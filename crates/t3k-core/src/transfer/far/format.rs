//! The text of everything that is typed into the far shell. No other file knows
//! it.
//!
//! The start is a line with a short script, which turns echo off and reads the
//! receiver as a second line. That first line is the only one without
//! [`GUARD`]. Every line typed after it begins with it, so that a line which
//! reaches a local shell after the session has died is a comment or an unknown
//! command there.

use super::Nonce;
use super::names::FarName;

// The two scripts have been run and measured in real shells (bash, dash, zsh,
// busybox ash) over ssh. Do not edit them without doing that again; a test pins
// their digests.

/// The script of the start line. It is quoted with `'` there, so it holds none,
/// and no line end. It writes the markers of the replies in pieces, so that the
/// echo of the line is no reply.
pub(super) const START: &str = r##"n=$1;case $TMUX$STY:$TERM in :tmux*|:screen*|?*:*)F=1;r(){ R=1;printf "\r@@T%s:%s:%s:@@\033[K" 3K $n "$1";};;*)F=;r(){ R=1;printf "\033]5379;T3K;%s:%s\007" $n "$1";};;esac;q(){ r fail:0:$1;exit 3;};o=$(stty -g)||{ r fail:0:no-stty;echo;exit 3;};t=;trap "trap \"\" 1 2 15;rm -f \"\$t\";[ \"\$R\" ]||r fail:0:frame;stty $o;echo" 0;trap "r cancelled;exit 130" 2 15;trap "exit 129" 1;stty -echo||exit;[ "$(echo QQ==|base64 -d)" = A ]||q no-base64;r boot;R=;IFS= read -r s;case $s in "#"?*);;*)q frame;;esac;s=$(printf %s "${s#?}"|base64 -d 2>/dev/null)&&[ "$s" ]||q frame;eval "$s""##;
/// The receiver. Its base64 is typed after [`GUARD`] as a line of its own; at
/// 3072 characters of script the far terminal cuts that line.
pub(super) const RECEIVER: &str = r##"for c in mktemp head tr;do command -v $c >/dev/null||q no-$c;done;for H in sha256sum "shasum -a 256" "openssl dgst -r -sha256";do command -v ${H%% *} >/dev/null&&break;H=;done;[ "$H" ]||q no-sha256;t=$(mktemp ./.t3k-XXXXXX 2>/dev/null)||q not-writable;rm -f "$t";d=$(printf %s "$(pwd)"|base64|tr -d "\n");[ "$F" ]&&{ c=$(stty size);[ $((${#d}+26)) -lt ${c#* } ]||d=;};r dir:$d;[ "$F" ]&&echo;r ready;nm(){ f=$(echo "$1"|base64 -d 2>/dev/null);case $f in ""|*/*|.|..)return 1;;esac;};while IFS= read -r l;do set -- $l;[ "$1" = "#$n" ]||q frame;i=$3;case $2 in x)stty $o;r bye;exit;;q)nm "$4"||{ r fail:$i:name;continue;};e=new;[ -e "./$f" ]||[ -h "./$f" ]&&e=other;[ -f "./$f" ]&&e=exists;r $e:$i;;f|F)nm "$6"||{ r fail:$i:name;continue;};if [ $2 = f ];then [ -e "./$f" ]||[ -h "./$f" ];else [ -e "./$f" ]&&[ ! -f "./$f" ];fi&&{ r fail:$i:exists;continue;};t=$(mktemp ./.t3k-XXXXXX 2>/dev/null)||{ r fail:$i:write;continue;};r go:$i;{ L=$4;k=0;while [ $L -gt 0 ];do c=216;[ $L -lt $c ]&&c=$L;head -n $c;L=$((L-c));k=$((k+1));r ack:$i:$k >&2;done;}|tr -d "#"|{ base64 -d >"$t" 2>/dev/null;s=$?;cat >/dev/null;exit $s;}&&{ h=$($H <"$t");if [ "${h%% *}" != "$5" ];then r fail:$i:mismatch;else chmod =rw "$t";if [ $2 = F ];then mv -f "$t" "./$f";else ln "$t" "./$f" 2>/dev/null||{ [ ! -e "./$f" ]&&mv "$t" "./$f";};fi&&r ok:$i||r fail:$i:rename;fi;}||r fail:$i:decode;rm -f "$t";t=;;*)q frame;;esac;done"##;

/// The word in the markers of the replies.
pub(super) const MARKER: &str = "T3K";
/// The name the receiver is given in the far shell.
pub(super) const PROGRAM: &str = "t3k";

/// Moves to the end of the line.
pub(super) const CTRL_E: u8 = 0x05;
/// Clears the line before the cursor.
pub(super) const CTRL_U: u8 = 0x15;
/// Interrupts the receiver.
pub(super) const CTRL_C: u8 = 0x03;

const GUARD: u8 = b'#';
const ENTER: u8 = b'\r';
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// What starts the receiver.
pub(super) struct Start {
    /// The line that is echoed, with its Enter. It begins with a space, which
    /// keeps it out of the history of many shells.
    pub line: Vec<u8>,
    /// The line with the receiver, with its Enter.
    pub receiver: Vec<u8>,
}

pub(super) fn start(nonce: Nonce) -> Start {
    let mut receiver = vec![GUARD];
    base64(RECEIVER.as_bytes(), &mut receiver);
    receiver.push(ENTER);
    Start {
        line: format!(" sh -c '{START}' {PROGRAM} {nonce}\r").into_bytes(),
        receiver,
    }
}

/// Asks whether the name of file `index`, from 1, is taken.
pub(super) fn ask(nonce: Nonce, index: usize, name: &FarName) -> Vec<u8> {
    let mut line = format!("#{nonce} q {index} ").into_bytes();
    base64(name.as_str().as_bytes(), &mut line);
    line.push(ENTER);
    line
}

/// Announces the data of file `index`. With `replace` a regular file of the
/// name is replaced; else the name must be free.
pub(super) fn store(
    nonce: Nonce,
    replace: bool,
    index: usize,
    lines: u64,
    digest: &[u8; 32],
    name: &FarName,
) -> Vec<u8> {
    let verb = if replace { 'F' } else { 'f' };
    let mut line = format!("#{nonce} {verb} {index} {lines} ").into_bytes();
    for byte in digest {
        line.extend_from_slice(format!("{byte:02x}").as_bytes());
    }
    line.push(b' ');
    base64(name.as_str().as_bytes(), &mut line);
    line.push(ENTER);
    line
}

/// The data lines of `bytes`, `line_bytes` of them on each. `line_bytes` is a
/// multiple of 3, so that only the last line of a file is padded.
pub(super) fn data(bytes: &[u8], line_bytes: usize) -> Vec<u8> {
    let lines = bytes.len().div_ceil(line_bytes);
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4 + lines * 2);
    for chunk in bytes.chunks(line_bytes) {
        out.push(GUARD);
        base64(chunk, &mut out);
        out.push(ENTER);
    }
    out
}

/// `lines` data lines without data, in place of those of a file that cannot be
/// read any more: what arrives is then too short to have the announced digest,
/// the receiver removes it and goes on.
pub(super) fn filler(lines: u64) -> Vec<u8> {
    (0..lines).flat_map(|_| [GUARD, ENTER]).collect()
}

/// Ends the receiver.
pub(super) fn end(nonce: Nonce) -> Vec<u8> {
    format!("#{nonce} x\r").into_bytes()
}

pub(super) fn base64(bytes: &[u8], out: &mut Vec<u8>) {
    for group in bytes.chunks(3) {
        let mut word = [0; 4];
        word[1..=group.len()].copy_from_slice(group);
        let word = u32::from_be_bytes(word);
        for place in 0..4 {
            if place <= group.len() {
                let six = (word >> (18 - 6 * place)) & 63;
                out.push(ALPHABET[six as usize]);
            } else {
                out.push(b'=');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Sha256;
    use super::*;

    const NONCE: Nonce = Nonce([0x01, 0x23, 0x45, 0x67, 0x89, 0xab]);
    /// What would be read as a reply if the echo of a typed line held it.
    fn markers() -> [String; 2] {
        [format!("@@{MARKER}:"), format!("\x1b]5379;{MARKER};")]
    }

    fn encoded(bytes: &[u8]) -> String {
        let mut out = Vec::new();
        base64(bytes, &mut out);
        String::from_utf8(out).unwrap()
    }

    fn name(text: &str) -> FarName {
        FarName::new(text.as_ref()).unwrap()
    }

    #[test]
    fn base64_of_known_vectors() {
        for (bytes, text) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
            (&[0xff, 0xfe, 0xfd], "//79"),
            (&[0; 2], "AAA="),
        ] {
            assert_eq!(encoded(bytes), text);
        }
        for (len, characters) in [(56, 76), (57, 76), (58, 80)] {
            assert_eq!(encoded(&vec![0; len]).len(), characters);
        }
        assert_eq!(encoded(&[0; 56]).find('='), Some(75));
        assert_eq!(encoded(&[0; 57]).find('='), None);
    }

    #[test]
    fn data_lines_around_the_boundaries() {
        for (len, lines) in [
            (0, 0),
            (1, 1),
            (56, 1),
            (57, 1),
            (58, 2),
            (114, 2),
            (115, 3),
            (57 * 216, 216),
        ] {
            let typed = data(&vec![7; len], 57);
            assert_eq!(typed.iter().filter(|&&b| b == ENTER).count(), lines);
            let typed = String::from_utf8(typed).unwrap();
            for line in typed.split_terminator('\r') {
                assert!(line.starts_with('#') && line.len() <= 77, "{line}");
            }
        }
        assert_eq!(data(b"foobar", 3), b"#Zm9v\r#YmFy\r");
        assert_eq!(filler(3), b"#\r#\r#\r");
        assert!(filler(0).is_empty());
    }

    #[test]
    fn frames() {
        assert_eq!(ask(NONCE, 2, &name("foo")), b"#0123456789ab q 2 Zm9v\r");
        let mut digest = [0; 32];
        digest[0] = 0xab;
        digest[31] = 1;
        let zeros = "0".repeat(60);
        assert_eq!(
            store(NONCE, false, 1, 3, &digest, &name("foo")),
            format!("#0123456789ab f 1 3 ab{zeros}01 Zm9v\r").into_bytes()
        );
        assert!(store(NONCE, true, 1, 3, &digest, &name("foo")).starts_with(b"#0123456789ab F 1 "));
        assert_eq!(end(NONCE), b"#0123456789ab x\r");
    }

    #[test]
    fn the_longest_frame_fits_a_line() {
        let long = name(&"a".repeat(255));
        let line = store(NONCE, false, 100, u64::MAX, &[0xff; 32], &long);
        assert!(line.len() < 4000, "{}", line.len());
    }

    fn hex_digest(text: &str) -> String {
        let mut sha = Sha256::new();
        sha.update(text.as_bytes());
        sha.finish().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The texts are checked against real shells and must not be edited without
    /// that: a change here has to come with new measurements.
    #[test]
    fn the_scripts_are_the_measured_ones() {
        assert_eq!(START.len(), 577);
        assert_eq!(RECEIVER.len(), 1398);
        assert_eq!(
            hex_digest(START),
            "de2ee8a3a21397080b51c937922e2ad699d987e144369b0e39d8f4feef1be9b1"
        );
        assert_eq!(
            hex_digest(RECEIVER),
            "24efffb5d3a0b1fe41ff4911f90d289c2f73a47f6261321b9e2d0fc632d3eb68"
        );
    }

    #[test]
    fn what_the_start_may_hold() {
        let typed = start(NONCE);
        let line = String::from_utf8(typed.line).unwrap();
        assert_eq!(line, format!(" sh -c '{START}' {PROGRAM} 0123456789ab\r"));
        assert!(line.len() < 1000, "{}", line.len());
        assert!(!START.contains('\''));
        for script in [START, RECEIVER] {
            // No line end, and nothing a terminal would take for a key.
            assert!(script.bytes().all(|b| (0x20..=0x7e).contains(&b)));
        }
        assert!(RECEIVER.len() <= 3000, "{}", RECEIVER.len());
        assert!(typed.receiver.len() < 4000, "{}", typed.receiver.len());
    }

    /// What the far shell echoes, or a person sees of what is typed, is never
    /// read as a reply, in either framing.
    #[test]
    fn no_marker_is_typed_in_one_piece() {
        let typed = start(NONCE);
        let receiver = String::from_utf8(typed.receiver).unwrap();
        let line = String::from_utf8(typed.line).unwrap();
        for text in [line.as_str(), receiver.as_str(), START, RECEIVER] {
            for marker in markers() {
                assert!(!text.contains(&marker), "{marker:?}");
            }
        }
        // The pieces that the far shell puts together.
        assert!(START.contains("@@T%s:") && START.contains("\\033]5379;"));
    }

    /// One guarded line.
    #[test]
    fn the_receiver_line() {
        let mut expected = b"#".to_vec();
        base64(RECEIVER.as_bytes(), &mut expected);
        expected.push(b'\r');
        assert_eq!(start(NONCE).receiver, expected);
    }
}
