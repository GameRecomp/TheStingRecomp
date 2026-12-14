// SPDX-License-Identifier: MIT
//! A document (PDF) shown over the game, as a video is: the caller's thread shows it until the
//! player closes it, the game waits. Its pages lie below each other; they are scrolled, moved and
//! zoomed with
//!
//! | | move | zoom | page | close |
//! |---|---|---|---|---|
//! | mouse | wheel, dragging, the scroll bar | Ctrl and wheel, + and - on the screen | | × on the screen |
//! | touchpad | two fingers | pinch (in a browser) | | |
//! | keyboard | arrows | +, -, 0 | Page Up, Page Down, Home, End | Escape |
//! | gamepad | stick, directional buttons | L2, R2 | L1, R1 | circle, start |
//! | fingers | one (it runs on), the scroll bar's thumb | two, a double tap, + and - | | × |
//!
//! The page's number is at the bottom right. Pages are drawn by `hayro`, in plain Rust.

mod draw;
mod pages;
mod view;

use pages::Pages;
use view::View;

/// The picture's size for an output (window) of `size` pixels: its own, within `MOST` pixels.
fn picture_size((w, h): (u32, u32)) -> (u32, u32) {
    const MOST: f32 = if cfg!(any(target_family = "wasm", target_os = "horizon")) {
        4e6
    } else {
        8.4e6
    };
    if w == 0 || h == 0 {
        return (1280, 960);
    }
    let s = (MOST / (w as f32 * h as f32)).sqrt().min(1.0);
    (
        ((w as f32 * s) as u32).max(64),
        ((h as f32 * s) as u32).max(64),
    )
}

/// What the viewer needs of the game's side.
pub trait Host {
    /// Milliseconds, from any start.
    fn now(&mut self) -> f64;
    /// After a frame handed over.
    fn shown(&mut self);
    /// Nothing new to show: wait a little.
    fn idle(&mut self);
    /// Show a frame each time, also the same one again (scripted runs count them).
    fn always(&self) -> bool {
        false
    }
}

/// Show the document in `data` until it is closed; false if it is none. `font` is a TrueType
/// face with the digits. The buttons look like those of the game's windows.
pub fn show(data: Vec<u8>, font: &[u8], host: &mut dyn Host) -> bool {
    let Some(mut pages) = Pages::open(data) else {
        return false;
    };
    let output = rc_platform::render::output;
    let mut size = picture_size(output());
    let mut view = View::new(&pages.sizes, size.0, size.1);
    rc_platform::capture::set(true);
    // The game's own pointer, as large on the screen as there.
    rc_platform::cursor::set_hold(true);
    let mut last = host.now();
    let always = host.always();
    while !view.closed() {
        let now = host.now();
        let ms = (now - last).clamp(0.0, 100.0) as f32;
        last = now;
        for i in rc_platform::capture::take() {
            // The wheel and the mouse are used: the hardware pointer stays.
            match i {
                rc_platform::Input::Key { .. } => rc_platform::cursor::key_used(),
                rc_platform::Input::Cursor { .. } | rc_platform::Input::Scroll { .. } => {
                    rc_platform::cursor::mouse_used();
                }
                _ => {}
            }
            view.input(i);
        }
        view.tick(ms);
        let want = picture_size(output());
        if want != size {
            size = want;
            view.resize(size.0, size.1);
        }
        let came = pages.work(&view);
        if view.take_changed() || came || always {
            let f = draw::frame(&view, &pages, size, font);
            rc_platform::submit_frame_scaled(size, f.width, f.height, f.rgba);
            host.shown();
        } else {
            host.idle();
        }
    }
    rc_platform::cursor::set_hold(false);
    rc_platform::capture::set(false);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use rc_platform::Input;

    /// A document of pages 200 x 300 points, each wholly in its colour.
    fn document(colours: &[&str]) -> Vec<u8> {
        let mut objects = vec!["<< /Type /Catalog /Pages 2 0 R >>".to_string()];
        let kids: Vec<String> = (0..colours.len())
            .map(|i| format!("{} 0 R", 3 + 2 * i))
            .collect();
        objects.push(format!(
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            kids.len(),
            kids.join(" ")
        ));
        for (i, c) in colours.iter().enumerate() {
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents {} 0 R >>",
                4 + 2 * i
            ));
            let draw = format!("{c} rg 0 0 200 300 re f");
            objects.push(format!(
                "<< /Length {} >>\nstream\n{draw}\nendstream",
                draw.len()
            ));
        }
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut at = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            at.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).into_bytes());
        }
        let table = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", at.len() + 1).into_bytes());
        for a in &at {
            out.extend(format!("{a:010} 00000 n \n").into_bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
                at.len() + 1
            )
            .into_bytes(),
        );
        out
    }

    /// A player who looks, turns the page, looks again and closes: each once nothing new has been
    /// shown for a while, and the page is there (on a busy machine its drawing takes longer).
    #[derive(Default)]
    struct Player {
        frames: u32,
        idle: u32,
        seen: Vec<[u8; 3]>,
        started: Option<std::time::Instant>,
    }

    impl Host for Player {
        fn now(&mut self) -> f64 {
            let t = *self.started.get_or_insert_with(std::time::Instant::now);
            assert!(t.elapsed().as_secs() < 120, "still open");
            t.elapsed().as_secs_f64() * 1000.0
        }

        fn shown(&mut self) {
            self.frames += 1;
            self.idle = 0;
        }

        fn idle(&mut self) {
            std::thread::sleep(std::time::Duration::from_millis(2));
            self.idle += 1;
            if self.idle < 60 {
                return;
            }
            let f = rc_platform::latest_frame();
            let at = 4 * (f.height / 2 * f.width + f.width / 2) as usize;
            if f.rgba[at..at + 4] == draw::PAPER {
                return;
            }
            self.seen.push([f.rgba[at], f.rgba[at + 1], f.rgba[at + 2]]);
            self.idle = 0;
            let (scan, vk) = if self.seen.len() < 3 {
                (0xd1, 0x22)
            } else {
                (0x01, 0x1b)
            };
            let down = true;
            rc_platform::input(Input::Key { scan, vk, down });
        }
    }

    #[test]
    fn a_document_is_read_and_closed() {
        let mut p = Player::default();
        assert!(show(
            document(&["1 0 0", "0 1 0", "0 0 1"]),
            include_bytes!("../../assets/fonts/DejaVuSans.ttf"),
            &mut p
        ));
        assert_eq!(p.seen, [[255, 0, 0], [0, 255, 0], [0, 0, 255]]);
        assert!(p.frames > 3, "the pages slide");
        assert!(!rc_platform::capture::on());
        assert!(!show(b"no document".to_vec(), &[], &mut p));
        assert!(!rc_platform::capture::on());
    }
}
