// SPDX-License-Identifier: MIT
//! gdi32: device contexts, bitmaps (DIB sections and compatible bitmaps in guest memory), pens,
//! brushes, fonts, rectangular regions and palettes, drawn in software. What The Sting uses GDI
//! for is 2D work in its own bitmaps (text into DIB sections, blits, a few lines and polygons);
//! MFC needs the rest of the state (mapping modes, saving and restoring a DC, clipping).
//!
//! A window's DC draws into nothing (the game shows its frames through DirectDraw and
//! Direct3D); a memory DC draws into the bitmap selected into it. Text is drawn with DejaVu Sans
//! (Bold from weight 600) at the font's height, ink where a glyph covers half a pixel or more,
//! as GDI draws without antialiasing. Printing and metafiles are refused.

#![allow(non_snake_case)]

use rc_runtime::cpu::Cpu;
use rc_runtime::imports::{self, ret_stdcall};
use rc_runtime::mem::Mem;
use rc_runtime::vm;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

fn arg(c: &Cpu, n: u32) -> u32 {
    c.arg(n)
}

#[derive(Debug, Clone)]
pub(crate) struct Bitmap {
    pub w: i32,
    pub h: i32,
    pub bpp: u32,
    /// Guest address of the pixels (0: none).
    pub bits: u32,
    pub pitch: u32,
    /// Rows from the top (a DIB with a negative height, or a compatible bitmap).
    pub top_down: bool,
    /// Masks of 16- and 32-bit pixels.
    pub masks: [u32; 3],
    /// The colour table of an 8-bit bitmap (0x00RRGGBB).
    pub palette: Vec<u32>,
    pub dib: bool,
    /// The BITMAPINFOHEADER of a DIB section, for `GetObject`.
    pub header: [u8; 40],
    nearest: Nearest,
}

/// The palette entries found for colours so far (`Bitmap::nearest_index`): a picture drawn into
/// an 8-bit bitmap has few colours and many pixels. A copy starts anew.
#[derive(Debug, Default)]
struct Nearest(std::cell::RefCell<std::collections::HashMap<u32, u8>>);

impl Clone for Nearest {
    fn clone(&self) -> Self {
        Nearest::default()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Font {
    pub height: i32,
    pub weight: u32,
    pub italic: bool,
    pub face: String,
    /// The LOGFONTA it was made from (60 bytes).
    pub logfont: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
struct DcState {
    bitmap: u32,
    font: u32,
    pen: u32,
    brush: u32,
    palette: u32,
    text_color: u32,
    bk_color: u32,
    bk_mode: u32,
    align: u32,
    rop2: u32,
    pos: (i32, i32),
    map_mode: u32,
    window_org: (i32, i32),
    window_ext: (i32, i32),
    viewport_org: (i32, i32),
    viewport_ext: (i32, i32),
    clip: Option<[i32; 4]>,
    stretch_mode: u32,
    poly_fill: u32,
    char_extra: i32,
    brush_org: (i32, i32),
}

#[derive(Debug, Clone)]
pub(crate) struct Dc {
    window: u32,
    state: DcState,
    saved: Vec<DcState>,
    /// Something was drawn with it, or looked at.
    used: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum Obj {
    Dc(Dc),
    Bitmap(Bitmap),
    Font(Font),
    Pen { style: u32, width: u32, color: u32 },
    Brush { style: u32, color: u32, hatch: u32 },
    Region([i32; 4]),
    Palette(Vec<u32>),
}

const OBJ_PEN: u32 = 1;
const OBJ_BRUSH: u32 = 2;
const OBJ_DC: u32 = 3;
const OBJ_PAL: u32 = 5;
const OBJ_FONT: u32 = 6;
const OBJ_BITMAP: u32 = 7;
const OBJ_REGION: u32 = 8;
const OBJ_MEMDC: u32 = 10;

/// Stock objects: `0x0080_0000 + index` (WHITE_BRUSH 0 ... DC_PEN 19).
const STOCK_BASE: u32 = 0x0080_0000;
const STOCK_BITMAP: u32 = STOCK_BASE + 0x40;
const FIRST: u32 = 0x0090_0010;

struct State {
    objects: BTreeMap<u32, Obj>,
    next: u32,
}

static STATE: Mutex<State> = Mutex::new(State {
    objects: BTreeMap::new(),
    next: FIRST,
});

fn st() -> MutexGuard<'static, State> {
    let mut s = STATE.lock().expect("gdi");
    if s.objects.is_empty() {
        let stock = |i: u32| STOCK_BASE + i;
        for (i, gray) in [(0u32, 0xff), (1, 0xc0), (2, 0x80), (3, 0x40), (4, 0)] {
            let g = gray as u32;
            s.objects.insert(
                stock(i),
                Obj::Brush {
                    style: 0,
                    color: g | (g << 8) | (g << 16),
                    hatch: 0,
                },
            );
        }
        s.objects.insert(
            stock(5),
            Obj::Brush {
                style: 1,
                color: 0,
                hatch: 0,
            },
        ); // NULL_BRUSH
        s.objects.insert(
            stock(6),
            Obj::Pen {
                style: 0,
                width: 1,
                color: 0xffffff,
            },
        );
        s.objects.insert(
            stock(7),
            Obj::Pen {
                style: 0,
                width: 1,
                color: 0,
            },
        );
        s.objects.insert(
            stock(8),
            Obj::Pen {
                style: 5,
                width: 1,
                color: 0,
            },
        ); // NULL_PEN
        for i in [10u32, 11, 12, 13, 14, 16, 17] {
            s.objects.insert(stock(i), Obj::Font(default_font()));
        }
        s.objects.insert(stock(15), Obj::Palette(vec![0; 20]));
        s.objects.insert(
            stock(18),
            Obj::Brush {
                style: 0,
                color: 0xffffff,
                hatch: 0,
            },
        );
        s.objects.insert(
            stock(19),
            Obj::Pen {
                style: 0,
                width: 1,
                color: 0,
            },
        );
        s.objects.insert(
            STOCK_BITMAP,
            Obj::Bitmap(Bitmap {
                w: 1,
                h: 1,
                bpp: 1,
                bits: 0,
                pitch: 0,
                top_down: true,
                masks: [0; 3],
                palette: Vec::new(),
                dib: false,
                header: [0; 40],
                nearest: Nearest::default(),
            }),
        );
    }
    s
}

fn default_font() -> Font {
    Font {
        height: -13,
        weight: 400,
        italic: false,
        face: "MS Sans Serif".into(),
        logfont: vec![0; 60],
    }
}

fn insert(o: Obj) -> u32 {
    let mut s = st();
    let h = s.next;
    s.next += 4;
    s.objects.insert(h, o);
    h
}

fn new_dc(window: u32) -> Dc {
    Dc {
        window,
        state: DcState {
            bitmap: STOCK_BITMAP,
            font: STOCK_BASE + 13,
            pen: STOCK_BASE + 7,
            brush: STOCK_BASE,
            palette: STOCK_BASE + 15,
            text_color: 0,
            bk_color: 0xffffff,
            bk_mode: 2,
            align: 0,
            rop2: 13,
            pos: (0, 0),
            map_mode: 1,
            window_org: (0, 0),
            window_ext: (1, 1),
            viewport_org: (0, 0),
            viewport_ext: (1, 1),
            clip: None,
            stretch_mode: 1,
            poly_fill: 1,
            char_extra: 0,
            brush_org: (0, 0),
        },
        saved: Vec::new(),
        used: false,
    }
}

/// A DC for a window (the user32 side's `GetDC`, `BeginPaint`).
pub fn window_dc(_m: Mem, hwnd: u32) -> u32 {
    insert(Obj::Dc(new_dc(hwnd)))
}

pub fn release_dc(dc: u32) {
    let mut s = st();
    if matches!(s.objects.get(&dc), Some(Obj::Dc(d)) if d.window != 0) {
        s.objects.remove(&dc);
    }
}

pub fn dc_window(dc: u32) -> u32 {
    match st().objects.get(&dc) {
        Some(Obj::Dc(d)) => d.window,
        _ => 0,
    }
}

/// A DC drawing into pixels someone else owns (a DirectDraw surface's, `GetDC`): `bpp` 16 or 32
/// with the colour masks given, rows from the top. [`release_surface_dc`] ends it without
/// freeing the pixels.
pub fn surface_dc(bits: u32, w: u32, h: u32, pitch: u32, bpp: u32, masks: [u32; 3]) -> u32 {
    let b = Bitmap {
        w: w as i32,
        h: h as i32,
        bpp,
        bits,
        pitch,
        top_down: true,
        masks,
        palette: Vec::new(),
        dib: false,
        header: [0; 40],
        nearest: Nearest::default(),
    };
    let hb = insert(Obj::Bitmap(b));
    let mut dc = new_dc(0);
    dc.state.bitmap = hb;
    insert(Obj::Dc(dc))
}

/// Whether its pixels were drawn into (or looked at) is returned.
pub fn release_surface_dc(dc: u32) -> bool {
    let mut s = st();
    let Some(Obj::Dc(d)) = s.objects.remove(&dc) else {
        return false;
    };
    // The bitmap made for it, not its pixels.
    s.objects.remove(&d.state.bitmap);
    d.used
}

/// A stock brush's handle (user32's `WM_CTLCOLOR*`, `GetSysColorBrush`).
pub fn stock_brush(i: u32) -> u32 {
    drop(st()); // the stock objects exist
    STOCK_BASE + i
}

/// A new solid brush of `color` (user32's `GetSysColorBrush`).
pub fn solid_brush(color: u32) -> u32 {
    insert(Obj::Brush {
        style: 0,
        color,
        hatch: 0,
    })
}

fn with_dc<R>(dc: u32, f: impl FnOnce(&mut Dc) -> R) -> Option<R> {
    match st().objects.get_mut(&dc) {
        Some(Obj::Dc(d)) => Some(f(d)),
        _ => None,
    }
}

fn dc_state(dc: u32) -> Option<DcState> {
    with_dc(dc, |d| d.state)
}

// --- pixels ------------------------------------------------------------------------------------------

/// A COLORREF (0x00BBGGRR, or 0x01000000 | palette index) as 0x00RRGGBB.
fn rgb_of(color: u32, palette: &[u32]) -> u32 {
    if color & 0xff00_0000 == 0x0100_0000 {
        return palette.get((color & 0xff) as usize).copied().unwrap_or(0);
    }
    let (r, g, b) = (color & 0xff, (color >> 8) & 0xff, (color >> 16) & 0xff);
    (r << 16) | (g << 8) | b
}

fn colorref(rgb: u32) -> u32 {
    let (r, g, b) = ((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff);
    r | (g << 8) | (b << 16)
}

fn mask_put(v: u32, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    ((v >> (8 - bits.min(8))) << shift) & mask
}

/// A channel of a masked pixel, widened to 8 bits (its top bits repeated below).
fn mask_get(px: u32, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let v = (px & mask) >> shift;
    if bits >= 8 {
        v >> (bits - 8)
    } else if 2 * bits >= 8 {
        (v << (8 - bits)) | (v >> (2 * bits - 8))
    } else {
        v << (8 - bits)
    }
}

impl Bitmap {
    fn row(&self, y: i32) -> u32 {
        let r = if self.top_down { y } else { self.h - 1 - y };
        self.bits + r as u32 * self.pitch
    }

    fn get(&self, m: Mem, x: i32, y: i32) -> u32 {
        if self.bits == 0 || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return 0;
        }
        let a = self.row(y);
        match self.bpp {
            32 => {
                let p = m.ld32(a + 4 * x as u32);
                if self.masks == [0; 3] {
                    p & 0xff_ffff
                } else {
                    (mask_get(p, self.masks[0]) << 16)
                        | (mask_get(p, self.masks[1]) << 8)
                        | mask_get(p, self.masks[2])
                }
            }
            24 => {
                let p = a + 3 * x as u32;
                (u32::from(m.ld8(p + 2)) << 16)
                    | (u32::from(m.ld8(p + 1)) << 8)
                    | u32::from(m.ld8(p))
            }
            16 => {
                let p = u32::from(m.ld16(a + 2 * x as u32));
                let k = if self.masks == [0; 3] {
                    [0x7c00, 0x03e0, 0x001f]
                } else {
                    self.masks
                };
                (mask_get(p, k[0]) << 16) | (mask_get(p, k[1]) << 8) | mask_get(p, k[2])
            }
            8 => self
                .palette
                .get(usize::from(m.ld8(a + x as u32)))
                .copied()
                .unwrap_or(0),
            4 => {
                let byte = m.ld8(a + x as u32 / 2);
                let i = if x % 2 == 0 { byte >> 4 } else { byte & 15 };
                self.palette.get(usize::from(i)).copied().unwrap_or(0)
            }
            1 => {
                let byte = m.ld8(a + x as u32 / 8);
                let bit = (byte >> (7 - (x % 8))) & 1;
                self.palette
                    .get(usize::from(bit))
                    .copied()
                    .unwrap_or(if bit == 1 { 0xffffff } else { 0 })
            }
            _ => 0,
        }
    }

    fn nearest_index(&self, rgb: u32) -> u8 {
        let mut found = self.nearest.0.borrow_mut();
        *found.entry(rgb).or_insert_with(|| self.find_nearest(rgb))
    }

    fn find_nearest(&self, rgb: u32) -> u8 {
        let d = |p: u32| {
            let dr = ((p >> 16) & 0xff) as i32 - ((rgb >> 16) & 0xff) as i32;
            let dg = ((p >> 8) & 0xff) as i32 - ((rgb >> 8) & 0xff) as i32;
            let db = (p & 0xff) as i32 - (rgb & 0xff) as i32;
            dr * dr + dg * dg + db * db
        };
        self.palette
            .iter()
            .enumerate()
            .min_by_key(|(_, &p)| d(p))
            .map_or(0, |(i, _)| i as u8)
    }

    fn put(&self, m: Mem, x: i32, y: i32, rgb: u32) {
        if self.bits == 0 || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let a = self.row(y);
        let (r, g, b) = ((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff);
        match self.bpp {
            32 => {
                let v = if self.masks == [0; 3] {
                    rgb & 0xff_ffff
                } else {
                    mask_put(r, self.masks[0])
                        | mask_put(g, self.masks[1])
                        | mask_put(b, self.masks[2])
                };
                m.st32(a + 4 * x as u32, v);
            }
            24 => {
                let p = a + 3 * x as u32;
                m.st8(p, b as u8);
                m.st8(p + 1, g as u8);
                m.st8(p + 2, r as u8);
            }
            16 => {
                let k = if self.masks == [0; 3] {
                    [0x7c00, 0x03e0, 0x001f]
                } else {
                    self.masks
                };
                m.st16(
                    a + 2 * x as u32,
                    (mask_put(r, k[0]) | mask_put(g, k[1]) | mask_put(b, k[2])) as u16,
                );
            }
            8 => m.st8(a + x as u32, self.nearest_index(rgb)),
            4 => {
                let p = a + x as u32 / 2;
                let i = self.nearest_index(rgb) & 15;
                let v = m.ld8(p);
                m.st8(
                    p,
                    if x % 2 == 0 {
                        (v & 0x0f) | (i << 4)
                    } else {
                        (v & 0xf0) | i
                    },
                );
            }
            1 => {
                let p = a + x as u32 / 8;
                let bit = 7 - (x % 8) as u8;
                let on = (r + g + b) > 3 * 127;
                let v = m.ld8(p);
                m.st8(p, if on { v | (1 << bit) } else { v & !(1 << bit) });
            }
            _ => {}
        }
    }
}

/// The DC's state and its bitmap (a clone: the pixels are in guest memory).
fn target(dc: u32) -> Option<(DcState, Bitmap)> {
    let mut s = st();
    let Some(Obj::Dc(d)) = s.objects.get_mut(&dc) else {
        return None;
    };
    d.used = true;
    let state = d.state;
    match s.objects.get(&state.bitmap) {
        Some(Obj::Bitmap(b)) if b.bits != 0 => Some((state, b.clone())),
        _ => None,
    }
}

fn to_device(s: &DcState, x: i32, y: i32) -> (i32, i32) {
    let (wx, wy) = s.window_org;
    let (vx, vy) = s.viewport_org;
    if s.map_mode == 1 {
        return (x - wx + vx, y - wy + vy);
    }
    let (we, he) = (s.window_ext.0.max(1), s.window_ext.1.max(1));
    let (ve, vh) = s.viewport_ext;
    ((x - wx) * ve / we + vx, (y - wy) * vh / he + vy)
}

fn to_logical(s: &DcState, x: i32, y: i32) -> (i32, i32) {
    let (wx, wy) = s.window_org;
    let (vx, vy) = s.viewport_org;
    if s.map_mode == 1 {
        return (x - vx + wx, y - vy + wy);
    }
    let (ve, vh) = (s.viewport_ext.0.max(1), s.viewport_ext.1.max(1));
    let (we, he) = s.window_ext;
    ((x - vx) * we / ve + wx, (y - vy) * he / vh + wy)
}

fn clipped(s: &DcState, b: &Bitmap, x: i32, y: i32) -> bool {
    if x < 0 || y < 0 || x >= b.w || y >= b.h {
        return true;
    }
    s.clip
        .is_some_and(|[l, t, r, bb]| x < l || y < t || x >= r || y >= bb)
}

fn fill_device(m: Mem, s: &DcState, b: &Bitmap, rect: [i32; 4], rgb: u32) {
    let [l, t, r, bb] = rect;
    for y in t.max(0)..bb.min(b.h) {
        for x in l.max(0)..r.min(b.w) {
            if !clipped(s, b, x, y) {
                b.put(m, x, y, rgb);
            }
        }
    }
}

fn brush_rgb(br: u32, palette: &[u32]) -> Option<u32> {
    match st().objects.get(&br) {
        Some(Obj::Brush { style: 1, .. }) | None => None,
        Some(Obj::Brush { color, .. }) => Some(rgb_of(*color, palette)),
        _ => None,
    }
}

fn pen_rgb(pen: u32, palette: &[u32]) -> Option<u32> {
    match st().objects.get(&pen) {
        Some(Obj::Pen { style: 5, .. }) | None => None,
        Some(Obj::Pen { color, .. }) => Some(rgb_of(*color, palette)),
        _ => None,
    }
}

/// Fill a logical rectangle of the DC with a brush (user32's `FillRect` too).
pub fn fill_rect(m: Mem, dc: u32, rect: [i32; 4], brush: u32) {
    let Some((s, b)) = target(dc) else {
        return;
    };
    let brush = if brush < 32 {
        syscolor_brush(brush - 1)
    } else {
        brush
    };
    if let Some(rgb) = brush_rgb(brush, &b.palette) {
        let (l, t) = to_device(&s, rect[0], rect[1]);
        let (r, bb) = to_device(&s, rect[2], rect[3]);
        fill_device(m, &s, &b, [l.min(r), t.min(bb), l.max(r), t.max(bb)], rgb);
    }
}

fn syscolor_brush(i: u32) -> u32 {
    solid_brush(crate::user32_ui::sys_color(i))
}

fn line_device(
    m: Mem,
    s: &DcState,
    b: &Bitmap,
    (x0, y0): (i32, i32),
    (x1, y1): (i32, i32),
    rgb: u32,
) {
    let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
    let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
    let (mut x, mut y, mut err) = (x0, y0, dx + dy);
    loop {
        if (x, y) == (x1, y1) {
            break; // the end point is not drawn
        }
        if !clipped(s, b, x, y) {
            b.put(m, x, y, rgb);
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

/// Fill a polygon (device points) by scanlines, alternate or winding.
fn fill_polygon(m: Mem, s: &DcState, b: &Bitmap, pts: &[(i32, i32)], rgb: u32, winding: bool) {
    if pts.len() < 3 {
        return;
    }
    let (ymin, ymax) = pts.iter().fold((i32::MAX, i32::MIN), |(lo, hi), p| {
        (lo.min(p.1), hi.max(p.1))
    });
    for y in ymin.max(0)..ymax.min(b.h) {
        let yc = y as f32 + 0.5;
        let mut xs: Vec<(f32, i32)> = Vec::new();
        for i in 0..pts.len() {
            let (a, c) = (pts[i], pts[(i + 1) % pts.len()]);
            let (ya, yb) = (a.1 as f32, c.1 as f32);
            if (ya <= yc) != (yb <= yc) {
                let t = (yc - ya) / (yb - ya);
                xs.push((
                    a.0 as f32 + t * (c.0 - a.0) as f32,
                    if yb > ya { 1 } else { -1 },
                ));
            }
        }
        xs.sort_by(|a, c| a.0.total_cmp(&c.0));
        let mut wind = 0;
        for k in 0..xs.len() {
            let inside = if winding {
                wind += xs[k].1;
                wind != 0
            } else {
                k % 2 == 0
            };
            if inside && k + 1 < xs.len() {
                let (x0, x1) = (xs[k].0.round() as i32, xs[k + 1].0.round() as i32);
                for x in x0.max(0)..x1.min(b.w) {
                    if !clipped(s, b, x, y) {
                        b.put(m, x, y, rgb);
                    }
                }
            }
        }
    }
}

// --- text ----------------------------------------------------------------------------------------------

const FACE: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");
const FACE_BOLD: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans-Bold.ttf");

fn font_of(h: u32) -> Font {
    match st().objects.get(&h) {
        Some(Obj::Font(f)) => f.clone(),
        _ => default_font(),
    }
}

/// The face, the pixel size and the metrics (ascent, descent, average width) of a GDI font.
struct Face {
    font: ab_glyph::FontRef<'static>,
    px: f32,
    ascent: i32,
    descent: i32,
}

fn face(f: &Font) -> Face {
    use ab_glyph::{Font as _, ScaleFont};
    let font = ab_glyph::FontRef::try_from_slice(if f.weight >= 600 { FACE_BOLD } else { FACE })
        .expect("the font");
    // A negative height is the em (character) height, a positive one the cell height.
    let units = font.height_unscaled();
    let em = font.units_per_em().unwrap_or(2048.0);
    let h = if f.height == 0 { 13 } else { f.height.abs() };
    let px = if f.height < 0 {
        h as f32 * units / em
    } else {
        h as f32
    };
    let scaled = font.as_scaled(px);
    let ascent = scaled.ascent().round() as i32;
    let descent = (-scaled.descent()).round() as i32;
    Face {
        font,
        px,
        ascent,
        descent,
    }
}

fn advance(face: &Face, ch: char) -> i32 {
    use ab_glyph::{Font as _, ScaleFont};
    let s = face.font.as_scaled(face.px);
    s.h_advance(face.font.glyph_id(ch)).round() as i32
}

fn chars(b: &[u8]) -> impl Iterator<Item = char> + '_ {
    b.iter()
        .map(|&x| char::from_u32(u32::from(crate::codepage::to_unicode(x))).unwrap_or('?'))
}

/// Width and height of `text` in the DC's font, in logical units (device = logical here).
pub(crate) fn text_extent(dc: u32, text: &[u8]) -> (i32, i32) {
    let s = dc_state(dc);
    let f = font_of(s.map_or(STOCK_BASE + 13, |s| s.font));
    let face = face(&f);
    let extra = s.map_or(0, |s| s.char_extra);
    let w: i32 = chars(text).map(|ch| advance(&face, ch) + extra).sum();
    (w, face.ascent + face.descent)
}

/// Draw `text` at logical `(x, y)` with the DC's font, colours, background mode and alignment;
/// `cell` (device) is filled with the background first when given (ExtTextOut's ETO_OPAQUE).
pub(crate) fn draw_text(
    m: Mem,
    dc: u32,
    x: i32,
    y: i32,
    text: &[u8],
    cell: Option<[i32; 4]>,
) -> i32 {
    use ab_glyph::{point, Font as _, ScaleFont};
    let (w, _) = text_extent(dc, text);
    if rc_runtime::host::env("RC_TRACE").is_some_and(|t| t.contains("gdi")) {
        rc_runtime::log!("[gdi] text at {x},{y}: {:?}", crate::codepage::decode(text));
    }
    let Some((s, b)) = target(dc) else {
        return w;
    };
    let f = font_of(s.font);
    let face = face(&f);
    let (mut dx, mut dy) = to_device(&s, x, y);
    // TA_CENTER 6, TA_RIGHT 2; TA_BASELINE 24, TA_BOTTOM 8.
    match s.align & 6 {
        6 => dx -= w / 2,
        2 => dx -= w,
        _ => {}
    }
    match s.align & 24 {
        24 => dy -= face.ascent,
        8 => dy -= face.ascent + face.descent,
        _ => {}
    }
    let fg = rgb_of(s.text_color, &b.palette);
    if let Some(r) = cell {
        fill_device(m, &s, &b, r, rgb_of(s.bk_color, &b.palette));
    } else if s.bk_mode == 2 {
        fill_device(
            m,
            &s,
            &b,
            [dx, dy, dx + w, dy + face.ascent + face.descent],
            rgb_of(s.bk_color, &b.palette),
        );
    }
    let scaled = face.font.as_scaled(face.px);
    let mut pen = dx as f32;
    let base = (dy + face.ascent) as f32;
    for ch in chars(text) {
        let id = face.font.glyph_id(ch);
        let g = id.with_scale_and_position(face.px, point(pen, base));
        if let Some(o) = face.font.outline_glyph(g) {
            let bb = o.px_bounds();
            o.draw(|gx, gy, cov| {
                if cov >= 0.5 {
                    let (px, py) = (bb.min.x as i32 + gx as i32, bb.min.y as i32 + gy as i32);
                    if !clipped(&s, &b, px, py) {
                        b.put(m, px, py, fg);
                    }
                }
            });
        }
        pen += scaled.h_advance(id) + s.char_extra as f32;
    }
    w
}

/// TEXTMETRICA of the DC's font.
fn text_metrics(m: Mem, dc: u32, out: u32) {
    let f = font_of(dc_state(dc).map_or(STOCK_BASE + 13, |s| s.font));
    let face = face(&f);
    let avg = advance(&face, 'x');
    let max = advance(&face, 'W');
    let vals: [i32; 7] = [
        face.ascent + face.descent,
        face.ascent,
        face.descent,
        0,
        0,
        avg,
        max,
    ];
    for (i, v) in vals.iter().enumerate() {
        m.st32(out + 4 * i as u32, *v as u32);
    }
    m.st32(out + 28, f.weight);
    m.st32(out + 32, 0);
    m.st32(out + 36, 96);
    m.st32(out + 40, 96);
    // first, last, default, break char; italic, underlined, struck out, pitch and family,
    // charset.
    for (o, v) in [
        (44, 0x20u8),
        (45, 0xff),
        (46, 0x1f),
        (47, 0x20),
        (48, u8::from(f.italic)),
        (49, 0),
        (50, 0),
        (51, 0x26),
        (52, 0),
    ] {
        m.st8(out + o, v);
    }
}

// --- DC functions --------------------------------------------------------------------------------------

fn CreateCompatibleDC(c: &mut Cpu) {
    let h = insert(Obj::Dc(new_dc(0)));
    ret_stdcall(c, h, 1);
}

fn CreateDCA(c: &mut Cpu) {
    let h = insert(Obj::Dc(new_dc(crate::user32::DESKTOP)));
    ret_stdcall(c, h, 4);
}

fn DeleteDC(c: &mut Cpu) {
    let ok = st().objects.remove(&arg(c, 0)).is_some();
    ret_stdcall(c, u32::from(ok), 1);
}

fn SaveDC(c: &mut Cpu) {
    let n = with_dc(arg(c, 0), |d| {
        d.saved.push(d.state);
        d.saved.len() as u32
    });
    ret_stdcall(c, n.unwrap_or(0), 1);
}

fn RestoreDC(c: &mut Cpu) {
    let (dc, which) = (arg(c, 0), arg(c, 1) as i32);
    let ok = with_dc(dc, |d| {
        let keep = if which < 0 {
            d.saved.len() as i32 + which
        } else {
            which - 1
        };
        if keep < 0 || keep as usize >= d.saved.len() {
            return false;
        }
        d.state = d.saved[keep as usize];
        d.saved.truncate(keep as usize);
        true
    })
    .unwrap_or(false);
    ret_stdcall(c, u32::from(ok), 2);
}

fn object_type(o: &Obj) -> u32 {
    match o {
        Obj::Dc(d) if d.window == 0 => OBJ_MEMDC,
        Obj::Dc(_) => OBJ_DC,
        Obj::Bitmap(_) => OBJ_BITMAP,
        Obj::Font(_) => OBJ_FONT,
        Obj::Pen { .. } => OBJ_PEN,
        Obj::Brush { .. } => OBJ_BRUSH,
        Obj::Region(_) => OBJ_REGION,
        Obj::Palette(_) => OBJ_PAL,
    }
}

fn SelectObject(c: &mut Cpu) {
    let (dc, h) = (arg(c, 0), arg(c, 1));
    let mut s = st();
    let kind = s.objects.get(&h).map(object_type);
    let old = match (kind, s.objects.get_mut(&dc)) {
        (Some(k), Some(Obj::Dc(d))) => {
            let slot = match k {
                OBJ_BITMAP => &mut d.state.bitmap,
                OBJ_FONT => &mut d.state.font,
                OBJ_PEN => &mut d.state.pen,
                OBJ_BRUSH => &mut d.state.brush,
                OBJ_REGION => {
                    d.state.clip = None;
                    drop(s);
                    return ret_stdcall(c, 2, 2); // SIMPLEREGION
                }
                _ => {
                    drop(s);
                    return ret_stdcall(c, 0, 2);
                }
            };
            std::mem::replace(slot, h)
        }
        _ => 0,
    };
    drop(s);
    ret_stdcall(c, old, 2);
}

fn SelectPalette(c: &mut Cpu) {
    let (dc, h) = (arg(c, 0), arg(c, 1));
    let old = with_dc(dc, |d| std::mem::replace(&mut d.state.palette, h)).unwrap_or(0);
    ret_stdcall(c, old, 3);
}

fn RealizePalette(c: &mut Cpu) {
    ret_stdcall(c, 0, 1);
}

fn UnrealizeObject(c: &mut Cpu) {
    ret_stdcall(c, 1, 1);
}

fn DeleteObject(c: &mut Cpu) {
    let h = arg(c, 0);
    let ok = h >= FIRST && {
        let mut s = st();
        // A bitmap's pixels go with it (a DIB section's are the guest's to keep: they were
        // handed out, so they are freed too).
        if let Some(Obj::Bitmap(b)) = s.objects.get(&h) {
            if b.bits != 0 {
                vm::heap_free(b.bits);
            }
        }
        s.objects.remove(&h).is_some()
    };
    ret_stdcall(c, u32::from(ok || h >= STOCK_BASE), 1);
}

fn GetStockObject(c: &mut Cpu) {
    let i = arg(c, 0);
    drop(st()); // the stock objects exist
    ret_stdcall(c, STOCK_BASE + i, 1);
}

fn GetObjectType(c: &mut Cpu) {
    let t = st().objects.get(&arg(c, 0)).map_or(0, object_type);
    ret_stdcall(c, t, 1);
}

fn GetObjectA(c: &mut Cpu) {
    let m = c.mem();
    let (h, n, out) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let o = st().objects.get(&h).cloned();
    let r = match o {
        Some(Obj::Bitmap(b)) => {
            let full = n >= 84 && b.dib;
            if out != 0 {
                for (o, v) in [
                    (0u32, 0u32),
                    (4, b.w as u32),
                    (8, b.h as u32),
                    (12, b.pitch),
                ] {
                    m.st32(out + o, v);
                }
                m.st16(out + 16, 1);
                m.st16(out + 18, b.bpp as u16);
                m.st32(out + 20, b.bits);
                if full {
                    m.write(out + 24, &b.header);
                    for (i, k) in b.masks.iter().enumerate() {
                        m.st32(out + 64 + 4 * i as u32, *k);
                    }
                    m.st32(out + 76, 0);
                    m.st32(out + 80, 0);
                }
            }
            if full {
                84
            } else {
                24
            }
        }
        Some(Obj::Font(f)) => {
            if out != 0 {
                m.write(out, &f.logfont[..n.min(60) as usize]);
            }
            60.min(n)
        }
        Some(Obj::Pen {
            style,
            width,
            color,
        }) => {
            if out != 0 {
                m.st32(out, style);
                m.st32(out + 4, width);
                m.st32(out + 8, 0);
                m.st32(out + 12, color);
            }
            16
        }
        Some(Obj::Brush {
            style,
            color,
            hatch,
        }) => {
            if out != 0 {
                m.st32(out, style);
                m.st32(out + 4, color);
                m.st32(out + 8, hatch);
            }
            12
        }
        Some(Obj::Palette(p)) => {
            if out != 0 {
                m.st16(out, p.len() as u16);
            }
            2
        }
        _ => 0,
    };
    ret_stdcall(c, r, 3);
}

macro_rules! dc_get {
    ($name:ident, $field:ident) => {
        fn $name(c: &mut Cpu) {
            let v = dc_state(arg(c, 0)).map_or(0, |s| s.$field);
            ret_stdcall(c, v, 1);
        }
    };
}

macro_rules! dc_set {
    ($name:ident, $field:ident) => {
        fn $name(c: &mut Cpu) {
            let (dc, v) = (arg(c, 0), arg(c, 1));
            let old = with_dc(dc, |d| std::mem::replace(&mut d.state.$field, v)).unwrap_or(0);
            ret_stdcall(c, old, 2);
        }
    };
}

dc_get!(GetTextColor, text_color);
dc_set!(SetTextColor, text_color);
dc_get!(GetBkColor, bk_color);
dc_set!(SetBkColor, bk_color);
dc_get!(GetBkMode, bk_mode);
dc_set!(SetBkMode, bk_mode);
dc_get!(GetTextAlign, align);
dc_set!(SetTextAlign, align);
dc_get!(GetROP2, rop2);
dc_set!(SetROP2, rop2);
dc_get!(GetMapMode, map_mode);
dc_get!(GetStretchBltMode, stretch_mode);
dc_set!(SetStretchBltMode, stretch_mode);
dc_get!(GetPolyFillMode, poly_fill);
dc_set!(SetPolyFillMode, poly_fill);

fn SetMapMode(c: &mut Cpu) {
    let (dc, v) = (arg(c, 0), arg(c, 1));
    let old = with_dc(dc, |d| {
        if v == 1 {
            d.state.window_ext = (1, 1);
            d.state.viewport_ext = (1, 1);
        }
        std::mem::replace(&mut d.state.map_mode, v)
    })
    .unwrap_or(0);
    ret_stdcall(c, old, 2);
}

fn SetTextCharacterExtra(c: &mut Cpu) {
    let (dc, v) = (arg(c, 0), arg(c, 1) as i32);
    let old = with_dc(dc, |d| std::mem::replace(&mut d.state.char_extra, v)).unwrap_or(0);
    ret_stdcall(c, old as u32, 2);
}

fn SetTextJustification(c: &mut Cpu) {
    ret_stdcall(c, 1, 3);
}

fn SetMapperFlags(c: &mut Cpu) {
    ret_stdcall(c, 0, 2);
}

fn SetArcDirection(c: &mut Cpu) {
    ret_stdcall(c, 1, 2);
}

fn SetColorAdjustment(c: &mut Cpu) {
    ret_stdcall(c, 1, 2);
}

fn put_point(m: Mem, p: u32, (x, y): (i32, i32)) {
    if p != 0 {
        m.st32(p, x as u32);
        m.st32(p + 4, y as u32);
    }
}

/// The two-value getters and setters of the mapping (`SetWindowOrgEx(dc, x, y, &old)`, ...).
macro_rules! pair {
    ($get:ident, $set:ident, $field:ident) => {
        fn $get(c: &mut Cpu) {
            let v = dc_state(arg(c, 0)).map_or((0, 0), |s| s.$field);
            put_point(c.mem(), arg(c, 1), v);
            ret_stdcall(c, 1, 2);
        }
        fn $set(c: &mut Cpu) {
            let (dc, x, y, old) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32, arg(c, 3));
            let v =
                with_dc(dc, |d| std::mem::replace(&mut d.state.$field, (x, y))).unwrap_or((0, 0));
            put_point(c.mem(), old, v);
            ret_stdcall(c, 1, 4);
        }
    };
}

pair!(GetWindowOrgEx, SetWindowOrgEx, window_org);
pair!(GetViewportOrgEx, SetViewportOrgEx, viewport_org);
pair!(GetWindowExtEx, SetWindowExtEx, window_ext);
pair!(GetViewportExtEx, SetViewportExtEx, viewport_ext);

macro_rules! offset {
    ($name:ident, $field:ident) => {
        fn $name(c: &mut Cpu) {
            let (dc, x, y, old) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32, arg(c, 3));
            let v = with_dc(dc, |d| {
                let o = d.state.$field;
                d.state.$field = (o.0 + x, o.1 + y);
                o
            })
            .unwrap_or((0, 0));
            put_point(c.mem(), old, v);
            ret_stdcall(c, 1, 4);
        }
    };
}

offset!(OffsetWindowOrgEx, window_org);
offset!(OffsetViewportOrgEx, viewport_org);

macro_rules! scale {
    ($name:ident, $field:ident) => {
        fn $name(c: &mut Cpu) {
            let a: Vec<i32> = (1..5).map(|i| arg(c, i) as i32).collect();
            let (dc, old) = (arg(c, 0), arg(c, 5));
            let v = with_dc(dc, |d| {
                let o = d.state.$field;
                if a[1] != 0 && a[3] != 0 {
                    d.state.$field = (o.0 * a[0] / a[1], o.1 * a[2] / a[3]);
                }
                o
            })
            .unwrap_or((0, 0));
            put_point(c.mem(), old, v);
            ret_stdcall(c, 1, 6);
        }
    };
}

scale!(ScaleWindowExtEx, window_ext);
scale!(ScaleViewportExtEx, viewport_ext);

fn SetBrushOrgEx(c: &mut Cpu) {
    let (dc, x, y, old) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32, arg(c, 3));
    let v = with_dc(dc, |d| std::mem::replace(&mut d.state.brush_org, (x, y))).unwrap_or((0, 0));
    put_point(c.mem(), old, v);
    ret_stdcall(c, 1, 4);
}

fn convert_points(c: &mut Cpu, to_dev: bool) {
    let m = c.mem();
    let (dc, p, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    if let Some(s) = dc_state(dc) {
        for i in 0..n {
            let q = p + 8 * i;
            let (x, y) = (m.ld32(q) as i32, m.ld32(q + 4) as i32);
            let v = if to_dev {
                to_device(&s, x, y)
            } else {
                to_logical(&s, x, y)
            };
            put_point(m, q, v);
        }
    }
    ret_stdcall(c, 1, 3);
}

fn LPtoDP(c: &mut Cpu) {
    convert_points(c, true)
}

fn DPtoLP(c: &mut Cpu) {
    convert_points(c, false)
}

fn GetDeviceCaps(c: &mut Cpu) {
    let (w, h) = (1024u32, 768u32);
    let r = match arg(c, 1) {
        8 => w,         // HORZRES
        10 => h,        // VERTRES
        4 => 320,       // HORZSIZE (mm)
        6 => 240,       // VERTSIZE
        12 => 32,       // BITSPIXEL
        14 => 1,        // PLANES
        24 => u32::MAX, // NUMCOLORS
        38 => 0x7e99,   // RASTERCAPS
        88 | 90 => 96,  // LOGPIXELSX/Y
        104 => 0,       // SIZEPALETTE
        2 => 0x400,     // DRIVERVERSION
        116 => 60,      // VREFRESH
        _ => 0,
    };
    ret_stdcall(c, r, 2);
}

fn Escape(c: &mut Cpu) {
    ret_stdcall(c, 0, 5);
}

// --- objects ----------------------------------------------------------------------------------------------

fn CreatePen(c: &mut Cpu) {
    let h = insert(Obj::Pen {
        style: arg(c, 0),
        width: arg(c, 1),
        color: arg(c, 2),
    });
    ret_stdcall(c, h, 3);
}

fn ExtCreatePen(c: &mut Cpu) {
    let m = c.mem();
    let (style, width, lb) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let color = if lb != 0 { m.ld32(lb + 4) } else { 0 };
    let h = insert(Obj::Pen {
        style: style & 0xf,
        width,
        color,
    });
    ret_stdcall(c, h, 5);
}

fn CreateSolidBrush(c: &mut Cpu) {
    let h = insert(Obj::Brush {
        style: 0,
        color: arg(c, 0),
        hatch: 0,
    });
    ret_stdcall(c, h, 1);
}

fn CreateHatchBrush(c: &mut Cpu) {
    let h = insert(Obj::Brush {
        style: 2,
        color: arg(c, 1),
        hatch: arg(c, 0),
    });
    ret_stdcall(c, h, 2);
}

/// A pattern brush is drawn as its first pixel's colour.
fn CreatePatternBrush(c: &mut Cpu) {
    let color = match st().objects.get(&arg(c, 0)) {
        Some(Obj::Bitmap(b)) => colorref(b.get(c.mem(), 0, 0)),
        _ => 0,
    };
    let h = insert(Obj::Brush {
        style: 3,
        color,
        hatch: 0,
    });
    ret_stdcall(c, h, 1);
}

fn CreateDIBPatternBrushPt(c: &mut Cpu) {
    let h = insert(Obj::Brush {
        style: 6,
        color: 0,
        hatch: 0,
    });
    ret_stdcall(c, h, 2);
}

fn logfont(m: Mem, p: u32) -> Font {
    let mut lf = vec![0u8; 60];
    m.read(p, &mut lf);
    let face_end = lf[28..].iter().position(|&b| b == 0).map_or(60, |i| 28 + i);
    Font {
        height: i32::from_le_bytes(lf[0..4].try_into().unwrap()),
        weight: u32::from_le_bytes(lf[16..20].try_into().unwrap()),
        italic: lf[20] != 0,
        face: crate::codepage::decode(&lf[28..face_end]),
        logfont: lf,
    }
}

fn CreateFontIndirectA(c: &mut Cpu) {
    let f = logfont(c.mem(), arg(c, 0));
    let h = insert(Obj::Font(f));
    ret_stdcall(c, h, 1);
}

fn CreateFontA(c: &mut Cpu) {
    let m = c.mem();
    let a: Vec<u32> = (0..14).map(|i| arg(c, i)).collect();
    let mut lf = vec![0u8; 60];
    for (i, v) in a[..5].iter().enumerate() {
        lf[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
    }
    for (i, v) in a[5..13].iter().enumerate() {
        lf[20 + i] = *v as u8;
    }
    let face = if a[13] == 0 {
        Vec::new()
    } else {
        m.cstr(a[13], 31)
    };
    lf[28..28 + face.len()].copy_from_slice(&face);
    let f = Font {
        height: a[0] as i32,
        weight: a[4],
        italic: a[5] != 0,
        face: crate::codepage::decode(&face),
        logfont: lf,
    };
    let h = insert(Obj::Font(f));
    ret_stdcall(c, h, 14);
}

fn GetTextFaceA(c: &mut Cpu) {
    let m = c.mem();
    let (dc, n, buf) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let f = font_of(dc_state(dc).map_or(STOCK_BASE + 13, |s| s.font));
    let b: Vec<u8> = f.face.bytes().take(n.saturating_sub(1) as usize).collect();
    if buf != 0 && n > 0 {
        crate::msvcrt::put_bytes(m, buf, &b);
    }
    ret_stdcall(c, b.len() as u32 + 1, 3);
}

fn EnumFontFamiliesA(c: &mut Cpu) {
    ret_stdcall(c, 1, 4);
}

fn CreatePalette(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let n = u32::from(m.ld16(p + 2));
    let entries: Vec<u32> = (0..n)
        .map(|i| {
            let e = m.ld32(p + 4 + 4 * i);
            ((e & 0xff) << 16) | (e & 0xff00) | ((e >> 16) & 0xff)
        })
        .collect();
    let h = insert(Obj::Palette(entries));
    ret_stdcall(c, h, 1);
}

fn GetPaletteEntries(c: &mut Cpu) {
    let m = c.mem();
    let (h, start, n, out) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let p = match st().objects.get(&h) {
        Some(Obj::Palette(p)) => p.clone(),
        _ => Vec::new(),
    };
    let mut k = 0;
    for i in start..(start + n).min(p.len() as u32) {
        let e = p[i as usize];
        if out != 0 {
            m.st32(
                out + 4 * k,
                ((e >> 16) & 0xff) | (e & 0xff00) | ((e & 0xff) << 16),
            );
        }
        k += 1;
    }
    ret_stdcall(c, k, 4);
}

/// The system palette: the 20 static colours and black.
fn GetSystemPaletteEntries(c: &mut Cpu) {
    let m = c.mem();
    let (start, n, out) = (arg(c, 1), arg(c, 2), arg(c, 3));
    if out != 0 {
        for i in 0..n {
            let k = start + i;
            let v = if k == 255 { 0x00ff_ffff } else { 0 };
            m.st32(out + 4 * i, v);
        }
    }
    ret_stdcall(c, n, 4);
}

fn GetNearestColor(c: &mut Cpu) {
    let v = arg(c, 1);
    ret_stdcall(c, v & 0x00ff_ffff, 2);
}

// --- bitmaps ------------------------------------------------------------------------------------------------

/// A bitmap from a BITMAPINFO in guest memory, its pixels in new guest memory.
fn bitmap_from_info(m: Mem, bmi: u32, alloc: bool) -> Option<Bitmap> {
    let w = m.ld32(bmi + 4) as i32;
    let h = m.ld32(bmi + 8) as i32;
    let bpp = u32::from(m.ld16(bmi + 14));
    let compression = m.ld32(bmi + 16);
    let hsize = m.ld32(bmi);
    if w <= 0 || h == 0 || !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    let masks = if compression == 3 {
        [
            m.ld32(bmi + hsize),
            m.ld32(bmi + hsize + 4),
            m.ld32(bmi + hsize + 8),
        ]
    } else if bpp == 16 {
        [0x7c00, 0x03e0, 0x001f]
    } else {
        [0; 3]
    };
    let colors = if bpp <= 8 {
        let used = m.ld32(bmi + 32);
        let n = if used == 0 { 1 << bpp } else { used };
        (0..n)
            .map(|i| {
                let q = m.ld32(bmi + hsize + 4 * i);
                q & 0xff_ffff
            })
            .collect()
    } else {
        Vec::new()
    };
    let pitch = ((w as u32 * bpp).div_ceil(32)) * 4;
    let bits = if alloc {
        vm::heap_alloc(m, pitch * h.unsigned_abs(), true)
    } else {
        0
    };
    let mut header = [0u8; 40];
    m.read(bmi, &mut header);
    Some(Bitmap {
        w,
        h: h.abs(),
        bpp,
        bits,
        pitch,
        top_down: h < 0,
        masks,
        palette: colors,
        dib: true,
        header,
        nearest: Nearest::default(),
    })
}

fn CreateDIBSection(c: &mut Cpu) {
    let m = c.mem();
    let (bmi, out) = (arg(c, 1), arg(c, 3));
    let Some(b) = bitmap_from_info(m, bmi, true) else {
        return ret_stdcall(c, 0, 6);
    };
    if out != 0 {
        m.st32(out, b.bits);
    }
    let h = insert(Obj::Bitmap(b));
    ret_stdcall(c, h, 6);
}

fn new_plain_bitmap(m: Mem, w: i32, h: i32, bpp: u32) -> Bitmap {
    let pitch = ((w.max(1) as u32 * bpp).div_ceil(32)) * 4;
    let bits = vm::heap_alloc(m, pitch * h.max(1) as u32, true);
    Bitmap {
        w: w.max(1),
        h: h.max(1),
        bpp,
        bits,
        pitch,
        top_down: true,
        masks: [0; 3],
        palette: vec![0, 0xffffff],
        dib: false,
        header: [0; 40],
        nearest: Nearest::default(),
    }
}

fn CreateCompatibleBitmap(c: &mut Cpu) {
    let (w, h) = (arg(c, 1) as i32, arg(c, 2) as i32);
    let b = new_plain_bitmap(c.mem(), w, h, 32);
    let hb = insert(Obj::Bitmap(b));
    ret_stdcall(c, hb, 3);
}

fn CreateBitmap(c: &mut Cpu) {
    let m = c.mem();
    let (w, h, bpp, bits) = (arg(c, 0) as i32, arg(c, 1) as i32, arg(c, 3), arg(c, 4));
    let bpp = if matches!(bpp, 1 | 8 | 16 | 24 | 32) {
        bpp
    } else {
        1
    };
    let mut b = new_plain_bitmap(m, w, h, bpp);
    // CreateBitmap's rows are word aligned.
    let src_pitch = ((w.max(1) as u32 * bpp).div_ceil(16)) * 2;
    if bits != 0 {
        for y in 0..b.h as u32 {
            let mut row = vec![0u8; src_pitch.min(b.pitch) as usize];
            m.read(bits + y * src_pitch, &mut row);
            m.write(b.bits + y * b.pitch, &row);
        }
    }
    if bpp == 1 {
        b.palette = vec![0, 0xffffff];
        b.nearest = Nearest::default();
    }
    let hb = insert(Obj::Bitmap(b));
    ret_stdcall(c, hb, 5);
}

fn GetPixel(c: &mut Cpu) {
    let (dc, x, y) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32);
    let r = match target(dc) {
        Some((s, b)) => {
            let (dx, dy) = to_device(&s, x, y);
            colorref(b.get(c.mem(), dx, dy))
        }
        None => u32::MAX,
    };
    ret_stdcall(c, r, 3);
}

fn SetPixel(c: &mut Cpu) {
    let (dc, x, y, color) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32, arg(c, 3));
    if let Some((s, b)) = target(dc) {
        let (dx, dy) = to_device(&s, x, y);
        if !clipped(&s, &b, dx, dy) {
            b.put(c.mem(), dx, dy, rgb_of(color, &b.palette));
        }
    }
    ret_stdcall(c, color, 4);
}

/// The raster operations on 0x00RRGGBB values: the source, the destination, the brush.
fn rop3(rop: u32, s: u32, d: u32, p: u32) -> u32 {
    match rop {
        0x00cc_0020 => s,                  // SRCCOPY
        0x00ee_0086 => s | d,              // SRCPAINT
        0x0088_00c6 => s & d,              // SRCAND
        0x0066_0046 => s ^ d,              // SRCINVERT
        0x0044_0328 => s & !d,             // SRCERASE
        0x0033_0008 => !s,                 // NOTSRCCOPY
        0x0011_00a6 => !(s | d),           // NOTSRCERASE
        0x00c0_00ca => s & p,              // MERGECOPY
        0x00bb_0226 => !s | d,             // MERGEPAINT
        0x00f0_0021 => p,                  // PATCOPY
        0x005a_0049 => p ^ d,              // PATINVERT
        0x0055_0009 => !d,                 // DSTINVERT
        0x0000_0042 => 0,                  // BLACKNESS
        0x00ff_0062 => 0xff_ffff,          // WHITENESS
        0x00aa_0029 => d,                  // NOP
        0x00b8_074a => (s & p) | (!s & d), // PSDPxax: the source picks the brush
        0x00e2_0746 => (s & d) | (!s & p), // DSPDxax
        _ => s,
    }
}

fn uses_source(rop: u32) -> bool {
    !matches!(
        rop,
        0x00f0_0021 | 0x005a_0049 | 0x0055_0009 | 0x42 | 0x00ff_0062 | 0x00aa_0029
    )
}

/// Blit `src` (a bitmap, its region `sr`) onto `dst`'s DC region `dr` (device), stretched.
fn blit(
    m: Mem,
    ds: &DcState,
    db: &Bitmap,
    dr: [i32; 4],
    src: Option<(&Bitmap, [i32; 4])>,
    rop: u32,
) {
    let [dx, dy, dw, dh] = dr;
    if dw == 0 || dh == 0 {
        return;
    }
    let pat = brush_rgb(ds.brush, &db.palette).unwrap_or(0);
    for j in 0..dh.abs() {
        for i in 0..dw.abs() {
            let (x, y) = (
                dx + if dw < 0 { -1 - i } else { i },
                dy + if dh < 0 { -1 - j } else { j },
            );
            if clipped(ds, db, x, y) {
                continue;
            }
            let s = match src {
                Some((sb, [sx, sy, sw, sh])) => {
                    let u = sx + (i64::from(i) * i64::from(sw) / i64::from(dw.abs())) as i32;
                    let v = sy + (i64::from(j) * i64::from(sh) / i64::from(dh.abs())) as i32;
                    sb.get(m, u, v)
                }
                None => 0,
            };
            let d = if matches!(
                rop,
                0x00cc_0020 | 0x00f0_0021 | 0x42 | 0x00ff_0062 | 0x0033_0008
            ) {
                0
            } else {
                db.get(m, x, y)
            };
            db.put(m, x, y, rop3(rop, s, d, pat) & 0xff_ffff);
        }
    }
}

fn bitblt(c: &mut Cpu, dst: u32, d: [i32; 4], src: u32, s: [i32; 4], rop: u32) -> bool {
    let m = c.mem();
    if rc_runtime::host::env("RC_TRACE").is_some_and(|t| t.contains("gdi")) {
        let desc = |dc: u32| {
            target(dc).map(|(_, b)| format!("{}x{}x{} bits {:#x}", b.w, b.h, b.bpp, b.bits))
        };
        rc_runtime::log!(
            "[gdi] blt {dst:#x} {d:?} ({:?}) <- {src:#x} {s:?} ({:?}) rop {rop:#x}",
            desc(dst),
            desc(src)
        );
    }
    let Some((ds, db)) = target(dst) else {
        return dc_state(dst).is_some(); // a window's DC: nothing to draw into
    };
    let (x0, y0) = to_device(&ds, d[0], d[1]);
    let (x1, y1) = to_device(&ds, d[0] + d[2], d[1] + d[3]);
    let dr = [x0, y0, x1 - x0, y1 - y0];
    if !uses_source(rop) {
        blit(m, &ds, &db, dr, None, rop);
        return true;
    }
    let Some((ss, sb)) = target(src) else {
        return false;
    };
    let (u0, v0) = to_device(&ss, s[0], s[1]);
    let (u1, v1) = to_device(&ss, s[0] + s[2], s[1] + s[3]);
    blit(
        m,
        &ds,
        &db,
        dr,
        Some((&sb, [u0, v0, u1 - u0, v1 - v0])),
        rop,
    );
    if rc_runtime::host::env("RC_TRACE").is_some_and(|t| t.contains("gdi")) {
        let row = |b: &Bitmap, y: i32| {
            (0..b.w.min(8))
                .map(|x| format!("{:06x}", b.get(m, x, y)))
                .collect::<Vec<_>>()
                .join(" ")
        };
        rc_runtime::log!(
            "[gdi]   src row 5: {} | dst row 5: {} | src palette {:x?}",
            row(&sb, 5),
            row(&db, 5),
            &sb.palette[..sb.palette.len().min(4)]
        );
    }
    true
}

fn BitBlt(c: &mut Cpu) {
    let a: Vec<u32> = (0..9).map(|i| arg(c, i)).collect();
    let (w, h) = (a[3] as i32, a[4] as i32);
    let ok = bitblt(
        c,
        a[0],
        [a[1] as i32, a[2] as i32, w, h],
        a[5],
        [a[6] as i32, a[7] as i32, w, h],
        a[8],
    );
    ret_stdcall(c, u32::from(ok), 9);
}

fn StretchBlt(c: &mut Cpu) {
    let a: Vec<u32> = (0..11).map(|i| arg(c, i)).collect();
    let ok = bitblt(
        c,
        a[0],
        [a[1] as i32, a[2] as i32, a[3] as i32, a[4] as i32],
        a[5],
        [a[6] as i32, a[7] as i32, a[8] as i32, a[9] as i32],
        a[10],
    );
    ret_stdcall(c, u32::from(ok), 11);
}

fn PatBlt(c: &mut Cpu) {
    let a: Vec<u32> = (0..6).map(|i| arg(c, i)).collect();
    let ok = bitblt(
        c,
        a[0],
        [a[1] as i32, a[2] as i32, a[3] as i32, a[4] as i32],
        0,
        [0; 4],
        a[5],
    );
    ret_stdcall(c, u32::from(ok), 6);
}

/// `StretchDIBits(dc, xd, yd, wd, hd, xs, ys, ws, hs, bits, bmi, usage, rop)`: the source in
/// guest memory with a BITMAPINFO (rows from the bottom unless the height is negative).
fn StretchDIBits(c: &mut Cpu) {
    let m = c.mem();
    let a: Vec<u32> = (0..13).map(|i| arg(c, i)).collect();
    let Some(mut sb) = bitmap_from_info(m, a[10], false) else {
        return ret_stdcall(c, 0, 13);
    };
    sb.bits = a[9];
    let Some((ds, db)) = target(a[0]) else {
        return ret_stdcall(c, a[8], 13);
    };
    let (x0, y0) = to_device(&ds, a[1] as i32, a[2] as i32);
    let (x1, y1) = to_device(&ds, (a[1] + a[3]) as i32, (a[2] + a[4]) as i32);
    // The source rectangle counts from the bottom-left for a bottom-up DIB.
    let (sx, sw, sh) = (a[5] as i32, a[7] as i32, a[8] as i32);
    let sy = if sb.top_down {
        a[6] as i32
    } else {
        sb.h - a[6] as i32 - sh
    };
    blit(
        m,
        &ds,
        &db,
        [x0, y0, x1 - x0, y1 - y0],
        Some((&sb, [sx, sy, sw, sh])),
        a[12],
    );
    ret_stdcall(c, sh as u32, 13);
}

// --- drawing ---------------------------------------------------------------------------------------------------

fn MoveToEx(c: &mut Cpu) {
    let (dc, x, y, old) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32, arg(c, 3));
    let v = with_dc(dc, |d| std::mem::replace(&mut d.state.pos, (x, y))).unwrap_or((0, 0));
    put_point(c.mem(), old, v);
    ret_stdcall(c, 1, 4);
}

fn GetCurrentPositionEx(c: &mut Cpu) {
    let v = dc_state(arg(c, 0)).map_or((0, 0), |s| s.pos);
    put_point(c.mem(), arg(c, 1), v);
    ret_stdcall(c, 1, 2);
}

fn line_to(m: Mem, dc: u32, x: i32, y: i32) {
    let from = with_dc(dc, |d| std::mem::replace(&mut d.state.pos, (x, y)));
    if let (Some(from), Some((s, b))) = (from, target(dc)) {
        if let Some(rgb) = pen_rgb(s.pen, &b.palette) {
            line_device(
                m,
                &s,
                &b,
                to_device(&s, from.0, from.1),
                to_device(&s, x, y),
                rgb,
            );
        }
    }
}

fn LineTo(c: &mut Cpu) {
    let (dc, x, y) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32);
    line_to(c.mem(), dc, x, y);
    ret_stdcall(c, 1, 3);
}

fn PolylineTo(c: &mut Cpu) {
    let m = c.mem();
    let (dc, p, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    for i in 0..n {
        line_to(
            m,
            dc,
            m.ld32(p + 8 * i) as i32,
            m.ld32(p + 8 * i + 4) as i32,
        );
    }
    ret_stdcall(c, 1, 3);
}

/// Bézier curves drawn as their control polygon.
fn PolyBezierTo(c: &mut Cpu) {
    PolylineTo(c)
}

fn PolyDraw(c: &mut Cpu) {
    let m = c.mem();
    let (dc, p, n) = (arg(c, 0), arg(c, 1), arg(c, 3));
    for i in 0..n {
        line_to(
            m,
            dc,
            m.ld32(p + 8 * i) as i32,
            m.ld32(p + 8 * i + 4) as i32,
        );
    }
    ret_stdcall(c, 1, 4);
}

fn ArcTo(c: &mut Cpu) {
    ret_stdcall(c, 1, 9);
}

fn Rectangle(c: &mut Cpu) {
    let m = c.mem();
    let (dc, l, t, r, b) = (
        arg(c, 0),
        arg(c, 1) as i32,
        arg(c, 2) as i32,
        arg(c, 3) as i32,
        arg(c, 4) as i32,
    );
    if let Some((s, bm)) = target(dc) {
        let (x0, y0) = to_device(&s, l, t);
        let (x1, y1) = to_device(&s, r, b);
        if let Some(rgb) = brush_rgb(s.brush, &bm.palette) {
            fill_device(m, &s, &bm, [x0 + 1, y0 + 1, x1 - 1, y1 - 1], rgb);
        }
        if let Some(rgb) = pen_rgb(s.pen, &bm.palette) {
            fill_device(m, &s, &bm, [x0, y0, x1, y0 + 1], rgb);
            fill_device(m, &s, &bm, [x0, y1 - 1, x1, y1], rgb);
            fill_device(m, &s, &bm, [x0, y0, x0 + 1, y1], rgb);
            fill_device(m, &s, &bm, [x1 - 1, y0, x1, y1], rgb);
        }
    }
    ret_stdcall(c, 1, 5);
}

fn Polygon(c: &mut Cpu) {
    let m = c.mem();
    let (dc, p, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    if let Some((s, b)) = target(dc) {
        let pts: Vec<(i32, i32)> = (0..n)
            .map(|i| to_device(&s, m.ld32(p + 8 * i) as i32, m.ld32(p + 8 * i + 4) as i32))
            .collect();
        if let Some(rgb) = brush_rgb(s.brush, &b.palette) {
            fill_polygon(m, &s, &b, &pts, rgb, s.poly_fill == 2);
        }
        if let Some(rgb) = pen_rgb(s.pen, &b.palette) {
            for i in 0..pts.len() {
                line_device(m, &s, &b, pts[i], pts[(i + 1) % pts.len()], rgb);
            }
        }
    }
    ret_stdcall(c, 1, 3);
}

fn TextOutA(c: &mut Cpu) {
    let m = c.mem();
    let (dc, x, y, s, n) = (
        arg(c, 0),
        arg(c, 1) as i32,
        arg(c, 2) as i32,
        arg(c, 3),
        arg(c, 4),
    );
    let text = m.cstr(s, n as usize);
    let text = &text[..text.len().min(n as usize)];
    let mut full = vec![0u8; n as usize];
    m.read(s, &mut full);
    let _ = text;
    draw_text(m, dc, x, y, &full, None);
    ret_stdcall(c, 1, 5);
}

/// `ExtTextOutA(dc, x, y, options, rect, text, n, dx)`: ETO_OPAQUE fills the rectangle,
/// ETO_CLIPPED clips to it (as the fill does).
fn ExtTextOutA(c: &mut Cpu) {
    let m = c.mem();
    let (dc, x, y, opt, r, s, n) = (
        arg(c, 0),
        arg(c, 1) as i32,
        arg(c, 2) as i32,
        arg(c, 3),
        arg(c, 4),
        arg(c, 5),
        arg(c, 6),
    );
    let mut text = vec![0u8; n as usize];
    m.read(s, &mut text);
    let cell = if opt & 2 != 0 && r != 0 {
        dc_state(dc).map(|st| {
            let (l, t) = to_device(&st, m.ld32(r) as i32, m.ld32(r + 4) as i32);
            let (rr, b) = to_device(&st, m.ld32(r + 8) as i32, m.ld32(r + 12) as i32);
            [l, t, rr, b]
        })
    } else {
        None
    };
    let saved_mode = if cell.is_some() {
        with_dc(dc, |d| std::mem::replace(&mut d.state.bk_mode, 1))
    } else {
        None
    };
    draw_text(m, dc, x, y, &text, cell);
    if let Some(mode) = saved_mode {
        with_dc(dc, |d| d.state.bk_mode = mode);
    }
    ret_stdcall(c, 1, 8);
}

fn GetTextExtentPoint32A(c: &mut Cpu) {
    let m = c.mem();
    let (dc, s, n, out) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let mut text = vec![0u8; n as usize];
    m.read(s, &mut text);
    let (w, h) = text_extent(dc, &text);
    put_point(m, out, (w, h));
    ret_stdcall(c, 1, 4);
}

fn GetTextMetricsA(c: &mut Cpu) {
    text_metrics(c.mem(), arg(c, 0), arg(c, 1));
    ret_stdcall(c, 1, 2);
}

fn GetCharWidthA(c: &mut Cpu) {
    let m = c.mem();
    let (dc, first, last, out) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    for (i, ch) in (first..=last).enumerate() {
        let (w, _) = text_extent(dc, &[ch as u8]);
        m.st32(out + 4 * i as u32, w as u32);
    }
    ret_stdcall(c, 1, 4);
}

// --- regions and clipping ---------------------------------------------------------------------------------------

fn rect_at(m: Mem, p: u32) -> [i32; 4] {
    [
        m.ld32(p) as i32,
        m.ld32(p + 4) as i32,
        m.ld32(p + 8) as i32,
        m.ld32(p + 12) as i32,
    ]
}

fn CreateRectRgn(c: &mut Cpu) {
    let r = [
        arg(c, 0) as i32,
        arg(c, 1) as i32,
        arg(c, 2) as i32,
        arg(c, 3) as i32,
    ];
    let h = insert(Obj::Region(r));
    ret_stdcall(c, h, 4);
}

fn CreateRectRgnIndirect(c: &mut Cpu) {
    let r = rect_at(c.mem(), arg(c, 0));
    let h = insert(Obj::Region(r));
    ret_stdcall(c, h, 1);
}

fn SetRectRgn(c: &mut Cpu) {
    let h = arg(c, 0);
    let r = [
        arg(c, 1) as i32,
        arg(c, 2) as i32,
        arg(c, 3) as i32,
        arg(c, 4) as i32,
    ];
    if let Some(Obj::Region(x)) = st().objects.get_mut(&h) {
        *x = r;
    }
    ret_stdcall(c, 1, 5);
}

fn OffsetRgn(c: &mut Cpu) {
    let (h, dx, dy) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32);
    if let Some(Obj::Region(r)) = st().objects.get_mut(&h) {
        *r = [r[0] + dx, r[1] + dy, r[2] + dx, r[3] + dy];
    }
    ret_stdcall(c, 2, 3);
}

/// Rectangular regions only: the bounds of the result (RGN_AND intersects).
fn CombineRgn(c: &mut Cpu) {
    let (dst, a, b, mode) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let mut s = st();
    let get = |h: u32| match s.objects.get(&h) {
        Some(Obj::Region(r)) => Some(*r),
        _ => None,
    };
    let (ra, rb) = (get(a), get(b));
    let r = match (ra, rb, mode) {
        (Some(x), Some(y), 1) => [
            x[0].max(y[0]),
            x[1].max(y[1]),
            x[2].min(y[2]),
            x[3].min(y[3]),
        ],
        (Some(x), Some(y), _) => [
            x[0].min(y[0]),
            x[1].min(y[1]),
            x[2].max(y[2]),
            x[3].max(y[3]),
        ],
        (Some(x), None, _) => x,
        _ => [0; 4],
    };
    if let Some(Obj::Region(d)) = s.objects.get_mut(&dst) {
        *d = r;
    }
    drop(s);
    let empty = r[2] <= r[0] || r[3] <= r[1];
    ret_stdcall(c, if empty { 1 } else { 2 }, 4);
}

fn set_clip(dc: u32, r: Option<[i32; 4]>) -> u32 {
    with_dc(dc, |d| {
        d.state.clip = r;
    });
    if r.is_some() {
        2
    } else {
        1
    }
}

fn SelectClipRgn(c: &mut Cpu) {
    let (dc, h) = (arg(c, 0), arg(c, 1));
    let r = match st().objects.get(&h) {
        Some(Obj::Region(r)) => Some(*r),
        _ => None,
    };
    let v = set_clip(dc, r);
    ret_stdcall(c, v, 2);
}

fn ExtSelectClipRgn(c: &mut Cpu) {
    let (dc, h) = (arg(c, 0), arg(c, 1));
    let r = match st().objects.get(&h) {
        Some(Obj::Region(r)) => Some(*r),
        _ => None,
    };
    let v = set_clip(dc, r);
    ret_stdcall(c, v, 3);
}

fn IntersectClipRect(c: &mut Cpu) {
    let dc = arg(c, 0);
    let mut r = [
        arg(c, 1) as i32,
        arg(c, 2) as i32,
        arg(c, 3) as i32,
        arg(c, 4) as i32,
    ];
    if let Some(s) = dc_state(dc) {
        let (l, t) = to_device(&s, r[0], r[1]);
        let (rr, b) = to_device(&s, r[2], r[3]);
        r = [l, t, rr, b];
        if let Some(o) = s.clip {
            r = [
                r[0].max(o[0]),
                r[1].max(o[1]),
                r[2].min(o[2]),
                r[3].min(o[3]),
            ];
        }
    }
    let v = set_clip(dc, Some(r));
    ret_stdcall(c, v, 5);
}

fn ExcludeClipRect(c: &mut Cpu) {
    ret_stdcall(c, 3, 5); // COMPLEXREGION: not modelled
}

fn OffsetClipRgn(c: &mut Cpu) {
    let (dc, dx, dy) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32);
    with_dc(dc, |d| {
        if let Some(r) = d.state.clip.as_mut() {
            *r = [r[0] + dx, r[1] + dy, r[2] + dx, r[3] + dy];
        }
    });
    ret_stdcall(c, 2, 3);
}

fn GetClipBox(c: &mut Cpu) {
    let m = c.mem();
    let (dc, out) = (arg(c, 0), arg(c, 1));
    let s = dc_state(dc);
    let size = target(dc).map_or((1024, 768), |(_, b)| (b.w, b.h));
    let r = s.and_then(|s| s.clip).unwrap_or([0, 0, size.0, size.1]);
    for (i, v) in r.iter().enumerate() {
        m.st32(out + 4 * i as u32, *v as u32);
    }
    ret_stdcall(c, 2, 2); // SIMPLEREGION
}

fn GetClipRgn(c: &mut Cpu) {
    ret_stdcall(c, 0, 2);
}

fn SelectClipPath(c: &mut Cpu) {
    ret_stdcall(c, 0, 2);
}

fn RectVisible(c: &mut Cpu) {
    ret_stdcall(c, 1, 2);
}

fn PtVisible(c: &mut Cpu) {
    ret_stdcall(c, 1, 3);
}

// --- printing and metafiles: refused --------------------------------------------------------------------------------

fn fail(c: &mut Cpu, args: u32) {
    ret_stdcall(c, 0, args);
}

fn CreateMetaFileA(c: &mut Cpu) {
    fail(c, 1)
}
fn CloseMetaFile(c: &mut Cpu) {
    fail(c, 1)
}
fn CopyMetaFileA(c: &mut Cpu) {
    fail(c, 2)
}
fn DeleteMetaFile(c: &mut Cpu) {
    fail(c, 1)
}
fn PlayMetaFile(c: &mut Cpu) {
    fail(c, 2)
}
fn EnumMetaFile(c: &mut Cpu) {
    fail(c, 4)
}
fn PlayMetaFileRecord(c: &mut Cpu) {
    fail(c, 4)
}
fn StartDocA(c: &mut Cpu) {
    ret_stdcall(c, u32::MAX, 2)
}
fn StartPage(c: &mut Cpu) {
    fail(c, 1)
}
fn EndPage(c: &mut Cpu) {
    fail(c, 1)
}
fn EndDoc(c: &mut Cpu) {
    fail(c, 1)
}
fn AbortDoc(c: &mut Cpu) {
    fail(c, 1)
}
fn SetAbortProc(c: &mut Cpu) {
    fail(c, 2)
}

macro_rules! table {
    ($($f:ident),* $(,)?) => {
        &[$((stringify!($f), $f as rc_runtime::dispatch::GuestFn)),*]
    };
}

pub fn register() {
    imports::register(
        "gdi32.dll",
        table![
            CreateCompatibleDC,
            CreateDCA,
            DeleteDC,
            SaveDC,
            RestoreDC,
            SelectObject,
            SelectPalette,
            RealizePalette,
            UnrealizeObject,
            DeleteObject,
            GetStockObject,
            GetObjectType,
            GetObjectA,
            GetTextColor,
            SetTextColor,
            GetBkColor,
            SetBkColor,
            GetBkMode,
            SetBkMode,
            GetTextAlign,
            SetTextAlign,
            GetROP2,
            SetROP2,
            GetMapMode,
            SetMapMode,
            GetStretchBltMode,
            SetStretchBltMode,
            GetPolyFillMode,
            SetPolyFillMode,
            SetTextCharacterExtra,
            SetTextJustification,
            SetMapperFlags,
            SetArcDirection,
            SetColorAdjustment,
            GetWindowOrgEx,
            SetWindowOrgEx,
            GetViewportOrgEx,
            SetViewportOrgEx,
            GetWindowExtEx,
            SetWindowExtEx,
            GetViewportExtEx,
            SetViewportExtEx,
            OffsetWindowOrgEx,
            OffsetViewportOrgEx,
            ScaleWindowExtEx,
            ScaleViewportExtEx,
            SetBrushOrgEx,
            LPtoDP,
            DPtoLP,
            GetDeviceCaps,
            Escape,
            CreatePen,
            ExtCreatePen,
            CreateSolidBrush,
            CreateHatchBrush,
            CreatePatternBrush,
            CreateDIBPatternBrushPt,
            CreateFontIndirectA,
            CreateFontA,
            GetTextFaceA,
            EnumFontFamiliesA,
            CreatePalette,
            GetPaletteEntries,
            GetSystemPaletteEntries,
            GetNearestColor,
            CreateDIBSection,
            CreateCompatibleBitmap,
            CreateBitmap,
            GetPixel,
            SetPixel,
            BitBlt,
            StretchBlt,
            PatBlt,
            StretchDIBits,
            MoveToEx,
            GetCurrentPositionEx,
            LineTo,
            PolylineTo,
            PolyBezierTo,
            PolyDraw,
            ArcTo,
            Rectangle,
            Polygon,
            TextOutA,
            ExtTextOutA,
            GetTextExtentPoint32A,
            GetTextMetricsA,
            GetCharWidthA,
            CreateRectRgn,
            CreateRectRgnIndirect,
            SetRectRgn,
            OffsetRgn,
            CombineRgn,
            SelectClipRgn,
            ExtSelectClipRgn,
            IntersectClipRect,
            ExcludeClipRect,
            OffsetClipRgn,
            GetClipBox,
            GetClipRgn,
            SelectClipPath,
            RectVisible,
            PtVisible,
            CreateMetaFileA,
            CloseMetaFile,
            CopyMetaFileA,
            DeleteMetaFile,
            PlayMetaFile,
            EnumMetaFile,
            PlayMetaFileRecord,
            StartDocA,
            StartPage,
            EndPage,
            EndDoc,
            AbortDoc,
            SetAbortProc,
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_and_masks() {
        assert_eq!(rgb_of(0x0000_00ff, &[]), 0x00ff_0000);
        assert_eq!(colorref(0x0012_3456), 0x0056_3412);
        assert_eq!(rgb_of(0x0100_0001, &[0, 0x00ab_cdef]), 0x00ab_cdef);
        assert_eq!(mask_put(0xff, 0xf800), 0xf800);
        assert_eq!(mask_put(0xff, 0x07e0), 0x07e0);
        assert_eq!(mask_get(0xf800, 0xf800), 0xff);
        assert_eq!(mask_get(0, 0xf800), 0);
        assert_eq!(rop3(0x00cc_0020, 5, 7, 9), 5);
        assert_eq!(rop3(0x0088_00c6, 0b1100, 0b1010, 0), 0b1000);
    }

    #[test]
    fn text_has_a_size() {
        let f = default_font();
        let face = face(&f);
        assert!(face.ascent > 8 && face.ascent < 16, "{}", face.ascent);
        assert!(advance(&face, 'W') > advance(&face, 'i'));
    }
}
