//! What keeps a script from running what one of its drops typed at a shell. A
//! drop beside the copy zone types the paths, and so does one that was meant
//! for the copy zone and came before that was there. A line end that follows
//! would run them: Windows then opens the file, or asks what to open it with,
//! on the desktop of whoever started the script.

use std::path::{Path, PathBuf};

use crate::app::event::InputEvent;
use crate::app::keyboard::vk;

/// Whether a drop of the run may have left, on a command line, a path that
/// opens something. Once it has, this stays so until the run ends.
#[derive(Debug, Default)]
pub struct DroppedPaths {
    typed: bool,
}

impl DroppedPaths {
    /// Files of `paths` were let go. `on_copy_zone` says that the zone under
    /// the pointer offered to copy them: such a drop types nothing.
    pub fn dropped(&mut self, on_copy_zone: bool, paths: &[PathBuf]) {
        self.typed |= !on_copy_zone && paths.iter().any(|path| may_open(path));
    }

    pub fn typed(&self) -> bool {
        self.typed
    }

    /// Refuses input that could run such a line. `asked` says that a question
    /// is on the screen, which takes the next key so that no program gets it.
    /// Text is refused all the same: it comes unit by unit, and the first unit
    /// takes the question away.
    pub fn check(&self, event: &InputEvent, asked: bool) -> Result<(), String> {
        let line_end = |unit: u16| unit == u16::from(b'\r') || unit == u16::from(b'\n');
        let refused = match event {
            InputEvent::Key(stroke) => {
                !asked
                    && (stroke.vk == vk::RETURN || stroke.text.iter().any(|&unit| line_end(unit)))
            }
            InputEvent::Text { unit, .. } => line_end(*unit),
            _ => false,
        };
        self.refuse_if(refused)
    }

    /// [`DroppedPaths::check`] for a posted key, which is read a turn later: a
    /// question that is up now may be gone by then.
    pub fn check_posted(&self, key: u16) -> Result<(), String> {
        self.refuse_if(key == vk::RETURN)
    }

    fn refuse_if(&self, line_end: bool) -> Result<(), String> {
        if self.typed && line_end {
            return Err(
                "--keys: a line end was not sent: an earlier drop typed paths at a shell, \
                 which would run them, and no question is up that takes the key"
                    .to_owned(),
            );
        }
        Ok(())
    }
}

/// Whether there could be something to open under this name. The file need not
/// be there: a shell adds extensions to a name, so it is enough that its folder
/// is, or that this cannot be told.
fn may_open(path: &Path) -> bool {
    let folder = path.parent().filter(|_| path.is_absolute());
    folder.is_none_or(|folder| !matches!(folder.try_exists(), Ok(false)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev::script::{self, Step};

    /// The events of one token of a script.
    fn events(token: &str) -> Vec<InputEvent> {
        match script::parse(token).expect(token).pop() {
            Some(Step::Keys(events)) => events,
            other => panic!("not keys: {other:?}"),
        }
    }

    fn refused(dropped: &DroppedPaths, token: &str, asked: bool) -> bool {
        events(token)
            .iter()
            .any(|event| dropped.check(event, asked).is_err())
    }

    /// A drop beside the copy zone of a path in a folder that is there.
    fn typed() -> DroppedPaths {
        let mut dropped = DroppedPaths::default();
        dropped.dropped(false, &[std::env::temp_dir().join("no-such-file.t3k")]);
        dropped
    }

    const ENDS_A_LINE: [&str; 6] = ["Enter", "S-Enter", "C-Enter", "C-m", "C-j", r"text:a\r"];

    #[test]
    fn no_line_end_follows_a_drop_that_typed_paths() {
        let dropped = typed();
        assert!(dropped.typed());
        for token in ENDS_A_LINE.into_iter().chain([r"text:\n"]) {
            assert!(refused(&dropped, token, false), "{token}");
        }
        assert!(dropped.check_posted(vk::RETURN).is_err());
        // What ends no line goes on.
        for token in ["Esc", "a", "L", "Space", "Tab", "C-c", "text:abc"] {
            assert!(!refused(&dropped, token, false), "{token}");
        }
        assert!(dropped.check_posted(vk::ESCAPE).is_ok());
    }

    #[test]
    fn a_question_takes_a_key_but_no_text() {
        let dropped = typed();
        for token in ["Enter", "S-Enter", "C-m"] {
            assert!(!refused(&dropped, token, true), "{token}");
        }
        assert!(refused(&dropped, r"text:\r", true));
        assert!(dropped.check_posted(vk::RETURN).is_err());
    }

    #[test]
    fn a_drop_that_typed_nothing_to_open_holds_nothing_back() {
        let there = [std::env::temp_dir().join("no-such-file.t3k")];
        let mut copied = DroppedPaths::default();
        copied.dropped(true, &there);
        let mut nowhere = DroppedPaths::default();
        let missing = std::env::temp_dir()
            .join("t3k-no-such-folder")
            .join("a.txt");
        nowhere.dropped(false, &[missing]);
        for dropped in [DroppedPaths::default(), copied, nowhere] {
            assert!(!dropped.typed());
            for token in ENDS_A_LINE {
                assert!(!refused(&dropped, token, false), "{token}");
            }
            assert!(dropped.check_posted(vk::RETURN).is_ok());
        }
    }

    #[test]
    fn what_was_typed_stays_on_the_line_after_a_later_copy() {
        let mut dropped = typed();
        dropped.dropped(true, &[std::env::temp_dir().join("a.txt")]);
        assert!(dropped.typed());
    }

    #[test]
    fn one_path_that_may_open_something_is_enough() {
        let missing = std::env::temp_dir()
            .join("t3k-no-such-folder")
            .join("a.txt");
        for path in [
            std::env::temp_dir(),
            // Its folder is there, and a shell adds extensions to a name.
            std::env::temp_dir().join("no-such-program"),
            PathBuf::from(r"C:\"),
            PathBuf::from("relative.txt"),
        ] {
            let mut dropped = DroppedPaths::default();
            dropped.dropped(false, &[missing.clone(), path.clone()]);
            assert!(dropped.typed(), "{path:?}");
        }
    }
}
