//! Turns an `.ico` file into a 32-bit `.res` file, which the MSVC linker takes
//! as it is: one icon resource for each frame and a group that names them.
//!
//! The build script uses it, and a test of the program includes it too.

/// The resource types of a frame and of the group of the frames.
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
/// The language of the resources: neutral.
const LANGUAGE: u16 = 0;
/// `MOVEABLE | DISCARDABLE`, and `PURE` for the group, as the resource compiler
/// writes them. The loader of today ignores them.
const ICON_FLAGS: u16 = 0x1010;
const GROUP_FLAGS: u16 = 0x1030;
/// The size of the header of a resource with numbers for its type and name.
const HEADER: u32 = 32;
/// The directory of an `.ico` file: its own header and one entry of it.
const ICO_HEADER: usize = 6;
const ICO_ENTRY: usize = 16;

/// One picture of an `.ico` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    /// The first twelve bytes of its entry: width, height, colours, a reserved
    /// byte, planes, bits for a pixel and the length of the picture. The group
    /// has the same.
    pub entry: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub data: &'a [u8],
}

/// The frames of an `.ico` file, in its order.
pub fn frames(ico: &[u8]) -> Result<Vec<Frame<'_>>, String> {
    let short = || "the icon file is cut short".to_owned();
    let word = |at: usize| -> Result<u16, String> {
        let bytes = ico.get(at..at + 2).ok_or_else(short)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    };
    if (word(0)?, word(2)?) != (0, 1) {
        return Err("not an icon file".to_owned());
    }
    let count = usize::from(word(4)?);
    if count == 0 {
        return Err("the icon file holds no picture".to_owned());
    }
    (0..count)
        .map(|index| {
            let at = ICO_HEADER + index * ICO_ENTRY;
            let entry = ico.get(at..at + ICO_ENTRY).ok_or_else(short)?;
            let number = |at: usize| {
                let bytes = [entry[at], entry[at + 1], entry[at + 2], entry[at + 3]];
                usize::try_from(u32::from_le_bytes(bytes)).map_err(|_| short())
            };
            let (length, offset) = (number(8)?, number(12)?);
            if length == 0 {
                return Err("the icon file holds an empty picture".to_owned());
            }
            if offset < ICO_HEADER + count * ICO_ENTRY {
                return Err("the icon file holds a picture inside its list".to_owned());
            }
            let end = offset.checked_add(length).ok_or_else(short)?;
            // A side of 256 is written as zero.
            let side = |byte: u8| if byte == 0 { 256 } else { u32::from(byte) };
            Ok(Frame {
                entry: &entry[..12],
                width: side(entry[0]),
                height: side(entry[1]),
                data: ico.get(offset..end).ok_or_else(short)?,
            })
        })
        .collect()
}

/// The `.res` file that holds the icon of `ico` as the group `group`. The
/// frames are the icon resources 1, 2 and so on.
pub fn res_file(ico: &[u8], group: u16) -> Result<Vec<u8>, String> {
    let frames = frames(ico)?;
    let count = u16::try_from(frames.len()).map_err(|_| "too many pictures".to_owned())?;
    let mut res = Vec::new();
    // A 32-bit file begins with an empty resource.
    push_resource(&mut res, 0, 0, 0, 0, &[])?;
    let mut directory = Vec::new();
    for word in [0u16, 1, count] {
        directory.extend_from_slice(&word.to_le_bytes());
    }
    for (id, frame) in (1..=count).zip(&frames) {
        push_resource(&mut res, RT_ICON, id, ICON_FLAGS, LANGUAGE, frame.data)?;
        directory.extend_from_slice(frame.entry);
        directory.extend_from_slice(&id.to_le_bytes());
    }
    push_resource(
        &mut res,
        RT_GROUP_ICON,
        group,
        GROUP_FLAGS,
        LANGUAGE,
        &directory,
    )?;
    Ok(res)
}

/// Appends one resource: its header, its data and the padding to four bytes.
fn push_resource(
    res: &mut Vec<u8>,
    kind: u16,
    name: u16,
    flags: u16,
    language: u16,
    data: &[u8],
) -> Result<(), String> {
    let length = u32::try_from(data.len()).map_err(|_| "a resource is too long".to_owned())?;
    res.extend_from_slice(&length.to_le_bytes());
    res.extend_from_slice(&HEADER.to_le_bytes());
    // `0xFFFF` says that a number follows and not a name.
    for word in [0xFFFF, kind, 0xFFFF, name] {
        res.extend_from_slice(&word.to_le_bytes());
    }
    // The version of the data, the flags, the language, the version and the
    // characteristics.
    res.extend_from_slice(&0u32.to_le_bytes());
    res.extend_from_slice(&flags.to_le_bytes());
    res.extend_from_slice(&language.to_le_bytes());
    res.extend_from_slice(&[0; 8]);
    res.extend_from_slice(data);
    res.resize(res.len().next_multiple_of(4), 0);
    Ok(())
}
