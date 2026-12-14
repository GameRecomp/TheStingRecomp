// SPDX-License-Identifier: MIT
//! The document's pages as pixels, made in the size they are shown in: on a thread of their own
//! (in a browser, which has none here, between two frames), so moving never waits for them. Until a
//! page is ready in its size it is shown in the one it was made in before, or empty.

use crate::view::View;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{RenderCache, RenderSettings};
use std::collections::BTreeMap;

/// A page's pixels: RGBA8, opaque.
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The most pixels a page is made in (beyond, it is enlarged), and the most of one made ahead.
const MOST: f32 = if cfg!(any(
    target_family = "wasm",
    target_os = "android",
    target_os = "ios",
    target_os = "horizon"
)) {
    10e6
} else {
    20e6
};
const AHEAD: f32 = 4e6;

/// A page to make: which, its size in pixels.
type Wish = (usize, u32, u32);

/// The pages' sizes (points).
fn sizes(pdf: &Pdf) -> Vec<(f32, f32)> {
    pdf.pages().iter().map(|p| p.render_dimensions()).collect()
}

fn make(pdf: &Pdf, (page, width, height): Wish) -> Option<Raster> {
    let pages = pdf.pages();
    let page = pages.get(page)?;
    let (w, h) = page.render_dimensions();
    let cache = RenderCache::new();
    let picture = hayro::render(
        page,
        &cache,
        &InterpreterSettings::default(),
        &RenderSettings {
            x_scale: width as f32 / w,
            y_scale: height as f32 / h,
            width: u16::try_from(width).ok(),
            height: u16::try_from(height).ok(),
            bg_color: WHITE,
        },
    );
    Some(Raster {
        width: u32::from(picture.width()),
        height: u32::from(picture.height()),
        rgba: picture.data_as_u8_slice().to_vec(),
    })
}

#[cfg(not(target_family = "wasm"))]
mod maker {
    use super::{make, Pdf, Raster, Wish};
    use std::sync::{Arc, Condvar, Mutex};

    #[derive(Default)]
    struct Desk {
        wish: Option<Wish>,
        done: Vec<(Wish, Option<Raster>)>,
        closed: bool,
    }

    /// The thread that makes pages: the latest wish first.
    pub struct Maker(Arc<(Mutex<Desk>, Condvar)>);

    impl Maker {
        pub fn new(pdf: Pdf) -> Maker {
            let desk = Arc::new((Mutex::new(Desk::default()), Condvar::new()));
            let there = desk.clone();
            std::thread::Builder::new()
                .name("pages".into())
                .stack_size(16 << 20)
                .spawn(move || loop {
                    let wish = {
                        let (m, c) = &*there;
                        let mut d = m.lock().expect("pages");
                        loop {
                            if d.closed {
                                return;
                            }
                            if let Some(w) = d.wish.take() {
                                break w;
                            }
                            d = c.wait(d).expect("pages");
                        }
                    };
                    // A page that cannot be drawn stays empty, the others are shown.
                    let made =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(&pdf, wish)))
                            .ok()
                            .flatten();
                    there.0.lock().expect("pages").done.push((wish, made));
                })
                .expect("the pages' thread");
            Maker(desk)
        }

        pub fn wish(&mut self, w: Wish) {
            self.0 .0.lock().expect("pages").wish = Some(w);
            self.0 .1.notify_one();
        }

        pub fn done(&mut self) -> Vec<(Wish, Option<Raster>)> {
            std::mem::take(&mut self.0 .0.lock().expect("pages").done)
        }
    }

    impl Drop for Maker {
        fn drop(&mut self) {
            self.0 .0.lock().expect("pages").closed = true;
            self.0 .1.notify_one();
        }
    }
}

#[cfg(target_family = "wasm")]
mod maker {
    use super::{make, Pdf, Raster, Wish};

    /// Without threads: a page is made when it is asked for.
    pub struct Maker(Pdf, Vec<(Wish, Option<Raster>)>);

    impl Maker {
        pub fn new(pdf: Pdf) -> Maker {
            Maker(pdf, Vec::new())
        }

        pub fn wish(&mut self, w: Wish) {
            let made = make(&self.0, w);
            self.1.push((w, made));
        }

        pub fn done(&mut self) -> Vec<(Wish, Option<Raster>)> {
            std::mem::take(&mut self.1)
        }
    }
}

pub struct Pages {
    pub sizes: Vec<(f32, f32)>,
    maker: maker::Maker,
    made: BTreeMap<usize, (Wish, Option<Raster>)>,
    asked: Option<Wish>,
}

impl Pages {
    /// The document in `data`; `None` if it is none.
    pub fn open(data: Vec<u8>) -> Option<Pages> {
        let pdf = Pdf::new(data).ok()?;
        let sizes = sizes(&pdf);
        (!sizes.is_empty()).then(|| Pages {
            sizes,
            maker: maker::Maker::new(pdf),
            made: BTreeMap::new(),
            asked: None,
        })
    }

    pub fn get(&self, page: usize) -> Option<&Raster> {
        self.made.get(&page)?.1.as_ref()
    }

    /// The page to make next: those on the screen that are not there in their size, the one in
    /// the middle first (while the zoom changes only those not there at all), then those before
    /// and after.
    fn next(&self, v: &View) -> Option<Wish> {
        let wish = |page: usize, most: f32| -> Wish {
            let p = v.on_screen(page);
            let s = (most / (p.w * p.h)).sqrt().min(1.0);
            (
                page,
                ((p.w * s).round() as u32).clamp(1, 16000),
                ((p.h * s).round() as u32).clamp(1, 16000),
            )
        };
        let missing = |&(page, w, h): &Wish| match self.made.get(&page) {
            Some((have, _)) => *have != (page, w, h) && !v.zooming(),
            None => true,
        };
        let seen = v.visible();
        let middle = v.page();
        let mut on: Vec<usize> = seen.clone().collect();
        on.sort_by_key(|p| p.abs_diff(middle));
        if let Some(w) = on.into_iter().map(|p| wish(p, MOST)).find(missing) {
            return Some(w);
        }
        if v.zooming() {
            return None;
        }
        [Some(seen.end), seen.start.checked_sub(1)]
            .into_iter()
            .flatten()
            .filter(|&p| p < v.pages())
            .map(|p| wish(p, AHEAD))
            .find(missing)
    }

    /// Take what is made, ask for what is missing, and drop what is far away; whether a page came.
    pub fn work(&mut self, v: &View) -> bool {
        let done = self.maker.done();
        let came = !done.is_empty();
        for (wish, raster) in done {
            if self.asked == Some(wish) {
                self.asked = None;
            }
            self.made.insert(wish.0, (wish, raster));
        }
        let seen = v.visible();
        let (first, last) = (seen.start.saturating_sub(2), seen.end + 2);
        self.made.retain(|p, _| (first..last).contains(p));
        if let Some(w) = self.next(v).filter(|w| self.asked != Some(*w)) {
            self.asked = Some(w);
            self.maker.wish(w);
        }
        came
    }
}
