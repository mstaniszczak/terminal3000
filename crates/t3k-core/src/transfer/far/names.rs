//! The names under which files arrive at the far end.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::json::disturbs;
use crate::quote::Shown;

/// Longest name, in bytes of UTF-8.
const NAME_CAP: usize = 255;

/// The bare name of a file that the far end can be given.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FarName(String);

/// Why a file cannot arrive under its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameRefusal {
    /// Nothing, `.` or `..`, or a path that ends in none of these names.
    NoName(PathBuf),
    NotUnicode(PathBuf),
    /// Longer than 255 bytes in UTF-8.
    TooLong(PathBuf),
    /// A `/`, which would name a folder there.
    Separator(PathBuf),
    /// A control character, or one that does not show as it is.
    Hidden(PathBuf, char),
}

impl FarName {
    /// Takes a bare name, not a path.
    pub fn new(name: &OsStr) -> Result<Self, NameRefusal> {
        let path = || PathBuf::from(name);
        if name.is_empty() || name == "." || name == ".." {
            return Err(NameRefusal::NoName(path()));
        }
        let Some(text) = name.to_str() else {
            return Err(NameRefusal::NotUnicode(path()));
        };
        if text.len() > NAME_CAP {
            return Err(NameRefusal::TooLong(path()));
        }
        if text.contains('/') {
            return Err(NameRefusal::Separator(path()));
        }
        // NUL and the other controls are among these.
        if let Some(c) = text.chars().find(|&c| disturbs(c)) {
            return Err(NameRefusal::Hidden(path(), c));
        }
        Ok(Self(text.to_owned()))
    }

    /// The name of the file at `path`.
    pub fn of(path: &Path) -> Result<Self, NameRefusal> {
        match path.file_name() {
            Some(name) => Self::new(name),
            None => Err(NameRefusal::NoName(path.to_owned())),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NameRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoName(path) => write!(f, "{} has no file name", Shown(path)),
            Self::NotUnicode(path) => write!(f, "{} is not valid Unicode", Shown(path)),
            Self::TooLong(path) => write!(
                f,
                "the name {} is longer than {NAME_CAP} bytes",
                Shown(path)
            ),
            Self::Separator(path) => write!(f, "the name {} holds a /", Shown(path)),
            Self::Hidden(path, c) => write!(
                f,
                "the name {} holds U+{:04X}, a character that does not show as it is",
                Shown(path),
                u32::from(*c)
            ),
        }
    }
}

/// The places of the first two names of the list that are equal but for the
/// case of letters: in a folder that does not tell the cases apart, the one
/// file would replace the other.
pub fn repeated<'a>(names: impl IntoIterator<Item = &'a FarName>) -> Option<(usize, usize)> {
    let mut seen = HashMap::new();
    names.into_iter().enumerate().find_map(|(place, name)| {
        // By way of the capitals, which also joins the two small sigmas, and
        // `ß` with `ss` and the dotless `i` with `i`. Which names a far folder
        // takes for one is not known, so this errs on the side of refusing.
        let folded: String = name
            .0
            .chars()
            .flat_map(char::to_uppercase)
            .flat_map(char::to_lowercase)
            .collect();
        seen.insert(folded, place).map(|earlier| (earlier, place))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(name: &str) -> Result<FarName, NameRefusal> {
        FarName::new(name.as_ref())
    }

    #[test]
    fn ordinary_names() {
        for name in [
            "a",
            "report 2.txt",
            "zażółć gęślą jaźń.PDF",
            "ZAŻÓŁĆ",
            "😀🎉.png",
            "-rf",
            "...",
            ".bashrc",
            "a'b\"c$(d)`e`;f&g|h*?",
            &"a".repeat(255),
            &"ą".repeat(127),
        ] {
            assert_eq!(new(name).unwrap().as_str(), name);
        }
    }

    #[test]
    fn refused_names() {
        for name in ["", ".", ".."] {
            assert!(matches!(new(name), Err(NameRefusal::NoName(_))), "{name:?}");
        }
        assert!(matches!(new("a/b"), Err(NameRefusal::Separator(_))));
        assert!(matches!(
            new(&"a".repeat(256)),
            Err(NameRefusal::TooLong(_))
        ));
        assert!(matches!(
            new(&"ą".repeat(128)),
            Err(NameRefusal::TooLong(_))
        ));
        for c in [
            '\0', '\n', '\r', '\t', '\x1b', '\u{7f}', '\u{202e}', '\u{200b}',
        ] {
            let refused = new(&format!("a{c}b")).unwrap_err();
            assert!(matches!(refused, NameRefusal::Hidden(_, found) if found == c));
            assert!(!refused.to_string().contains(disturbs));
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_name_that_is_not_unicode() {
        use std::os::windows::ffi::OsStringExt;

        let name = std::ffi::OsString::from_wide(&[0x61, 0xd800]);
        assert!(matches!(
            FarName::new(&name),
            Err(NameRefusal::NotUnicode(_))
        ));
    }

    #[test]
    fn the_name_of_a_path() {
        let path = Path::new("folder").join("a.txt");
        assert_eq!(FarName::of(&path).unwrap().as_str(), "a.txt");
        for path in ["", "..", "/"] {
            assert!(FarName::of(Path::new(path)).is_err(), "{path:?}");
        }
    }

    #[test]
    fn equal_names() {
        let names = |list: &[&str]| -> Vec<FarName> {
            list.iter().map(|name| new(name).unwrap()).collect()
        };
        assert_eq!(repeated(&names(&[])), None);
        assert_eq!(repeated(&names(&["a", "ą", "b", "a.txt"])), None);
        assert_eq!(repeated(&names(&["a", "b", "a", "b"])), Some((0, 2)));
        for pair in [["A.txt", "a.TXT"], ["Zażółć", "ZAŻÓŁĆ"], ["Σς", "σσ"]] {
            assert_eq!(repeated(&names(&pair)), Some((0, 1)), "{pair:?}");
        }
    }
}
