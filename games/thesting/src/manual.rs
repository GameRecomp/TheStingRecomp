// SPDX-License-Identifier: MIT
//! The game's manual, an entry of ours on the options menu's main page (`information` makes it):
//! the German and the Polish CD hold one as a PDF beside the game, the Hungarian one's installer
//! brings it. Shown over the game by `rc_viewer`. A release without one has no such entry.

use super::*;
use std::path::PathBuf;

/// Where a release has its manual: the converter puts it there from the CD (`game.toml`, `from_cd`),
/// or the installer.
const FILES: [&str; 2] = ["Manual.pdf", "Manual\\A Nagy Balhe!.pdf"];

const FACE: &[u8] = include_bytes!("../../../assets/fonts/DejaVuSans-Bold.ttf");

/// The entry's text.
pub const LABELS: Labels = [
    ("de", b"Handbuch"),
    ("en", b"Manual"),
    ("fr", b"Manuel"),
    ("es", b"Manual"),
    ("pl", b"Instrukcja"),
    ("hu", b"K\xe9zik\xf6nyv"),
    ("ru", b"\xd0\xf3\xea\xee\xe2\xee\xe4\xf1\xf2\xe2\xee"),
];

/// The manual, if this release has one.
pub fn file() -> Option<PathBuf> {
    FILES
        .iter()
        .find_map(|f| rc_runtime::vfs::host_path(&format!("{}\\{f}", rc_runtime::vfs::GAME_ROOT)))
}

struct Game<'a>(&'a mut Cpu);

impl rc_viewer::Host for Game<'_> {
    fn now(&mut self) -> f64 {
        rc_runtime::clock::ticks_ns() as f64 / 1e6
    }

    fn shown(&mut self) {
        rc_platform::pace();
        rc_hle::frame_done(self.0);
    }

    fn idle(&mut self) {
        rc_hle::idle(self.0);
    }

    fn always(&self) -> bool {
        rc_runtime::clock::is_virtual() || rc_runtime::host::env("RC_INPUT").is_some()
    }
}

/// Shows the manual until the player closes it; the game waits.
pub fn show(c: &mut Cpu) {
    let Some(path) = file() else {
        return;
    };
    rc_hle::d3d::settle();
    let shown = rc_runtime::host::read(&path)
        .map(|data| rc_viewer::show(data, FACE, &mut Game(c)))
        .unwrap_or(false);
    if !shown {
        rc_runtime::log!("thesting: {}: not shown", path.display());
    }
}
