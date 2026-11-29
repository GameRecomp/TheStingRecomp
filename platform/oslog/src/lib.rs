// SPDX-License-Identifier: MIT
//! A stand-in for the `tracing-oslog` crate, which Bevy's log uses on iOS: the same `OsLogger`
//! layer, writing each event to standard error (which Xcode's console and the device log show)
//! instead of through `os_log`, so no C wrapper is built (Rust only, docs/PLAN.md).

use std::fmt::Write as _;
use tracing_core::field::{Field, Visit};
use tracing_core::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

/// The layer Bevy adds on iOS (`OsLogger::default()`).
#[derive(Debug, Default)]
pub struct OsLogger;

impl OsLogger {
    /// As the original's constructor; the subsystem and category only label the lines.
    pub fn new<S: AsRef<str>, C: AsRef<str>>(_subsystem: S, _category: C) -> Self {
        OsLogger
    }
}

/// An event's fields as one line: its message, then the others as `name=value`.
#[derive(Default)]
struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        if field.name() == "message" {
            let _ = write!(self.0, "{value:?}");
        } else {
            let _ = write!(self.0, "{}={value:?}", field.name());
        }
    }
}

impl<S: Subscriber> Layer<S> for OsLogger {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut line = Line::default();
        event.record(&mut line);
        let meta = event.metadata();
        eprintln!("{} {}: {}", meta.level(), meta.target(), line.0);
    }
}
