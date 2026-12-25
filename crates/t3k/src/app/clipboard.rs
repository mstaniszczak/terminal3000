//! Where copies go and pastes come from: the Windows clipboard, or a private
//! one for `dev pane`, which must never touch what the user has copied.

use crate::win32::clipboard::SystemClipboard;

/// Largest clipboard text that is pasted, in bytes of its UTF-16 form.
pub const MAX_CLIPBOARD_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub enum Clipboard {
    System(SystemClipboard),
    /// Holds what a paste takes and what was copied last.
    Private {
        text: Option<String>,
        copied: Option<String>,
    },
}

/// The message about clipboard text that is too large to be pasted.
pub fn too_large(bytes: usize) -> String {
    format!(
        "the clipboard holds {bytes} bytes of text, more than the limit of {MAX_CLIPBOARD_BYTES}"
    )
}

impl Clipboard {
    /// The text on the clipboard, or `None` if it holds none.
    pub fn text(&self) -> Result<Option<String>, String> {
        match self {
            Self::System(system) => system.read_text(MAX_CLIPBOARD_BYTES),
            Self::Private { text, .. } => {
                let bytes = text
                    .as_deref()
                    .map_or(0, |text| text.encode_utf16().count().saturating_mul(2));
                if bytes > MAX_CLIPBOARD_BYTES {
                    Err(too_large(bytes))
                } else {
                    Ok(text.clone())
                }
            }
        }
    }

    pub fn set_text(&mut self, new: &str) -> Result<(), String> {
        match self {
            Self::System(system) => system.write_text(new),
            Self::Private { copied, .. } => {
                *copied = Some(new.to_owned());
                Ok(())
            }
        }
    }

    /// Takes the text a program copies (OSC 52), only from the focused pane:
    /// one the user does not look at must not replace what will be pasted. An
    /// empty text is left out: a program must not be able to empty what the user
    /// has copied.
    pub fn set_from_program(&mut self, text: &str, focused: bool) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        if !focused {
            return Err("clipboard copy ignored: the pane is not focused".to_owned());
        }
        self.set_text(&windows_line_ends(text))
            .map_err(|e| format!("a program's copy failed: {e}"))
    }
}

/// Every line end as CR LF, the form of text on the Windows clipboard.
pub fn windows_line_ends(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut after_cr = false;
    for ch in text.chars() {
        if ch == '\n' && !after_cr {
            out.push('\r');
        }
        after_cr = ch == '\r';
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_ends_become_cr_lf_once() {
        assert_eq!(
            windows_line_ends("a\nb\r\nc\rd\n\n"),
            "a\r\nb\r\nc\rd\r\n\r\n"
        );
        assert_eq!(windows_line_ends(""), "");
    }

    /// Regression: an empty OSC 52 copy emptied the clipboard.
    #[test]
    fn an_empty_copy_of_a_program_changes_nothing() {
        let mut clipboard = Clipboard::Private {
            text: None,
            copied: None,
        };
        clipboard.set_from_program("", true).expect("left out");
        assert_eq!(copied(&clipboard), None);
        clipboard.set_from_program("a\nb", true).expect("kept");
        clipboard.set_from_program("", true).expect("left out");
        assert_eq!(copied(&clipboard).as_deref(), Some("a\r\nb"));
    }

    fn copied(clipboard: &Clipboard) -> Option<String> {
        match clipboard {
            Clipboard::Private { copied, .. } => copied.clone(),
            Clipboard::System(_) => None,
        }
    }

    /// Regression: a program in a pane without the focus could replace what the
    /// user had copied.
    #[test]
    fn only_the_focused_pane_may_copy() {
        let mut clipboard = Clipboard::Private {
            text: None,
            copied: None,
        };
        clipboard.set_from_program("mine", true).expect("kept");
        let refused = clipboard
            .set_from_program("theirs", false)
            .expect_err("refused");
        assert_eq!(refused, "clipboard copy ignored: the pane is not focused");
        assert_eq!(copied(&clipboard).as_deref(), Some("mine"));
        // Nothing to say about a copy that would have done nothing.
        clipboard.set_from_program("", false).expect("left out");
    }

    #[test]
    fn the_private_clipboard_is_bounded_and_keeps_copies() {
        let mut clipboard = Clipboard::Private {
            text: Some("x".repeat(MAX_CLIPBOARD_BYTES / 2)),
            copied: None,
        };
        assert!(matches!(clipboard.text(), Ok(Some(_))));
        clipboard.set_text("copy").expect("kept");
        assert!(matches!(
            &clipboard,
            Clipboard::Private { copied: Some(copied), .. } if copied == "copy"
        ));
        let clipboard = Clipboard::Private {
            text: Some("x".repeat(MAX_CLIPBOARD_BYTES / 2 + 1)),
            copied: None,
        };
        assert!(clipboard.text().is_err());
    }
}
