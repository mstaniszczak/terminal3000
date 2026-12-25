//! The in-place editor for the name of a tab or a pane: one line of text and a
//! caret. It takes the events a pane would get and reads them through the same
//! [`Keyboard`], so that AltGr letters, dead keys and surrogate pairs arrive as
//! they do there. Nothing here calls Windows.

// Nothing opens it yet: this goes away when the chrome is connected.
#![allow(dead_code)]

use t3k_core::input::{KeyEvent, Mods};
use unicode_width::UnicodeWidthChar;

use super::event::InputEvent;
use super::keyboard::{Keyboard, Typed, vk};
use super::shortcuts::{self, Action};
use super::title::is_direction_control;
use crate::frame::chrome::{EditLook, text_cells};

/// The longest name, in characters (`char`s), which bounds it whatever is
/// combined with what.
pub const MAX_CHARS: usize = 60;

/// Joins the emoji around it into one.
const ZERO_WIDTH_JOINER: char = '\u{200D}';

/// What an event did to the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edited {
    /// Nothing to draw again.
    Unchanged,
    /// The text or the caret changed.
    Changed,
    /// A paste was asked for: the caller reads the clipboard and gives the text
    /// to [`LineEdit::insert`].
    Paste,
    /// The name is [`LineEdit::text`].
    Commit,
    /// The name stays as it was.
    Cancel,
}

fn changed(is: bool) -> Edited {
    if is {
        Edited::Changed
    } else {
        Edited::Unchanged
    }
}

/// Format characters that show nothing and join nothing: a zero width space,
/// the byte order mark, the word joiner and the soft hyphen. The joiner of
/// emoji and the variation selectors are part of what they stand with.
fn is_invisible_format(ch: char) -> bool {
    matches!(ch, '\u{200B}' | '\u{FEFF}' | '\u{2060}' | '\u{00AD}')
}

/// Whether a character may stand in a name: no control characters, which
/// includes line breaks and tabs, no line or paragraph separators, nothing
/// that reorders the text around it and nothing that only hides in it.
fn allowed(ch: char) -> bool {
    !ch.is_control()
        && !matches!(ch, '\u{2028}' | '\u{2029}')
        && !is_direction_control(ch)
        && !is_invisible_format(ch)
}

fn is_regional_indicator(ch: char) -> bool {
    matches!(ch, '\u{1F1E6}'..='\u{1F1FF}')
}

fn is_skin_tone(ch: char) -> bool {
    matches!(ch, '\u{1F3FB}'..='\u{1F3FF}')
}

/// Where what the user sees as one character ends, if one starts at `start`: a
/// character with the marks, selectors and skin tones that follow it, what a
/// joiner joins to it, or the two letters of a flag. Not the whole of the rules
/// of Unicode, but the caret never stands between a letter and its mark.
fn cluster_end(text: &str, start: usize) -> usize {
    let mut chars = text[start..].chars();
    let Some(first) = chars.next() else {
        return start;
    };
    let mut end = start + first.len_utf8();
    let mut previous = first;
    let mut half_a_flag = is_regional_indicator(first);
    for ch in chars {
        let joins = ch.width() == Some(0)
            || previous == ZERO_WIDTH_JOINER
            || is_skin_tone(ch)
            || half_a_flag && is_regional_indicator(ch);
        if !joins {
            break;
        }
        half_a_flag = false;
        previous = ch;
        end += ch.len_utf8();
    }
    end
}

/// Whether `piece` begins by joining `cluster`, which is one cluster.
fn joins(cluster: &str, piece: &str) -> bool {
    cluster_end(&format!("{cluster}{piece}"), 0) > cluster.len()
}

#[derive(Debug, Default)]
pub struct LineEdit {
    text: String,
    /// In bytes of `text`, always between two clusters.
    caret: usize,
    keyboard: Keyboard,
    /// A cluster that was removed because a later piece of it did not fit,
    /// with the pieces that have followed; more of them go the same way.
    dropped: Option<String>,
}

impl LineEdit {
    /// An editor of `name`, cleaned and cut like anything inserted, with the
    /// caret at its end.
    pub fn new(name: &str) -> Self {
        let mut edit = Self::default();
        edit.insert(name);
        edit
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether nothing of the text can be seen, so that the caller takes the
    /// name for an empty one.
    pub fn is_invisible(&self) -> bool {
        text_cells(&self.text) == 0
    }

    /// What the chrome draws: the text, and the cells before the caret, counted
    /// as the chrome draws them.
    pub fn look(&self) -> EditLook<'_> {
        EditLook {
            text: &self.text,
            caret: text_cells(&self.text[..self.caret]),
        }
    }

    pub fn handle(&mut self, event: &InputEvent) -> Edited {
        let typed = match event {
            InputEvent::Key(stroke) => self.keyboard.key(stroke),
            &InputEvent::Text { unit, repeat } => self.keyboard.text(unit, repeat),
            InputEvent::FocusLost => return Edited::Cancel,
            InputEvent::Mouse(_) | InputEvent::CaptureLost => None,
        };
        match typed {
            Some(Typed::Text(text)) => changed(self.insert(&text)),
            Some(Typed::Key { event, count }) => self.key(&event, count),
            None => Edited::Unchanged,
        }
    }

    /// Puts `text` at the caret, as typed or pasted: without what may not stand
    /// in a name, and as many whole clusters of it as still fit. A cluster can
    /// arrive a piece at a time; when a later piece does not fit, the cluster
    /// goes, for half a flag or a dangling joiner is no character. Returns
    /// whether the text changed.
    pub fn insert(&mut self, text: &str) -> bool {
        let room = MAX_CHARS.saturating_sub(self.text.chars().count());
        // One more than fits tells whether the last that fits is whole. A large
        // clipboard is not copied.
        let clean: String = text
            .chars()
            .filter(|&ch| allowed(ch))
            .take(room + 1)
            .collect();
        if clean.is_empty() {
            return false;
        }
        if let Some(dropped) = &mut self.dropped {
            if joins(dropped, &clean) {
                // Bounded: the pieces of one cluster beyond the limit say
                // nothing more.
                if dropped.len() < 4 * MAX_CHARS {
                    dropped.push_str(&clean);
                }
                return false;
            }
            self.dropped = None;
        }
        let (mut fits, mut chars) = (0, 0);
        while fits < clean.len() {
            let end = cluster_end(&clean, fits);
            chars += clean[fits..end].chars().count();
            if chars > room {
                break;
            }
            fits = end;
        }
        if fits == 0 {
            return self.drop_continued(&clean);
        }
        self.text.insert_str(self.caret, &clean[..fits]);
        self.caret += fits;
        self.settle();
        true
    }

    /// Removes the cluster before the caret if `piece`, which does not fit,
    /// belongs to it. Returns whether it did.
    fn drop_continued(&mut self, piece: &str) -> bool {
        let from = self.previous();
        if from == self.caret || !joins(&self.text[from..self.caret], piece) {
            return false;
        }
        self.dropped = Some(format!("{}{piece}", &self.text[from..self.caret]));
        self.text.replace_range(from..self.caret, "");
        self.caret = from;
        self.settle();
        true
    }

    fn key(&mut self, event: &KeyEvent, count: u16) -> Edited {
        let Mods {
            shift, ctrl, alt, ..
        } = event.mods;
        // The shortcuts of a pane, and the Ctrl+V of every text field.
        if shortcuts::action(event.vk, event.mods) == Some(Action::Paste)
            || event.vk == u16::from(b'V') && ctrl && !alt && !shift
        {
            return Edited::Paste;
        }
        // More than the longest name does nothing more.
        let count = usize::from(count.max(1)).min(MAX_CHARS);
        match event.vk {
            // A key still held from before the editor opened says nothing.
            vk::RETURN if !ctrl && !alt => {
                if event.repeat {
                    Edited::Unchanged
                } else {
                    Edited::Commit
                }
            }
            vk::ESCAPE => {
                if event.repeat {
                    Edited::Unchanged
                } else {
                    Edited::Cancel
                }
            }
            key @ (vk::BACK | vk::DELETE | vk::LEFT | vk::RIGHT | vk::HOME | vk::END) if !alt => {
                let before = (self.caret, self.text.len());
                self.dropped = None;
                for _ in 0..count {
                    match key {
                        vk::BACK => self.backspace(),
                        vk::DELETE => self.delete(),
                        vk::LEFT if ctrl => self.word_left(),
                        vk::LEFT => self.caret = self.previous(),
                        vk::RIGHT if ctrl => self.word_right(),
                        vk::RIGHT => self.caret = self.next(),
                        vk::HOME => self.caret = 0,
                        _ => self.caret = self.text.len(),
                    }
                }
                changed(before != (self.caret, self.text.len()))
            }
            // As for a pane: AltGr arrives as Ctrl+Alt and makes text, while
            // Ctrl or Alt alone make a shortcut. A dead key has no text yet.
            _ if ctrl == alt => changed(self.insert(&event.text.repeat(count))),
            _ => Edited::Unchanged,
        }
    }

    /// The start of the cluster before the caret.
    fn previous(&self) -> usize {
        let mut at = 0;
        loop {
            let end = cluster_end(&self.text, at);
            if end >= self.caret || end == at {
                return at;
            }
            at = end;
        }
    }

    /// The end of the cluster after the caret.
    fn next(&self) -> usize {
        cluster_end(&self.text, self.caret)
    }

    /// Moves the caret on to the next boundary if a change left it inside a
    /// cluster.
    fn settle(&mut self) {
        let mut at = 0;
        while at < self.caret && at < self.text.len() {
            at = cluster_end(&self.text, at);
        }
        self.caret = at;
    }

    fn backspace(&mut self) {
        let from = self.previous();
        self.text.replace_range(from..self.caret, "");
        self.caret = from;
        self.settle();
    }

    fn delete(&mut self) {
        let to = self.next();
        self.text.replace_range(self.caret..to, "");
        self.settle();
    }

    fn space_at(&self, at: usize) -> bool {
        self.text[at..].starts_with(char::is_whitespace)
    }

    /// Back over spaces and then over the word before them.
    fn word_left(&mut self) {
        while self.caret > 0 && self.space_at(self.previous()) {
            self.caret = self.previous();
        }
        while self.caret > 0 && !self.space_at(self.previous()) {
            self.caret = self.previous();
        }
    }

    /// On over the word and then over the spaces, to the start of the next.
    fn word_right(&mut self) {
        while self.caret < self.text.len() && !self.space_at(self.caret) {
            self.caret = self.next();
        }
        while self.caret < self.text.len() && self.space_at(self.caret) {
            self.caret = self.next();
        }
    }
}

#[cfg(test)]
mod tests {
    use t3k_core::input::MouseButton;

    use super::*;
    use crate::app::event::{KeyStroke, MouseInput, MouseKind};

    const NONE: Mods = mods(false, false, false);
    const SHIFT: Mods = mods(true, false, false);
    const CTRL: Mods = mods(false, true, false);
    const ALT: Mods = mods(false, false, true);
    const ALTGR: Mods = mods(false, true, true);

    const fn mods(shift: bool, ctrl: bool, alt: bool) -> Mods {
        Mods {
            shift,
            ctrl,
            alt,
            win: false,
        }
    }

    fn stroke(vk: u16, mods: Mods, text: &str) -> KeyStroke {
        KeyStroke {
            vk,
            mods,
            count: 1,
            text: text.encode_utf16().collect(),
            ..KeyStroke::default()
        }
    }

    fn press(edit: &mut LineEdit, key: u16, mods: Mods) -> Edited {
        edit.handle(&InputEvent::Key(stroke(key, mods, "")))
    }

    /// Text without key presses, one UTF-16 unit at a time, as it arrives.
    fn type_text(edit: &mut LineEdit, text: &str) {
        for unit in text.encode_utf16() {
            edit.handle(&InputEvent::Text { unit, repeat: 1 });
        }
    }

    /// The text with `|` where the caret is.
    fn shown(edit: &LineEdit) -> String {
        let (before, after) = edit.text.split_at(edit.caret);
        format!("{before}|{after}")
    }

    fn cells(edit: &LineEdit) -> u16 {
        edit.look().caret
    }

    #[test]
    fn altgr_and_dead_keys_type_their_letters() {
        let mut edit = LineEdit::new("");
        // As Windows reports AltGr on the Polish programmer's layout: a made-up
        // left Ctrl, the right Alt, then the letter with both held.
        for (key, letter) in [(b'A', "ą"), (b'X', "ź"), (b'Z', "ż")] {
            let alt = KeyStroke {
                extended: true,
                ..stroke(vk::MENU, ALTGR, "")
            };
            for stroke in [
                stroke(vk::CONTROL, CTRL, ""),
                alt,
                stroke(u16::from(key), ALTGR, letter),
            ] {
                edit.handle(&InputEvent::Key(stroke));
            }
        }
        assert_eq!(shown(&edit), "ąźż|");

        let dead = KeyStroke {
            dead: true,
            ..stroke(0xDE, NONE, "")
        };
        assert_eq!(edit.handle(&InputEvent::Key(dead)), Edited::Unchanged);
        let composed = stroke(u16::from(b'O'), NONE, "ó");
        assert_eq!(edit.handle(&InputEvent::Key(composed)), Edited::Changed);
        // A letter that does not combine brings both characters.
        edit.handle(&InputEvent::Key(stroke(u16::from(b'X'), NONE, "'x")));
        assert_eq!(shown(&edit), "ąźżó'x|");
        assert_eq!(cells(&edit), 6);
    }

    #[test]
    fn a_surrogate_pair_is_one_character() {
        let mut edit = LineEdit::new("a");
        let units: Vec<u16> = "😀".encode_utf16().collect();
        let first = InputEvent::Text {
            unit: units[0],
            repeat: 1,
        };
        assert_eq!(edit.handle(&first), Edited::Unchanged);
        let second = InputEvent::Text {
            unit: units[1],
            repeat: 1,
        };
        assert_eq!(edit.handle(&second), Edited::Changed);
        assert_eq!((shown(&edit).as_str(), cells(&edit)), ("a😀|", 3));
        press(&mut edit, vk::LEFT, NONE);
        assert_eq!((shown(&edit).as_str(), cells(&edit)), ("a|😀", 1));
        press(&mut edit, vk::RIGHT, NONE);
        press(&mut edit, vk::BACK, NONE);
        assert_eq!(shown(&edit), "a|");
    }

    /// Marks, joined emoji, skin tones and flags are each one step of the caret
    /// and go as a whole.
    #[test]
    fn what_is_seen_as_one_character_is_never_split() {
        for cluster in [
            "e\u{301}",
            "o\u{302}\u{301}",
            "👨\u{200D}👩\u{200D}👧",
            "👍\u{1F3FD}",
            "\u{1F1F5}\u{1F1F1}",
            "❤\u{FE0F}",
        ] {
            let mut edit = LineEdit::new(&format!("a{cluster}b"));
            press(&mut edit, vk::LEFT, NONE);
            press(&mut edit, vk::LEFT, NONE);
            assert_eq!(shown(&edit), format!("a|{cluster}b"));
            press(&mut edit, vk::RIGHT, NONE);
            assert_eq!(shown(&edit), format!("a{cluster}|b"));
            press(&mut edit, vk::BACK, NONE);
            assert_eq!(shown(&edit), "a|b", "{cluster:?}");
            let mut edit = LineEdit::new(cluster);
            press(&mut edit, vk::HOME, NONE);
            press(&mut edit, vk::DELETE, NONE);
            assert_eq!(shown(&edit), "|", "{cluster:?}");
        }
        // Two flags are two.
        let mut edit = LineEdit::new("\u{1F1F5}\u{1F1F1}\u{1F1E9}\u{1F1EA}");
        press(&mut edit, vk::BACK, NONE);
        assert_eq!(shown(&edit), "\u{1F1F5}\u{1F1F1}|");
    }

    /// A mark typed after its letter joins it, and one typed before a letter
    /// leaves the caret behind what it now belongs to.
    #[test]
    fn the_caret_stays_between_clusters_when_text_joins() {
        let mut edit = LineEdit::new("eb");
        press(&mut edit, vk::LEFT, NONE);
        type_text(&mut edit, "\u{301}");
        assert_eq!(shown(&edit), "e\u{301}|b");
        press(&mut edit, vk::LEFT, NONE);
        assert_eq!(shown(&edit), "|e\u{301}b");
        // A joiner takes the next character with it.
        let mut edit = LineEdit::new("👩");
        press(&mut edit, vk::HOME, NONE);
        type_text(&mut edit, "👨\u{200D}");
        assert_eq!(shown(&edit), "👨\u{200D}👩|");
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let mut edit = LineEdit::new("a中文e\u{301}");
        assert_eq!(cells(&edit), 6);
        press(&mut edit, vk::LEFT, NONE);
        assert_eq!(cells(&edit), 5);
        press(&mut edit, vk::LEFT, NONE);
        assert_eq!(cells(&edit), 3);
        assert_eq!(edit.look().text, "a中文e\u{301}");
    }

    #[test]
    fn a_name_is_at_most_sixty_characters() {
        let mut edit = LineEdit::new(&"ż".repeat(100));
        assert_eq!(edit.text(), "ż".repeat(MAX_CHARS));
        assert!(!edit.insert("a"));
        press(&mut edit, vk::BACK, NONE);
        type_text(&mut edit, "😀");
        assert_eq!(edit.text().chars().count(), MAX_CHARS);
        assert!(edit.text().ends_with('😀'));

        // A letter with its mark goes in whole or not at all.
        let mut edit = LineEdit::new(&"a".repeat(59));
        assert!(!edit.insert("e\u{301}x"));
        let mut edit = LineEdit::new(&"a".repeat(58));
        assert!(edit.insert("e\u{301}x"));
        assert_eq!(edit.text(), format!("{}e\u{301}", "a".repeat(58)));
        // A further mark for the last letter has no room: the letter goes
        // with it rather than stand without one of its marks.
        type_text(&mut edit, "\u{301}");
        assert_eq!(edit.text(), "a".repeat(58));

        // In the middle of a full name nothing moves.
        let mut edit = LineEdit::new(&"b".repeat(60));
        press(&mut edit, vk::HOME, NONE);
        assert!(!edit.insert("x"));
        assert_eq!(cells(&edit), 0);
    }

    /// Regression: the emoji panel sends one code point at a time, and the
    /// limit left a lone regional indicator of a flag, or a dangling joiner of
    /// a family.
    #[test]
    fn a_cluster_that_arrives_in_pieces_is_not_cut_by_the_limit() {
        let full = "a".repeat(59);
        for cluster in [
            "\u{1F1F5}\u{1F1F1}",
            "👨\u{200D}👩\u{200D}👧",
            "👍\u{1F3FD}",
            "❤\u{FE0F}",
        ] {
            let mut edit = LineEdit::new(&full);
            type_text(&mut edit, cluster);
            assert_eq!(shown(&edit), format!("{full}|"), "{cluster:?}");
            // What comes after it is taken again.
            type_text(&mut edit, "z");
            assert_eq!(shown(&edit), format!("{full}z|"), "{cluster:?}");
        }
        // With room for all of it, it stays.
        let mut edit = LineEdit::new(&"a".repeat(58));
        type_text(&mut edit, "\u{1F1F5}\u{1F1F1}");
        assert_eq!(edit.text().chars().count(), MAX_CHARS);
        // Two flags at the limit: the first is whole and stays.
        type_text(&mut edit, "\u{1F1E9}\u{1F1EA}");
        assert!(edit.text().ends_with("\u{1F1F5}\u{1F1F1}"));
        // An editing key ends what was dropped.
        let mut edit = LineEdit::new(&full);
        type_text(&mut edit, "👨\u{200D}");
        press(&mut edit, vk::BACK, NONE);
        type_text(&mut edit, "👩");
        assert_eq!(shown(&edit), format!("{}👩|", "a".repeat(58)));
    }

    #[test]
    fn the_caret_counts_cells_as_the_chrome_draws_them() {
        // `unicode-width` gives this one three cells; the chrome clamps to two.
        let edit = LineEdit::new("\u{17D8}");
        assert_eq!(cells(&edit), 2);
    }

    #[test]
    fn what_only_hides_in_a_name_is_left_out() {
        let mut edit = LineEdit::new("a\u{200B}b\u{FEFF}c\u{2060}d\u{00AD}e");
        assert_eq!(edit.text(), "abcde");
        assert!(!edit.insert("\u{200B}\u{FEFF}\u{2060}\u{00AD}"));
        assert!(!edit.is_invisible());
        assert!(LineEdit::new("").is_invisible());
        // A joiner and a selector are kept, and alone they show nothing.
        let edit = LineEdit::new("\u{200D}\u{FE0F}");
        assert_eq!(edit.text(), "\u{200D}\u{FE0F}");
        assert!(edit.is_invisible());
        assert!(!LineEdit::new("👨\u{200D}👩").is_invisible());
    }

    #[test]
    fn a_paste_is_one_clean_line() {
        let mut edit = LineEdit::new("[]");
        press(&mut edit, vk::LEFT, NONE);
        let pasted = "one\r\ntwo\n\tthree\x1b[31m\x07\x7f\u{9b}\u{2028}\u{2029}\
                      \u{202E}\u{2066}four\u{200F}\u{061C}";
        assert!(edit.insert(pasted));
        assert_eq!(shown(&edit), "[onetwothree[31mfour|]");
        assert!(!edit.insert("\r\n\u{202E}"));
        assert!(!edit.insert(""));
        // A large clipboard: only the start is taken.
        let mut edit = LineEdit::new("");
        assert!(edit.insert(&"x\n".repeat(1_000_000)));
        assert_eq!(edit.text(), "x".repeat(MAX_CHARS));
    }

    #[test]
    fn every_key_at_both_ends() {
        let keys = [
            (vk::BACK, NONE),
            (vk::LEFT, NONE),
            (vk::LEFT, CTRL),
            (vk::HOME, NONE),
        ];
        let ends = [
            (vk::DELETE, NONE),
            (vk::RIGHT, NONE),
            (vk::RIGHT, CTRL),
            (vk::END, NONE),
        ];
        let mut empty = LineEdit::new("");
        for (key, mods) in keys.into_iter().chain(ends) {
            assert_eq!(press(&mut empty, key, mods), Edited::Unchanged, "{key:#x}");
            assert_eq!(shown(&empty), "|");
        }
        let mut edit = LineEdit::new("żółw");
        for (key, mods) in ends {
            assert_eq!(press(&mut edit, key, mods), Edited::Unchanged, "{key:#x}");
        }
        assert_eq!(press(&mut edit, vk::HOME, NONE), Edited::Changed);
        for (key, mods) in keys {
            assert_eq!(press(&mut edit, key, mods), Edited::Unchanged, "{key:#x}");
        }
        assert_eq!(shown(&edit), "|żółw");
        press(&mut edit, vk::DELETE, NONE);
        assert_eq!(shown(&edit), "|ółw");
        press(&mut edit, vk::RIGHT, NONE);
        assert_eq!(shown(&edit), "ó|łw");
        press(&mut edit, vk::END, NONE);
        press(&mut edit, vk::BACK, CTRL);
        assert_eq!(shown(&edit), "ół|");
        press(&mut edit, vk::HOME, CTRL);
        assert_eq!(shown(&edit), "|ół");
    }

    #[test]
    fn ctrl_arrows_go_by_words() {
        let mut edit = LineEdit::new("  zażółć  gęślą jaźń ");
        let mut left = Vec::new();
        while press(&mut edit, vk::LEFT, CTRL) == Edited::Changed {
            left.push(shown(&edit));
        }
        assert_eq!(
            left,
            [
                "  zażółć  gęślą |jaźń ",
                "  zażółć  |gęślą jaźń ",
                "  |zażółć  gęślą jaźń ",
                "|  zażółć  gęślą jaźń ",
            ]
        );
        let mut right = Vec::new();
        while press(&mut edit, vk::RIGHT, CTRL) == Edited::Changed {
            right.push(shown(&edit));
        }
        assert_eq!(
            right,
            [
                "  |zażółć  gęślą jaźń ",
                "  zażółć  |gęślą jaźń ",
                "  zażółć  gęślą |jaźń ",
                "  zażółć  gęślą jaźń |",
            ]
        );
    }

    #[test]
    fn enter_commits_and_escape_cancels() {
        let mut edit = LineEdit::new("name");
        assert_eq!(press(&mut edit, vk::RETURN, NONE), Edited::Commit);
        assert_eq!(press(&mut edit, vk::RETURN, SHIFT), Edited::Commit);
        assert_eq!(press(&mut edit, vk::RETURN, CTRL), Edited::Unchanged);
        assert_eq!(press(&mut edit, vk::ESCAPE, NONE), Edited::Cancel);
        assert_eq!(edit.handle(&InputEvent::FocusLost), Edited::Cancel);
        // Held from before the editor opened.
        for key in [vk::RETURN, vk::ESCAPE] {
            let held = KeyStroke {
                repeat: true,
                ..stroke(key, NONE, "")
            };
            assert_eq!(edit.handle(&InputEvent::Key(held)), Edited::Unchanged);
        }
        assert_eq!(edit.text(), "name");
    }

    #[test]
    fn shortcuts_type_nothing() {
        let mut edit = LineEdit::new("a");
        let v = u16::from(b'V');
        for (key, mods, text) in [
            (v, ALT, "v"),
            (u16::from(b'C'), CTRL, "\x03"),
            (vk::TAB, NONE, "\t"),
            (vk::UP, NONE, ""),
            (vk::LEFT, ALT, ""),
        ] {
            let event = InputEvent::Key(stroke(key, mods, text));
            assert_eq!(edit.handle(&event), Edited::Unchanged, "{key:#x}");
        }
        assert_eq!(shown(&edit), "a|");
        for (key, mods) in [(v, CTRL), (v, mods(true, true, false)), (vk::INSERT, SHIFT)] {
            assert_eq!(press(&mut edit, key, mods), Edited::Paste, "{key:#x}");
        }
        let mouse = InputEvent::Mouse(MouseInput {
            kind: MouseKind::Down(MouseButton::Left),
            x: 0,
            y: 0,
            mods: NONE,
            time: 0,
        });
        assert_eq!(edit.handle(&mouse), Edited::Unchanged);
        assert_eq!(edit.handle(&InputEvent::CaptureLost), Edited::Unchanged);
        assert_eq!(shown(&edit), "a|");
    }

    #[test]
    fn a_held_key_counts_as_often_as_it_repeated() {
        let mut edit = LineEdit::new("");
        let held = KeyStroke {
            count: 3,
            repeat: true,
            ..stroke(u16::from(b'X'), NONE, "x")
        };
        edit.handle(&InputEvent::Key(held));
        assert_eq!(shown(&edit), "xxx|");
        let left = KeyStroke {
            count: u16::MAX,
            ..stroke(vk::LEFT, NONE, "")
        };
        edit.handle(&InputEvent::Key(left));
        assert_eq!(shown(&edit), "|xxx");
        edit.handle(&InputEvent::Text {
            unit: u16::from(b'y'),
            repeat: u16::MAX,
        });
        assert_eq!(edit.text().chars().count(), MAX_CHARS);
    }
}
