// SPDX-License-Identifier: MIT
//! A saved game's picture: 256 × 256 pixels, a byte of grey each, as a PNG and back.

pub const SIDE: usize = 256;
pub const LEN: usize = SIDE * SIDE;

pub fn to_png(grey: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, SIDE as u32, SIDE as u32);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::Balanced);
    let written = e
        .write_header()
        .and_then(|mut w| w.write_image_data(&grey[..LEN]));
    debug_assert!(written.is_ok(), "writing to memory");
    out
}

/// A PNG of 256 × 256 pixels: grey as it is, colours as bright as they look.
pub fn from_png(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut d = png::Decoder::new(std::io::Cursor::new(data));
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = d.read_info().map_err(|e| e.to_string())?;
    let (w, h) = (r.info().width as usize, r.info().height as usize);
    if (w, h) != (SIDE, SIDE) {
        return Err(format!(
            "the picture must be {SIDE} × {SIDE} pixels, not {w} × {h}"
        ));
    }
    let mut buf = vec![0; r.output_buffer_size().ok_or("too large")?];
    let info = r.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let buf = &buf[..info.buffer_size()];
    let grey = |c: &[u8]| {
        let [r, g, b] = [c[0], c[1], c[2]].map(u32::from);
        ((299 * r + 587 * g + 114 * b + 500) / 1000) as u8
    };
    Ok(match info.color_type {
        png::ColorType::Grayscale => buf.to_vec(),
        png::ColorType::GrayscaleAlpha => buf.iter().step_by(2).copied().collect(),
        png::ColorType::Rgb => buf.as_chunks::<3>().0.iter().map(|c| grey(c)).collect(),
        png::ColorType::Rgba => buf.as_chunks::<4>().0.iter().map(|c| grey(c)).collect(),
        png::ColorType::Indexed => return Err("a palette that was not read".into()),
    })
}

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (0..3).fold(0, |n, i| n << 8 | u32::from(*c.get(i).unwrap_or(&0)));
        for i in 0..4 {
            out.push(if i <= c.len() {
                char::from(DIGITS[(n >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}

pub fn from_base64(s: &str) -> Result<Vec<u8>, String> {
    let (mut out, mut n, mut bits) = (Vec::new(), 0u32, 0);
    let digits = s.bytes().filter(|b| !b.is_ascii_whitespace());
    for b in digits.take_while(|&b| b != b'=') {
        let v = DIGITS.iter().position(|&d| d == b).ok_or("no base64")?;
        n = n << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_come_back() {
        let p: Vec<u8> = (0..LEN).map(|i| (i * i / 77) as u8).collect();
        let text = base64(&to_png(&p));
        assert_eq!(from_png(&from_base64(&text).unwrap()).unwrap(), p);
        for n in 0..5 {
            assert_eq!(from_base64(&base64(&p[9..9 + n])).unwrap(), p[9..9 + n]);
        }
        assert_eq!(base64(b"Clou2"), "Q2xvdTI=");
        assert!(from_png(b"no picture").is_err());
    }
}
