use crate::gfx::canvas::viridis;

/// Fast 24-byte PNG header reader so raw PNG files can pass directly through KGP f=100
/// without decoding pixels first.
pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w > 0 && h > 0 { Some((w, h)) } else { None }
}

/// Pure-Rust Netpbm decoder (P2/P3 ASCII and P5/P6 binary PGM/PPM) — handles scientific
/// `.pgm`/`.ppm` dumps and Linux `pdftoppm` output natively with zero external crates.
pub fn decode_pnm(data: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    if data.len() < 3 || data[0] != b'P' {
        return Err("not a PNM file".into());
    }
    let magic = data[1];
    let mut i = 2usize;

    let next_token = |pos: &mut usize| -> Option<String> {
        loop {
            while *pos < data.len() && data[*pos].is_ascii_whitespace() {
                *pos += 1;
            }
            if *pos < data.len() && data[*pos] == b'#' {
                while *pos < data.len() && data[*pos] != b'\n' {
                    *pos += 1;
                }
                continue;
            }
            break;
        }
        if *pos >= data.len() {
            return None;
        }
        let start = *pos;
        while *pos < data.len() && !data[*pos].is_ascii_whitespace() && data[*pos] != b'#' {
            *pos += 1;
        }
        Some(String::from_utf8_lossy(&data[start..*pos]).into_owned())
    };

    let w: u32 = next_token(&mut i)
        .ok_or("missing PNM width")?
        .parse()
        .map_err(|_| "bad PNM width")?;
    let h: u32 = next_token(&mut i)
        .ok_or("missing PNM height")?
        .parse()
        .map_err(|_| "bad PNM height")?;
    let maxval: u32 = if magic == b'1' || magic == b'4' {
        1
    } else {
        next_token(&mut i)
            .ok_or("missing PNM maxval")?
            .parse()
            .map_err(|_| "bad PNM maxval")?
    };
    if w == 0 || h == 0 || maxval == 0 {
        return Err("invalid PNM dims".into());
    }
    // Single whitespace byte separates header from binary raster
    if i < data.len() && data[i].is_ascii_whitespace() {
        i += 1;
    }

    let npix = (w as usize) * (h as usize);
    let mut rgba = vec![255u8; npix * 4];
    match magic {
        b'5' => {
            // Binary PGM grayscale
            let bpp = if maxval > 255 { 2 } else { 1 };
            let src = &data[i..];
            for p in 0..npix {
                let v = if bpp == 1 {
                    *src.get(p).unwrap_or(&0) as u32
                } else {
                    let hi = *src.get(p * 2).unwrap_or(&0) as u32;
                    let lo = *src.get(p * 2 + 1).unwrap_or(&0) as u32;
                    (hi << 8) | lo
                };
                let g = ((v * 255) / maxval).min(255) as u8;
                rgba[p * 4] = g;
                rgba[p * 4 + 1] = g;
                rgba[p * 4 + 2] = g;
                rgba[p * 4 + 3] = 255;
            }
        }
        b'6' => {
            // Binary PPM RGB
            let src = &data[i..];
            for p in 0..npix {
                let r = ((*src.get(p * 3).unwrap_or(&0) as u32 * 255) / maxval).min(255) as u8;
                let g = ((*src.get(p * 3 + 1).unwrap_or(&0) as u32 * 255) / maxval).min(255) as u8;
                let b = ((*src.get(p * 3 + 2).unwrap_or(&0) as u32 * 255) / maxval).min(255) as u8;
                rgba[p * 4] = r;
                rgba[p * 4 + 1] = g;
                rgba[p * 4 + 2] = b;
                rgba[p * 4 + 3] = 255;
            }
        }
        b'2' => {
            for p in 0..npix {
                let v: u32 = next_token(&mut i).and_then(|t| t.parse().ok()).unwrap_or(0);
                let g = ((v * 255) / maxval).min(255) as u8;
                rgba[p * 4] = g;
                rgba[p * 4 + 1] = g;
                rgba[p * 4 + 2] = g;
                rgba[p * 4 + 3] = 255;
            }
        }
        b'3' => {
            for p in 0..npix {
                let r = (next_token(&mut i).and_then(|t| t.parse::<u32>().ok()).unwrap_or(0) * 255 / maxval).min(255) as u8;
                let g = (next_token(&mut i).and_then(|t| t.parse::<u32>().ok()).unwrap_or(0) * 255 / maxval).min(255) as u8;
                let b = (next_token(&mut i).and_then(|t| t.parse::<u32>().ok()).unwrap_or(0) * 255 / maxval).min(255) as u8;
                rgba[p * 4] = r;
                rgba[p * 4 + 1] = g;
                rgba[p * 4 + 2] = b;
                rgba[p * 4 + 3] = 255;
            }
        }
        _ => return Err(format!("unsupported PNM format P{}", magic as char)),
    }
    Ok((rgba, w, h))
}

/// Optional scientific Viridis colormap remap over a grayscale RGBA buffer.
pub fn apply_viridis(rgba: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; rgba.len()];
    for (src, dst) in rgba.as_chunks::<4>().0.iter().zip(out.as_chunks_mut::<4>().0.iter_mut()) {
        let t = src[0] as f32 / 255.0;
        dst.copy_from_slice(&viridis(t));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_binary_pgm_p5() {
        let pgm = b"P5\n# sim\n2 2\n255\n\x00\x80\xff\x40";
        let (rgba, w, h) = decode_pnm(pgm).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(&rgba[0..4], &[0, 0, 0, 255]);
        assert_eq!(&rgba[8..12], &[255, 255, 255, 255]);
    }
}
