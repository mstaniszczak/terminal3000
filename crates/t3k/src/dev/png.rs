//! A minimal PNG writer for the captures: 8-bit RGB, stored (uncompressed)
//! deflate blocks.

/// Largest payload of one stored deflate block.
const BLOCK: usize = 0xFFFF;

/// Encodes `width` x `height` BGRA pixels without row padding. Returns `None`
/// when the sizes do not match the data.
pub fn encode_bgra(width: u32, height: u32, bgra: &[u8]) -> Option<Vec<u8>> {
    let row = (width as usize).checked_mul(4)?;
    if width == 0 || height == 0 || row.checked_mul(height as usize)? != bgra.len() {
        return None;
    }

    // Each scanline starts with its filter type (0 = none).
    let mut raw = Vec::with_capacity((width as usize * 3 + 1) * height as usize);
    for line in bgra.chunks_exact(row) {
        raw.push(0);
        for pixel in line.as_chunks::<4>().0 {
            raw.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
    }

    let mut zlib = vec![0x78, 0x01];
    let count = raw.len().div_ceil(BLOCK);
    for (index, block) in raw.chunks(BLOCK).enumerate() {
        let length = block.len() as u16;
        zlib.push(u8::from(index + 1 == count));
        zlib.extend_from_slice(&length.to_le_bytes());
        zlib.extend_from_slice(&(!length).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    // Bit depth 8, colour type RGB, default compression, filter, no interlace.
    header.extend_from_slice(&[8, 2, 0, 0, 0]);

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut png, b"IHDR", &header)?;
    chunk(&mut png, b"IDAT", &zlib)?;
    chunk(&mut png, b"IEND", &[])?;
    Some(png)
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) -> Option<()> {
    png.extend_from_slice(&u32::try_from(data.len()).ok()?.to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
    Some(())
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (index, entry) in table.iter_mut().enumerate() {
        let mut value = index as u32;
        for _ in 0..8 {
            value = (value >> 1) ^ (0xEDB8_8320 & (value & 1).wrapping_neg());
        }
        *entry = value;
    }
    !data.iter().fold(!0u32, |crc, &byte| {
        (crc >> 8) ^ table[usize::from((crc as u8) ^ byte)]
    })
}

fn adler32(data: &[u8]) -> u32 {
    const MODULUS: u32 = 65_521;
    let (mut low, mut high) = (1u32, 0u32);
    // 5552 bytes is the most that cannot overflow before the reduction.
    for block in data.chunks(5552) {
        for &byte in block {
            low += u32::from(byte);
            high += low;
        }
        low %= MODULUS;
        high %= MODULUS;
    }
    (high << 16) | low
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_match_published_values() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn writes_the_chunks_and_swaps_to_rgb() {
        let png = encode_bgra(1, 1, &[10, 20, 30, 255]).expect("valid");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        // zlib header, one final stored block of 4 bytes, filter 0, R, G, B.
        let data = &png[41..];
        assert_eq!(
            &data[..11],
            &[0x78, 0x01, 1, 4, 0, 0xFB, 0xFF, 0, 30, 20, 10]
        );
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }

    #[test]
    fn splits_large_images_and_rejects_wrong_sizes() {
        let pixels = vec![0; 200 * 200 * 4];
        let png = encode_bgra(200, 200, &pixels).expect("valid");
        // 120200 raw bytes need two blocks of 5 header bytes each.
        assert_eq!(png.len(), 8 + 25 + 12 + 2 + 120_200 + 10 + 4 + 12);
        assert!(encode_bgra(2, 1, &[0; 4]).is_none());
        assert!(encode_bgra(0, 0, &[]).is_none());
    }
}
