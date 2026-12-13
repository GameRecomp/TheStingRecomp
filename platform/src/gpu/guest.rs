// SPDX-License-Identifier: MIT
//! What the passes over a render target kept on the GPU need to know of the surface the game
//! sees (natively `resident`, in a browser web/gl.js), and their uniforms.

/// A surface as the game sees it: its size, its colour bits per channel (red, green, blue,
/// alpha: 0 for none), its bytes per pixel, the widescreen margin on each side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guest {
    pub width: u32,
    pub height: u32,
    pub bits: [u32; 4],
    pub bpp: u32,
    pub margin: u32,
}

impl Guest {
    /// Whether its pixels are RGB565 (the format the present table expands by its bits).
    pub(crate) fn rgb565(&self) -> bool {
        self.bpp == 16 && self.bits == [5, 6, 5, 0]
    }
}

/// The uniforms of a pass for `guest` on a target of `size`.
pub(crate) fn uniforms(
    size: (u32, u32),
    guest: &Guest,
    flags: u32,
    strip: (u32, u32),
) -> [u32; 16] {
    let zero = |n: u32| if n == 0 { 255 } else { 0 };
    let scaled = u32::from(size != (guest.width, guest.height));
    [
        size.0,
        size.1,
        guest.width,
        guest.height,
        guest.margin,
        strip.0,
        strip.1,
        flags | scaled | if guest.bpp == 16 { 2 } else { 0 },
        guest.bits[0],
        guest.bits[1],
        guest.bits[2],
        guest.bits[3],
        zero(guest.bits[0]),
        zero(guest.bits[1]),
        zero(guest.bits[2]),
        zero(guest.bits[3]),
    ]
}

/// The pixels of the target that what is drawn from the screen's edge on does not cover: it
/// begins at the first screen pixel's centre. With antialiasing (`samples`) a pixel counts until
/// it is covered whole: one covered in part shows what lies under what was drawn.
pub(crate) fn strip(size: u32, view: u32, samples: u32) -> u32 {
    let s = size as f32 / view as f32;
    let first = if samples > 1 { s } else { s - 1.0 };
    ((first / 2.0).ceil().max(0.0) as u32).min(size - 1)
}

/// The uniforms of an overlay picture's pass over a frame of `size` (`flags` the present's).
pub(crate) fn overlay_uniforms(size: (u32, u32), o: &super::OverlayImage, flags: u32) -> [u32; 16] {
    let g = o.gradient.unwrap_or_default();
    [
        size.0,
        size.1,
        o.x as u32,
        o.y as u32,
        o.width,
        o.height,
        u32::from(o.gradient.is_some()),
        flags,
        g[0],
        g[1],
        g[2],
        g[3],
        g[4],
        g[5],
        0,
        0,
    ]
}

#[cfg(test)]
mod tests {
    use super::strip;

    /// The first pixel after the strip is covered whole with antialiasing, else at its centre.
    #[test]
    fn the_edge_strip_ends_where_the_picture_covers() {
        for size in [480, 720, 768, 1080, 1200, 1263, 1440, 1600, 2160] {
            let edge = size as f32 / 480.0 / 2.0;
            let (one, four) = (strip(size, 480, 1), strip(size, 480, 4));
            assert!(
                one as f32 + 0.5 >= edge && one as f32 - 0.5 < edge,
                "{size}"
            );
            assert!(four as f32 >= edge && four as f32 - 1.0 < edge, "{size}");
        }
        assert_eq!((strip(1440, 480, 1), strip(1440, 480, 4)), (1, 2));
    }
}
