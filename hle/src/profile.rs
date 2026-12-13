// SPDX-License-Identifier: MIT
//! A frame profiler (`RC_TRACE=profile`): the time each frame spends in named sections, written
//! as one CSV line per frame to `RC_PROFILE` (default `profile.csv`). Sections nest; each counts
//! only its own time (an inner one's is taken off the outer). What no section covers is the
//! game's own code (and the HLE's other calls): the column `game`.

use rc_runtime::host::Stamp;
use std::sync::Mutex;
use std::sync::OnceLock;

/// The sections measured.
#[derive(Clone, Copy)]
pub enum Section {
    /// The game patch's walk over the ordering table before it is drawn.
    OtWalk,
    /// A Direct3D draw recorded (converted for the GPU, or rasterized in software).
    Record,
    /// The batch of draws: the target read from guest memory into RGBA.
    FlushRead,
    /// The batch of draws: uploaded, drawn and read back on the GPU.
    FlushRender,
    /// The batch of draws: the result written back into guest memory.
    FlushWrite,
    /// In the render: the target uploaded, the vertices built, the commands encoded.
    GpuPrepare,
    /// In the render: waited for the GPU (drawing and the copy back).
    GpuWait,
    /// In the render: the result's rows unpacked, its edges filled.
    GpuUnpack,
    /// At `Flip`: the picture with native resolution (the GPU's large one, composed).
    Picture,
    /// At `Flip` and presents: the surface converted to RGBA.
    ToRgba,
    /// Over the frame: the game patch's overlay (gamepad buttons, touch buttons).
    Overlay,
    /// The frame handed to the platform.
    Submit,
    /// At `Flip`: the frame copied into the front surface.
    FrontCopy,
    /// At `Flip`: the margins cleared.
    ClearMargins,
    /// `Sleep` and waits of the game.
    Sleep,
    /// Other guest threads' turns and the host's frame yield.
    Yield,
    /// The frame before drawn on its own thread, beside all of the others (not in their sum).
    RenderThread,
}

const NAMES: [&str; 17] = [
    "ot_walk",
    "record",
    "flush_read",
    "flush_render",
    "flush_write",
    "gpu_prepare",
    "gpu_wait",
    "gpu_unpack",
    "picture",
    "to_rgba",
    "overlay",
    "submit",
    "front_copy",
    "clear_margins",
    "sleep",
    "yield",
    "render_thread",
];

struct State {
    /// This frame's time per section (ns), own time only.
    own: [u64; NAMES.len()],
    /// Calls per section this frame.
    calls: [u32; NAMES.len()],
    /// The sections open: which, since when, and their inner sections' time.
    open: Vec<(usize, Stamp, u64)>,
    frame_start: Option<Stamp>,
    out: Option<std::fs::File>,
}

static STATE: Mutex<State> = Mutex::new(State {
    own: [0; NAMES.len()],
    calls: [0; NAMES.len()],
    open: Vec::new(),
    frame_start: None,
    out: None,
});

/// Whether the profile is written (`RC_TRACE=profile`).
fn traced() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| rc_runtime::host::env("RC_TRACE").is_some_and(|v| v.contains("profile")))
}

/// Whether the profiler runs: written, or shown with the frame rate (its details). Switched
/// only between frames (`frame_end`), so that no section is begun and not ended.
pub fn on() -> bool {
    ACTIVE.load(std::sync::atomic::Ordering::Relaxed)
}

static ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn wanted() -> bool {
    traced() || rc_platform::render::show_fps() >= 2
}

/// Run `f` as section `s`.
pub fn time<R>(s: Section, f: impl FnOnce() -> R) -> R {
    if !on() {
        return f();
    }
    begin(s);
    let r = f();
    end();
    r
}

/// Section `s` begins (`end` closes it): for code a closure does not fit.
pub fn begin(s: Section) {
    if !on() {
        return;
    }
    let mut st = STATE.lock().expect("profile");
    st.open.push((s as usize, Stamp::now(), 0));
}

/// The innermost open section ends.
pub fn end() {
    if !on() {
        return;
    }
    let mut st = STATE.lock().expect("profile");
    let Some((i, t, inner)) = st.open.pop() else {
        return;
    };
    let all = t.elapsed_ns();
    st.own[i] += all.saturating_sub(inner);
    st.calls[i] += 1;
    if let Some(parent) = st.open.last_mut() {
        parent.2 += all;
    }
}

/// A frame shown (frame `n`): its line written, the next one begins.
pub fn frame_end(n: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let want = wanted();
    if !on() {
        if want {
            let mut st = STATE.lock().expect("profile");
            st.own = [0; NAMES.len()];
            st.calls = [0; NAMES.len()];
            st.open.clear();
            st.frame_start = Some(Stamp::now());
            ACTIVE.store(true, Relaxed);
        }
        return;
    }
    if !want {
        ACTIVE.store(false, Relaxed);
        return;
    }
    use std::io::Write;
    let mut st = STATE.lock().expect("profile");
    let now = Stamp::now();
    if let Some(start) = st.frame_start {
        let total = start.elapsed_ns();
        details(&st.own, total);
        if !traced() {
            st.own = [0; NAMES.len()];
            st.calls = [0; NAMES.len()];
            st.frame_start = Some(now);
            return;
        }
        if st.out.is_none() {
            let path = rc_runtime::host::env("RC_PROFILE").unwrap_or_else(|| "profile.csv".into());
            let mut f = std::fs::File::create(&path).ok();
            if let Some(f) = f.as_mut() {
                let mut head = String::from("frame,total_us,game_us");
                for name in NAMES {
                    head.push_str(&format!(",{name}_us"));
                }
                for name in NAMES {
                    head.push_str(&format!(",{name}_n"));
                }
                let _ = writeln!(f, "{head}");
            }
            st.out = f;
        }
        let beside = st.own[Section::RenderThread as usize];
        let measured = st.own.iter().sum::<u64>() - beside;
        let mut line = format!(
            "{n},{},{}",
            total / 1000,
            total.saturating_sub(measured) / 1000
        );
        for v in st.own {
            line.push_str(&format!(",{}", v / 1000));
        }
        for v in st.calls {
            line.push_str(&format!(",{v}"));
        }
        if let Some(f) = st.out.as_mut() {
            let _ = writeln!(f, "{line}");
        }
    }
    st.own = [0; NAMES.len()];
    st.calls = [0; NAMES.len()];
    st.frame_start = Some(now);
}

/// Time measured otherwise, for section `s`.
pub fn add(s: Section, ns: u64) {
    if !on() {
        return;
    }
    let mut st = STATE.lock().expect("profile");
    st.own[s as usize] += ns;
    st.calls[s as usize] += 1;
}

/// Move `ns` of section `from`'s time this frame to section `to` (a part measured inside it).
pub fn shift(from: Section, to: Section, ns: u64) {
    if !on() {
        return;
    }
    let mut st = STATE.lock().expect("profile");
    let ns = ns.min(st.own[from as usize]);
    st.own[from as usize] -= ns;
    st.own[to as usize] += ns;
    st.calls[to as usize] += 1;
}

/// With the frame rate's details shown: where the frames' time went, averaged over half a
/// second (as the frame rate is), in lines for `rc_platform::fps`: the frame, the game's own
/// code, Direct3D on the CPU (recorded, prepared, encoded), of that the submits to the GPU
/// (where a busy GPU or the window's own work holds the device, the CPU waits there), the GPU
/// waited for, the frame shown, and the game's sleeps and other threads' turns.
fn details(own: &[u64; NAMES.len()], total: u64) {
    use Section as S;
    static SUM: Mutex<([u64; 7], u32, Option<Stamp>)> = Mutex::new(([0; 7], 0, None));
    #[cfg(all(feature = "gpu", not(target_family = "wasm")))]
    let send = rc_platform::gpu::gate::take_submit_time();
    #[cfg(any(not(feature = "gpu"), target_family = "wasm"))]
    let send = 0;
    if rc_platform::render::show_fps() < 2 {
        return;
    }
    let t = |s: S| own[s as usize];
    // The frame before, drawn beside the others, is not part of this one's time.
    let measured = own.iter().sum::<u64>() - t(S::RenderThread);
    let parts = [
        total,
        total.saturating_sub(measured),
        t(S::OtWalk)
            + t(S::Record)
            + t(S::FlushRead)
            + t(S::FlushRender)
            + t(S::FlushWrite)
            + t(S::GpuPrepare)
            + t(S::GpuUnpack),
        send,
        t(S::GpuWait),
        t(S::Picture)
            + t(S::ToRgba)
            + t(S::Overlay)
            + t(S::Submit)
            + t(S::FrontCopy)
            + t(S::ClearMargins),
        t(S::Sleep) + t(S::Yield),
    ];
    let mut sum = SUM.lock().expect("details");
    for (a, p) in sum.0.iter_mut().zip(parts) {
        *a += p;
    }
    sum.1 += 1;
    let since = *sum.2.get_or_insert_with(Stamp::now);
    if since.elapsed_ns() < 500_000_000 {
        return;
    }
    let n = u64::from(sum.1.max(1));
    let ms = |v: u64| v as f64 / n as f64 / 1e6;
    let names = ["FRAME", "GAME", "DRAW", "SEND", "GPU", "SHOW", "WAIT"];
    let lines = names
        .iter()
        .zip(sum.0)
        .map(|(name, v)| format!("{name} {:.1}", ms(v)))
        .collect();
    rc_platform::fps::set_details(lines);
    *sum = ([0; 7], 0, Some(Stamp::now()));
}
