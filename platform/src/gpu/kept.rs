// SPDX-License-Identifier: MIT
//! Draws that come again as they were in the frames before, by a number: nearly all of a still world.
//! Whoever makes them hands each over once ([`hand_over`]) and puts only its number into a batch
//! ([`super::Command::Kept`]); the renderer keeps it with all it has worked out for it. So the two
//! threads share nothing a frame goes through: to count the users of some thousand things up on the
//! one and to look into them on the other took more than making them anew.

use super::Draw;
use std::collections::VecDeque;
use std::sync::Mutex;

/// Draws handed over that the renderer has not taken yet.
static NEW: Mutex<Vec<(u32, Box<Draw>)>> = Mutex::new(Vec::new());

/// Numbers let go, and the frame that was in; how many there are.
static FREE: Mutex<(VecDeque<(u64, u32)>, u32)> = Mutex::new((VecDeque::new(), 0));

/// The same for the renderer, which lets go of the draws.
static GONE: Mutex<VecDeque<(u64, u32)>> = Mutex::new(VecDeque::new());

/// Frames until a number let go is another's. (The renderer is a frame behind at most.)
const REST: u64 = 3;

/// The number of a draw handed over, the draw's as long as this is there.
#[derive(Debug)]
pub struct Number(u32);

impl Number {
    pub fn get(&self) -> u32 {
        self.0
    }
}

impl Drop for Number {
    fn drop(&mut self) {
        let now = crate::frame_number();
        FREE.lock().expect("numbers").0.push_back((now, self.0));
        GONE.lock().expect("numbers gone").push_back((now, self.0));
    }
}

/// `draw` is to be kept: its number, from this batch on.
pub fn hand_over(draw: Draw) -> Number {
    let n = {
        let mut free = FREE.lock().expect("numbers");
        let now = crate::frame_number();
        match free.0.front() {
            Some(&(since, n)) if since + REST <= now => {
                free.0.pop_front();
                n
            }
            _ => {
                free.1 += 1;
                free.1 - 1
            }
        }
    };
    NEW.lock().expect("new draws").push((n, Box::new(draw)));
    Number(n)
}

/// The draws handed over since the last call, with their numbers.
#[cfg(not(target_family = "wasm"))]
pub(super) fn take() -> Vec<(u32, Box<Draw>)> {
    std::mem::take(&mut *NEW.lock().expect("new draws"))
}

/// The numbers whose draws nobody has any more, and no batch. To be asked before [`take`]: a number may
/// be another draw's already.
#[cfg(not(target_family = "wasm"))]
pub(super) fn gone() -> Vec<u32> {
    let mut gone = GONE.lock().expect("numbers gone");
    let now = crate::frame_number();
    let n = gone.partition_point(|&(since, _)| since + REST <= now);
    gone.drain(..n).map(|(_, n)| n).collect()
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    fn draw(enlarged: u32) -> Draw {
        Draw {
            vertices: Vec::new(),
            mesh: None,
            textures: [None, None],
            stages: Default::default(),
            factor: [0.0; 4],
            specular_add: false,
            keyed: false,
            alpha_test: None,
            blend: None,
            depth: None,
            fog: None,
            pixel_exact: false,
            enlarged,
            target_alpha: false,
        }
    }

    #[test]
    fn a_number_rests_before_it_is_anothers() {
        let a = hand_over(draw(1));
        let first = a.get();
        let b = hand_over(draw(2));
        assert_ne!(first, b.get());
        drop(a);
        // The batch on its way may have it still.
        assert!(!gone().contains(&first));
        let c = hand_over(draw(3));
        assert_ne!(c.get(), first);
        (0..REST).for_each(|_| _ = crate::next_frame());
        let d = hand_over(draw(4));
        assert_eq!(d.get(), first);
        // The old one goes before the new one comes.
        assert!(gone().contains(&first) && !gone().contains(&first));
        let new = take();
        assert_eq!(new.last().map(|(n, d)| (*n, d.enlarged)), Some((first, 4)));
    }
}
