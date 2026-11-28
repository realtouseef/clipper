//! Color profiles: everything the tools write is sRGB. A picture tagged with another RGB
//! profile (Display P3 screenshots, Adobe RGB photos) is converted once, at decode, with qcms;
//! an sRGB profile is kept and embedded again where the format allows it.

use image::RgbaImage;

fn u32_be(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// The tag table: (signature, offset, size).
fn tags(icc: &[u8]) -> Vec<([u8; 4], usize, usize)> {
    let n = u32_be(icc, 128).unwrap_or(0).min(256) as usize;
    (0..n)
        .filter_map(|k| {
            let e = 132 + k * 12;
            let sig: [u8; 4] = icc.get(e..e + 4)?.try_into().ok()?;
            Some((sig, u32_be(icc, e + 4)? as usize, u32_be(icc, e + 8)? as usize))
        })
        .collect()
}

fn tag<'a>(icc: &'a [u8], sig: &[u8; 4]) -> Option<&'a [u8]> {
    let (_, off, size) = tags(icc).into_iter().find(|(s, _, _)| s == sig)?;
    icc.get(off..off.checked_add(size)?)
}

/// The profile's description text ('desc' in v2 profiles, 'mluc' in v4).
pub fn description(icc: &[u8]) -> Option<String> {
    let t = tag(icc, b"desc")?;
    match t.get(0..4)? {
        b"desc" => {
            let n = u32_be(t, 8)? as usize;
            let s = t.get(12..12 + n.saturating_sub(1))?;
            Some(String::from_utf8_lossy(s).to_string())
        }
        b"mluc" => {
            let len = u32_be(t, 20)? as usize;
            let off = u32_be(t, 24)? as usize;
            let raw = t.get(off..off + len)?;
            let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            Some(String::from_utf16_lossy(&units))
        }
        _ => None,
    }
}

/// An XYZ tag as three floats (s15Fixed16).
fn xyz(icc: &[u8], sig: &[u8; 4]) -> Option<[f32; 3]> {
    let t = tag(icc, sig)?;
    if t.get(0..4)? != b"XYZ " {
        return None;
    }
    let f = |i: usize| u32_be(t, i).map(|v| v as i32 as f32 / 65536.0);
    Some([f(8)?, f(12)?, f(16)?])
}

/// An RGB profile (not gray, CMYK or Lab).
pub fn is_rgb(icc: &[u8]) -> bool {
    icc.get(16..20) == Some(b"RGB ")
}

/// sRGB, by name or by its colorants (D50-adapted BT.709 primaries).
pub fn is_srgb(icc: &[u8]) -> bool {
    if !is_rgb(icc) {
        return false;
    }
    if description(icc).is_some_and(|d| d.to_ascii_lowercase().contains("srgb")) {
        return true;
    }
    const SRGB: [[f32; 3]; 3] = [[0.4361, 0.2225, 0.0139], [0.3851, 0.7169, 0.0971], [0.1431, 0.0606, 0.7141]];
    let got = [xyz(icc, b"rXYZ"), xyz(icc, b"gXYZ"), xyz(icc, b"bXYZ")];
    got.iter().zip(SRGB).all(|(g, want)| g.is_some_and(|g| g.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.003)))
}

/// Converts `img` from the profile `icc` to sRGB in place. Returns false (and leaves the
/// pixels alone) for sRGB, non-RGB or unreadable profiles.
pub fn to_srgb(img: &mut RgbaImage, icc: &[u8]) -> bool {
    if !is_rgb(icc) || is_srgb(icc) {
        return false;
    }
    let Some(src) = qcms::Profile::new_from_slice(icc, false) else { return false };
    let mut dst = qcms::Profile::new_sRGB();
    dst.precache_output_transform();
    let Some(xf) = qcms::Transform::new(&src, &dst, qcms::DataType::RGBA8, qcms::Intent::Perceptual) else { return false };
    // Rows in parallel: a 12 MP photo is ~50 MB of pixels.
    use rayon::prelude::*;
    let w = img.width() as usize * 4;
    let buf: &mut [u8] = img.as_mut();
    buf.par_chunks_mut(w * 64).for_each(|rows| xf.apply(rows));
    true
}

/// A small Display P3 profile (tests): v2 matrix/TRC with a 2.2 gamma.
#[cfg(test)]
pub fn test_p3_profile() -> Vec<u8> {
    // Header + 6 tags: desc, rXYZ, gXYZ, bXYZ, wtpt, rTRC (shared by g/b).
    let mut tags: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    let mut desc = b"desc\0\0\0\0".to_vec();
    let name = b"Test Display P3\0";
    desc.extend_from_slice(&(name.len() as u32).to_be_bytes());
    desc.extend_from_slice(name);
    desc.extend_from_slice(&[0; 4 + 4 + 2 + 1 + 67]);
    tags.push((*b"desc", desc));
    let xyz = |v: [f32; 3]| {
        let mut t = b"XYZ \0\0\0\0".to_vec();
        for c in v {
            t.extend_from_slice(&((c * 65536.0).round() as i32).to_be_bytes());
        }
        t
    };
    tags.push((*b"rXYZ", xyz([0.5151, 0.2412, -0.0011])));
    tags.push((*b"gXYZ", xyz([0.2920, 0.6922, 0.0419])));
    tags.push((*b"bXYZ", xyz([0.1571, 0.0666, 0.7841])));
    tags.push((*b"wtpt", xyz([0.9642, 1.0, 0.8249])));
    let mut trc = b"curv\0\0\0\0".to_vec();
    trc.extend_from_slice(&1u32.to_be_bytes());
    trc.extend_from_slice(&((2.2 * 256.0) as u16).to_be_bytes());
    trc.extend_from_slice(&[0, 0]);
    for s in [*b"rTRC", *b"gTRC", *b"bTRC"] {
        tags.push((s, trc.clone()));
    }
    let table_len = 4 + tags.len() * 12;
    let mut data = Vec::new();
    let mut table = (tags.len() as u32).to_be_bytes().to_vec();
    for (sig, body) in &tags {
        let off = 128 + table_len + data.len();
        table.extend_from_slice(sig);
        table.extend_from_slice(&(off as u32).to_be_bytes());
        table.extend_from_slice(&(body.len() as u32).to_be_bytes());
        data.extend_from_slice(body);
        while data.len() % 4 != 0 {
            data.push(0);
        }
    }
    let total = 128 + table.len() + data.len();
    let mut h = vec![0u8; 128];
    h[0..4].copy_from_slice(&(total as u32).to_be_bytes());
    h[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    h[12..16].copy_from_slice(b"mntr");
    h[16..20].copy_from_slice(b"RGB ");
    h[20..24].copy_from_slice(b"XYZ ");
    h[36..40].copy_from_slice(b"acsp");
    // D50 illuminant.
    for (i, c) in [0.9642f32, 1.0, 0.8249].into_iter().enumerate() {
        h[68 + i * 4..72 + i * 4].copy_from_slice(&((c * 65536.0).round() as i32).to_be_bytes());
    }
    [h, table, data].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p3_converts_and_srgb_is_kept() {
        let p3 = test_p3_profile();
        assert!(is_rgb(&p3));
        assert!(!is_srgb(&p3));
        assert_eq!(description(&p3).as_deref(), Some("Test Display P3"));
        // Pure P3 red is outside sRGB: it maps to sRGB red (clipped), and mid grey stays grey.
        let mut img = RgbaImage::from_pixel(4, 1, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(3, 0, image::Rgba([128, 128, 128, 200]));
        assert!(to_srgb(&mut img, &p3));
        let red = img.get_pixel(0, 0);
        assert!(red[0] > 240 && red[1] < 30 && red[2] < 30, "{red:?}");
        let grey = img.get_pixel(3, 0);
        assert!((grey[0] as i32 - grey[1] as i32).abs() <= 2 && (grey[1] as i32 - grey[2] as i32).abs() <= 2, "{grey:?}");
        assert_eq!(grey[3], 200, "alpha untouched");
        // A profile named sRGB is left alone.
        let mut srgb = p3.clone();
        let at = srgb.windows(15).position(|w| w == b"Test Display P3").unwrap();
        srgb[at..at + 15].copy_from_slice(b"sRGB IEC61966-2");
        assert!(is_srgb(&srgb));
        let mut img2 = RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
        assert!(!to_srgb(&mut img2, &srgb));
        assert_eq!(img2.get_pixel(0, 0).0, [10, 20, 30, 255]);
    }

    #[test]
    fn junk_profiles_do_nothing() {
        let mut img = RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 4]));
        for junk in [vec![], vec![0u8; 50], b"not a profile at all, really not".to_vec()] {
            assert!(!to_srgb(&mut img, &junk));
            assert!(!is_srgb(&junk));
        }
        assert_eq!(img.get_pixel(1, 1).0, [1, 2, 3, 4]);
    }
}
