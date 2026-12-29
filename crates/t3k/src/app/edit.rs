//! The in-place editor for the name of a tab or a pane: one line of text and a
//! caret. It takes the events a pane would get and reads them through the same
//! [`Keyboard`], so that AltGr letters, dead keys and surrogate pairs arrive as
//! they do there. Nothing here calls Windows.

use t3k_core::input::{KeyEvent, Mods};
use unicode_width::UnicodeWidthChar;

use super::event::InputEvent;
use super::keyboard::{Keyboard, Typed, vk};
use super::shortcuts;
use super::title::is_direction_control;
use crate::frame::chrome::{EditLook, text_cells};

/// The longest name, in characters: Unicode scalar values (`char`s), not cells
/// and not what is seen as one character, so that a name is bounded whatever is
/// combined with what.
pub const MAX_CHARS: usize = 60;

/// Joins the emoji around it into one.
const ZERO_WIDTH_JOINER: char = '\u{200D}';

/// Starts the flags of regions, which spell them out in tag characters.
const BLACK_FLAG: char = '\u{1F3F4}';

/// Ends such a flag.
const CANCEL_TAG: char = '\u{E007F}';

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
    /// The name is [`LineEdit::text`], the same as [`LineEdit::finish`] returns.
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

/// Characters that show nothing, or a blank that is no space, wherever they
/// stand, so that two names with and without one look the same: the soft
/// hyphen, the fillers and invisible vowels, the zero width space and
/// non-joiner, the word joiner, the invisible operators, the byte order mark,
/// the format characters that the settings reader also refuses and the code
/// points that Unicode reserves to be ignored. The joiner, the variation
/// selectors and the tags show nothing either; [`Tail`] says where they may
/// stand.
fn hides(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{0600}'..='\u{0605}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200C}'
            | '\u{2060}'..='\u{2065}'
            | '\u{206A}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E001F}'
            | '\u{E0080}'..='\u{E00FF}'
            | '\u{E01F0}'..='\u{E0FFF}'
    )
}

/// Whether a character may stand in a name at all: no control characters, which
/// includes line breaks and tabs, no line or paragraph separators, nothing
/// that reorders the text around it and nothing that only hides in it.
fn allowed(ch: char) -> bool {
    !ch.is_control()
        && !matches!(ch, '\u{2028}' | '\u{2029}')
        && !is_direction_control(ch)
        && !hides(ch)
}

/// The variation selectors, which choose how the character before them looks.
fn is_variation_selector(ch: char) -> bool {
    matches!(ch, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

/// The Han characters.
fn is_ideograph(ch: char) -> bool {
    matches!(
        ch,
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{3FFFF}'
    )
}

/// Whether `selector` can change how `base` looks: the selectors of ideographs
/// only that of an ideograph, the others also that of an emoji, of a symbol
/// that has an emoji form and of the key of a keycap. After any other character
/// a selector would only hide.
fn selects(selector: char, base: char) -> bool {
    is_ideograph(base)
        || selector <= '\u{FE0F}'
            && (is_pictograph(base)
                || matches!(
                    base,
                    '0'..='9'
                        | '#'
                        | '*'
                        | '\u{00A9}'
                        | '\u{00AE}'
                        | '\u{203C}'
                        | '\u{2049}'
                        | '\u{2122}'
                        | '\u{2139}'
                        | '\u{2934}'
                        | '\u{2935}'
                        | '\u{3030}'
                        | '\u{303D}'
                        | '\u{3297}'
                        | '\u{3299}'
                ))
}

fn is_tag(ch: char) -> bool {
    matches!(ch, '\u{E0020}'..=CANCEL_TAG)
}

/// The symbols and emoji a joiner can join, by the blocks they are in; neither
/// the letters of flags nor the skin tones.
fn is_pictograph(ch: char) -> bool {
    matches!(
        ch,
        '\u{2194}'..='\u{21AA}'
            | '\u{2300}'..='\u{27BF}'
            | '\u{2B00}'..='\u{2BFF}'
            | '\u{1F000}'..='\u{1F1E5}'
            | '\u{1F200}'..='\u{1F3FA}'
            | '\u{1F400}'..='\u{1FAFF}'
    )
}

fn is_regional_indicator(ch: char) -> bool {
    matches!(ch, '\u{1F1E6}'..='\u{1F1FF}')
}

fn is_skin_tone(ch: char) -> bool {
    matches!(ch, '\u{1F3FB}'..='\u{1F3FF}')
}

/// Whether `text` ends in an emoji, with or without its selector or skin tone.
fn ends_in_emoji(text: &str) -> bool {
    text.chars()
        .rev()
        .find(|&ch| !is_variation_selector(ch) && !is_skin_tone(ch))
        .is_some_and(is_pictograph)
}

/// What the next character would follow, which decides whether one that shows
/// nothing by itself may stand there:
///
/// - a joiner only after an emoji, with or without its selector or skin tone;
/// - a variation selector only after a character it [`selects`] a look of;
/// - a tag only in the flag of a region, after the black flag or another tag,
///   and the one that ends the flag only after another tag.
struct Tail {
    last: Option<char>,
    /// The text ends in an emoji.
    emoji: bool,
}

impl Tail {
    fn of(text: &str) -> Self {
        Self {
            last: text.chars().next_back(),
            emoji: ends_in_emoji(text),
        }
    }

    /// Whether `ch` may come next; if so, it is now the last.
    fn takes(&mut self, ch: char) -> bool {
        let taken = if ch == ZERO_WIDTH_JOINER {
            self.emoji
        } else if is_variation_selector(ch) {
            self.last.is_some_and(|last| selects(ch, last))
        } else if is_tag(ch) {
            self.last.is_some_and(|last| {
                is_tag(last) && last != CANCEL_TAG || last == BLACK_FLAG && ch != CANCEL_TAG
            })
        } else {
            true
        };
        if taken {
            self.emoji =
                is_pictograph(ch) || self.emoji && (is_variation_selector(ch) || is_skin_tone(ch));
            self.last = Some(ch);
        }
        taken
    }
}

/// A cluster, what the user sees as one character, as far as it has been read:
/// what decides whether the next character is part of it. A cluster is a
/// character with the marks, selectors, tags and skin tones that follow it, the
/// emoji a joiner joins to it, or the two letters of a flag. That is not the
/// whole of the rules of Unicode, but the caret never stands between a letter
/// and its mark.
#[derive(Debug, Clone, Copy)]
struct Cluster {
    last: char,
    /// It is one letter of a flag, waiting for the other.
    half_a_flag: bool,
}

impl Cluster {
    fn new(first: char) -> Self {
        Self {
            last: first,
            half_a_flag: is_regional_indicator(first),
        }
    }

    /// Whether `ch` is part of the cluster; if so, it has been added.
    fn takes(&mut self, ch: char) -> bool {
        let joins = ch.width() == Some(0)
            || self.last == ZERO_WIDTH_JOINER && is_pictograph(ch)
            || is_skin_tone(ch)
            || self.half_a_flag && is_regional_indicator(ch);
        if joins {
            self.last = ch;
            self.half_a_flag = false;
        }
        joins
    }
}

/// Where the cluster that starts at `start` ends.
fn cluster_end(text: &str, start: usize) -> usize {
    let mut chars = text[start..].chars();
    let Some(first) = chars.next() else {
        return start;
    };
    let mut cluster = Cluster::new(first);
    let rest: usize = chars
        .take_while(|&ch| cluster.takes(ch))
        .map(char::len_utf8)
        .sum();
    start + first.len_utf8() + rest
}

/// Whether the letters of flags at the start of `piece` are odd in number, so
/// that the first of them completes a letter that waits before it.
fn completes_a_flag(piece: impl Iterator<Item = char>) -> bool {
    piece.take_while(|&ch| is_regional_indicator(ch)).count() % 2 == 1
}

/// What is before the caret when it is only a part of a character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Half {
    /// A joiner with no emoji after it yet.
    Joiner,
    /// One letter of a flag.
    Flag,
    /// The tags of a flag whose end has not come.
    Tags,
}

impl Half {
    /// Whether `piece` goes on with what is missing.
    fn awaits(self, mut piece: impl Iterator<Item = char>) -> bool {
        match self {
            Half::Joiner => piece.next().is_some_and(is_pictograph),
            Half::Flag => completes_a_flag(piece),
            Half::Tags => piece.next().is_some_and(is_tag),
        }
    }
}

/// One line of text being typed.
///
/// A character can arrive a piece at a time, as from the emoji panel. While the
/// last piece has left one incomplete (a joiner with no emoji yet, one letter
/// of a flag, tags without their end) the editor is *open*: the caret stays
/// right behind the piece, even if the text after it could be read as the rest.
/// The next piece completes it. Any other piece, Enter and
/// [`finish`](Self::finish) take the incomplete part out, and so do Backspace,
/// Delete, the arrows, Home and End before they do their work. A letter of a
/// flag differs, for it can be seen, and a key press should not take two
/// visible characters:
///
/// - Backspace takes out the letter and does nothing more;
/// - Delete and the keys that move keep it as an ordinary character;
/// - where it cannot stand by itself, because the text after the caret would be
///   read with it, it goes: Delete then does nothing more, the keys that move
///   still move.
///
/// Keys that mean nothing here, such as Up, Tab, Page Up and Ctrl+C, leave the
/// editor open, and so does the request to paste.
///
/// Whenever the editor is not open, which includes after
/// [`finish`](Self::finish) and after [`Edited::Commit`], every joiner in the
/// text is between two emoji, every run of tags follows a black flag and ends
/// its flag, every variation selector follows a character it can change, and
/// the editor has left no flag with one letter of its own making (a letter that
/// a key has kept is the user's).
#[derive(Debug, Default)]
pub struct LineEdit {
    text: String,
    /// In bytes of `text`, between two clusters unless `open`.
    caret: usize,
    keyboard: Keyboard,
    /// What is before the caret waits for the next piece.
    open: bool,
    /// The cluster the limit cut, as it would have been: further pieces of it
    /// are refused too, and do not join what is left in the text.
    cut: Option<Cluster>,
    /// The whole text is selected: what comes next stands in its place.
    selected: bool,
    /// The longest text in characters, if it is not [`MAX_CHARS`].
    limit: Option<usize>,
}

impl LineEdit {
    /// An editor of `name`, cleaned and cut like anything inserted, with the
    /// caret at its end.
    pub fn new(name: &str) -> Self {
        Self::of(name, None)
    }

    /// [`LineEdit::new`] for a text of at most `limit` characters.
    pub fn with_limit(text: &str, limit: usize) -> Self {
        Self::of(text, Some(limit))
    }

    fn of(name: &str, limit: Option<usize>) -> Self {
        let mut edit = Self {
            limit,
            ..Self::default()
        };
        edit.insert(name);
        // The name is all there is: nothing more of it is on its way. A letter
        // of a flag that it brought by itself is its own.
        edit.open = false;
        edit.cut = None;
        edit.tidy();
        edit
    }

    /// The text for a caller that ends the edit other than by
    /// [`Edited::Commit`], as by a click outside the field: without what still
    /// waited for the rest of it.
    pub fn finish(mut self) -> String {
        self.seal();
        self.text
    }

    /// The text as it is being typed. While the editor is open it can end a
    /// character half way; to store it, use [`finish`](Self::finish) or wait for
    /// [`Edited::Commit`].
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether nothing of the name that [`finish`](Self::finish) would return
    /// can be seen, so that the caller takes it for an empty one.
    pub fn is_invisible(&self) -> bool {
        let waiting = self
            .open
            .then(|| self.half())
            .flatten()
            .map_or(0, |(_, bytes)| bytes);
        text_cells(&self.text[..self.caret - waiting]) == 0
            && text_cells(&self.text[self.caret..]) == 0
    }

    /// Selects the whole text, so that the next text typed or pasted takes its
    /// place.
    pub fn select_all(&mut self) {
        self.seal();
        self.caret = self.text.len();
        self.selected = !self.text.is_empty();
    }

    /// Whether the whole text is selected.
    pub fn is_selected(&self) -> bool {
        self.selected
    }

    fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
        self.open = false;
        self.cut = None;
        self.selected = false;
    }

    fn limit(&self) -> usize {
        self.limit.unwrap_or(MAX_CHARS)
    }

    /// What the chrome draws.
    pub fn look(&self) -> EditLook<'_> {
        EditLook {
            text: &self.text,
            caret: self.caret,
        }
    }

    pub fn handle(&mut self, event: &InputEvent) -> Edited {
        let typed = match event {
            InputEvent::Key(stroke) => self.keyboard.key(stroke),
            &InputEvent::Text { unit, repeat } => self.keyboard.text(unit, repeat),
            InputEvent::FocusLost => return Edited::Cancel,
            InputEvent::KeyUp(_)
            | InputEvent::Mouse(_)
            | InputEvent::PointerLeft
            | InputEvent::CaptureLost => None,
        };
        match typed {
            Some(Typed::Text(text)) => changed(self.insert(&text)),
            Some(Typed::Key { event, count }) => self.key(&event, count),
            None => Edited::Unchanged,
        }
    }

    /// Puts `text` at the caret, as typed or pasted: without what may not stand
    /// in a name, and as many whole clusters of it as still fit. Returns whether
    /// the text changed.
    ///
    /// A cluster can arrive a piece at a time. What does not fit is refused,
    /// and so are the further pieces of its cluster; what arrived before stays,
    /// unless it is only a part as it stands.
    pub fn insert(&mut self, text: &str) -> bool {
        let mut piece = text.chars().filter(|&ch| allowed(ch)).peekable();
        if piece.peek().is_none() {
            return false;
        }
        let replaced = self.selected;
        if replaced {
            self.clear();
        }
        if let Some(mut cut) = self.cut.take() {
            // The rest of what was refused. A letter of a flag only if it is
            // the one that was missing.
            if !cut.half_a_flag || completes_a_flag(piece.clone()) {
                while piece.next_if(|&ch| cut.takes(ch)).is_some() {}
                if piece.peek().is_none() {
                    self.cut = Some(cut);
                    return false;
                }
            }
        }
        let closed = self.open
            && self
                .half()
                .is_some_and(|(half, _)| !half.awaits(piece.clone()))
            && self.close();
        let mut changed = replaced || closed;
        let room = self.limit().saturating_sub(self.text.chars().count());
        let mut tail = Tail::of(&self.text[..self.caret]);
        // One more than fits tells whether the last that fits is whole. A large
        // clipboard is not copied.
        let clean: String = piece.filter(|&ch| tail.takes(ch)).take(room + 1).collect();
        if clean.is_empty() {
            return changed;
        }
        let fits = self.fitting(&clean, room);
        if fits > 0 {
            self.text.insert_str(self.caret, &clean[..fits]);
            self.caret += fits;
            self.open = fits == clean.len() && self.half().is_some();
            changed = true;
        }
        if fits < clean.len() {
            let fresh = fits > 0 || self.open;
            changed |= self.refuse(&clean[fits..], fresh);
        }
        self.tidy();
        changed
    }

    /// The bytes of `clean` that go in: whole clusters of at most `room`
    /// characters, the first of which may go on from the one before the caret.
    fn fitting(&self, clean: &str, room: usize) -> usize {
        let mut joined = self.text[self.previous()..self.caret].to_owned();
        let head = joined.len();
        joined.push_str(clean);
        let (mut at, mut end, mut chars) = (0, head, 0);
        while at < joined.len() {
            let next = cluster_end(&joined, at);
            if next > head {
                chars += joined[at.max(head)..next].chars().count();
                if chars > room {
                    break;
                }
                end = next;
            }
            at = next;
        }
        end - head
    }

    /// What is before the caret if it is only a part, and its length in bytes.
    fn half(&self) -> Option<(Half, usize)> {
        let before = &self.text[self.previous()..self.caret];
        let tags = before.len() - before.trim_end_matches(is_tag).len();
        let mut letters = before.chars();
        if before.ends_with(ZERO_WIDTH_JOINER) {
            Some((Half::Joiner, ZERO_WIDTH_JOINER.len_utf8()))
        } else if letters.next().is_some_and(is_regional_indicator) && letters.next().is_none() {
            Some((Half::Flag, before.len()))
        } else if tags > 0 && !before.ends_with(CANCEL_TAG) {
            Some((Half::Tags, tags))
        } else {
            None
        }
    }

    fn remove_before_caret(&mut self, bytes: usize) {
        self.text.replace_range(self.caret - bytes..self.caret, "");
        self.caret -= bytes;
    }

    /// Ends the wait for the rest of the last piece: what waited for it goes.
    /// Returns whether the text changed.
    fn close(&mut self) -> bool {
        if !std::mem::take(&mut self.open) {
            return false;
        }
        let known = self.text.len();
        if let Some((_, bytes)) = self.half() {
            self.remove_before_caret(bytes);
        }
        self.tidy();
        self.text.len() != known
    }

    /// Ends the open state for an editing key, as described at [`LineEdit`].
    /// Returns whether that was all that the key press does.
    fn close_for(&mut self, key: u16) -> bool {
        let letter = self.open && matches!(self.half(), Some((Half::Flag, _)));
        if !letter {
            self.close();
            return false;
        }
        if key != vk::BACK && self.boundary() == self.caret {
            self.open = false;
            return false;
        }
        self.close();
        matches!(key, vk::BACK | vk::DELETE)
    }

    /// Leaves the text as it is to be stored. Returns whether it changed.
    fn seal(&mut self) -> bool {
        self.cut = None;
        self.close()
    }

    /// Notes that `rest`, which begins with a cluster, found no room. With
    /// `fresh`, what is before the caret has just been typed, and goes if the
    /// limit has left it incomplete. Returns whether it did.
    fn refuse(&mut self, rest: &str, fresh: bool) -> bool {
        let next = &rest[..cluster_end(rest, 0)];
        let half = self.half().filter(|&(half, _)| {
            fresh && (half != Half::Flag || next.starts_with(is_regional_indicator))
        });
        let mut cut: Option<Cluster> = None;
        for ch in self.text[self.previous()..self.caret]
            .chars()
            .chain(next.chars())
        {
            if !cut.as_mut().is_some_and(|cluster| cluster.takes(ch)) {
                cut = Some(Cluster::new(ch));
            }
        }
        self.cut = cut;
        self.open = false;
        let Some((_, bytes)) = half else {
            return false;
        };
        self.remove_before_caret(bytes);
        true
    }

    /// Takes out the joiners that do not join two emoji and the tags of flags
    /// that have no start or no end, none of which show. While open, what is
    /// right before the caret stays. Otherwise the caret is then moved out of
    /// any cluster.
    fn tidy(&mut self) {
        let mut at = 0;
        while let Some(found) = self.text[at..].find(|ch| ch == ZERO_WIDTH_JOINER || is_tag(ch)) {
            let from = at + found;
            let rest = &self.text[from..];
            let (to, whole) = if rest.starts_with(ZERO_WIDTH_JOINER) {
                let to = from + ZERO_WIDTH_JOINER.len_utf8();
                let whole =
                    ends_in_emoji(&self.text[..from]) && self.text[to..].starts_with(is_pictograph);
                (to, whole)
            } else {
                let to = self.text.len() - rest.trim_start_matches(is_tag).len();
                let whole = self.text[..from].ends_with(BLACK_FLAG)
                    && self.text[..to].ends_with(CANCEL_TAG);
                (to, whole)
            };
            if whole || self.open && to == self.caret {
                at = to;
                continue;
            }
            self.text.replace_range(from..to, "");
            if self.caret >= to {
                self.caret -= to - from;
            } else if self.caret > from {
                self.caret = from;
            }
            at = from;
        }
        if !self.open {
            self.settle();
        }
    }

    fn key(&mut self, event: &KeyEvent, count: u16) -> Edited {
        let Mods {
            shift, ctrl, alt, ..
        } = event.mods;
        // The shortcuts of a pane, and the Ctrl+V of every text field.
        if shortcuts::is_paste_key(event.vk, event.mods)
            || event.vk == u16::from(b'V') && ctrl && !alt && !shift
        {
            // What is pasted is no further piece of what the limit refused.
            // What is open stays so: `insert` decides by what comes.
            self.cut = None;
            return Edited::Paste;
        }
        // A key that moves ends the selection; one that deletes takes all of it.
        if self.selected && !alt {
            match event.vk {
                vk::BACK | vk::DELETE => {
                    self.clear();
                    return Edited::Changed;
                }
                vk::LEFT | vk::HOME => {
                    (self.selected, self.caret) = (false, 0);
                    return Edited::Changed;
                }
                vk::RIGHT | vk::END => {
                    self.selected = false;
                    return Edited::Changed;
                }
                _ => {}
            }
        }
        // More than the longest name does nothing more.
        let count = usize::from(count.max(1)).min(self.limit());
        match event.vk {
            // A key still held from before the editor opened says nothing.
            vk::RETURN if !ctrl && !alt => {
                if event.repeat {
                    Edited::Unchanged
                } else {
                    self.seal();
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
                self.cut = None;
                let spent = self.close_for(key);
                for _ in usize::from(spent)..count {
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

    /// The first boundary of a cluster at or after the caret.
    fn boundary(&self) -> usize {
        let mut at = 0;
        while at < self.caret && at < self.text.len() {
            at = cluster_end(&self.text, at);
        }
        at
    }

    /// Moves the caret on to the next boundary if a change left it inside a
    /// cluster.
    fn settle(&mut self) {
        self.caret = self.boundary();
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

    #[test]
    fn selected_text_gives_way_to_what_is_typed_or_deleted() {
        let selected = || {
            let mut edit = LineEdit::with_limit("żółć", 8);
            edit.select_all();
            assert!(edit.is_selected());
            edit
        };
        let mut edit = selected();
        type_text(&mut edit, "ab");
        assert_eq!(
            (shown(&edit), edit.is_selected()),
            ("ab|".to_owned(), false)
        );
        for key in [vk::BACK, vk::DELETE] {
            let mut edit = selected();
            assert_eq!(press(&mut edit, key, NONE), Edited::Changed);
            assert_eq!(shown(&edit), "|");
        }
        for (key, after) in [
            (vk::LEFT, "|żółć"),
            (vk::HOME, "|żółć"),
            (vk::RIGHT, "żółć|"),
            (vk::END, "żółć|"),
        ] {
            let mut edit = selected();
            assert_eq!(press(&mut edit, key, NONE), Edited::Changed);
            assert_eq!((shown(&edit).as_str(), edit.is_selected()), (after, false));
        }
        // What may not stand in it takes nothing away.
        let mut edit = selected();
        assert!(!edit.insert("\r\n"));
        assert_eq!(
            (shown(&edit), edit.is_selected()),
            ("żółć|".to_owned(), true)
        );
        // The limit is that of this editor.
        assert!(edit.insert("123456789"));
        assert_eq!(shown(&edit), "12345678|");
        let mut empty = LineEdit::new("");
        empty.select_all();
        assert!(!empty.is_selected());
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
        let look = edit.look();
        text_cells(&look.text[..look.caret])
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
        // A joiner typed before an emoji that was there does not take it: the
        // caret waits behind it for the emoji that is still to come.
        let mut edit = LineEdit::new("👩");
        press(&mut edit, vk::HOME, NONE);
        type_text(&mut edit, "👨\u{200D}");
        assert_eq!(shown(&edit), "👨\u{200D}|👩");
        assert_eq!(cells(&edit), 2);
        assert_eq!(press(&mut edit, vk::RETURN, NONE), Edited::Commit);
        assert_eq!(shown(&edit), "👨|👩");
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

        // In the middle of a full name nothing moves.
        let mut edit = LineEdit::new(&"b".repeat(60));
        press(&mut edit, vk::HOME, NONE);
        assert!(!edit.insert("x"));
        assert_eq!(cells(&edit), 0);
    }

    /// Regression: a mark typed at the limit took the letter before it along.
    #[test]
    fn a_mark_without_room_is_refused_and_the_letter_stays() {
        let full = format!("{}e", "a".repeat(59));
        for piece in ["\u{301}", "\u{FE0F}", "\u{1F3FD}", "\u{200D}"] {
            let mut edit = LineEdit::new(&full);
            for unit in piece.encode_utf16() {
                let event = InputEvent::Text { unit, repeat: 1 };
                assert_eq!(edit.handle(&event), Edited::Unchanged, "{piece:?}");
            }
            assert_eq!(shown(&edit), format!("{full}|"), "{piece:?}");
        }
        // A further mark for a letter that has one already.
        let marked = format!("{}e\u{301}", "a".repeat(58));
        let mut edit = LineEdit::new(&marked);
        assert!(!edit.insert("\u{302}"));
        assert_eq!(edit.text(), marked);
    }

    /// Regression: the mark of a letter that was refused went to the letter
    /// before it.
    #[test]
    fn the_marks_of_a_refused_letter_are_refused_too() {
        let mut edit = LineEdit::new(&"a".repeat(59));
        assert!(!edit.insert("e\u{301}"));
        type_text(&mut edit, "\u{302}");
        assert_eq!(edit.text(), "a".repeat(59));
        // Anything else is taken, and marks go to it.
        type_text(&mut edit, "o\u{301}");
        assert_eq!(edit.text(), format!("{}o", "a".repeat(59)));
        // A paste is not a further piece of it.
        let mut edit = LineEdit::new(&"a".repeat(59));
        assert!(!edit.insert("e\u{301}"));
        assert_eq!(press(&mut edit, u16::from(b'V'), CTRL), Edited::Paste);
        assert!(edit.insert("\u{302}"));
        assert_eq!(edit.text(), format!("{}\u{302}", "a".repeat(59)));
    }

    /// Regression: the emoji panel sends one code point at a time, and the
    /// limit left a lone letter of a flag, or a dangling joiner of a family.
    #[test]
    fn a_cluster_that_arrives_in_pieces_is_not_cut_by_the_limit() {
        const FLAG: &str = "\u{1F1F5}\u{1F1F1}";
        const FAMILY: &str = "👨\u{200D}👩\u{200D}👧";
        const SCOTLAND: &str = "🏴\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}";
        // The cluster, the room for it, and what is left of it.
        let cases = [
            (FLAG, 0, ""),
            (FLAG, 1, ""),
            (FLAG, 2, FLAG),
            (FAMILY, 0, ""),
            (FAMILY, 1, "👨"),
            (FAMILY, 2, "👨"),
            (FAMILY, 3, "👨\u{200D}👩"),
            (FAMILY, 4, "👨\u{200D}👩"),
            (FAMILY, 5, FAMILY),
            ("👍\u{1F3FD}", 1, "👍"),
            ("❤\u{FE0F}", 1, "❤"),
            ("👩\u{1F3FD}\u{200D}💻", 1, "👩"),
            ("👩\u{1F3FD}\u{200D}💻", 3, "👩\u{1F3FD}"),
            (SCOTLAND, 0, ""),
            (SCOTLAND, 1, "🏴"),
            (SCOTLAND, 2, "🏴"),
            (SCOTLAND, 4, "🏴"),
            (SCOTLAND, 6, "🏴"),
            (SCOTLAND, 7, SCOTLAND),
        ];
        for (cluster, room, left) in cases {
            let head = "a".repeat(MAX_CHARS - room);
            let mut edit = LineEdit::new(&head);
            for unit in cluster.encode_utf16() {
                edit.handle(&InputEvent::Text { unit, repeat: 1 });
                assert!(edit.text().chars().count() <= MAX_CHARS);
            }
            assert_eq!(shown(&edit), format!("{head}{left}|"), "{cluster:?} {room}");
            // In one piece it goes in whole or not at all.
            let mut edit = LineEdit::new(&head);
            edit.insert(cluster);
            let whole = if cluster.chars().count() <= room {
                cluster
            } else {
                ""
            };
            assert_eq!(edit.text(), format!("{head}{whole}"), "{cluster:?} {room}");
        }
        // Two flags with room for one and a half: the first is whole and stays,
        // and what comes after the second is taken.
        let head = "a".repeat(57);
        let mut edit = LineEdit::new(&head);
        type_text(&mut edit, "\u{1F1F5}\u{1F1F1}\u{1F1E9}\u{1F1EA}z");
        assert_eq!(shown(&edit), format!("{head}{FLAG}z|"));
        // An editing key ends what was cut.
        let head = "a".repeat(59);
        let mut edit = LineEdit::new(&head);
        type_text(&mut edit, "👨\u{200D}");
        press(&mut edit, vk::BACK, NONE);
        type_text(&mut edit, "👩");
        assert_eq!(shown(&edit), format!("{head}👩|"));
    }

    /// Regression: the text after the caret was read as the rest of what was
    /// being typed, the caret moved behind it and the next piece followed.
    #[test]
    fn a_character_typed_before_text_stays_together() {
        const ROCKET: &str = "🚀 build";
        const PL: &str = "\u{1F1F5}\u{1F1F1}";
        const DE: &str = "\u{1F1E9}\u{1F1EA}";
        for (before, typed, after) in [
            ("", "👩\u{200D}💻", ROCKET),
            ("", "👨\u{200D}👩\u{200D}👧", "🐶"),
            ("", DE, PL),
            ("ab", "👨\u{200D}👩\u{200D}👧", "cd"),
            ("x", "👩\u{200D}💻", "👨\u{200D}👧"),
            (PL, DE, PL),
            ("", "🏴\u{E0067}\u{E0062}\u{E007F}", "🏴"),
        ] {
            let mut edit = LineEdit::new(&format!("{before}{after}"));
            press(&mut edit, vk::HOME, NONE);
            while edit.caret < before.len() {
                press(&mut edit, vk::RIGHT, NONE);
            }
            for ch in typed.chars() {
                type_text(&mut edit, &ch.to_string());
            }
            assert_eq!(
                shown(&edit),
                format!("{before}{typed}|{after}"),
                "{typed:?}"
            );
        }
    }

    /// What is incomplete waits for its rest only, whatever follows it.
    #[test]
    fn what_is_left_incomplete_goes_with_the_next_thing() {
        const PL: &str = "\u{1F1F5}\u{1F1F1}";
        let open = |typed: &str| {
            let mut edit = LineEdit::new(PL);
            press(&mut edit, vk::HOME, NONE);
            type_text(&mut edit, typed);
            assert_eq!(shown(&edit), format!("{typed}|{PL}"));
            edit
        };
        for typed in ["\u{1F1E9}", "👨\u{200D}", "🏴\u{E0067}"] {
            // Half of it goes; a joined emoji and a flag keep what is whole.
            let whole = match typed {
                "\u{1F1E9}" => "",
                "👨\u{200D}" => "👨",
                _ => "🏴",
            };
            let mut edit = open(typed);
            type_text(&mut edit, "z");
            assert_eq!(shown(&edit), format!("{whole}z|{PL}"), "{typed:?}");
            let mut edit = open(typed);
            assert_eq!(press(&mut edit, vk::END, NONE), Edited::Changed);
            assert_eq!(shown(&edit), format!("{whole}{PL}|"), "{typed:?}");
            let mut edit = open(typed);
            assert_eq!(press(&mut edit, vk::RETURN, NONE), Edited::Commit);
            assert_eq!(edit.text(), format!("{whole}{PL}"), "{typed:?}");
            assert_eq!(open(typed).finish(), format!("{whole}{PL}"), "{typed:?}");
        }
        // Whole flags do not complete a letter that waits.
        let mut edit = open("\u{1F1E9}");
        assert!(edit.insert("\u{1F1EE}\u{1F1F9}"));
        assert_eq!(shown(&edit), format!("\u{1F1EE}\u{1F1F9}|{PL}"));
    }

    /// Regression: one key press took a waiting letter of a flag and the
    /// character next to it.
    #[test]
    fn a_key_takes_one_visible_thing_from_a_waiting_letter() {
        const P: &str = "\u{1F1F5}";
        let open = |after: &str| {
            let mut edit = LineEdit::new(&format!("ab{after}"));
            press(&mut edit, vk::HOME, NONE);
            press(&mut edit, vk::RIGHT, NONE);
            press(&mut edit, vk::RIGHT, NONE);
            assert!(edit.insert(P));
            assert_eq!(shown(&edit), format!("ab{P}|{after}"));
            edit
        };
        for (key, left) in [
            (vk::BACK, "ab|cd".to_owned()),
            (vk::DELETE, format!("ab{P}|d")),
            (vk::LEFT, format!("ab|{P}cd")),
            (vk::RIGHT, format!("ab{P}c|d")),
            (vk::HOME, format!("|ab{P}cd")),
            (vk::END, format!("ab{P}cd|")),
        ] {
            let mut edit = open("cd");
            assert_eq!(press(&mut edit, key, NONE), Edited::Changed, "{key:#x}");
            assert_eq!(shown(&edit), left, "{key:#x}");
        }
        // A held Backspace: the letter is the first of its presses.
        let mut edit = open("cd");
        let held = KeyStroke {
            count: 2,
            ..stroke(vk::BACK, NONE, "")
        };
        edit.handle(&InputEvent::Key(held));
        assert_eq!(shown(&edit), "a|cd");
        // Before a flag the letter cannot stay: it would be read with it.
        const PL: &str = "\u{1F1F5}\u{1F1F1}";
        for (key, left) in [
            (vk::BACK, format!("ab|{PL}")),
            (vk::DELETE, format!("ab|{PL}")),
            (vk::LEFT, format!("a|b{PL}")),
            (vk::RIGHT, format!("ab{PL}|")),
        ] {
            let mut edit = open(PL);
            assert_eq!(press(&mut edit, key, NONE), Edited::Changed, "{key:#x}");
            assert_eq!(shown(&edit), left, "{key:#x}");
        }
        // Keys that mean nothing here leave the letter waiting.
        for (key, mods) in [(vk::UP, NONE), (vk::TAB, NONE), (vk::PRIOR, NONE)] {
            let mut edit = open("cd");
            assert_eq!(press(&mut edit, key, mods), Edited::Unchanged);
            assert!(edit.insert("\u{1F1F1}"));
            assert_eq!(shown(&edit), format!("ab{PL}|cd"));
        }
    }

    /// Regression: a waiting letter made a name seem visible that would be
    /// stored empty.
    #[test]
    fn what_still_waits_does_not_make_a_name_visible() {
        let mut edit = LineEdit::new("");
        assert!(edit.insert("\u{1F1F5}"));
        assert!(edit.is_invisible());
        assert_eq!(edit.finish(), "");
        // What is whole beside it counts.
        let mut edit = LineEdit::new("a");
        press(&mut edit, vk::HOME, NONE);
        edit.insert("\u{1F1F5}");
        assert!(!edit.is_invisible());
        let mut edit = LineEdit::new("");
        edit.insert("👨\u{200D}");
        assert!(!edit.is_invisible());
    }

    /// Regression: a caller that did not end the edit with Enter got the joiner
    /// that still waited for its emoji.
    #[test]
    fn finish_gives_what_a_commit_would() {
        let mut edit = LineEdit::new("a");
        edit.insert("👨\u{200D}");
        assert_eq!(edit.finish(), "a👨");
        let mut edit = LineEdit::new("\u{301}");
        press(&mut edit, vk::HOME, NONE);
        edit.insert("中🏴\u{200D}");
        assert_eq!(edit.finish(), "中🏴\u{301}");
        assert_eq!(LineEdit::new("name").finish(), "name");
        // A lone letter that the name brought is its own.
        assert_eq!(LineEdit::new("a\u{1F1F5}").finish(), "a\u{1F1F5}");
    }

    /// Regression: the first letter of a flag was taken out although the second,
    /// which came with more behind it, fitted.
    #[test]
    fn the_second_letter_of_a_flag_completes_the_first_at_the_limit() {
        let head = "a".repeat(58);
        let mut edit = LineEdit::new(&head);
        type_text(&mut edit, "\u{1F1F5}");
        assert!(edit.insert("\u{1F1F1}\u{1F1E9}\u{1F1EA}"));
        assert_eq!(shown(&edit), format!("{head}\u{1F1F5}\u{1F1F1}|"));
        // The second letter of a refused flag goes with the first, and only it.
        let head = "a".repeat(59);
        let mut edit = LineEdit::new(&format!("{head}b"));
        assert!(!edit.insert("\u{1F1F5}"));
        press(&mut edit, vk::BACK, NONE);
        press(&mut edit, vk::BACK, NONE);
        type_text(&mut edit, "bb");
        assert!(!edit.insert("\u{1F1F5}"));
        assert!(!edit.insert("\u{1F1F1}"));
        assert_eq!(edit.text(), format!("{}bb", "a".repeat(58)));
    }

    /// The rest of a piece is taken when only its start belongs to what the
    /// limit cut.
    #[test]
    fn only_the_continuation_of_a_cut_cluster_is_refused() {
        let head = "a".repeat(58);
        let mut edit = LineEdit::new(&head);
        type_text(&mut edit, "👨\u{200D}");
        // Three with what is there: refused, and the joiner goes.
        assert!(edit.insert("👩\u{200D}👧"));
        assert_eq!(edit.text(), format!("{head}👨"));
        assert!(edit.insert("\u{200D}👦b"));
        assert_eq!(edit.text(), format!("{head}👨b"));
    }

    #[test]
    fn nothing_that_hides_gets_into_a_name() {
        // Controls, what the settings reader takes for disturbing a line (the
        // joiner and the tags stand only in their places), and what Unicode
        // says to ignore.
        let ranges = [
            (0x00, 0x1F),
            (0x7F, 0x9F),
            (0xAD, 0xAD),
            (0x34F, 0x34F),
            (0x600, 0x605),
            (0x61C, 0x61C),
            (0x6DD, 0x6DD),
            (0x70F, 0x70F),
            (0x890, 0x891),
            (0x8E2, 0x8E2),
            (0x115F, 0x1160),
            (0x17B4, 0x17B5),
            (0x180B, 0x180F),
            (0x200B, 0x200F),
            (0x2028, 0x202E),
            (0x2060, 0x206F),
            (0x3164, 0x3164),
            (0xFE00, 0xFE0F),
            (0xFEFF, 0xFEFF),
            (0xFFA0, 0xFFA0),
            (0xFFF0, 0xFFFB),
            (0x110BD, 0x110BD),
            (0x110CD, 0x110CD),
            (0x13430, 0x1343F),
            (0x1BCA0, 0x1BCA3),
            (0x1D173, 0x1D17A),
            (0xE0000, 0xE0FFF),
        ];
        for ch in ranges
            .into_iter()
            .flat_map(|(from, to)| from..=to)
            .filter_map(char::from_u32)
        {
            let edit = LineEdit::new(&format!("a{ch}b"));
            assert_eq!(edit.text(), "ab", "U+{:04X}", u32::from(ch));
        }
    }

    /// A small generator of the same numbers every run.
    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % limit as u64).unwrap_or(0)
        }

        fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
            from[self.below(from.len())]
        }
    }

    /// Whole things, as a name or a paste has them: no half a flag among them.
    const WHOLE: &[&str] = &[
        "a",
        " ",
        "1",
        "中",
        "e\u{301}",
        "\u{301}",
        "\u{200D}",
        "👨",
        "👩",
        "❤",
        "\u{FE0F}",
        "\u{E0100}",
        "\u{20E3}",
        "\u{1F3FD}",
        "\u{1F1F5}\u{1F1F1}",
        "\u{1F1E9}\u{1F1EA}",
        "🏴",
        "\u{E0067}",
        "\u{E007F}",
        "\u{200B}",
        "\u{3164}",
        "\n",
        "\u{202E}",
    ];

    /// No flag has one letter only.
    fn assert_paired(text: &str) {
        for run in text.split(|ch| !is_regional_indicator(ch)) {
            assert_eq!(run.chars().count() % 2, 0, "{text:?}");
        }
    }

    fn assert_tidy(text: &str) {
        for (from, ch) in text.char_indices() {
            let (before, rest) = text.split_at(from);
            let after = &rest[ch.len_utf8()..];
            if ch == ZERO_WIDTH_JOINER {
                assert!(ends_in_emoji(before), "{text:?}");
                assert!(after.starts_with(is_pictograph), "{text:?}");
            } else if is_variation_selector(ch) {
                let base = before.chars().next_back();
                assert!(base.is_some_and(|base| selects(ch, base)), "{text:?}");
            } else if is_tag(ch) && !before.ends_with(is_tag) {
                assert!(before.ends_with(BLACK_FLAG), "{text:?}");
                let run = &rest[..rest.len() - rest.trim_start_matches(is_tag).len()];
                assert!(run.ends_with(CANCEL_TAG), "{text:?}");
            }
        }
    }

    /// With `kept`, a key has made a waiting letter of a flag an ordinary one.
    fn assert_sound(edit: &LineEdit, kept: bool) {
        let text = edit.text();
        assert!(text.chars().count() <= MAX_CHARS, "{text:?}");
        assert!(text.chars().all(allowed), "{text:?}");
        assert!(text.is_char_boundary(edit.caret), "{text:?}");
        edit.look();
        if edit.open {
            assert!(edit.half().is_some(), "{text:?} {}", edit.caret);
        } else {
            let mut at = 0;
            while at < edit.caret {
                at = cluster_end(text, at);
            }
            assert_eq!(at, edit.caret, "{text:?}");
            assert_tidy(text);
            if !kept {
                assert_paired(text);
            }
        }
    }

    /// Layout files and requests take exactly the names the editor keeps.
    #[test]
    fn a_layout_takes_the_names_the_editor_keeps() {
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        for _ in 0..20_000 {
            let name: String = (0..1 + random.below(8))
                .map(|_| random.pick(WHOLE))
                .collect();
            assert_taken_as_kept(&name);
        }
        // Every character of the planes that have something special, after a
        // letter and an ideograph, between two emoji and inside a flag.
        for ch in ('\0'..='\u{3FFFF}').chain('\u{E0000}'..='\u{E0FFF}') {
            for (before, after) in [("a", ""), ("中", ""), ("👨", "👩"), ("🏴", "\u{E007F}")]
            {
                assert_taken_as_kept(&format!("{before}{ch}{after}"));
            }
        }
    }

    fn assert_taken_as_kept(name: &str) {
        // A blank name is stored as none.
        let kept = LineEdit::new(name).finish() == name && !name.trim().is_empty();
        let taken = t3k_core::layout::check_name(name).is_ok();
        assert_eq!(taken, kept, "{name:?}");
    }

    /// Any order of pieces and keys leaves a sound editor and a tidy name.
    #[test]
    fn any_sequence_of_events_keeps_the_name_sound() {
        // Typed one at a time, also the letters of flags by themselves.
        let pieces: Vec<&str> = WHOLE
            .iter()
            .copied()
            .chain([
                "\u{1F1F5}",
                "\u{1F1F1}",
                "\u{1F1E9}",
                "👨",
                "\u{200D}",
                "\u{200D}",
            ])
            .filter(|piece| {
                !(piece.chars().count() == 2 && piece.starts_with(is_regional_indicator))
            })
            .collect();
        let keys = [
            vk::BACK,
            vk::DELETE,
            vk::LEFT,
            vk::RIGHT,
            vk::HOME,
            vk::END,
            vk::RETURN,
            u16::from(b'V'),
        ];
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        for _ in 0..4000 {
            let mut name = "a".repeat(if random.below(2) == 0 {
                50 + random.below(12)
            } else {
                0
            });
            for _ in 0..random.below(8) {
                name.push_str(random.pick(WHOLE));
            }
            let mut edit = LineEdit::new(&name);
            let mut kept = false;
            assert_sound(&edit, kept);
            for _ in 0..random.below(30) {
                match random.below(10) {
                    0..=4 => type_text(&mut edit, random.pick(&pieces)),
                    5 | 6 => {
                        let paste: String =
                            (0..=random.below(6)).map(|_| random.pick(WHOLE)).collect();
                        edit.insert(&paste);
                    }
                    _ => {
                        let key = keys[random.below(keys.len())];
                        let mods = if random.below(3) == 0 { CTRL } else { NONE };
                        kept |= edit.open
                            && matches!(edit.half(), Some((Half::Flag, _)))
                            && matches!(
                                key,
                                vk::DELETE | vk::LEFT | vk::RIGHT | vk::HOME | vk::END
                            );
                        if press(&mut edit, key, mods) == Edited::Commit {
                            assert!(!edit.open);
                        }
                    }
                }
                assert_sound(&edit, kept);
            }
            let text = edit.finish();
            assert!(text.chars().count() <= MAX_CHARS, "{text:?}");
            assert!(text.chars().all(allowed), "{text:?}");
            assert_tidy(&text);
            if !kept {
                assert_paired(&text);
            }
        }
    }

    /// Whole characters typed a code point at a time, anywhere in a name with
    /// room for them, arrive as they are and move nothing else.
    #[test]
    fn typing_in_pieces_never_scrambles_the_name() {
        const CLUSTERS: &[&str] = &[
            "a",
            " ",
            "中",
            "e\u{301}",
            "🚀",
            "👨\u{200D}👩\u{200D}👧",
            "👩\u{1F3FD}\u{200D}💻",
            "🏳\u{FE0F}\u{200D}🌈",
            "👍\u{1F3FD}",
            "❤\u{FE0F}",
            "1\u{FE0F}\u{20E3}",
            "葛\u{E0100}",
            "\u{1F1F5}\u{1F1F1}",
            "\u{1F1E9}\u{1F1EA}",
            "🏴",
            "🏴\u{E0067}\u{E0062}\u{E007F}",
        ];
        let mut random = Random(0x2545_F491_4F6C_DD1D);
        let mut some = |least: usize| -> Vec<&str> {
            (0..least + random.below(4))
                .map(|_| random.pick(CLUSTERS))
                .collect()
        };
        for _ in 0..4000 {
            // At most ten clusters of five characters: below the limit.
            let (before, typed, after) = (some(0), some(1), some(0));
            let [before, typed, after] = [before, typed, after].map(|part| part.concat());
            let mut edit = LineEdit::new(&format!("{before}{after}"));
            press(&mut edit, vk::HOME, NONE);
            while edit.caret < before.len() {
                press(&mut edit, vk::RIGHT, NONE);
            }
            for ch in typed.chars() {
                type_text(&mut edit, ch.encode_utf8(&mut [0; 4]));
            }
            assert_eq!(shown(&edit), format!("{before}{typed}|{after}"));
            assert!(!edit.open, "{typed:?}");
        }
    }

    #[test]
    fn half_a_surrogate_pair_adds_nothing() {
        let high = InputEvent::Text {
            unit: 0xD83D,
            repeat: 1,
        };
        for name in [String::new(), "a".repeat(59), "a".repeat(60)] {
            let mut edit = LineEdit::new(&name);
            assert_eq!(edit.handle(&high), Edited::Unchanged);
            assert_eq!(press(&mut edit, vk::RETURN, NONE), Edited::Commit);
            assert_eq!(edit.text(), name);
        }
    }

    /// The caret is told in bytes, always at the start of what a step of the
    /// arrow keys goes over.
    #[test]
    fn the_chrome_is_told_the_bytes_before_the_caret() {
        let name = "a中e\u{301}👨\u{200D}👩b";
        let mut edit = LineEdit::new(name);
        // From the end to the start: what is right of the caret.
        for rest in ["", "b", "👨\u{200D}👩b", "e\u{301}👨\u{200D}👩b"] {
            let look = edit.look();
            assert_eq!((look.text, &name[look.caret..]), (name, rest));
            press(&mut edit, vk::LEFT, NONE);
        }
        press(&mut edit, vk::HOME, NONE);
        assert_eq!(edit.look().caret, 0);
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
        assert!(!edit.insert("\u{200B}\u{FEFF}\u{3164}\u{FFA0}\u{115F}"));
        assert!(!edit.is_invisible());
        assert!(LineEdit::new("").is_invisible());
        // A mark with no letter has no cell.
        assert!(LineEdit::new("\u{301}").is_invisible());
    }

    #[test]
    fn a_joiner_is_taken_only_between_emoji() {
        for (given, kept) in [
            ("a\u{200D}b", "ab"),
            ("\u{200D}a", "a"),
            ("a\u{200D}👩", "a👩"),
            ("👨\u{200D}a", "👨a"),
            ("👨\u{200D}\u{200D}👩", "👨\u{200D}👩"),
            ("👨\u{200D}", "👨"),
            ("👨\u{200D} 👩", "👨 👩"),
        ] {
            assert_eq!(LineEdit::new(given).text(), kept, "{given:?}");
        }
        for emoji in [
            "👨\u{200D}👩\u{200D}👧\u{200D}👦",
            "👩\u{1F3FD}\u{200D}💻",
            "🏳\u{FE0F}\u{200D}🌈",
            "❤\u{FE0F}\u{200D}🔥",
            "🙂\u{200D}↔\u{FE0F}",
            "🏃\u{200D}♀\u{FE0F}\u{200D}➡\u{FE0F}",
            "🐦\u{200D}⬛",
        ] {
            assert_eq!(LineEdit::new(emoji).text(), emoji, "{emoji:?}");
            let mut edit = LineEdit::new("");
            type_text(&mut edit, emoji);
            assert_eq!(shown(&edit), format!("{emoji}|"), "{emoji:?}");
            press(&mut edit, vk::BACK, NONE);
            assert_eq!(shown(&edit), "|", "{emoji:?}");
        }
    }

    /// A joiner waits for its emoji only until something else happens.
    #[test]
    fn a_joiner_that_joins_nothing_goes() {
        let open = || {
            let mut edit = LineEdit::new("xy");
            press(&mut edit, vk::LEFT, NONE);
            type_text(&mut edit, "👨\u{200D}");
            assert_eq!(shown(&edit), "x👨\u{200D}|y");
            edit
        };
        let mut edit = open();
        type_text(&mut edit, "z");
        assert_eq!(shown(&edit), "x👨z|y");
        for (key, left) in [
            (vk::RETURN, "x👨|y"),
            (vk::END, "x👨y|"),
            (vk::LEFT, "x|👨y"),
            (vk::BACK, "x|y"),
            (vk::DELETE, "x👨|"),
        ] {
            let mut edit = open();
            press(&mut edit, key, NONE);
            assert_eq!(shown(&edit), left, "{key:#x}");
        }
        // With nothing but the joiner to take away, the key changed the text.
        let mut edit = LineEdit::new("");
        type_text(&mut edit, "👨\u{200D}");
        assert_eq!(press(&mut edit, vk::END, NONE), Edited::Changed);
    }

    #[test]
    fn selectors_and_tags_need_something_to_stand_with() {
        for (given, kept) in [
            ("\u{FE0F}a", "a"),
            ("a \u{FE0F}", "a "),
            ("❤\u{FE0F}\u{FE0F}", "❤\u{FE0F}"),
            ("a\u{FE0F}b", "ab"),
            ("a\u{E0100}", "a"),
            ("❤\u{E0100}", "❤"),
            ("葛\u{FE00}", "葛\u{FE00}"),
            ("©\u{FE0F}#\u{FE0F}\u{20E3}", "©\u{FE0F}#\u{FE0F}\u{20E3}"),
            ("a\u{180B}", "a"),
            ("👨\u{200D}\u{FE0F}👩", "👨\u{200D}👩"),
            ("1\u{FE0F}\u{20E3}", "1\u{FE0F}\u{20E3}"),
            ("葛\u{E0100}", "葛\u{E0100}"),
            ("a\u{E0067}\u{E007F}b", "ab"),
            (
                "🏴\u{E0067}\u{E0062}\u{E007F}\u{E0067}",
                "🏴\u{E0067}\u{E0062}\u{E007F}",
            ),
            // A flag without its end, and an end without a flag to end.
            ("\u{1F3F4}\u{E0067}\u{E0062}", "🏴"),
            ("\u{1F3F4}\u{E0067}\u{E0062}x", "🏴x"),
            ("\u{1F3F4}\u{E007F}", "🏴"),
        ] {
            assert_eq!(LineEdit::new(given).text(), kept, "{given:?}");
        }
        // As the pieces of one emoji arrive.
        let flag = "🏴\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}";
        let mut edit = LineEdit::new("");
        type_text(&mut edit, flag);
        assert_eq!(shown(&edit), format!("{flag}|"));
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
