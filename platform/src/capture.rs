// SPDX-License-Identifier: MIT
//! Input for something shown over the game (a document): while it is [`set`], what comes from the
//! system waits in [`take`] instead of reaching the game, the fingers as they are
//! ([`Input::Finger`]). Whoever was pressed before is let go for the game all the same, and what
//! was pressed for the one over it never reaches the game, also when it is let go after it closed.

use crate::touch::Phase;
use crate::Input;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// A key or a button of the mouse that is down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Key(u8, u32),
    Button(u8),
}

#[derive(Default)]
struct Capture {
    on: bool,
    waiting: Vec<Input>,
    /// What was put down since it began.
    held: Vec<Held>,
    fingers: Vec<u64>,
    /// The gamepad's buttons held, and those the game is not to see until they are let go.
    pad: u16,
    hidden: u16,
}

static CAPTURE: Mutex<Capture> = Mutex::new(Capture {
    on: false,
    waiting: Vec::new(),
    held: Vec::new(),
    fingers: Vec::new(),
    pad: 0,
    hidden: 0,
});
/// Whether there is anything to do here at all: input comes often, a capture hardly ever.
static USED: AtomicBool = AtomicBool::new(false);

impl Capture {
    /// Takes what is not the game's; what is left is.
    fn pass(&mut self, i: Input) -> Option<Input> {
        let press = match i {
            Input::Key { scan, vk, down } => Some((Held::Key(scan, vk), down)),
            Input::MouseButton { button, down } => Some((Held::Button(button), down)),
            _ => None,
        };
        if let Some((what, down)) = press {
            let ours = self.held.contains(&what);
            if down && self.on && !ours {
                self.held.push(what);
            } else if !ours {
                return Some(i);
            } else if !down {
                self.held.retain(|h| *h != what);
            }
            if self.on {
                self.waiting.push(i);
            }
            return None;
        }
        match i {
            Input::Pad(mut state) => {
                self.pad = state.buttons;
                if self.on {
                    self.waiting.push(i);
                    return None;
                }
                self.hidden &= state.buttons;
                state.buttons &= !self.hidden;
                Some(Input::Pad(state))
            }
            Input::Close => {
                if self.on {
                    self.waiting.push(i);
                }
                Some(i)
            }
            Input::TouchButtons { .. } => Some(i),
            _ if self.on => {
                self.waiting.push(i);
                None
            }
            Input::Scroll { .. } | Input::Finger { .. } => None,
            _ => Some(i),
        }
    }

    /// Whether a finger is not the game's.
    fn finger(&mut self, id: u64, phase: Phase, x: f32, y: f32) -> bool {
        let ends = matches!(phase, Phase::End | Phase::Cancel);
        let ours = self.fingers.contains(&id);
        if phase == Phase::Start {
            self.fingers.retain(|f| *f != id);
            if !self.on {
                return false;
            }
            self.fingers.push(id);
        } else if !ours {
            // One from before: lifted for the game, its way there does not matter any more.
            return self.on && !ends;
        } else if ends {
            self.fingers.retain(|f| *f != id);
        }
        if self.on {
            self.waiting.push(Input::Finger { id, phase, x, y });
        }
        true
    }
}

/// Begin, or end. The gamepad is let go for the game.
pub fn set(on: bool) {
    USED.store(true, Ordering::Release);
    {
        let mut c = CAPTURE.lock().expect("capture");
        c.waiting.clear();
        if c.on == on {
            return;
        }
        c.on = on;
        c.hidden = if on { 0 } else { c.pad };
    }
    if on {
        crate::hand_on(Input::Pad(crate::pad::PadState::NONE));
    }
}

pub fn on() -> bool {
    USED.load(Ordering::Acquire) && CAPTURE.lock().expect("capture").on
}

/// The input since the last call.
pub fn take() -> Vec<Input> {
    std::mem::take(&mut CAPTURE.lock().expect("capture").waiting)
}

/// The system's input on its way to the game: what of it is the game's.
pub(crate) fn pass(i: Input) -> Option<Input> {
    if !USED.load(Ordering::Acquire) {
        // (The game has the wheel's steps and the mouse for these.)
        return Some(i).filter(|i| !matches!(i, Input::Scroll { .. } | Input::Finger { .. }));
    }
    CAPTURE.lock().expect("capture").pass(i)
}

/// A finger on the touch screen: whether it was taken.
pub(crate) fn finger(id: u64, phase: Phase, x: f32, y: f32) -> bool {
    USED.load(Ordering::Acquire) && CAPTURE.lock().expect("capture").finger(id, phase, x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad::{self, PadState};

    fn key(down: bool) -> Input {
        let (scan, vk) = (0x01, 0x1b);
        Input::Key { scan, vk, down }
    }

    fn button(down: bool) -> Input {
        Input::MouseButton { button: 0, down }
    }

    #[test]
    fn what_is_pressed_for_one_is_let_go_for_the_same() {
        let mut c = Capture::default();
        // Pressed for the game, let go while something is over it.
        assert_eq!(c.pass(button(true)), Some(button(true)));
        c.on = true;
        assert_eq!(c.pass(button(false)), Some(button(false)));
        assert!(c.waiting.is_empty());
        // Pressed for what is over it, let go for the same one, and after it closed.
        assert_eq!(c.pass(button(true)), None);
        assert_eq!(c.pass(button(false)), None);
        assert_eq!(c.waiting, [button(true), button(false)]);
        assert_eq!(c.pass(key(true)), None);
        c.on = false;
        assert_eq!(c.pass(key(true)), None, "its repeats");
        assert_eq!(c.pass(key(false)), None);
        assert_eq!(c.pass(key(true)), Some(key(true)), "pressed anew");
    }

    #[test]
    fn a_gamepads_button_that_closed_it_is_not_the_games() {
        let mut c = Capture::default();
        let state = |buttons| {
            Input::Pad(PadState {
                buttons,
                ..PadState::NONE
            })
        };
        (c.on, c.pad) = (false, pad::CIRCLE);
        c.hidden = c.pad;
        assert_eq!(c.pass(state(pad::CIRCLE | pad::UP)), Some(state(pad::UP)));
        assert_eq!(c.pass(state(0)), Some(state(0)));
        assert_eq!(c.pass(state(pad::CIRCLE)), Some(state(pad::CIRCLE)));
    }

    #[test]
    fn fingers_belong_to_whom_they_came_down_on() {
        let mut c = Capture {
            on: true,
            ..Capture::default()
        };
        assert!(c.finger(1, Phase::Move, 0.0, 0.0), "one from before");
        assert!(!c.finger(1, Phase::End, 0.0, 0.0), "lifted for the game");
        assert!(c.waiting.is_empty());
        assert!(c.finger(2, Phase::Start, 0.0, 0.0));
        c.on = false;
        assert!(c.finger(2, Phase::Move, 0.0, 0.0));
        assert!(c.finger(2, Phase::End, 0.0, 0.0));
        assert!(!c.finger(2, Phase::Start, 0.0, 0.0), "down anew");
    }
}
