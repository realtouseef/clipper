//! The bits of EXIF the image tools touch: the orientation tag (read, and reset to 1 once the
//! pixels have been turned upright, so no viewer turns them a second time). Everything else in
//! the block is copied as-is, and only when the user turned metadata stripping off.
//!
//! EXIF is a TIFF structure: an 8-byte header ("II*\0" little-endian or "MM\0*" big-endian),
//! the offset of IFD0, then 12-byte entries. Orientation is tag 0x0112, a SHORT in IFD0.

const ORIENTATION: u16 = 0x0112;

/// Strips an "Exif\0\0" prefix (JPEG APP1 style) if present.
fn body(exif: &[u8]) -> (&[u8], usize) {
    if exif.starts_with(b"Exif\0\0") { (&exif[6..], 6) } else { (exif, 0) }
}

/// Where IFD0's orientation value sits in `exif` (byte offset of the 2-byte value), and
/// whether the block is little-endian.
fn orientation_slot(exif: &[u8]) -> Option<(usize, bool)> {
    let (t, base) = body(exif);
    if t.len() < 8 {
        return None;
    }
    let le = match &t[0..4] {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |i: usize| -> Option<u16> {
        let b = t.get(i..i + 2)?;
        Some(if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
    };
    let u32_at = |i: usize| -> Option<u32> {
        let b = t.get(i..i + 4)?;
        Some(if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) })
    };
    let ifd = u32_at(4)? as usize;
    let n = u16_at(ifd)? as usize;
    for k in 0..n.min(512) {
        let e = ifd + 2 + k * 12;
        if u16_at(e)? == ORIENTATION {
            // Type SHORT (3), count 1: the value sits in the first two bytes of the value field.
            return (u16_at(e + 2)? == 3).then_some((base + e + 8, le));
        }
    }
    None
}

/// The orientation tag (1..=8), if the block has one.
#[cfg_attr(not(test), allow(dead_code))]
pub fn orientation(exif: &[u8]) -> Option<u16> {
    let (i, le) = orientation_slot(exif)?;
    let b = [exif[i], exif[i + 1]];
    let v = if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) };
    (1..=8).contains(&v).then_some(v)
}

/// A copy with the orientation set to 1 (upright). Blocks without the tag come back unchanged.
pub fn reset_orientation(exif: &[u8]) -> Vec<u8> {
    let mut out = exif.to_vec();
    if let Some((i, le)) = orientation_slot(exif) {
        let one = if le { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() };
        out[i..i + 2].copy_from_slice(&one);
    }
    out
}

/// A copy that is safe to write next to edited pixels: orientation 1, and the embedded
/// thumbnail (IFD1) and maker notes zeroed and unlinked, since they can hold a preview of the
/// original picture, redacted parts included.
pub fn scrub(exif: &[u8]) -> Vec<u8> {
    let mut out = reset_orientation(exif);
    let (t, base) = body(exif);
    if t.len() < 8 {
        return out;
    }
    let le = &t[0..2] == b"II";
    let u16_at = |b: &[u8], i: usize| -> Option<u16> {
        let s = b.get(base + i..base + i + 2)?;
        Some(if le { u16::from_le_bytes([s[0], s[1]]) } else { u16::from_be_bytes([s[0], s[1]]) })
    };
    let u32_at = |b: &[u8], i: usize| -> Option<u32> {
        let s = b.get(base + i..base + i + 4)?;
        Some(if le { u32::from_le_bytes([s[0], s[1], s[2], s[3]]) } else { u32::from_be_bytes([s[0], s[1], s[2], s[3]]) })
    };
    let zero = |out: &mut Vec<u8>, from: usize, len: usize| {
        let (a, b) = ((base + from).min(out.len()), (base + from + len).min(out.len()));
        out[a..b].fill(0);
    };
    let Some(ifd0) = u32_at(&out, 4).map(|v| v as usize) else { return out };
    let Some(n0) = u16_at(&out, ifd0).map(|v| v as usize) else { return out };
    let next_at = ifd0 + 2 + n0 * 12;
    // IFD1: zero the thumbnail bytes, then the link to it.
    if let Some(ifd1) = u32_at(&out, next_at).map(|v| v as usize).filter(|v| *v != 0) {
        let n1 = u16_at(&out, ifd1).unwrap_or(0) as usize;
        let (mut off, mut len) = (None, None);
        for k in 0..n1.min(512) {
            let e = ifd1 + 2 + k * 12;
            match u16_at(&out, e) {
                Some(0x0201) => off = u32_at(&out, e + 8),
                Some(0x0202) => len = u32_at(&out, e + 8),
                _ => {}
            }
        }
        if let (Some(o), Some(l)) = (off, len) {
            zero(&mut out, o as usize, l as usize);
        }
        zero(&mut out, ifd1, 2 + n1 * 12 + 4);
        zero(&mut out, next_at, 4);
    }
    // The Exif sub-IFD's MakerNote (0x927C): vendor data, often with a preview JPEG.
    for k in 0..n0.min(512) {
        let e = ifd0 + 2 + k * 12;
        if u16_at(&out, e) == Some(0x8769)
            && let Some(sub) = u32_at(&out, e + 8).map(|v| v as usize)
        {
            let ns = u16_at(&out, sub).unwrap_or(0) as usize;
            for j in 0..ns.min(512) {
                let se = sub + 2 + j * 12;
                if u16_at(&out, se) == Some(0x927C) {
                    let len = u32_at(&out, se + 4).unwrap_or(0) as usize;
                    if len > 4
                        && let Some(o) = u32_at(&out, se + 8)
                    {
                        zero(&mut out, o as usize, len);
                    }
                }
            }
        }
    }
    out
}

/// A minimal EXIF block holding only an orientation tag (tests and fixtures).
#[cfg(test)]
pub fn with_orientation(v: u16, little_endian: bool) -> Vec<u8> {
    let w16 = |x: u16| if little_endian { x.to_le_bytes() } else { x.to_be_bytes() };
    let w32 = |x: u32| if little_endian { x.to_le_bytes() } else { x.to_be_bytes() };
    let mut t = Vec::new();
    t.extend_from_slice(if little_endian { b"II*\0" } else { b"MM\0*" });
    t.extend_from_slice(&w32(8));
    t.extend_from_slice(&w16(1));
    t.extend_from_slice(&w16(ORIENTATION));
    t.extend_from_slice(&w16(3));
    t.extend_from_slice(&w32(1));
    t.extend_from_slice(&w16(v));
    t.extend_from_slice(&[0, 0]);
    t.extend_from_slice(&w32(0));
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_resets_orientation_both_byte_orders() {
        for le in [true, false] {
            let e = with_orientation(6, le);
            assert_eq!(orientation(&e), Some(6));
            let r = reset_orientation(&e);
            assert_eq!(orientation(&r), Some(1));
            assert_eq!(r.len(), e.len());
            // With the JPEG-style prefix too.
            let mut p = b"Exif\0\0".to_vec();
            p.extend_from_slice(&e);
            assert_eq!(orientation(&p), Some(6));
            assert_eq!(orientation(&reset_orientation(&p)), Some(1));
        }
    }

    #[test]
    fn scrub_drops_the_thumbnail() {
        // IFD0 (orientation) → IFD1 with a 16-byte "thumbnail" right after it.
        let mut e = with_orientation(6, true);
        let next_at = 8 + 2 + 12;
        let ifd1 = e.len() as u32;
        e[next_at..next_at + 4].copy_from_slice(&ifd1.to_le_bytes());
        let thumb_at = ifd1 + 2 + 2 * 12 + 4;
        e.extend_from_slice(&2u16.to_le_bytes());
        for (tag, v) in [(0x0201u16, thumb_at), (0x0202, 16)] {
            e.extend_from_slice(&tag.to_le_bytes());
            e.extend_from_slice(&4u16.to_le_bytes());
            e.extend_from_slice(&1u32.to_le_bytes());
            e.extend_from_slice(&v.to_le_bytes());
        }
        e.extend_from_slice(&0u32.to_le_bytes());
        e.extend_from_slice(&[0xAB; 16]);
        let s = scrub(&e);
        assert_eq!(orientation(&s), Some(1));
        assert!(!s.contains(&0xAB), "thumbnail bytes survived");
        assert_eq!(&s[next_at..next_at + 4], &[0, 0, 0, 0]);
    }

    #[test]
    fn garbage_is_left_alone() {
        for junk in [&b""[..], b"hello world", b"II*\0\xff\xff\xff\xff"] {
            assert_eq!(orientation(junk), None);
            assert_eq!(reset_orientation(junk), junk);
        }
    }
}
