// SPDX-License-Identifier: MIT
//! `RC_TRACE=gpu`: how long the GPU itself takes for each pass of a frame (its own timestamps, where
//! the graphics driver has them), and how much it is given to do, as the mean of a hundred frames.
//! (Mesa's driver in a virtual machine, virgl, takes some of a frame's first stamps by another
//! clock: there the draws' time is nonsense in frames with much in them.)

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Passes measured in a frame at most, and frames whose times are on their way.
const PASSES: usize = 16;
const SLOTS: usize = 4;

/// What a frame's draws are.
#[derive(Default, Clone, Copy)]
pub(crate) struct Work {
    pub draws: u64,
    pub pipelines: u64,
    pub textures: u64,
    /// Of what stays on the GPU, and of what is sent for each frame.
    pub kept: u64,
    pub sent: u64,
    pub bytes: u64,
}

struct Slot {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    read: wgpu::Buffer,
    names: Vec<&'static str>,
    /// Mapped: its times can be read.
    ready: Arc<Mutex<bool>>,
    busy: bool,
}

pub(crate) struct Timing {
    slots: Vec<Slot>,
    at: usize,
    /// Nanoseconds a tick.
    tick: f64,
    sums: BTreeMap<&'static str, f64>,
    measured: u64,
    work: Work,
    frames: u64,
}

pub(crate) fn asked() -> bool {
    std::env::var("RC_TRACE").is_ok_and(|v| v.split(',').any(|w| w == "gpu"))
}

/// The features a device needs for it, of those `adapter` has.
pub(crate) fn features(adapter: &wgpu::Adapter) -> wgpu::Features {
    if asked() {
        adapter.features() & wgpu::Features::TIMESTAMP_QUERY
    } else {
        wgpu::Features::empty()
    }
}

impl Timing {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Timing> {
        if !asked() {
            return None;
        }
        let there = device.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        if !there {
            eprintln!("[gpu] no timestamps here: only what it is given to do");
        }
        let size = 16 * PASSES as u64;
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("times"),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let slot = |_| Slot {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("times"),
                ty: wgpu::QueryType::Timestamp,
                count: 2 * PASSES as u32,
            }),
            resolved: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            read: buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            names: Vec::new(),
            ready: Arc::default(),
            busy: false,
        };
        Some(Timing {
            slots: (0..if there { SLOTS } else { 0 }).map(slot).collect(),
            at: 0,
            tick: f64::from(queue.get_timestamp_period()),
            sums: BTreeMap::new(),
            measured: 0,
            work: Work::default(),
            frames: 0,
        })
    }

    /// The timestamps of the next pass, called `name`.
    pub fn pass(&mut self, name: &'static str) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let s = self.slots.get_mut(self.at).filter(|s| !s.busy)?;
        let n = s.names.len();
        if n >= PASSES {
            return None;
        }
        s.names.push(name);
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &s.queries,
            beginning_of_pass_write_index: Some(2 * n as u32),
            end_of_pass_write_index: Some(2 * n as u32 + 1),
        })
    }

    pub fn work(&mut self, w: Work) {
        let s = &mut self.work;
        s.draws += w.draws;
        s.pipelines += w.pipelines;
        s.textures += w.textures;
        s.kept += w.kept;
        s.sent += w.sent;
        s.bytes += w.bytes;
    }

    /// The frame's last pass is recorded in `enc`.
    pub fn end(&mut self, enc: &mut wgpu::CommandEncoder) {
        let Some(s) = self.slots.get(self.at).filter(|s| !s.busy) else {
            return;
        };
        let n = 2 * s.names.len() as u32;
        if n > 0 {
            enc.resolve_query_set(&s.queries, 0..n, &s.resolved, 0);
            enc.copy_buffer_to_buffer(&s.resolved, 0, &s.read, 0, 8 * u64::from(n));
        }
    }

    /// The frame is handed to the GPU.
    pub fn submitted(&mut self) {
        if let Some(s) = self.slots.get_mut(self.at) {
            if !s.busy && !s.names.is_empty() {
                s.busy = true;
                let ready = s.ready.clone();
                s.read.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                    *ready.lock().expect("times") = r.is_ok();
                });
            }
            self.at = (self.at + 1) % self.slots.len();
        }
        for s in &mut self.slots {
            if !std::mem::take(&mut *s.ready.lock().expect("times")) {
                continue;
            }
            if let Ok(data) = s.read.slice(..).get_mapped_range() {
                let t = |i: usize| {
                    let b: [u8; 8] = data[8 * i..8 * i + 8].try_into().expect("eight bytes");
                    u64::from_le_bytes(b)
                };
                for (i, name) in s.names.iter().enumerate() {
                    let ticks = t(2 * i + 1).saturating_sub(t(2 * i));
                    *self.sums.entry(name).or_default() += ticks as f64 * self.tick / 1e6;
                }
                self.measured += 1;
            }
            s.read.unmap();
            s.names.clear();
            s.busy = false;
        }
        self.frames += 1;
        if self.frames == 100 {
            self.tell();
        }
    }

    fn tell(&mut self) {
        let m = self.measured.max(1) as f64;
        let times: Vec<String> = self
            .sums
            .iter()
            .map(|(name, t)| format!("{name} {:.2} ms", t / m))
            .collect();
        let w = self.work;
        eprintln!(
            "[gpu] a frame: {}; {} draws, {} pipelines, {} textures set, {} + {} vertices, {} KiB sent",
            times.join(", "),
            w.draws / 100,
            w.pipelines / 100,
            w.textures / 100,
            w.kept / 100,
            w.sent / 100,
            w.bytes / 102_400
        );
        (self.frames, self.measured, self.work) = (0, 0, Work::default());
        self.sums.clear();
    }
}
