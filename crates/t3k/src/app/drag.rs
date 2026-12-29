//! Files dragged over a pane, as far as it is decided without a window: which
//! pane is under the pointer, what is offered there, the frame that shows the
//! zones, and what a drop writes at the shell once it is known what runs there.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use t3k_core::ShellCommand;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::directory::Directory;
use t3k_core::foreground::{
    Foreground, Process, Remoteness, Session, ShellKind, foreground, remote_session,
};
use t3k_core::model::PaneId;
use t3k_core::quote::{self, Target};
use t3k_core::start::{named_distribution, starts_default_distribution};

use super::chrome::DROP_KEY;
use super::copying::{CopyLook, not_copied};
use super::far_end::{Answered, FarShell};
use crate::frame::chrome::{
    Brush, Hint, Hit, Offer, Scale, Zone, Zones, chrome_frame, deceives, no_copy_sentence,
};
use crate::frame::picture::{Item, Measure};
use crate::frame::{PaneFrame, PixelRect};

/// Whether files can be copied into the folder of a shell. While they cannot,
/// only pasting their paths is offered and nothing is said about copying.
pub const COPYING: bool = true;

/// Why paths are not typed at a program that would take them for commands.
pub const NOT_PASTED: &str = "a full-screen program would read a pasted path as commands";

/// What is known of the pane under the pointer.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    /// Its shell runs.
    pub running: bool,
    /// It shows a question that waits for an answer.
    pub asks: bool,
    /// Its name is being typed.
    pub renamed: bool,
    /// The folder files would be copied into, as shown to the user, or why
    /// they would not be; `None` until that has been looked at.
    pub copy: Option<Result<&'a str, &'a str>>,
    /// The program through which files would be sent, or why they would not
    /// be; `None` where sending has nothing to do with the pane.
    pub send: Option<Result<&'a str, &'a str>>,
    /// Why the pane takes no drop for now, though its zones are shown.
    pub refused: Option<&'a str>,
    /// What is to be said of the shell at the far end; `None` where the pane
    /// is not known to have one.
    pub far_end: Option<&'a str>,
    pub alternate_screen: bool,
    pub bracketed_paste: bool,
}

/// Whether pasted paths reach something that takes them for text. A program on
/// the alternate screen that did not ask for bracketed paste reads them key by
/// key.
pub fn pastes(alternate_screen: bool, bracketed_paste: bool) -> bool {
    !alternate_screen || bracketed_paste
}

/// What is offered for files over a pane with these facts; `None` if the pane
/// takes no drop at all and no zones are shown. `copying` says whether the
/// application can copy.
fn offer<'a>(copying: bool, facts: &Facts<'a>) -> Option<Offer<'a>> {
    if !facts.running || facts.asks || facts.renamed {
        return None;
    }
    if let Some(why) = facts.refused {
        return Some(Offer {
            copy_to: None,
            no_copy: None,
            send: None,
            refused: Some(why),
            paste: true,
            no_paste: None,
            far_end: None,
            checking: false,
        });
    }
    let paste = pastes(facts.alternate_screen, facts.bracketed_paste);
    let (copy_to, no_copy) = match facts.copy.filter(|_| copying) {
        None => (None, None),
        Some(Ok(folder)) => (Some(folder), None),
        Some(Err(why)) => (None, Some(why)),
    };
    // Where the files cannot be copied, they may be sent through the pane.
    let mut send = None;
    let mut no_copy = no_copy;
    match facts.send.filter(|_| copying && copy_to.is_none()) {
        Some(Ok(program)) => (send, no_copy) = (Some(program), None),
        Some(Err(why)) => no_copy = Some(why),
        None => {}
    }
    // A full-screen program gets no zone that copies, whatever else runs.
    let checking = copying && paste && facts.copy.is_none() && !facts.alternate_screen;
    Some(Offer {
        copy_to,
        no_copy,
        send,
        refused: None,
        checking,
        paste,
        no_paste: (!paste).then_some(NOT_PASTED),
        far_end: facts.far_end,
    })
}

/// The whole decision for a pane whose content is at `area`: what is offered and
/// where the zones of that are, see [`offer`]. A pane too small for two zones
/// has one.
pub fn decide<'a>(
    copying: bool,
    facts: &Facts<'a>,
    area: PixelRect,
    scale: Scale,
) -> Option<(Offer<'a>, Zones)> {
    let offer = offer(copying, facts)?;
    let zones = Zones::layout(area, &offer, scale);
    Some((offer, zones))
}

/// The place, among `contents`, of the pane whose content is at a point of the
/// client area. `hit` is what the chrome has there: the tab bar, the headers and
/// the dividers belong to no pane.
pub fn content_at(
    hit: Hit,
    mut contents: impl Iterator<Item = PixelRect>,
    x: i32,
    y: i32,
) -> Option<usize> {
    if matches!(hit, Hit::Tabs(_) | Hit::Header(_) | Hit::Divider { .. }) {
        return None;
    }
    let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
    let within =
        |value: u32, start: u32, length: u32| value.checked_sub(start).is_some_and(|d| d < length);
    contents.position(|rect| within(x, rect.x, rect.width) && within(y, rect.y, rect.height))
}

/// The zones over one pane, and the frame that is shown in place of the pane's.
#[derive(Debug)]
pub struct Zoned {
    pub pane: PaneId,
    pub frame: PaneFrame,
    /// What the picture says, for the developer commands.
    pub words: String,
    /// The box that says why nothing is copied, where the pane cannot.
    pub hint: Option<PaneFrame>,
    /// What that box says.
    pub hint_words: String,
    /// The same, where not even the window has room for the box: it is to be
    /// said on the pane after a drop there.
    pub unsaid: Option<String>,
    scratch: Vec<Item>,
    /// What the picture was made of; `None` before the first one.
    made_of: Option<MadeOf>,
}

#[derive(Debug)]
struct MadeOf {
    /// The zones of the offer as it was asked for, and those that are drawn:
    /// without the copy zone where the pane cannot name the folder.
    asked: Zones,
    zones: Zones,
    /// The client area of the window, which holds the box.
    client: (u32, u32),
    hot: Option<Zone>,
    copy_to: Option<String>,
    no_copy: Option<String>,
    send: Option<String>,
    refused: Option<String>,
    paste: bool,
    no_paste: Option<String>,
    far_end: Option<String>,
    checking: bool,
}

impl MadeOf {
    fn is(
        &self,
        zones: &Zones,
        client: (u32, u32),
        offer: &Offer<'_>,
        at: Option<(i32, i32)>,
    ) -> bool {
        self.asked == *zones
            && self.client == client
            && self.hot
                == at
                    .and_then(|(x, y)| self.zones.at(x, y))
                    .filter(|_| offer.refused.is_none())
            && self.copy_to.as_deref() == offer.copy_to
            && self.no_copy.as_deref() == offer.no_copy
            && self.send.as_deref() == offer.send
            && self.refused.as_deref() == offer.refused
            && self.paste == offer.paste
            && self.no_paste.as_deref() == offer.no_paste
            && self.far_end.as_deref() == offer.far_end
            && self.checking == offer.checking
    }
}

impl Zoned {
    pub fn new(pane: PaneId, area: PixelRect) -> Self {
        let mut frame = chrome_frame(area);
        // Not the frame of the pane, which has its identifier for a key.
        frame.key = DROP_KEY | pane.get();
        Self {
            pane,
            frame,
            words: String::new(),
            hint: None,
            hint_words: String::new(),
            unsaid: None,
            scratch: Vec::new(),
            made_of: None,
        }
    }

    /// Whether the picture lies over any of what the pane `pane` shows at
    /// `area`, so that a question there cannot be read: the zones over their
    /// own pane, or the box over any.
    pub fn hides(&self, pane: PaneId, area: PixelRect) -> bool {
        let overlaps = |over: PixelRect| {
            over.x < area.x.saturating_add(area.width)
                && area.x < over.x.saturating_add(over.width)
                && over.y < area.y.saturating_add(area.height)
                && area.y < over.y.saturating_add(over.height)
        };
        self.pane == pane || self.hint.as_ref().is_some_and(|hint| overlaps(hint.rect))
    }

    /// Whether the picture already shows this, with the pointer at `at`.
    pub fn shows(
        &self,
        zones: &Zones,
        client: (u32, u32),
        offer: &Offer<'_>,
        at: Option<(i32, i32)>,
    ) -> bool {
        self.made_of
            .as_ref()
            .is_some_and(|made| made.is(zones, client, offer, at))
    }

    /// The zone at a point, as the picture has it.
    pub fn zone_at(&self, x: i32, y: i32) -> Option<Zone> {
        self.made_of.as_ref()?.zones.at(x, y)
    }

    /// Whether it is not yet known whether the zone that copies, which the
    /// picture has, will be there.
    pub fn checking(&self) -> bool {
        self.made_of.as_ref().is_some_and(|made| made.checking)
    }

    /// Whether the zone that copies is one that sends through the pane.
    pub fn sends(&self) -> bool {
        self.made_of
            .as_ref()
            .is_some_and(|made| made.send.is_some())
    }

    /// Why the zones say that the pane takes no drop for now, if they do.
    pub fn refused(&self) -> Option<&str> {
        self.made_of.as_ref()?.refused.as_deref()
    }

    /// Why the picture offers no copy, if it was asked to say why.
    pub fn no_copy(&self) -> Option<&str> {
        self.made_of.as_ref()?.no_copy.as_deref()
    }

    /// The highlighted zone.
    pub fn hot(&self) -> Option<Zone> {
        self.made_of.as_ref()?.hot
    }

    /// Makes the picture anew, unless it shows this already. `area` is where the
    /// pane is now in the client area of `client` pixels; a frame is marked
    /// only if its picture differs.
    pub fn show(
        &mut self,
        area: PixelRect,
        client: (u32, u32),
        asked: Zones,
        offer: &Offer<'_>,
        at: Option<(i32, i32)>,
        font: &mut dyn Measure,
    ) {
        if self.shows(&asked, client, offer, at) {
            return;
        }
        self.frame.rect = area;
        let mut brush = Brush {
            font,
            scratch: &mut self.scratch,
        };
        let (drawn, zones) = asked.naming(*offer, &mut brush);
        // A zone that takes nothing is not picked out.
        let hot = at.and_then(|(x, y)| zones.at(x, y));
        let hot = hot.filter(|_| offer.refused.is_none());
        let readable = zones.draw(&mut self.frame, &drawn, hot, &mut self.words, &mut brush);
        let sentence = drawn.no_copy.filter(|_| !readable).map(no_copy_sentence);
        let hint = sentence
            .as_deref()
            .and_then(|text| Hint::layout(text, area, client, asked.scale(), brush.font));
        self.unsaid = sentence.filter(|_| hint.is_none());
        match hint {
            Some(hint) => {
                let frame = self.hint.take().filter(|frame| frame.rect == hint.rect);
                let mut frame = frame.unwrap_or_else(|| hint.frame());
                frame.key = DROP_KEY | self.pane.get();
                hint.draw(&mut frame, asked.scale(), &mut self.hint_words, &mut brush);
                self.hint = Some(frame);
            }
            None => {
                self.hint = None;
                self.hint_words.clear();
            }
        }
        let owned = |text: Option<&str>| text.map(str::to_owned);
        self.made_of = Some(MadeOf {
            asked,
            zones,
            client,
            hot,
            copy_to: owned(offer.copy_to),
            no_copy: owned(offer.no_copy),
            send: owned(drawn.send),
            refused: owned(offer.refused),
            paste: offer.paste,
            no_paste: owned(offer.no_paste),
            far_end: owned(offer.far_end),
            checking: offer.checking,
        });
    }
}

/// What the files of a drop that is turned away were let go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropOn {
    Paste,
    Copy,
    Send,
}

/// Whether a drop at `at` on `pane` is turned away, what it was let go on and
/// why. `picture` is the one the files were let go on, and `now` why the pane
/// takes no drop at this moment, if it does not. A picture that said the pane
/// takes none holds for this drop, also where that has ended meanwhile: the
/// zones it showed must not turn into others under the files.
pub fn turned_away<'a>(
    picture: Option<&'a Zoned>,
    pane: PaneId,
    at: (i32, i32),
    now: Option<&'a str>,
) -> Option<(DropOn, &'a str)> {
    let over = picture.filter(|over| over.pane == pane);
    let zone = over.and_then(|over| over.zone_at(at.0, at.1));
    let shown = over
        .filter(|_| zone.is_some())
        .and_then(|over| over.refused());
    let why = now.or(shown)?;
    let on = match zone {
        Some(Zone::Copy) if shown.is_some() || over.is_some_and(Zoned::sends) => DropOn::Send,
        Some(Zone::Copy) => DropOn::Copy,
        _ => DropOn::Paste,
    };
    Some((on, why))
}

/// What a drop finds in a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub found: Foreground,
    /// The run of the remote program that is in front, if one is.
    pub session: Option<Session>,
}

impl Seen {
    /// What the list of processes says of the pane whose program is `pid`.
    pub fn of(list: &[Process], pid: u32) -> Self {
        Self {
            found: foreground(list, pid),
            session: remote_session(list, pid),
        }
    }
}

/// What was found in a pane, or why that failed.
pub type Looked = Result<Seen, String>;

/// What the look for a drag finds in a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hovered {
    /// Where files could be copied to, or why not.
    pub copy: CopyLook,
    pub session: Option<Session>,
    /// The name of the program that may lead to another shell, through which
    /// files could be sent.
    pub far: Option<String>,
    /// A question that the answer needed did not come back, so nothing is known
    /// of the far end and another look may tell more.
    pub unsure: bool,
}

/// Most looks that a drag takes at a pane before it keeps one that stayed
/// unsure.
const LOOKS: usize = 3;

/// A drag of files over a window.
#[derive(Debug)]
pub struct Drag {
    /// Where the pointer was last, in pixels of the client area.
    pub at: (i32, i32),
    /// The zones, while the pane under the pointer takes a drop.
    pub over: Option<Zoned>,
    /// Where files could be copied to from the panes the pointer has been
    /// over: each is looked at once in a drag. A drop asks again, see
    /// [`Pending`].
    seen: Vec<(PaneId, Hovered)>,
    /// The panes of the looks that stayed unsure and were not kept, each as
    /// often as that happened.
    unsure: Vec<PaneId>,
}

impl Drag {
    pub fn new(at: (i32, i32)) -> Self {
        Self {
            at,
            over: None,
            seen: Vec::new(),
            unsure: Vec::new(),
        }
    }

    pub fn found(&self, pane: PaneId) -> Option<&Hovered> {
        let mut seen = self.seen.iter();
        seen.find(|(own, _)| *own == pane).map(|(_, looked)| looked)
    }

    /// Takes what a look found at `pane`. A look that is unsure is not kept
    /// at first: the pane stays unseen, so another look is started. Kept at
    /// once, one slow answer would hold until the drag leaves the window.
    pub fn see(&mut self, pane: PaneId, looked: Hovered) {
        if self.found(pane).is_some() {
            return;
        }
        let before = self.unsure.iter().filter(|own| **own == pane).count();
        if looked.unsure && before + 1 < LOOKS {
            self.unsure.push(pane);
        } else {
            self.seen.push((pane, looked));
        }
    }
}

/// Why the dropped paths cannot be used whatever runs in the pane. One such path
/// refuses all of them.
pub fn unusable(paths: &[PathBuf]) -> Option<String> {
    if paths.is_empty() {
        return Some("the drop holds no file".to_owned());
    }
    let relative = paths.iter().find(|path| !path.is_absolute())?;
    Some(format!(
        "a dropped path is not a full path: {}",
        quote::Shown(relative)
    ))
}

/// The text a drop of `paths` writes into a pane where `found` runs: each path
/// quoted and followed by a space, never a line end. `distro` is the WSL
/// distribution of the pane, if it is known.
pub fn dropped_text(
    paths: &[PathBuf],
    found: Foreground,
    distro: Option<&str>,
) -> Result<String, String> {
    if let Some(why) = unusable(paths) {
        return Err(why);
    }
    let target = match (found.remote, found.shell) {
        // Whatever the shell on this machine is, it is not the one that reads.
        // The paths are not converted: what they are for is up to the user.
        (Remoteness::Remote(_), _) => Target::Remote,
        // These two count as unknown even at their own prompt. What they hide
        // is taken to read the same quoting, which holds for a Posix shell
        // anywhere and not for another kind of shell at the far end.
        (_, ShellKind::Posix) => Target::Posix,
        (_, ShellKind::Wsl) => {
            // Paths on a drive are the same in every distribution; a path
            // inside one is right for that one only.
            let inside_one = |path: &PathBuf| {
                matches!(
                    path.to_str().and_then(Directory::from_text),
                    Some(Directory::Wsl { .. })
                )
            };
            if distro.is_none() && paths.iter().any(inside_one) {
                return Err(
                    "the WSL distribution of this shell is not known, so the path \
                            of a file inside WSL cannot be written"
                        .to_owned(),
                );
            }
            Target::Wsl {
                distro: distro.unwrap_or_default().to_owned(),
            }
        }
        (_, ShellKind::Csh) => Target::Csh,
        (Remoteness::Unknown, ShellKind::PowerShell | ShellKind::Cmd | ShellKind::Other) => {
            Target::Unsure
        }
        (Remoteness::Local, ShellKind::PowerShell) => Target::PowerShell,
        (Remoteness::Local, ShellKind::Cmd) => Target::Cmd,
        (Remoteness::Local, ShellKind::Other) => Target::Plain,
    };
    quote::paste_paths(paths, &target).map_err(|error| error.to_string())
}

/// The WSL distribution of a pane, if it can be told: the one its command names,
/// or else, for a `wsl.exe` that starts the default one, the one its shell
/// reported. What another program reports of a folder inside WSL says nothing of
/// which distribution is started from it later.
pub fn distribution<'a>(
    program: &'a ShellCommand,
    reported: Option<&'a Directory>,
) -> Option<&'a str> {
    if let Some(named) = named_distribution(program) {
        return Some(named);
    }
    match reported {
        Some(Directory::Wsl { distro, .. }) if starts_default_distribution(program) => Some(distro),
        _ => None,
    }
}

/// A pane at the moment the paths of a drop are to be written into it.
#[derive(Debug, Clone, Copy)]
pub struct Destination<'a> {
    /// Its shell runs.
    pub running: bool,
    /// A question waits for an answer in its window.
    pub asks: bool,
    /// Its name is being typed.
    pub renamed: bool,
    pub mode: TermMode,
    /// What the pane was started with.
    pub program: &'a ShellCommand,
    /// Where its shell last said it is.
    pub directory: Option<&'a Directory>,
    /// What the user has said of the shell at the far end.
    pub answered: Option<Answered>,
    /// The session the user was asked about just now, whose answer this drop
    /// follows.
    pub asked: Option<Session>,
}

/// What is written into a pane, and how.
#[derive(Debug, PartialEq, Eq)]
pub struct Paste {
    pub text: String,
    /// As the program asked for it.
    pub bracketed: bool,
}

/// What becomes of a drop on the zone that pastes.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Write(Paste),
    /// The user has to say first which shell is at the far end of this session.
    Ask(Session),
    /// The pane has ended, which it says itself.
    Nothing,
}

/// Why an answer about the far end types nothing.
pub const SESSION_GONE: &str =
    "the session that was asked about is not in front any more; drop the files again";

/// Why none of the three forms can write `paths`, if none can.
fn unwritable_anywhere(paths: &[PathBuf]) -> Option<String> {
    let why = |shell: FarShell| quote::paste_paths(paths, &shell.target()).err();
    let posix = why(FarShell::Linux)?;
    why(FarShell::PowerShell)?;
    why(FarShell::Cmd)?;
    Some(posix.to_string())
}

/// What a drop writes into the pane, after the time that has passed since its
/// files were let go: all that held then is asked again. An error says why
/// nothing is written.
pub fn paste_for(paths: &[PathBuf], to: &Destination<'_>, looked: &Looked) -> Result<Step, String> {
    if !to.running {
        return Ok(Step::Nothing);
    }
    let bracketed = to.mode.contains(TermMode::BRACKETED_PASTE);
    let changed = [
        (to.asks, "a question was waiting for an answer"),
        (to.renamed, "the name of the pane is being typed"),
        (
            !pastes(to.mode.contains(TermMode::ALT_SCREEN), bracketed),
            NOT_PASTED,
        ),
    ];
    if let Some((_, why)) = changed.iter().find(|(is, _)| *is) {
        return Err((*why).to_owned());
    }
    let seen = looked.as_ref().map_err(String::clone)?;
    // Never a form the user chose for one session into anything else: what is
    // quoted for one shell can run a command in another.
    if to.asked.is_some() && to.asked != seen.session {
        return Err(SESSION_GONE.to_owned());
    }
    let text = match seen.session {
        Some(session) => {
            if let Some(why) = unusable(paths).or_else(|| unwritable_anywhere(paths)) {
                return Err(why);
            }
            let Some(answered) = Answered::still(to.answered, Some(session)) else {
                return Ok(Step::Ask(session));
            };
            quote::paste_paths(paths, &answered.shell.target())
                .map_err(|error| error.to_string())?
        }
        None => dropped_text(paths, seen.found, distribution(to.program, to.directory))?,
    };
    Ok(Step::Write(Paste { text, bracketed }))
}

/// The kind of the shell the pane was started with, as a command line for it is
/// to be written.
pub fn local_target(program: &ShellCommand, reported: Option<&Directory>) -> Target {
    let own = Process {
        id: 1,
        parent: 0,
        name: program.program.to_string_lossy().into_owned(),
        created: 0,
    };
    match foreground(&[own], 1).shell {
        ShellKind::PowerShell => Target::PowerShell,
        ShellKind::Cmd => Target::Cmd,
        ShellKind::Posix => Target::Posix,
        ShellKind::Wsl => Target::Wsl {
            distro: distribution(program, reported)
                .unwrap_or_default()
                .to_owned(),
        },
        ShellKind::Csh => Target::Csh,
        ShellKind::Other => Target::Plain,
    }
}

/// Longest a drop waits to learn what runs in its pane.
pub const LOOK_WAIT: Duration = Duration::from_secs(2);

/// A drop that waits to learn what runs in its pane. It is told by the look that
/// was started when the files were let go and by nothing that was seen before:
/// a session may have ended or begun since.
#[derive(Debug)]
pub struct Pending {
    pub pane: PaneId,
    pub paths: Vec<PathBuf>,
    answer: Receiver<Looked>,
    /// When it is given up.
    pub until: Instant,
    /// The session whose shell the user has just named, if the drop waited for
    /// that.
    pub asked: Option<Session>,
    /// What is to be said on the pane once the paths are typed.
    pub note: Option<String>,
}

impl Pending {
    /// `answer` is that of a look started just now.
    pub fn new(pane: PaneId, paths: Vec<PathBuf>, answer: Receiver<Looked>, now: Instant) -> Self {
        Self {
            pane,
            paths,
            answer,
            until: now + LOOK_WAIT,
            asked: None,
            note: None,
        }
    }

    /// What was found; `None` while it is still to come and there is time.
    pub fn answered(&self, now: Instant) -> Option<Looked> {
        match self.answer.try_recv() {
            Ok(looked) => Some(looked),
            Err(TryRecvError::Disconnected) => Some(Err(
                "what runs in this pane is not known: looking at it failed".to_owned(),
            )),
            Err(TryRecvError::Empty) if now >= self.until => Some(Err(
                "what runs in this pane was not found out in time".to_owned(),
            )),
            Err(TryRecvError::Empty) => None,
        }
    }
}

/// The message for a drop that wrote nothing. `why` may name files or hold what
/// the system said, so what could reorder or hide the text of the line is
/// spelled out.
pub fn refusal(why: &str) -> String {
    format!("nothing was pasted: {}", shown(why))
}

/// The message for a drop that the system's drag refused, `zone` being the one
/// the files were over.
pub fn refused(zone: Option<Zone>, why: &str) -> String {
    match zone {
        Some(Zone::Copy) => not_copied(why),
        Some(Zone::Paste) | None => refusal(why),
    }
}

/// `text` with what could reorder or hide the text of a line spelled out, and
/// what looks like the separator of two folders.
pub fn shown(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        if deceives(c) {
            shown.extend(c.escape_unicode());
        } else {
            shown.push(c);
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use t3k_core::input::prepare_paste;
    use t3k_core::model::{Axis, SplitId, TabId};

    use t3k_core::foreground::Remote;

    use super::*;
    use crate::frame::chrome::TabHit;
    use crate::frame::picture::FakeFont;

    const FOLDER: &str = r"C:\work\project-a";

    fn remote(name: &str) -> Remoteness {
        Remoteness::Remote(Remote::named(name).expect(name))
    }

    /// A shell at its prompt, with all that is needed to copy.
    fn prompt() -> Facts<'static> {
        Facts {
            running: true,
            asks: false,
            renamed: false,
            copy: Some(Ok(FOLDER)),
            send: None,
            refused: None,
            far_end: None,
            alternate_screen: false,
            bracketed_paste: true,
        }
    }

    fn rect(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    fn pane(number: u32) -> PaneId {
        PaneId::new(number).expect("not zero")
    }

    /// Where a large pane at the origin has zones, and what they say.
    fn said(copying: bool, facts: &Facts<'_>, area: PixelRect) -> Option<String> {
        let (offer, zones) = decide(copying, facts, area, Scale::new(96))?;
        let mut zoned = Zoned::new(pane(1), area);
        zoned.show(area, CLIENT, zones, &offer, None, &mut FakeFont(96));
        Some(zoned.words)
    }

    const CLIENT: (u32, u32) = (1000, 800);

    const LARGE: PixelRect = PixelRect {
        x: 0,
        y: 0,
        width: 800,
        height: 400,
    };

    #[test]
    fn where_nothing_is_copied_a_zone_may_send_instead() {
        let remote = Facts {
            copy: Some(Err("ssh is running here")),
            send: Some(Ok("ssh")),
            ..prompt()
        };
        let text = said(true, &remote, rect(0, 0, 800, 400)).expect("zones");
        assert!(
            text.contains("Send files here through ssh; asks first"),
            "{text}"
        );
        assert!(!text.contains("ssh is running here"), "{text}");
        // Too small for two zones.
        let text = said(true, &remote, rect(0, 0, 310, 80)).expect("zones");
        assert!(
            text.contains("the pane is too small for both zones"),
            "{text}"
        );
        assert!(!text.contains("Send files here"), "{text}");
        let narrow = Facts {
            send: Some(Err("the pane is too narrow to send through")),
            ..remote
        };
        let text = said(true, &narrow, rect(0, 0, 800, 400)).expect("zones");
        assert!(text.contains("too narrow to send through"), "{text}");
        // A folder that can be copied into is copied into.
        let local = Facts {
            copy: Some(Ok(FOLDER)),
            ..remote
        };
        let text = said(true, &local, rect(0, 0, 800, 400)).expect("zones");
        assert!(text.contains("Copy to project-a"), "{text}");
    }

    #[test]
    fn a_pane_that_takes_no_drop_says_why_on_both_zones() {
        let why = "files are about to be sent through this pane";
        for alternate_screen in [false, true] {
            let busy = Facts {
                refused: Some(why),
                alternate_screen,
                bracketed_paste: false,
                ..prompt()
            };
            let text = said(true, &busy, rect(0, 0, 900, 400)).expect("zones");
            assert_eq!(text, format!("Send files here {why} Paste path {why}"));
        }
        // No question is covered by it.
        let asks = Facts {
            asks: true,
            refused: Some(why),
            ..prompt()
        };
        assert_eq!(said(true, &asks, rect(0, 0, 900, 400)), None);
    }

    #[test]
    fn a_drop_on_a_picture_that_took_nothing_takes_nothing_later_either() {
        let why = "files are being sent through this pane";
        let picture = |facts: &Facts<'_>| {
            let (offer, zones) = decide(true, facts, LARGE, Scale::new(96)).expect("zones");
            let mut over = Zoned::new(pane(1), LARGE);
            over.show(LARGE, CLIENT, zones, &offer, None, &mut FakeFont(96));
            over
        };
        let busy = picture(&Facts {
            refused: Some(why),
            ..prompt()
        });
        let (left, right) = ((10, 10), (790, 10));
        // The send is over, and the picture has not been made anew.
        let turned = |at| turned_away(Some(&busy), pane(1), at, None);
        assert_eq!(turned(left), Some((DropOn::Send, why)));
        assert_eq!(turned(right), Some((DropOn::Paste, why)));
        // A picture of another pane says nothing of this one.
        assert_eq!(turned_away(Some(&busy), pane(2), left, None), None);

        // What holds now is said, where something does.
        let copy = picture(&prompt());
        assert_eq!(turned_away(Some(&copy), pane(1), left, None), None);
        let now = Some("now");
        for (at, on) in [(left, DropOn::Copy), (right, DropOn::Paste)] {
            assert_eq!(
                turned_away(Some(&copy), pane(1), at, now),
                Some((on, "now"))
            );
        }
        assert_eq!(
            turned_away(None, pane(1), left, now),
            Some((DropOn::Paste, "now"))
        );
    }

    #[test]
    fn a_picture_of_a_drag_hides_its_pane_and_what_its_box_lies_over() {
        let mut over = Zoned::new(pane(1), rect(0, 0, 100, 100));
        let below = rect(0, 101, 100, 100);
        assert!(over.hides(pane(1), rect(0, 0, 100, 100)));
        assert!(!over.hides(pane(2), below));
        // A box that reaches one pixel into the pane below, then one that ends
        // where that pane begins.
        for (hint, hidden) in [
            (rect(0, 90, 50, 12), true),
            (rect(0, 89, 50, 12), false),
            (rect(99, 150, 50, 12), true),
            (rect(100, 150, 50, 12), false),
        ] {
            over.hint = Some(chrome_frame(hint));
            assert_eq!(over.hides(pane(2), below), hidden, "{hint:?}");
        }
    }

    #[test]
    fn a_pane_that_cannot_take_files_has_no_zones() {
        for facts in [
            Facts {
                running: false,
                ..prompt()
            },
            Facts {
                asks: true,
                ..prompt()
            },
            Facts {
                renamed: true,
                ..prompt()
            },
        ] {
            for copying in [false, true] {
                assert_eq!(said(copying, &facts, LARGE), None, "{facts:?}");
            }
        }
    }

    #[test]
    fn without_copying_there_is_one_zone_and_no_word_about_copying() {
        for copy in [None, Some(Ok(FOLDER)), Some(Err("ssh is running here"))] {
            let facts = Facts { copy, ..prompt() };
            let (offer, zones) = decide(false, &facts, LARGE, Scale::new(96)).expect("an offer");
            assert_eq!((offer.copy_to, offer.no_copy), (None, None), "{facts:?}");
            assert!(offer.paste && offer.no_paste.is_none());
            // All of the pane pastes.
            for (x, y) in [(0, 0), (799, 0), (0, 399), (400, 200)] {
                assert_eq!(zones.at(x, y), Some(Zone::Paste));
            }
            assert_eq!(
                said(false, &facts, LARGE).as_deref(),
                Some("Paste path nothing is run")
            );
        }
    }

    #[test]
    fn the_alternate_screen_takes_paths_only_in_a_bracketed_paste() {
        assert!(pastes(false, false) && pastes(false, true) && pastes(true, true));
        assert!(!pastes(true, false));
        let facts = Facts {
            alternate_screen: true,
            ..prompt()
        };
        assert_eq!(
            said(false, &facts, LARGE).as_deref(),
            Some("Paste path nothing is run")
        );
        let facts = Facts {
            bracketed_paste: false,
            ..facts
        };
        let (offer, zones) = decide(false, &facts, LARGE, Scale::new(96)).expect("reasons");
        assert_eq!((offer.paste, offer.no_paste), (false, Some(NOT_PASTED)));
        assert_eq!(zones.at(400, 200), None);
        assert_eq!(said(false, &facts, LARGE).as_deref(), Some(NOT_PASTED));
        // With copying the files can still be copied there.
        let (offer, zones) = decide(true, &facts, LARGE, Scale::new(96)).expect("an offer");
        assert_eq!((offer.copy_to, offer.paste), (Some(FOLDER), false));
        assert_eq!(zones.at(400, 200), Some(Zone::Copy));
        // A shell without bracketed paste on its normal screen takes text.
        let facts = Facts {
            bracketed_paste: false,
            ..prompt()
        };
        assert!(super::offer(false, &facts).is_some_and(|offer| offer.paste));
    }

    #[test]
    fn the_zones_name_the_folder_or_say_why_nothing_is_copied() {
        let with = |copy| {
            let facts = Facts { copy, ..prompt() };
            let offer = offer(true, &facts).expect("an offer");
            assert!(offer.paste);
            (offer.copy_to, offer.no_copy)
        };
        assert_eq!(with(Some(Ok(FOLDER))), (Some(FOLDER), None));
        assert_eq!(
            with(Some(Err("ssh is running here"))),
            (None, Some("ssh is running here"))
        );
        // Until it is known neither is said.
        assert_eq!(with(None), (None, None));
        let facts = Facts {
            copy: Some(Err("a program is running here")),
            ..prompt()
        };
        assert_eq!(
            said(true, &facts, LARGE).as_deref(),
            Some("Paste path nothing is run a program is running here")
        );
    }

    #[test]
    fn until_it_is_known_whether_files_can_be_copied_a_zone_says_that_it_is_looked_at() {
        let unknown = Facts {
            copy: None,
            ..prompt()
        };
        let (offer, zones) = decide(true, &unknown, LARGE, Scale::new(96)).expect("an offer");
        assert!(offer.checking);
        assert_eq!(zones.at(10, 10), Some(Zone::Copy));
        assert_eq!(zones.at(790, 10), Some(Zone::Paste));
        assert_eq!(
            said(true, &unknown, LARGE).as_deref(),
            Some("Copy checking what runs here… Paste path nothing is run")
        );
        // Nothing is looked for where the answer is known, or changes nothing.
        let checks = |copying, facts: &Facts<'static>| {
            super::offer(copying, facts).is_some_and(|offer| offer.checking)
        };
        assert!(!checks(false, &unknown));
        assert!(!checks(true, &prompt()));
        let full_screen = Facts {
            alternate_screen: true,
            ..unknown
        };
        assert!(!checks(true, &full_screen));
    }

    #[test]
    fn the_size_of_the_pane_decides_how_many_zones_it_has() {
        let both = |area| decide(true, &prompt(), area, Scale::new(96)).expect("an offer");
        let (_, zones) = both(LARGE);
        assert_eq!(zones.at(10, 10), Some(Zone::Copy));
        assert_eq!(zones.at(790, 10), Some(Zone::Paste));
        let (_, zones) = both(rect(0, 0, 100, 40));
        assert_eq!(zones.at(5, 5), Some(Zone::Paste));
        assert_eq!(zones.at(95, 5), Some(Zone::Paste));
        let (_, zones) = both(rect(0, 0, 0, 0));
        assert_eq!(zones.at(0, 0), None);
    }

    #[test]
    fn only_the_content_of_a_pane_takes_files() {
        let contents = [rect(0, 40, 100, 60), rect(101, 40, 100, 60)];
        let at = |hit, x, y| content_at(hit, contents.into_iter(), x, y);
        for (x, y, place) in [
            (0, 40, Some(0)),
            (99, 99, Some(0)),
            (101, 40, Some(1)),
            (200, 99, Some(1)),
            // The line between them, above, below and beside them.
            (100, 50, None),
            (50, 39, None),
            (50, 100, None),
            (201, 50, None),
            (-1, 50, None),
            (50, -1, None),
            (i32::MIN, i32::MAX, None),
        ] {
            assert_eq!(at(Hit::Pane(pane(1)), x, y), place, "{x},{y}");
            // The fixed grid of the developer commands has no chrome.
            assert_eq!(at(Hit::Nothing, x, y), place, "{x},{y}");
        }
        let divider = Hit::Divider {
            split: SplitId::new(1).expect("not zero"),
            index: 0,
            axis: Axis::Row,
        };
        // Even where the chrome reaches into the content, as a divider does.
        for hit in [
            Hit::Tabs(TabHit::Empty),
            Hit::Tabs(TabHit::Tab(TabId::new(1).expect("not zero"))),
            Hit::Header(pane(1)),
            divider,
        ] {
            assert_eq!(at(hit, 50, 50), None, "{hit:?}");
        }
    }

    #[test]
    fn the_zones_are_drawn_again_only_when_they_change() {
        let area = rect(10, 20, 800, 400);
        let (offer, zones) = decide(false, &prompt(), area, Scale::new(96)).expect("an offer");
        let mut zoned = Zoned::new(pane(3), area);
        assert_ne!(zoned.frame.key, pane(3).get());
        assert_eq!(zoned.zone_at(400, 200), None);
        let mut font = FakeFont(96);
        let mut damaged = |zoned: &mut Zoned, at| {
            zoned.frame.damage.clear();
            zoned.show(area, CLIENT, zones, &offer, at, &mut font);
            !zoned.frame.damage.is_empty()
        };
        assert!(damaged(&mut zoned, None));
        assert!(!damaged(&mut zoned, None));
        assert!(damaged(&mut zoned, Some((410, 220))));
        for _ in 0..200 {
            assert!(!damaged(&mut zoned, Some((400, 200))));
        }
        assert_eq!(zoned.hot(), Some(Zone::Paste));
        assert_eq!(zoned.zone_at(400, 200), Some(Zone::Paste));
        assert_eq!(zoned.zone_at(0, 0), None);
    }

    #[test]
    fn a_drag_looks_at_a_pane_once() {
        let mut drag = Drag::new((0, 0));
        assert_eq!(drag.found(pane(1)), None);
        let hovered = |copy| Hovered {
            copy,
            session: None,
            far: None,
            unsure: false,
        };
        drag.see(pane(1), hovered(Err("no")));
        let other = Directory::Windows(PathBuf::from(FOLDER));
        drag.see(pane(1), hovered(Ok(other.clone())));
        drag.see(pane(2), hovered(Ok(other.clone())));
        assert_eq!(drag.found(pane(1)), Some(&hovered(Err("no"))));
        assert_eq!(drag.found(pane(2)), Some(&hovered(Ok(other))));
    }

    /// Regression: the first answer was kept for the whole drag, so one
    /// `wsl.exe` that did not answer in time left a pane without the offer to
    /// send until the drag had left the window.
    #[test]
    fn a_look_that_did_not_get_its_answer_is_taken_again() {
        let unsure = Hovered {
            copy: Err("no"),
            session: None,
            far: None,
            unsure: true,
        };
        let known = Hovered {
            far: Some("ssh".to_owned()),
            unsure: false,
            ..unsure.clone()
        };
        let mut drag = Drag::new((0, 0));
        drag.see(pane(1), unsure.clone());
        assert_eq!(drag.found(pane(1)), None);
        drag.see(pane(1), known.clone());
        assert_eq!(drag.found(pane(1)), Some(&known));

        // Not for ever, and each pane counts for itself.
        for _ in 1..LOOKS {
            drag.see(pane(2), unsure.clone());
            assert_eq!(drag.found(pane(2)), None);
        }
        drag.see(pane(2), unsure.clone());
        assert_eq!(drag.found(pane(2)), Some(&unsure));
    }

    fn paths(all: &[&str]) -> Vec<PathBuf> {
        all.iter().map(PathBuf::from).collect()
    }

    /// What is in front at the prompt of a shell of this machine. Inside WSL and
    /// Git Bash nothing can be seen.
    fn at_prompt(shell: ShellKind) -> Foreground {
        let remote = match shell {
            ShellKind::Wsl | ShellKind::Posix => Remoteness::Unknown,
            _ => Remoteness::Local,
        };
        Foreground { shell, remote }
    }

    fn text(all: &[&str], shell: ShellKind) -> Result<String, String> {
        dropped_text(&paths(all), at_prompt(shell), Some("Ubuntu"))
    }

    #[test]
    fn each_shell_gets_the_paths_in_its_own_quoting() {
        let files = [
            r"C:\work\my file.txt",
            r"C:\work\it's $HOME.txt",
            "C:\\work\\zażółć’.txt",
            r"C:\work\-rf",
        ];
        for (shell, expected) in [
            (
                ShellKind::PowerShell,
                "'C:\\work\\my file.txt' 'C:\\work\\it''s $HOME.txt' \
                 'C:\\work\\zażółć’’.txt' C:\\work\\-rf ",
            ),
            (
                ShellKind::Cmd,
                "\"C:\\work\\my file.txt\" \"C:\\work\\it's $HOME.txt\" \
                 \"C:\\work\\zażółć’.txt\" C:\\work\\-rf ",
            ),
            (
                ShellKind::Posix,
                "'C:\\work\\my file.txt' 'C:\\work\\it'\\''s $HOME.txt' \
                 'C:\\work\\zażółć’.txt' 'C:\\work\\-rf' ",
            ),
            (
                ShellKind::Wsl,
                "'/mnt/c/work/my file.txt' '/mnt/c/work/it'\\''s $HOME.txt' \
                 '/mnt/c/work/zażółć’.txt' /mnt/c/work/-rf ",
            ),
            (
                ShellKind::Other,
                "\"C:\\work\\my file.txt\" \"C:\\work\\it's $HOME.txt\" \
                 \"C:\\work\\zażółć’.txt\" C:\\work\\-rf ",
            ),
        ] {
            assert_eq!(text(&files, shell).as_deref(), Ok(expected), "{shell:?}");
        }
    }

    const KINDS: [ShellKind; 5] = [
        ShellKind::PowerShell,
        ShellKind::Cmd,
        ShellKind::Posix,
        ShellKind::Wsl,
        ShellKind::Other,
    ];

    #[test]
    fn a_drop_never_writes_a_line_end() {
        let files = [r"C:\work\a b", r"C:\work\$(x);`y`&z"];
        for shell in KINDS {
            let written = text(&files, shell).expect("usable");
            for bracketed in [false, true] {
                let bytes = prepare_paste(&written, bracketed);
                assert!(!bytes.iter().any(|&b| b == b'\r' || b == b'\n'));
                let wrapped = bytes.starts_with(b"\x1b[200~") && bytes.ends_with(b"\x1b[201~");
                assert_eq!(wrapped, bracketed);
                let inside = if bracketed {
                    &bytes[6..bytes.len() - 6]
                } else {
                    &bytes[..]
                };
                assert_eq!(inside, written.as_bytes());
            }
        }
    }

    /// Names that shells read in their own ways.
    const AWKWARD: [&str; 8] = [
        r"C:\w\it's",
        "C:\\w\\a\"b",
        r"C:\w\$(x)",
        r"C:\w\a`b",
        r"C:\w\%PATH%",
        r"C:\w\!x!",
        r"C:\w\-rf",
        r"C:\w\a b",
    ];

    #[test]
    fn a_session_elsewhere_gets_posix_quotes_whatever_the_shell_here_is() {
        // Without the two names that hold a quote, which are refused.
        let names = &AWKWARD[2..];
        let expected = concat!(
            r"'C:\w\$(x)' 'C:\w\a`b' ",
            r"'C:\w\%PATH%' 'C:\w\!x!' 'C:\w\-rf' 'C:\w\a b' ",
        );
        for name in ["ssh", "docker", "kubectl", "plink"] {
            for shell in KINDS {
                let found = Foreground {
                    shell,
                    remote: remote(name),
                };
                // Also in a WSL pane the paths are not converted.
                let written = dropped_text(&paths(names), found, None);
                assert_eq!(written.as_deref(), Ok(expected), "{found:?}");
                for quoted in &AWKWARD[..2] {
                    let why = dropped_text(&paths(&[quoted]), found, None).expect_err(quoted);
                    assert!(why.contains("at the far end"), "{why}");
                }
            }
        }
    }

    #[test]
    fn an_unknown_reader_gets_single_quotes_or_nothing() {
        let unknown = |shell| Foreground {
            shell,
            remote: Remoteness::Unknown,
        };
        let allowed = [
            r"C:\w\$(x)",
            r"C:\w\a`b",
            r"C:\w\%PATH%",
            r"C:\w\!x!",
            r"C:\w\-rf",
            r"C:\w\a b",
            r"C:\w\plain.txt",
        ];
        let expected = concat!(
            r"'C:\w\$(x)' 'C:\w\a`b' 'C:\w\%PATH%' 'C:\w\!x!' 'C:\w\-rf' ",
            r"'C:\w\a b' 'C:\w\plain.txt' ",
        );
        for shell in [ShellKind::PowerShell, ShellKind::Cmd, ShellKind::Other] {
            let found = unknown(shell);
            let written = dropped_text(&paths(&allowed), found, None);
            assert_eq!(written.as_deref(), Ok(expected), "{shell:?}");
            for name in ["it's", "it’s", "‘a", "a‚", "a‛", "a&b", "a|b", "a<b", "a>b"] {
                let all = paths(&[r"C:\w\fine", &format!(r"C:\w\{name}")]);
                let why = dropped_text(&all, found, None).expect_err(name);
                assert!(why.contains("it cannot be told what reads"), "{why}");
            }
        }
        // csh expands `!` inside quotes, at its prompt and before it.
        for found in [unknown(ShellKind::Csh), at_prompt(ShellKind::Csh)] {
            let why = dropped_text(&paths(&[r"C:\w\!x!"]), found, None).expect_err("csh");
            assert!(why.contains("csh expands"), "{why}");
            assert_eq!(
                dropped_text(&paths(&[r"C:\w\a b"]), found, None).as_deref(),
                Ok(r"'C:\w\a b' ")
            );
        }
        // Git Bash and WSL are unknown at their own prompts and stay as they are.
        assert_eq!(
            dropped_text(&paths(&[r"C:\w\a&b's"]), unknown(ShellKind::Posix), None).as_deref(),
            Ok(r"'C:\w\a&b'\''s' ")
        );
        assert_eq!(
            dropped_text(&paths(&AWKWARD[..1]), unknown(ShellKind::Wsl), None).as_deref(),
            Ok(r"'/mnt/c/w/it'\''s' ")
        );
    }

    #[test]
    fn the_shells_of_this_machine_keep_their_own_quoting() {
        for (shell, expected) in [
            (
                ShellKind::PowerShell,
                concat!(
                    r#"'C:\w\it''s' 'C:\w\$(x)' 'C:\w\a`b' 'C:\w\%PATH%' "#,
                    r"'C:\w\!x!' C:\w\-rf 'C:\w\a b' ",
                ),
            ),
            (
                ShellKind::Cmd,
                concat!(
                    r#""C:\w\it's" "C:\w\$(x)" "C:\w\a`b" "C:\w"\^%"PATH"^%"" "#,
                    r#""C:\w\!x!" C:\w\-rf "C:\w\a b" "#,
                ),
            ),
            (
                ShellKind::Wsl,
                concat!(
                    r"'/mnt/c/w/it'\''s' '/mnt/c/w/$(x)' '/mnt/c/w/a`b' '/mnt/c/w/%PATH%' ",
                    r"'/mnt/c/w/!x!' /mnt/c/w/-rf '/mnt/c/w/a b' ",
                ),
            ),
        ] {
            // A double quote is left out: not every shell here can take one.
            let mut names = AWKWARD.to_vec();
            names.remove(1);
            assert_eq!(text(&names, shell).as_deref(), Ok(expected), "{shell:?}");
        }
    }

    #[test]
    fn a_name_that_does_not_show_as_it_is_refuses_the_whole_drop() {
        for (name, code) in [
            ("a\u{202e}gpj.exe", "U+202E"),
            ("a\u{2066}b", "U+2066"),
            ("a\u{200b}b", "U+200B"),
            ("a\u{200d}b", "U+200D"),
            ("a\u{feff}", "U+FEFF"),
            ("a\u{2028}b", "U+2028"),
            ("a\u{ad}b", "U+00AD"),
            ("a\u{e0041}", "U+E0041"),
        ] {
            let all = paths(&[r"C:\w\fine", &format!(r"C:\w\{name}")]);
            for shell in KINDS {
                let elsewhere = Foreground {
                    shell,
                    remote: remote("ssh"),
                };
                for found in [at_prompt(shell), elsewhere] {
                    let why = dropped_text(&all, found, Some("Ubuntu")).expect_err(code);
                    assert!(why.contains(code), "{why}");
                    let shown = refusal(&why);
                    assert!(!shown.chars().any(t3k_core::disturbs), "{shown:?}");
                }
            }
        }
    }

    #[test]
    fn a_name_that_would_run_or_be_lost_refuses_the_whole_drop() {
        for name in ["a\nb", "a\rb", "a\tb", "a\u{1b}b", "a\u{85}b", "a\0b"] {
            let bad = format!(r"C:\work\{name}");
            for shell in KINDS {
                let why = text(&[r"C:\work\fine", &bad], shell).expect_err("refused");
                assert!(why.contains("control character"), "{why}");
                let shown = refusal(&why);
                assert!(shown.starts_with("nothing was pasted: "), "{shown}");
                assert!(!shown.chars().any(char::is_control), "{shown:?}");
            }
        }
    }

    #[test]
    fn what_is_no_full_path_refuses_the_whole_drop() {
        for bad in ["file.txt", r".\file.txt", r"\work\file", "C:file", "", "-x"] {
            let all = paths(&[r"C:\work\fine", bad]);
            let why = unusable(&all).expect(bad);
            assert!(
                why.starts_with("a dropped path is not a full path"),
                "{why}"
            );
            for shell in KINDS {
                assert_eq!(dropped_text(&all, at_prompt(shell), None), Err(why.clone()));
            }
        }
        assert_eq!(unusable(&[]).as_deref(), Some("the drop holds no file"));
        assert_eq!(unusable(&paths(&[r"C:\a", r"\\server\share\b"])), None);
    }

    #[test]
    fn a_wsl_pane_of_an_unknown_distribution_takes_paths_on_a_drive_only() {
        let inside = r"\\wsl.localhost\Ubuntu\home\x";
        assert_eq!(
            dropped_text(&paths(&[r"D:\a"]), at_prompt(ShellKind::Wsl), None).as_deref(),
            Ok("/mnt/d/a ")
        );
        let why = dropped_text(&paths(&[r"D:\a", inside]), at_prompt(ShellKind::Wsl), None);
        assert!(why.is_err_and(|why| why.contains("distribution of this shell is not known")));
        assert_eq!(text(&[inside], ShellKind::Wsl).as_deref(), Ok("/home/x "));
        let other = dropped_text(&paths(&[inside]), at_prompt(ShellKind::Wsl), Some("Debian"));
        assert!(other.is_err_and(|why| why.contains("another WSL distribution")));
    }

    #[test]
    fn a_drop_refused_on_the_copy_zone_says_that_nothing_was_copied() {
        let why = "too many files were dropped";
        assert_eq!(
            refused(Some(Zone::Copy), why),
            "nothing was copied: too many files were dropped"
        );
        for zone in [Some(Zone::Paste), None] {
            assert_eq!(
                refused(zone, why),
                "nothing was pasted: too many files were dropped"
            );
        }
    }

    #[test]
    fn a_message_holds_nothing_that_reorders_or_hides_text() {
        let shown = refusal("a \u{202E}gpj.\u{2066}\u{200B}\u{FEFF} b\u{2028}c");
        assert_eq!(
            shown,
            r"nothing was pasted: a \u{202e}gpj.\u{2066}\u{200b}\u{feff} b\u{2028}c"
        );
    }

    #[test]
    fn a_path_that_is_not_full_is_shown_with_nothing_left_out() {
        let why = unusable(&paths(&["a\u{202e}b\nc"])).expect("refused");
        assert_eq!(
            why,
            r"a dropped path is not a full path: 'a\u{202e}b\u{a}c'"
        );
    }

    const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    const WSL: &str = r"C:\Windows\System32\wsl.exe";

    fn program(path: &str, args: &[&str]) -> ShellCommand {
        ShellCommand::new(path, args.iter().copied())
    }

    /// A shell at its prompt that takes a bracketed paste.
    fn destination<'a>(program: &'a ShellCommand) -> Destination<'a> {
        Destination {
            running: true,
            asks: false,
            renamed: false,
            mode: TermMode::BRACKETED_PASTE,
            program,
            directory: None,
            answered: None,
            asked: None,
        }
    }

    /// What a drop finds where nothing remote is in front.
    fn looked(found: Foreground) -> Looked {
        Ok(Seen {
            found,
            session: None,
        })
    }

    const SESSION: Session = Session { id: 40, created: 7 };

    /// What a drop finds with `ssh` in front, run as `session`.
    fn over_ssh(session: Session) -> Looked {
        Ok(Seen {
            found: Foreground {
                shell: ShellKind::PowerShell,
                remote: remote("ssh"),
            },
            session: Some(session),
        })
    }

    fn answered(shell: FarShell) -> Option<Answered> {
        Some(Answered {
            session: SESSION,
            shell,
        })
    }

    /// The text of what is written, for a step that writes.
    fn written_text(step: Result<Step, String>) -> String {
        match step {
            Ok(Step::Write(paste)) => paste.text,
            other => panic!("nothing is written: {other:?}"),
        }
    }

    #[test]
    fn what_held_at_the_drop_is_asked_again_before_the_paths_are_written() {
        let shell = program(POWERSHELL, &[]);
        let files = paths(&[r"C:\w\a b"]);
        let found = looked(at_prompt(ShellKind::PowerShell));
        let to = destination(&shell);
        let written = |to: &Destination<'_>| paste_for(&files, to, &found);
        let paste = |bracketed| {
            Ok(Step::Write(Paste {
                text: r"'C:\w\a b' ".to_owned(),
                bracketed,
            }))
        };
        assert_eq!(written(&to), paste(true));
        // Bracketed only for a program that asked for it.
        let plain = Destination {
            mode: TermMode::empty(),
            ..to
        };
        assert_eq!(written(&plain), paste(false));
        let full_screen = Destination {
            mode: TermMode::ALT_SCREEN | TermMode::BRACKETED_PASTE,
            ..to
        };
        assert_eq!(written(&full_screen), paste(true));
        for (changed, why) in [
            (
                Destination {
                    mode: TermMode::ALT_SCREEN,
                    ..to
                },
                NOT_PASTED,
            ),
            (
                Destination { asks: true, ..to },
                "a question was waiting for an answer",
            ),
            (
                Destination {
                    renamed: true,
                    ..to
                },
                "the name of the pane is being typed",
            ),
        ] {
            assert_eq!(written(&changed), Err(why.to_owned()));
        }
        // A pane that has ended gets nothing and no message of this.
        let ended = Destination {
            running: false,
            ..to
        };
        assert_eq!(written(&ended), Ok(Step::Nothing));
        let failed = Err("what runs in this pane was not found out in time".to_owned());
        assert_eq!(paste_for(&files, &ended, &failed), Ok(Step::Nothing));
        assert_eq!(
            paste_for(&files, &to, &failed),
            Err("what runs in this pane was not found out in time".to_owned())
        );
    }

    #[test]
    fn the_look_at_drop_time_decides_the_quoting() {
        let shell = program(POWERSHELL, &[]);
        let files = paths(&[r"C:\w\x';calc;'.txt"]);
        let to = destination(&shell);
        assert_eq!(
            paste_for(&files, &to, &over_ssh(SESSION)),
            Ok(Step::Ask(SESSION))
        );
        let here = looked(at_prompt(ShellKind::PowerShell));
        assert_eq!(
            written_text(paste_for(&files, &to, &here)),
            r"'C:\w\x'';calc;''.txt' "
        );
    }

    #[test]
    fn the_answer_decides_the_form_of_the_paths_at_the_far_end() {
        let shell = program(POWERSHELL, &[]);
        let files = paths(&[
            r"C:\w\it's.txt",
            r"C:\w\R&D.txt",
            r"C:\w\two words.txt",
            r"C:\w\100%.txt",
        ]);
        for (far, expected) in [
            (
                FarShell::Linux,
                r"'C:\w\it'\''s.txt' 'C:\w\R&D.txt' 'C:\w\two words.txt' 'C:\w\100%.txt' ",
            ),
            (
                FarShell::PowerShell,
                r"'C:\w\it''s.txt' 'C:\w\R&D.txt' 'C:\w\two words.txt' 'C:\w\100%.txt' ",
            ),
            (
                FarShell::Cmd,
                concat!(
                    r#""C:\w\it's.txt" "C:\w\R&D.txt" "C:\w\two words.txt" "#,
                    r#""C:\w\100"^%".txt" "#,
                ),
            ),
        ] {
            let to = Destination {
                answered: answered(far),
                ..destination(&shell)
            };
            let text = written_text(paste_for(&files, &to, &over_ssh(SESSION)));
            assert_eq!(text, expected, "{far:?}");
            // The same when the drop is the one that waited for the answer.
            let to = Destination {
                asked: Some(SESSION),
                ..to
            };
            let again = written_text(paste_for(&files, &to, &over_ssh(SESSION)));
            assert_eq!(again, expected, "{far:?}");
        }
    }

    #[test]
    fn a_far_linux_shell_is_given_a_form_that_fish_reads_too() {
        let shell = program(POWERSHELL, &[]);
        let to = Destination {
            answered: answered(FarShell::Linux),
            ..destination(&shell)
        };
        let files = paths(&[r"C:\dl\';reboot;#", r"C:\"]);
        assert_eq!(
            written_text(paste_for(&files, &to, &over_ssh(SESSION))),
            r"'C:\dl'\\\'';reboot;#' 'C:'\\ "
        );
    }

    #[test]
    fn a_program_that_need_not_read_the_keyboard_gets_the_cautious_form_unasked() {
        let shell = program(POWERSHELL, &[]);
        let to = destination(&shell);
        for name in ["docker.exe", "scp.exe", "gh.exe", "kubectl.exe"] {
            let process = |id, parent, name: &str| Process {
                id,
                parent,
                name: name.to_owned(),
                created: u64::from(id),
            };
            let list = [process(10, 1, "cmd.exe"), process(11, 10, name)];
            let found: Looked = Ok(Seen::of(&list, 10));
            let written = paste_for(&paths(&[r"C:\dl\a.txt"]), &to, &found);
            assert_eq!(written_text(written), r"'C:\dl\a.txt' ", "{name}");
            let refused = paste_for(&paths(&[r"C:\dl\x&calc&.txt"]), &to, &found);
            let why = refused.expect_err(name);
            assert!(why.contains("could run something at the far end"), "{why}");
        }
    }

    #[test]
    fn an_answer_is_for_the_session_it_was_given_for() {
        let shell = program(POWERSHELL, &[]);
        let files = paths(&[r"C:\w\R&D.txt"]);
        let later = Session {
            created: 8,
            ..SESSION
        };
        let remembered = Destination {
            answered: answered(FarShell::Linux),
            ..destination(&shell)
        };
        // Another run of the program is asked about anew.
        assert_eq!(
            paste_for(&files, &remembered, &over_ssh(later)),
            Ok(Step::Ask(later))
        );
        // Without a session the answer counts for nothing.
        let here = looked(at_prompt(ShellKind::PowerShell));
        assert_eq!(
            written_text(paste_for(&files, &remembered, &here)),
            r"'C:\w\R&D.txt' "
        );
        // A drop that waited for an answer types nothing into anything else:
        // not into another session and not into the shell of this machine,
        // where the form for another shell could run a part of a name.
        let waited = Destination {
            asked: Some(SESSION),
            ..remembered
        };
        for elsewhere in [
            over_ssh(later),
            looked(at_prompt(ShellKind::Cmd)),
            looked(at_prompt(ShellKind::PowerShell)),
        ] {
            assert_eq!(
                paste_for(&files, &waited, &elsewhere),
                Err(SESSION_GONE.to_owned()),
                "{elsewhere:?}"
            );
        }
    }

    #[test]
    fn what_no_shell_could_take_is_refused_without_a_question() {
        let shell = program(POWERSHELL, &[]);
        let to = destination(&shell);
        for name in ["a\nb", "a\u{202e}b", "a\u{200b}b"] {
            let files = paths(&[r"C:\w\fine", &format!(r"C:\w\{name}")]);
            let refused = paste_for(&files, &to, &over_ssh(SESSION));
            assert!(refused.is_err(), "{name:?}: {refused:?}");
        }
        // One form can write it: the question is asked, and the answer decides.
        let files = paths(&[r"C:\w\a'b"]);
        assert_eq!(
            paste_for(&files, &to, &over_ssh(SESSION)),
            Ok(Step::Ask(SESSION))
        );
        // And what stops any paste stops the question too.
        let full_screen = Destination {
            mode: TermMode::ALT_SCREEN,
            ..to
        };
        assert_eq!(
            paste_for(&files, &full_screen, &over_ssh(SESSION)),
            Err(NOT_PASTED.to_owned())
        );
    }

    #[test]
    fn a_distribution_is_taken_only_from_what_cannot_be_of_another() {
        let reported = Directory::Wsl {
            distro: "Ubuntu".to_owned(),
            path: "/home".to_owned(),
        };
        let windows = Directory::Windows(PathBuf::from(r"C:\w"));
        let cases = [
            (program(WSL, &[]), Some(&reported), Some("Ubuntu")),
            (
                program(WSL, &["--cd", "~"]),
                Some(&reported),
                Some("Ubuntu"),
            ),
            (
                program(WSL, &["-d", "Debian"]),
                Some(&reported),
                Some("Debian"),
            ),
            (program(WSL, &["-d", "Debian"]), None, Some("Debian")),
            (program(WSL, &[]), None, None),
            (program(WSL, &[]), Some(&windows), None),
            (program(WSL, &["--system"]), Some(&reported), None),
            // A Windows shell that went to a folder of one distribution may
            // start another from there.
            (program(POWERSHELL, &[]), Some(&reported), None),
        ];
        for (program, directory, expected) in &cases {
            assert_eq!(
                distribution(program, *directory),
                *expected,
                "{program:?} {directory:?}"
            );
        }

        let inside = paths(&[r"\\wsl.localhost\Ubuntu\home\x"]);
        let found = looked(at_prompt(ShellKind::Wsl));
        let written = |shell: &ShellCommand| {
            let to = Destination {
                directory: Some(&reported),
                ..destination(shell)
            };
            paste_for(&inside, &to, &found).map(|step| written_text(Ok(step)))
        };
        assert_eq!(written(&program(WSL, &[])), Ok("/home/x ".to_owned()));
        assert!(
            written(&program(WSL, &["-d", "Debian"]))
                .is_err_and(|why| why.contains("another WSL distribution"))
        );
        assert!(
            written(&program(POWERSHELL, &[]))
                .is_err_and(|why| why.contains("distribution of this shell is not known"))
        );
    }

    #[test]
    fn a_drop_takes_the_answer_of_its_own_look_or_none() {
        let start = Instant::now();
        let late = start + LOOK_WAIT;
        let pending = || {
            let (send, answer) = std::sync::mpsc::sync_channel(1);
            (
                send,
                Pending::new(pane(1), paths(&[r"C:\a"]), answer, start),
            )
        };
        let (send, waiting) = pending();
        assert_eq!(waiting.until, late);
        assert_eq!(waiting.answered(start), None);
        let found = looked(at_prompt(ShellKind::Cmd));
        send.send(found.clone()).expect("room");
        assert_eq!(waiting.answered(late), Some(found));
        let (send, waiting) = pending();
        assert!(
            waiting
                .answered(late)
                .is_some_and(|looked| looked.is_err_and(|why| why.contains("in time")))
        );
        drop(send);
        assert!(
            waiting
                .answered(start)
                .is_some_and(|looked| looked.is_err_and(|why| why.contains("failed")))
        );
    }
}
