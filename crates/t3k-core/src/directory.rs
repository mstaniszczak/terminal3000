//! The working directory that a shell reports with OSC 7 or OSC 9;9.
//!
//! The report is hostile input: any program in a pane can print it, the output
//! of a remote host included, and the result becomes the directory new shells
//! start in and files are copied to. Two rules follow from that:
//!
//! - A Linux path holds no `"`, `\` or control character, because `wsl.exe
//!   --cd` does not follow the usual argument quoting and such a path can end
//!   the argument and start a command.
//! - The only network paths are those of WSL, because merely touching another
//!   server sends it the credentials of the user.
//!
//! Everything here works on text alone and never looks at the file system.

use std::path::PathBuf;

/// Largest form of a path, in characters.
const MAX_PATH_CHARS: usize = 1024;
/// Longest name of a WSL distribution.
const MAX_DISTRO_CHARS: usize = 64;
/// Servers under which Windows shows the files of the WSL distributions.
const WSL_SERVERS: [&str; 2] = ["wsl.localhost", "wsl$"];
const SEPARATORS: [char; 2] = ['\\', '/'];

/// A directory report as the program sent it, not yet checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryReport {
    /// OSC 7: a `file://host/path` URL.
    Url(Vec<u8>),
    /// OSC 9;9: a Windows path.
    Path(Vec<u8>),
}

/// A directory that is safe to use. [`parse`] and [`Directory::from_text`] make
/// only such values; the conversions check again what they rely on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Directory {
    /// A path on a drive: `C:\work`.
    Windows(PathBuf),
    /// A directory inside a WSL distribution; `path` starts with `/`.
    Wsl { distro: String, path: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reported {
    Known(Directory),
    /// The shell is somewhere that cannot or must not be used. A directory
    /// known from before no longer holds.
    Elsewhere,
}

/// Reads a report. `local_host` is the name of this computer, which a URL may
/// carry.
pub fn parse(report: &DirectoryReport, local_host: &str) -> Reported {
    let directory = match report {
        DirectoryReport::Url(url) => from_url(url, local_host),
        DirectoryReport::Path(path) => std::str::from_utf8(path)
            .ok()
            .and_then(Directory::from_text),
    };
    directory.map_or(Reported::Elsewhere, Reported::Known)
}

impl Directory {
    /// Reads the one-string Windows form: a path on a drive or a WSL network
    /// path, possibly in one pair of double quotes.
    pub fn from_text(text: &str) -> Option<Self> {
        let text = text
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or(text);
        match text
            .strip_prefix(SEPARATORS)
            .and_then(|rest| rest.strip_prefix(SEPARATORS))
        {
            Some(network) => wsl_network_path(network),
            None => drive_path(text).map(Self::Windows),
        }
    }

    /// The one-string Windows form, which [`Directory::from_text`] reads back.
    pub fn as_text(&self) -> String {
        match self {
            Self::Windows(path) => path.to_string_lossy().into_owned(),
            Self::Wsl { distro, path } => network_text(distro, path.split('/')),
        }
    }

    /// The form to show to the user.
    pub fn display(&self) -> String {
        match self {
            Self::Windows(_) => self.as_text(),
            Self::Wsl { distro, path } => format!("{distro}:{path}"),
        }
    }

    /// The path for a Windows program. A directory under `/mnt/<letter>` is
    /// given as the path on that drive, since the network path of a mounted
    /// drive is refused by Windows. `None` if a name in the path cannot be a
    /// Windows file name.
    pub fn to_windows(&self) -> Option<PathBuf> {
        let (distro, path) = match self {
            Self::Windows(path) => return drive_path(path.to_str()?),
            Self::Wsl { distro, path } => (distro, path),
        };
        if !is_distro(distro) {
            return None;
        }
        let path = linux_path(path.strip_prefix('/')?.split('/'))?;
        let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
        if !names.iter().all(|name| is_windows_name(name)) {
            return None;
        }
        let text = match names.as_slice() {
            // Only the lower-case letter is where WSL mounts a drive.
            ["mnt", letter, rest @ ..] if matches!(letter.as_bytes(), [b'a'..=b'z']) => {
                format!("{}:\\{}", letter.to_ascii_uppercase(), rest.join("\\"))
            }
            _ => network_text(distro, names.iter().copied()),
        };
        Some(PathBuf::from(text))
    }

    /// The path inside the distribution `distro`. `None` for a directory of
    /// another distribution, and for a path on a drive that is too long once
    /// `/mnt/<letter>` stands before it.
    pub fn to_linux(&self, distro: &str) -> Option<String> {
        match self {
            Self::Windows(path) => {
                let path = drive_path(path.to_str()?)?;
                let (drive, names) = path.to_str()?.split_once(":\\")?;
                let drive = drive.to_ascii_lowercase();
                linux_path(["mnt", &drive].into_iter().chain(names.split('\\')))
            }
            Self::Wsl { distro: own, path } => {
                if !own.eq_ignore_ascii_case(distro) {
                    return None;
                }
                linux_path(path.strip_prefix('/')?.split('/'))
            }
        }
    }
}

fn from_url(url: &[u8], local_host: &str) -> Option<Directory> {
    let url = std::str::from_utf8(url).ok()?;
    let (scheme, rest) = url.split_at_checked("file://".len())?;
    if !scheme.eq_ignore_ascii_case("file://") {
        return None;
    }
    let (host, path) = rest.split_at(rest.find('/')?);
    let path = percent_decode(path)?;
    if is_wsl_server(host) {
        return wsl_directory(path.split('/'));
    }
    let local = host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || host.to_lowercase() == local_host.to_lowercase();
    if !local {
        return None;
    }
    // The first `/` ends the host. A second separator starts a network path.
    let rest = path.trim_start_matches(SEPARATORS);
    if path.len() - rest.len() >= 2 {
        wsl_network_path(rest)
    } else {
        drive_path(rest).map(Directory::Windows)
    }
}

/// Decodes every `%XX` once. `None` for a broken escape or if the result is not
/// UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    fn digit(byte: u8) -> Option<u8> {
        char::from(byte)
            .to_digit(16)
            .and_then(|digit| u8::try_from(digit).ok())
    }

    let mut bytes = text.bytes();
    let mut decoded = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = digit(bytes.next()?)?;
            let low = digit(bytes.next()?)?;
            decoded.push(high * 16 + low);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).ok()
}

/// `path` as `X:\a\b`, if it is a full path on a drive.
fn drive_path(path: &str) -> Option<PathBuf> {
    let [letter, b':', b'\\' | b'/', ..] = path.as_bytes() else {
        return None;
    };
    if !letter.is_ascii_alphabetic() {
        return None;
    }
    let mut out = format!("{}:", char::from(letter.to_ascii_uppercase()));
    for name in path[3..].split(SEPARATORS).filter(|name| !name.is_empty()) {
        // A name that ends in a dot or a space, or that is a device, is
        // another path to Windows than the one written.
        if !is_name(name)
            || name.contains([':', '"', '<', '>', '|', '*', '?'])
            || name.ends_with(['.', ' '])
            || is_device(name)
        {
            return None;
        }
        out.push('\\');
        out.push_str(name);
    }
    if out.len() == 2 {
        out.push('\\');
    }
    fits(&out).then(|| PathBuf::from(out))
}

/// A network path without its two leading separators. Only WSL is accepted,
/// which also refuses the `\\?\` and `\\.\` prefixes.
fn wsl_network_path(path: &str) -> Option<Directory> {
    let (server, rest) = path.split_once(SEPARATORS)?;
    if !is_wsl_server(server) {
        return None;
    }
    wsl_directory(rest.split(SEPARATORS))
}

/// A directory from the distribution name followed by the names of its path.
fn wsl_directory<'a>(names: impl Iterator<Item = &'a str>) -> Option<Directory> {
    let mut names = names.filter(|name| !name.is_empty());
    let distro = names.next().filter(|name| is_distro(name))?;
    Some(Directory::Wsl {
        distro: distro.to_owned(),
        path: linux_path(names)?,
    })
}

/// The absolute Linux path made of `names`, empty ones skipped.
fn linux_path<'a>(names: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut path = String::new();
    for name in names.filter(|name| !name.is_empty()) {
        if !is_name(name) || name.contains(['"', '\\']) {
            return None;
        }
        path.push('/');
        path.push_str(name);
    }
    if path.is_empty() {
        path.push('/');
    }
    fits(&path).then_some(path)
}

fn network_text<'a>(distro: &str, names: impl Iterator<Item = &'a str>) -> String {
    let mut text = format!(r"\\{}\{distro}", WSL_SERVERS[0]);
    for name in names.filter(|name| !name.is_empty()) {
        text.push('\\');
        text.push_str(name);
    }
    text
}

fn fits(path: &str) -> bool {
    path.chars().count() <= MAX_PATH_CHARS
}

pub(crate) fn is_wsl_server(name: &str) -> bool {
    WSL_SERVERS
        .iter()
        .any(|server| name.eq_ignore_ascii_case(server))
}

/// A leading letter or digit also rules out `.`, `..` and anything a program
/// could take for an option.
pub(crate) fn is_distro(name: &str) -> bool {
    name.len() <= MAX_DISTRO_CHARS
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Whether one name between separators may be part of a path at all.
fn is_name(name: &str) -> bool {
    name != "." && name != ".." && !name.chars().any(disturbs)
}

/// Whether a name from Linux can be used as it is in a Windows path.
pub(crate) fn is_windows_name(name: &str) -> bool {
    !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !name.ends_with(['.', ' '])
        && !is_device(name)
}

/// Whether Windows takes the name for a device, with or without an extension.
pub(crate) fn is_device(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let is = |device: &str| stem.eq_ignore_ascii_case(device);
    if ["con", "prn", "aux", "nul", "conin$", "conout$"]
        .into_iter()
        .any(is)
    {
        return true;
    }
    let Some((port, number)) = stem.split_at_checked(3) else {
        return false;
    };
    let mut number = number.chars();
    (port.eq_ignore_ascii_case("com") || port.eq_ignore_ascii_case("lpt"))
        && matches!(number.next(), Some('0'..='9' | '¹' | '²' | '³'))
        && number.next().is_none()
}

/// Whether a character could break or reorder the line it is shown in: controls,
/// line and paragraph separators, and the invisible format characters, the
/// bidirectional ones among them. The settings reader has the same list.
fn disturbs(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{600}'..='\u{605}'
                | '\u{61c}'
                | '\u{6dd}'
                | '\u{70f}'
                | '\u{890}'..='\u{891}'
                | '\u{8e2}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{110bd}'
                | '\u{110cd}'
                | '\u{13430}'..='\u{1343f}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "Desk-PC";

    fn url(text: &str) -> Reported {
        parse(&DirectoryReport::Url(text.as_bytes().to_vec()), HOST)
    }

    fn path(text: &str) -> Reported {
        parse(&DirectoryReport::Path(text.as_bytes().to_vec()), HOST)
    }

    fn windows(path: &str) -> Directory {
        Directory::Windows(PathBuf::from(path))
    }

    fn wsl(distro: &str, path: &str) -> Directory {
        Directory::Wsl {
            distro: distro.to_owned(),
            path: path.to_owned(),
        }
    }

    fn assert_elsewhere(read: fn(&str) -> Reported, inputs: &[&str]) {
        for input in inputs {
            assert_eq!(read(input), Reported::Elsewhere, "{input:?}");
        }
    }

    /// Also checks that the one-string form reads back.
    fn assert_known(read: fn(&str) -> Reported, cases: &[(&str, Directory)]) {
        for (input, expected) in cases {
            assert_eq!(read(input), Reported::Known(expected.clone()), "{input:?}");
            let text = expected.as_text();
            assert_eq!(
                Directory::from_text(&text).as_ref(),
                Some(expected),
                "{input:?} as {text:?}"
            );
        }
    }

    #[test]
    fn urls_of_this_computer() {
        assert_known(
            url,
            &[
                ("file:///C:/x", windows(r"C:\x")),
                ("file://localhost/C:/x", windows(r"C:\x")),
                ("file://LocalHost/C:/x", windows(r"C:\x")),
                ("file://Desk-PC/C:/x", windows(r"C:\x")),
                ("file://DESK-pc/C:/x", windows(r"C:\x")),
                ("FILE:///c:/x/", windows(r"C:\x")),
                (r"file:///C:\x\y", windows(r"C:\x\y")),
                ("file:///C:/", windows(r"C:\")),
                ("file:///C:/a%20b", windows(r"C:\a b")),
                ("file:///C:/a%2Fb", windows(r"C:\a\b")),
                ("file:///C:/a%5Cb", windows(r"C:\a\b")),
                ("file:///C:/a%5cb", windows(r"C:\a\b")),
                // Decoded once only.
                ("file:///C:/a%2541", windows(r"C:\a%41")),
                ("file:///C:/a#b", windows(r"C:\a#b")),
                ("file:///C:/zażółć", windows(r"C:\zażółć")),
                (
                    "file:///C:/za%C5%BC%C3%B3%C5%82%C4%87",
                    windows(r"C:\zażółć"),
                ),
                ("file:///C:/😀/%F0%9F%98%80", windows("C:\\😀\\😀")),
            ],
        );
    }

    #[test]
    fn urls_of_wsl() {
        assert_known(
            url,
            &[
                (
                    "file://wsl.localhost/Ubuntu-22.04/home/m",
                    wsl("Ubuntu-22.04", "/home/m"),
                ),
                ("file://WSL.LOCALHOST/Ubuntu/", wsl("Ubuntu", "/")),
                ("file://wsl.localhost/Ubuntu", wsl("Ubuntu", "/")),
                ("file://wsl$/Ubuntu//a//b/", wsl("Ubuntu", "/a/b")),
                (
                    "file://wsl.localhost/Ubuntu/a%20b/zażółć/😀",
                    wsl("Ubuntu", "/a b/zażółć/😀"),
                ),
                (
                    "file://wsl.localhost/Ubuntu/a?b#c:d",
                    wsl("Ubuntu", "/a?b#c:d"),
                ),
                (
                    "file://wsl.localhost/Ubuntu/tmp%2Fx",
                    wsl("Ubuntu", "/tmp/x"),
                ),
                // A network path inside a URL of this computer.
                ("file:////wsl.localhost/Ubuntu/home", wsl("Ubuntu", "/home")),
                (
                    "file://Desk-PC///wsl.localhost/Ubuntu/home",
                    wsl("Ubuntu", "/home"),
                ),
                (r"file:///\\wsl$\Ubuntu\home", wsl("Ubuntu", "/home")),
                (
                    r"file://localhost/\\wsl.localhost\Ubuntu",
                    wsl("Ubuntu", "/"),
                ),
            ],
        );
    }

    #[test]
    fn urls_that_cannot_be_used() {
        assert_elsewhere(
            url,
            &[
                "",
                "file://",
                "file:///",
                "file://localhost",
                "C:/x",
                "file:/C:/x",
                "http://localhost/C:/x",
                "zażółć",
                // No distribution can be known.
                "file:///home/x",
                "file://localhost/home/x",
                "file://Desk-PC/home/x",
                "file://Desk-PC/mnt/c/x",
                "file://wsl.localhost/",
                // Other hosts.
                "file://evil.example/C:/x",
                "file://evil.example/home/x",
                "file://Desk-PC.evil.example/C:/x",
                "file://user@localhost/C:/x",
                "file://C:/x",
                // Broken escapes, and what is not UTF-8.
                "file:///C:/%zz",
                "file:///C:/%",
                "file:///C:/%4",
                "file:///C:/a%+1",
                "file:///C:/%ff",
                "file:///C:/%C5",
                // Controls, and characters Windows does not allow.
                "file:///C:/%00",
                "file:///C:/a%0Ab",
                "file:///C:/a%7F",
                "file:///C:/a%C2%85",
                "file:///C:/a?b",
                "file:///C:/a%22b",
                "file:///C:/a%3Ab",
                "file:///C:",
                "file:///C:x",
                "file:///C:/a/../b",
                "file:///C:/a/%2E%2E/b",
                "file://wsl.localhost/Ubuntu/a/./b",
                "file://wsl.localhost/Ubuntu/a/..",
                "file://wsl.localhost/Ubuntu/%00",
                "file://wsl.localhost/Ubuntu/a%5Cb",
                r"file://wsl.localhost/Ubuntu/a\b",
                "file://wsl.localhost/Ubuntu/a%22b",
                // Distribution names.
                "file://wsl.localhost/My%20Distro/home",
                "file://wsl.localhost/a$b/home",
                "file://wsl.localhost/../home",
                "file://wsl.localhost/-d/home",
                "file://wsl.localhost/Ubuntu%5C../home",
                "file://wsl.localhost/zażółć/home",
            ],
        );
        let report = DirectoryReport::Url(b"file:///C:/\xff".to_vec());
        assert_eq!(parse(&report, HOST), Reported::Elsewhere);
    }

    #[test]
    fn paths() {
        assert_known(
            path,
            &[
                (r"C:\x", windows(r"C:\x")),
                (r"c:\x", windows(r"C:\x")),
                (r#""C:\Program Files""#, windows(r"C:\Program Files")),
                ("C:/a/b/", windows(r"C:\a\b")),
                (r"C:\a\\b\\", windows(r"C:\a\b")),
                ("C:/", windows(r"C:\")),
                (r"C:\", windows(r"C:\")),
                // A path is not a URL: nothing is decoded.
                (r"C:\a%20b", windows(r"C:\a%20b")),
                (r"C:\zażółć\😀", windows(r"C:\zażółć\😀")),
                (r"\\wsl.localhost\Ubuntu\home\m", wsl("Ubuntu", "/home/m")),
                (r"\\WSL$\Ubuntu", wsl("Ubuntu", "/")),
                (r#""\\wsl.localhost\Ubuntu\a b\""#, wsl("Ubuntu", "/a b")),
                ("//wsl.localhost/Ubuntu/home", wsl("Ubuntu", "/home")),
            ],
        );
    }

    #[test]
    fn paths_that_cannot_be_used() {
        assert_elsewhere(
            path,
            &[
                "",
                r#""""#,
                r#"""#,
                r#""C:\x"#,
                r#"""C:\x"""#,
                "x",
                r"a\b",
                r"\a",
                "/home/x",
                "C:",
                "C:x",
                r"1:\x",
                r"CC:\x",
                r"C:\a\..\b",
                r"C:\a\.\b",
                r"C:\a:b",
                r"C:\a<b",
                r"C:\a>b",
                r"C:\a|b",
                r"C:\a?b",
                r"C:\a*b",
                "C:\\a\u{7f}",
                "C:\\a\u{202e}txt.exe",
                "C:\\a\u{200b}",
                r"\\server\share\x",
                "//server/share",
                r"\\?\C:\x",
                r"\\?\UNC\server\share",
                r"\\.\pipe\x",
                r"\\\wsl.localhost\Ubuntu",
                r"\\wsl.localhost",
                r"\\wsl.localhost\",
                r"\\wsl.localhost.evil.example\share",
                r"\\wsl.localhost@80\share",
                r"\\wsl.localhost\..\x",
                r"\\wsl.localhost\Ubuntu\..\x",
                r"\\wsl.localhost\My Distro\x",
                "\\\\wsl.localhost\\Ubuntu\\a\u{202e}",
            ],
        );
        let report = DirectoryReport::Path(b"C:\\\xff".to_vec());
        assert_eq!(parse(&report, HOST), Reported::Elsewhere);
    }

    #[test]
    fn names_that_windows_reads_as_something_else() {
        assert_elsewhere(
            path,
            &[
                r"C:\nul",
                r"C:\x\COM1",
                r"C:\x\com1.txt",
                r"C:\con\x",
                r"C:\a.",
                r"C:\a ",
                r"C:\a.\b",
                r"C:\work\conout$",
            ],
        );
        assert_elsewhere(
            url,
            &[
                "file:///C:/aux.txt",
                "file:///C:/x/lpt1",
                "file:///C:/a%20/b",
            ],
        );
        // A value made by hand is checked like one that was read.
        for made in [r"\\evil\share", r"C:\nul", r"C:\a\..\b", "work"] {
            assert_eq!(Directory::Windows(PathBuf::from(made)).to_windows(), None);
        }
        assert_eq!(
            windows(r"C:\work").to_windows(),
            Some(PathBuf::from(r"C:\work"))
        );
    }

    #[test]
    fn a_path_cannot_end_the_argument_of_wsl() {
        assert_elsewhere(
            url,
            &[
                r#"file://wsl.localhost/Ubuntu/tmp/a\" --exec /bin/echo INJECTED \""#,
                "file://wsl.localhost/Ubuntu/tmp/a%5C%22%20--exec%20/bin/echo%20INJECTED%20%5C%22",
                "file://wsl.localhost/Ubuntu/tmp/a%22%20--exec%20/bin/echo%20INJECTED%20%22",
                r#"file:////wsl.localhost/Ubuntu/tmp/a\" --exec /bin/echo INJECTED \""#,
            ],
        );
        assert_elsewhere(
            path,
            &[
                r#"\\wsl.localhost\Ubuntu\tmp\a\" --exec /bin/echo INJECTED \""#,
                r#"C:\tmp\a\" --exec /bin/echo INJECTED \""#,
            ],
        );
        // Not even a value built by hand yields such a path.
        for bad in [r#"/tmp/a" --exec x"#, r"/tmp/a\b", "/tmp/a\n"] {
            assert_eq!(wsl("Ubuntu", bad).to_linux("Ubuntu"), None, "{bad:?}");
        }
        assert_eq!(windows(r#"C:\a" --exec x"#).to_linux("Ubuntu"), None);
    }

    #[test]
    fn no_other_server_is_ever_named() {
        assert_elsewhere(
            path,
            &[
                r"\\evil\share",
                "//evil/share",
                r"\/evil\share",
                r#""\\evil\share""#,
                r"\\?\UNC\evil\share",
                r"\\.\UNC\evil\share",
            ],
        );
        assert_elsewhere(
            url,
            &[
                "file://evil/share",
                "file:////evil/share",
                "file://///evil/share",
                "file://localhost//evil/share",
                "file://Desk-PC/%2Fevil/share",
                "file:///%5C%5Cevil%5Cshare",
                r"file:///\\evil\share",
                "file:////%3F/UNC/evil/share",
            ],
        );
        assert_eq!(windows(r"\\evil\share").to_linux("Ubuntu"), None);
        for distro in [r"..\..\evil", r"x\y", "..", ""] {
            assert_eq!(wsl(distro, "/x").to_windows(), None, "{distro:?}");
        }
    }

    #[test]
    fn length_and_distribution_limits() {
        // In characters, not bytes.
        let longest = format!(r"C:\{}", "ą".repeat(MAX_PATH_CHARS - 3));
        assert_known(path, &[(&longest, windows(&longest))]);
        assert_elsewhere(path, &[&format!("{longest}a")]);

        let longest = format!("/{}", "ą".repeat(MAX_PATH_CHARS - 1));
        let report = format!("file://wsl.localhost/U{longest}");
        assert_known(url, &[(&report, wsl("U", &longest))]);
        assert_elsewhere(url, &[&format!("{report}a")]);

        let distro = "d".repeat(MAX_DISTRO_CHARS);
        let report = format!(r"\\wsl$\{distro}");
        assert_known(path, &[(&report, wsl(&distro, "/"))]);
        assert_elsewhere(path, &[&format!("{report}d")]);
    }

    #[test]
    fn windows_paths_of_wsl_directories() {
        let cases = [
            ("/", r"\\wsl.localhost\Ubuntu"),
            ("/home/m", r"\\wsl.localhost\Ubuntu\home\m"),
            ("/mnt", r"\\wsl.localhost\Ubuntu\mnt"),
            ("/mnt/c", r"C:\"),
            ("/mnt/c/", r"C:\"),
            ("/mnt/d/work/zażółć", r"D:\work\zażółć"),
            ("/mnt/cc/x", r"\\wsl.localhost\Ubuntu\mnt\cc\x"),
            ("/mnt/C/x", r"\\wsl.localhost\Ubuntu\mnt\C\x"),
            ("/mnt/1", r"\\wsl.localhost\Ubuntu\mnt\1"),
            (
                "/com/console/nul_",
                r"\\wsl.localhost\Ubuntu\com\console\nul_",
            ),
        ];
        for (linux, expected) in cases {
            assert_eq!(
                wsl("Ubuntu", linux).to_windows(),
                Some(PathBuf::from(expected)),
                "{linux:?}"
            );
        }
        for name in [
            "a:b", "a*b", "a?b", "a<b", "a>b", "a|b", "a.", "a ", "con", "CON", "nul", "com1",
            "LPT9", "com¹", "aux.txt", "prn .log", "conin$",
        ] {
            for parent in ["/home", "/mnt/c"] {
                let directory = wsl("Ubuntu", &format!("{parent}/{name}/x"));
                assert_eq!(directory.to_windows(), None, "{directory:?}");
            }
        }
        assert_eq!(wsl("Ubuntu", "home").to_windows(), None);
        assert_eq!(windows(r"C:\x").to_windows(), Some(PathBuf::from(r"C:\x")));
    }

    #[test]
    fn linux_paths() {
        let cases = [
            (windows(r"C:\x\y"), Some("/mnt/c/x/y")),
            (windows(r"D:\"), Some("/mnt/d")),
            (wsl("Ubuntu", "/home/m"), Some("/home/m")),
            (wsl("UBUNTU", "/"), Some("/")),
            (wsl("Debian", "/home/m"), None),
            (wsl("Debian", "/mnt/c"), None),
        ];
        for (directory, expected) in cases {
            assert_eq!(
                directory.to_linux("ubuntu").as_deref(),
                expected,
                "{directory:?}"
            );
        }
    }

    #[test]
    fn drive_paths_survive_the_way_to_wsl_and_back() {
        for text in [r"C:\", r"C:\x\y", r"E:\a b\zażółć\😀"] {
            let linux = windows(text).to_linux("Ubuntu").expect(text);
            let back = wsl("Ubuntu", &linux).to_windows();
            assert_eq!(back, Some(PathBuf::from(text)), "{linux:?}");
        }
        let network = wsl("Ubuntu", "/home/m")
            .to_windows()
            .expect("a network path");
        let read = Directory::from_text(network.to_str().expect("UTF-8"));
        assert_eq!(read, Some(wsl("Ubuntu", "/home/m")));
    }

    #[test]
    fn shown_text() {
        assert_eq!(windows(r"C:\x").display(), r"C:\x");
        assert_eq!(wsl("Ubuntu", "/home/m").display(), "Ubuntu:/home/m");
    }
}
