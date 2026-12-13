// SPDX-License-Identifier: MIT
//! Textures enlarged in the background ("smooth textures", "smooth fonts"): the renderer asks for
//! an enlarged texture, draws the plain one while it is made, and takes the enlarged one from the
//! frame it is done in (its GPU texture key differs, so it simply replaces the other).
//!
//! The work is a `Job` that can stop after any band of rows and go on later. Natively a few
//! worker threads run the jobs to their end; in a browser (no threads) they run at the end of
//! each frame for a few milliseconds (`pump`). With the virtual clock (`RC_CLOCK=virtual`,
//! scripted runs) a job is done at once, so pictures stay the same from run to run.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::{Arc, Condvar, Mutex};

use crate::glyphs::GlyphSet;
use crate::upscale;

type Px = [u8; 4];

/// A texture's identity for the enlarged cache: object, content version, colour-keyed, variant.
pub(crate) type Key = (u32, u32, bool, u32);

/// What `Key` names apart from the version: a newer version of one replaces a waiting older one.
fn slot(k: &Key) -> (u32, bool, u32) {
    (k.0, k.2, k.3)
}

/// Output pixels per band: how much a job does between looks at the clock.
const BAND: usize = 4 * 1024;

/// Glyphs drawn per band.
const GLYPHS: usize = 8;

/// What a frame lends to jobs where there are no worker threads: what is left of a 60th of a
/// second after the game's own work in it, at least 3 and at most 12 ms.
const FRAME_NS: u64 = 16_000_000;
const LEAST_NS: u64 = 3_000_000;
const MOST_NS: u64 = 12_000_000;

/// When the game's frame began (after the last frame's wait for the display).
static FRAME_START: Mutex<Option<rc_runtime::host::Stamp>> = Mutex::new(None);

/// The frame begins (after the wait for the display): `pump` lends what the game leaves of it.
pub(crate) fn frame_started() {
    *FRAME_START.lock().expect("frame start") = Some(rc_runtime::host::Stamp::now());
}

/// What is handed over in a frame at most, textures and bytes (one texture however large): each
/// goes to the GPU when it is first drawn, and the frame waits for that. A turn of the camera has
/// hundreds made at once, which held a frame for a fifth of a second.
const HANDED: (usize, usize) = (8, 8 << 20);

/// At most this many worker threads.
const MAX_WORKERS: usize = 4;

enum Stage {
    /// Smooth: source rows into the 2× picture.
    First,
    /// Smooth: 2× rows into the 4× picture.
    Second,
    /// Smooth: 4× rows sharpened.
    Sharpen,
    /// Not smooth: every texel taken `factor` times over.
    Nearest,
    /// Smooth, for a factor other than 4: the 4× picture taken to `factor` (2: the average of
    /// four texels, as its first mipmap; others: nearest).
    Resample,
    /// The fonts' glyphs drawn over, a few at a time (set, first glyph), then done.
    Fonts(usize, usize),
}

/// One texture's enlargement, done in bands of rows.
pub(crate) struct Job {
    w: usize,
    h: usize,
    /// How many times larger the result is (4 when smooth unless fonts ask for another).
    factor: usize,
    /// Whether any texel is colour-keyed, handed on to `Done`.
    keyed: bool,
    src: Arc<Vec<Px>>,
    fonts: Vec<Arc<GlyphSet>>,
    stage: Stage,
    row: usize,
    /// The 2× picture (smooth), then the 4× picture.
    twice: Vec<Px>,
    four: Vec<Px>,
    /// The result: 4× and sharpened, or taken over.
    out: Vec<Px>,
}

impl Job {
    /// `w × h` texels `src` to be enlarged `factor` times, smoothed (four times, then taken to
    /// `factor`) or not, with the glyphs of `fonts` drawn over them.
    pub(crate) fn new(
        src: Arc<Vec<Px>>,
        (w, h): (usize, usize),
        factor: usize,
        keyed: bool,
        smooth: bool,
        fonts: Vec<Arc<GlyphSet>>,
    ) -> Job {
        Job {
            w,
            h,
            factor: factor.max(1),
            keyed,
            src,
            fonts,
            stage: if smooth { Stage::First } else { Stage::Nearest },
            row: 0,
            twice: Vec::new(),
            four: Vec::new(),
            out: Vec::new(),
        }
    }

    /// The next `n` rows of `0..height`, none when the stage is through.
    fn rows(&mut self, height: usize, width: usize) -> Option<Range<usize>> {
        if self.row >= height {
            self.row = 0;
            return None;
        }
        let n = (BAND / width.max(1)).max(1);
        let r = self.row..(self.row + n).min(height);
        self.row = r.end;
        Some(r)
    }

    /// Work on until done (the enlarged texels) or until `more` says to stop (`None`).
    pub(crate) fn run(&mut self, more: &mut dyn FnMut() -> bool) -> Option<Vec<Px>> {
        let (w, h) = (self.w, self.h);
        while more() {
            match self.stage {
                Stage::First => {
                    if self.twice.is_empty() {
                        self.twice = vec![[0; 4]; 4 * w * h];
                    }
                    match self.rows(h, 4 * w) {
                        Some(r) => upscale::scale2x_rows(&self.src, w, h, r, &mut self.twice),
                        None => self.stage = Stage::Second,
                    }
                }
                Stage::Second => {
                    if self.four.is_empty() {
                        self.four = vec![[0; 4]; 16 * w * h];
                    }
                    match self.rows(2 * h, 8 * w) {
                        Some(r) => {
                            upscale::scale2x_rows(&self.twice, 2 * w, 2 * h, r, &mut self.four)
                        }
                        None => {
                            self.twice = Vec::new();
                            self.out = self.four.clone();
                            self.stage = Stage::Sharpen;
                        }
                    }
                }
                Stage::Sharpen => match self.rows(4 * h, 4 * w) {
                    Some(r) => upscale::sharpen_rows(
                        &self.four,
                        4 * w,
                        4 * h,
                        upscale::SHARPNESS,
                        r,
                        &mut self.out,
                    ),
                    None => {
                        self.four = Vec::new();
                        self.stage = if self.factor == 4 {
                            Stage::Fonts(0, 0)
                        } else {
                            Stage::Resample
                        };
                    }
                },
                Stage::Resample => {
                    // The sharpened 4× picture is `out`; it becomes `factor`×, row by row.
                    let k = self.factor;
                    if self.four.is_empty() {
                        self.four = std::mem::replace(&mut self.out, vec![[0; 4]; k * k * w * h]);
                    }
                    match self.rows(k * h, k * w) {
                        Some(r) => {
                            for y in r.clone().filter(|_| k == 2) {
                                let (one, two) = (2 * y * 4 * w, (2 * y + 1) * 4 * w);
                                for x in 0..2 * w {
                                    let at = [
                                        one + 2 * x,
                                        one + 2 * x + 1,
                                        two + 2 * x,
                                        two + 2 * x + 1,
                                    ];
                                    self.out[y * 2 * w + x] = rc_platform::gpu::average(
                                        at.map(|i| self.four[i]),
                                        self.keyed,
                                    );
                                }
                            }
                            for y in r.filter(|_| k != 2) {
                                let sy = (4 * y + 2) / k;
                                for x in 0..k * w {
                                    let sx = (4 * x + 2) / k;
                                    self.out[y * k * w + x] = self.four[sy * 4 * w + sx];
                                }
                            }
                        }
                        None => {
                            self.four = Vec::new();
                            self.stage = Stage::Fonts(0, 0);
                        }
                    }
                }
                Stage::Nearest => {
                    let k = self.factor;
                    if self.out.is_empty() {
                        self.out = vec![[0; 4]; k * k * w * h];
                    }
                    match self.rows(k * h, k * w) {
                        Some(r) => {
                            for y in r {
                                let row = &mut self.out[y * k * w..(y + 1) * k * w];
                                for (x, p) in row.iter_mut().enumerate() {
                                    *p = self.src[(y / k) * w + x / k];
                                }
                            }
                        }
                        None => self.stage = Stage::Fonts(0, 0),
                    }
                }
                Stage::Fonts(set, first) => {
                    let Some(glyphs) = self.fonts.get(set) else {
                        return Some(std::mem::take(&mut self.out));
                    };
                    let end = (first + GLYPHS).min(glyphs.cells.len());
                    crate::glyphs::refine_cells(
                        glyphs,
                        first..end,
                        &self.src,
                        w,
                        h,
                        self.factor,
                        &mut self.out,
                    );
                    self.stage = if end < glyphs.cells.len() {
                        Stage::Fonts(set, end)
                    } else {
                        Stage::Fonts(set + 1, 0)
                    };
                }
            }
        }
        None
    }
}

/// An enlarged texture made: its key, size (texels a side), keying and texels.
pub(crate) struct Done {
    pub key: Key,
    pub w: u32,
    pub h: u32,
    pub keyed: bool,
    pub texels: Vec<Px>,
}

impl Job {
    fn done(&self, key: Key, texels: Vec<Px>) -> Done {
        Done {
            key,
            w: (self.factor * self.w) as u32,
            h: (self.factor * self.h) as u32,
            keyed: self.keyed,
            texels,
        }
    }
}

/// The enlarged textures drawn with, as far as the GPU has room for them. One more is an upload,
/// new or not: what went from the GPU for others and is seen again costs as much as at first. A
/// turn of the camera on a phone, whose GPU had no room for one view, uploaded up to a thousand in
/// each frame and left 5 frames a second. Now a frame uploads a few (`HANDED`), and what has no room
/// or is not its turn yet is drawn plain.
#[derive(Default)]
pub(crate) struct Shown {
    /// By `gpu::Texture::key`: bytes, and the frame it was last drawn in.
    on: HashMap<(u32, u32, u32), (usize, u64)>,
    bytes: usize,
    /// The frame something was last uploaded in, and how much (textures, bytes).
    handed: (u64, usize, usize),
    /// The frame there was no room in.
    full: Option<u64>,
}

impl Shown {
    /// Whether the texture `key` of `bytes` is drawn enlarged in `frame`, with room for `limit`
    /// bytes on the GPU.
    pub(crate) fn draw(
        &mut self,
        key: (u32, u32, u32),
        bytes: usize,
        frame: u64,
        limit: usize,
    ) -> bool {
        if let Some(t) = self.on.get_mut(&key) {
            t.1 = frame;
            return true;
        }
        if self.handed.0 != frame {
            self.handed = (frame, 0, 0);
        }
        let (_, textures, uploaded) = self.handed;
        let enough = textures > 0 && uploaded + bytes > HANDED.1;
        if textures >= HANDED.0 || enough || self.full == Some(frame) {
            return false;
        }
        if self.bytes + bytes > limit && !self.make_room(limit.saturating_sub(bytes), frame) {
            self.full = Some(frame);
            return false;
        }
        self.on.insert(key, (bytes, frame));
        self.bytes += bytes;
        self.handed = (frame, textures + 1, uploaded + bytes);
        true
    }

    /// Down to `most` bytes by what was drawn longest ago, but nothing of this frame and the last.
    fn make_room(&mut self, most: usize, frame: u64) -> bool {
        let old = self.on.iter().filter(|(_, t)| t.1 + 1 < frame);
        let mut old: Vec<_> = old.map(|(k, t)| (t.1, *k)).collect();
        old.sort_unstable();
        for (_, key) in old {
            if self.bytes <= most {
                break;
            }
            self.dropped(key);
        }
        self.bytes <= most
    }

    /// `key` went from the GPU.
    pub(crate) fn dropped(&mut self, key: (u32, u32, u32)) {
        if let Some((bytes, _)) = self.on.remove(&key) {
            self.bytes -= bytes;
        }
    }
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<(Key, Job)>,
    /// Waiting, being worked on or done and not handed over yet.
    pending: HashSet<Key>,
    done: Vec<Done>,
    /// The frame something was last handed over in, and how much (textures, bytes).
    handed: (u64, usize, usize),
    workers: usize,
    /// Worker threads could not be started: `pump` does the work.
    no_threads: bool,
}

static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);
static WORK: Condvar = Condvar::new();

fn with<R>(f: impl FnOnce(&mut Queue) -> R) -> R {
    f(QUEUE
        .lock()
        .expect("enlarging")
        .get_or_insert_with(Default::default))
}

/// Whether `key` is being made.
pub(crate) fn pending(key: &Key) -> bool {
    with(|q| q.pending.contains(key))
}

/// Enlarged textures made, as many as `frame` still takes (`HANDED`), the largest first: they are
/// the most of the picture. With the virtual clock all of them.
pub(crate) fn take_done(frame: u64) -> Vec<Done> {
    let all = rc_runtime::clock::is_virtual();
    with(|q| q.hand_over(frame, all))
}

impl Queue {
    fn hand_over(&mut self, frame: u64, all: bool) -> Vec<Done> {
        if self.handed.0 != frame {
            self.handed = (frame, 0, 0);
        }
        let mut out = Vec::new();
        while !self.done.is_empty() && (all || self.handed.1 < HANDED.0) {
            let size = |d: &Done| d.texels.len() * std::mem::size_of::<Px>();
            let largest = (0..self.done.len()).max_by_key(|&i| size(&self.done[i]));
            let i = largest.expect("not empty");
            let bytes = size(&self.done[i]);
            if !all && self.handed.1 > 0 && self.handed.2 + bytes > HANDED.1 {
                break;
            }
            let d = self.done.swap_remove(i);
            self.pending.remove(&d.key);
            self.handed.1 += 1;
            self.handed.2 += bytes;
            out.push(d);
        }
        out
    }
}

/// Have `job` make `key`; a waiting job for an older version of the same texture is dropped.
pub(crate) fn submit(key: Key, mut job: Job) {
    if rc_runtime::clock::is_virtual() {
        let texels = job.run(&mut || true).expect("a job run to its end");
        with(|q| q.done.push(job.done(key, texels)));
        return;
    }
    let start = with(|q| {
        let s = slot(&key);
        let pending = &mut q.pending;
        q.waiting.retain(|(k, _)| {
            let stale = slot(k) == s;
            if stale {
                pending.remove(k);
            }
            !stale
        });
        q.pending.insert(key);
        q.waiting.push_back((key, job));
        let want = if cfg!(target_family = "wasm") || q.no_threads {
            0
        } else {
            std::thread::available_parallelism()
                .map_or(1, |n| n.get() / 2)
                .clamp(1, MAX_WORKERS)
        };
        let start = want.saturating_sub(q.workers);
        q.workers += start;
        start
    });
    for _ in 0..start {
        let spawned = std::thread::Builder::new()
            .name("enlarging".into())
            .spawn(worker);
        if spawned.is_err() {
            with(|q| {
                q.workers -= 1;
                q.no_threads = true;
            });
        }
    }
    WORK.notify_one();
}

fn worker() {
    loop {
        let (key, mut job) = {
            let mut guard = QUEUE.lock().expect("enlarging");
            loop {
                let q = guard.get_or_insert_with(Default::default);
                if let Some(next) = q.waiting.pop_front() {
                    break next;
                }
                guard = WORK.wait(guard).expect("enlarging");
            }
        };
        let texels = job.run(&mut || true).expect("a job run to its end");
        with(|q| q.done.push(job.done(key, texels)));
    }
}

/// Where there are no worker threads (a browser): work on the waiting jobs for a few
/// milliseconds, called once a frame.
pub(crate) fn pump() {
    if with(|q| q.workers > 0 || q.waiting.is_empty()) {
        return;
    }
    let start = rc_runtime::host::Stamp::now();
    let used = (*FRAME_START.lock().expect("frame start")).map_or(0, |t| t.elapsed_ns());
    let budget = FRAME_NS.saturating_sub(used).clamp(LEAST_NS, MOST_NS);
    let mut more = || start.elapsed_ns() < budget;
    while let Some((key, mut job)) = with(|q| q.waiting.pop_front()) {
        match job.run(&mut more) {
            Some(texels) => with(|q| q.done.push(job.done(key, texels))),
            None => {
                // Out of time: first again next frame, unless a newer version came meanwhile.
                with(|q| {
                    if q.waiting.iter().any(|(k, _)| slot(k) == slot(&key)) {
                        q.pending.remove(&key);
                    } else {
                        q.waiting.push_front((key, job));
                    }
                });
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_in_bands_makes_what_scale4x_makes() {
        let (w, h) = (37, 23);
        let src: Vec<Px> = (0..w * h)
            .map(|i| {
                let v = (i * 97 % 251) as u8;
                [v, v / 2, 255 - v, if i % 7 == 0 { 0 } else { 255 }]
            })
            .collect();
        let whole = upscale::scale4x(&src, w, h);
        let mut job = Job::new(Arc::new(src), (w, h), 4, false, true, Vec::new());
        // One band at a time.
        let mut steps = 0;
        let out = loop {
            let mut once = true;
            if let Some(out) = job.run(&mut || std::mem::replace(&mut once, false)) {
                break out;
            }
            steps += 1;
        };
        assert!(steps > 3);
        assert_eq!(out, whole);
    }

    #[test]
    fn twice_as_large_is_the_first_mipmap_of_four_times() {
        let (w, h) = (9, 7);
        let src: Vec<Px> = (0..w * h)
            .map(|i| [(i * 41 % 256) as u8, 7, 90, 255])
            .collect();
        let four = upscale::scale4x(&src, w, h);
        let mut job = Job::new(Arc::new(src), (w, h), 2, false, true, Vec::new());
        let two = job.run(&mut || true).expect("done");
        assert_eq!(two.len(), 4 * w * h);
        for (i, p) in two.iter().enumerate() {
            let (x, y) = (2 * (i % (2 * w)), 2 * (i / (2 * w)));
            let at = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)];
            let of = at.map(|(x, y)| four[y * 4 * w + x]);
            assert_eq!(*p, rc_platform::gpu::average(of, false));
        }
    }

    #[test]
    fn a_frame_uploads_a_few_whether_new_or_not() {
        let mut s = Shown::default();
        let draw = |s: &mut Shown, frame| {
            (0..20)
                .filter(|&i| s.draw((i, 0, 2), 1, frame, 100))
                .count()
        };
        assert_eq!(draw(&mut s, 1), HANDED.0);
        assert_eq!(draw(&mut s, 1), HANDED.0);
        assert_eq!(draw(&mut s, 2), 2 * HANDED.0);
        assert_eq!(draw(&mut s, 3), 20);
        // Gone from the GPU, they come back as slowly.
        (0..20).for_each(|i| s.dropped((i, 0, 2)));
        assert_eq!(s.bytes, 0);
        assert_eq!(draw(&mut s, 4), HANDED.0);
    }

    #[test]
    fn a_view_larger_than_the_gpu_keeps_what_has_room() {
        let mut s = Shown::default();
        let mut uploads = 0;
        for frame in 1..50 {
            let drawn: Vec<u32> = (0..20)
                .filter(|&i| s.draw((i, 0, 2), 10, frame, 100))
                .collect();
            uploads += if s.handed.0 == frame { s.handed.1 } else { 0 };
            assert!(s.bytes <= 100);
            if frame > 2 {
                assert_eq!(drawn, (0..10).collect::<Vec<_>>());
            }
        }
        assert_eq!(uploads, 10);
        // Another view: the old one makes room.
        assert!(!s.draw((99, 0, 2), 10, 50, 100));
        assert!(s.draw((99, 0, 2), 10, 51, 100));
    }

    #[test]
    fn a_frame_gets_a_few_the_largest_first() {
        let done = |n: u32, side: usize| Done {
            key: (n, 1, false, 0),
            w: side as u32,
            h: side as u32,
            keyed: false,
            texels: vec![[0; 4]; side * side],
        };
        let mut q = Queue::default();
        for n in 0..20 {
            q.pending.insert((n, 1, false, 0));
            q.done.push(done(n, 16));
        }
        // Larger than a frame takes: handed over all the same, on its own.
        q.pending.insert((99, 1, false, 0));
        q.done.push(done(99, 2048));
        let keys = |d: Vec<Done>| d.iter().map(|d| d.key.0).collect::<Vec<_>>();
        assert_eq!(keys(q.hand_over(7, false)), [99]);
        assert!(q.hand_over(7, false).is_empty());
        assert_eq!(q.hand_over(8, false).len(), HANDED.0);
        assert!(q.hand_over(8, false).is_empty());
        // What waits is not made again.
        assert_eq!(q.pending.len(), 20 - HANDED.0);
        assert_eq!(q.hand_over(8, true).len(), 20 - HANDED.0);
        assert!(q.pending.is_empty());
    }

    #[test]
    fn glyphs_in_bands_are_drawn_as_at_once() {
        const FACE: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");
        // A page of 20 glyph cells, 6 × 8 each, white blocks on the key's zero.
        let (w, h) = (120usize, 8usize);
        let cells: Vec<_> = (0..20u16)
            .map(|i| crate::glyphs::Cell {
                rect: [6 * i, 0, 6, 8],
                ch: char::from(b'A' + i as u8),
            })
            .collect();
        let set = Arc::new(GlyphSet { cells, face: FACE });
        let src: Vec<Px> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x % 6 != 0 && (1..7).contains(&y) {
                    [255, 255, 255, 255]
                } else {
                    [0, 0, 0, 0]
                }
            })
            .collect();
        let mut at_once = Job::new(Arc::new(src.clone()), (w, h), 3, true, false, Vec::new())
            .run(&mut || true)
            .expect("done");
        crate::glyphs::refine(std::slice::from_ref(&set), &src, w, h, 3, &mut at_once);
        let mut job = Job::new(Arc::new(src), (w, h), 3, true, false, vec![set]);
        let out = loop {
            let mut once = true;
            if let Some(out) = job.run(&mut || std::mem::replace(&mut once, false)) {
                break out;
            }
        };
        assert_eq!(out, at_once);
    }
}
