// SPDX-License-Identifier: MIT
//! The game's round buttons are a ball, a symbol on it and a gloss over both. Those of the map it
//! opens over the world (its cross, its glasses) have no gloss: the ball looks half white and half
//! black there. The map finds its elements by their number in its list, so none is added to it; the
//! gloss is drawn after the list, by the game's own function, from the ball's element.

use super::*;

/// In an element: whether it is shown, its texture, and how it is drawn.
const SHOWN: u32 = 0x10;
const TEXTURE: u32 = 0xb0;
const DRAWN: u32 = 0x134;
/// Of its four corners: how far down the texture.
const DOWN: [u32; 4] = [0x38, 0x58, 0x78, 0x98];
/// What [`DRAWN`] is for a ball (what is transparent left out) and for a gloss (adding light).
const CUT_OUT: u32 = 4;
const ADDED: u32 = 2;
/// How near elements are drawn: 0.5, as a float.
const NEAR: u32 = 0x3f00_0000;

/// Which of a list's elements are balls whose gloss is missing: a ball, shown, with a symbol after
/// it, and after that no gloss.
fn without(list: &[Element], ball: u32, gloss: u32) -> Vec<u32> {
    let is = |e: Option<&Element>, texture: u32| e.is_some_and(|e| e.texture == texture);
    (0..list.len())
        .filter(|&i| is(list.get(i), ball) && list[i].shown && list[i].drawn == CUT_OUT)
        .filter(|&i| list.get(i + 1).is_some_and(|symbol| symbol.shown))
        .filter(|&i| !is(list.get(i + 2), gloss))
        .map(|i| list[i].at)
        .collect()
}

struct Element {
    at: u32,
    shown: bool,
    /// Of a symbol this is something else, and no texture's address.
    texture: u32,
    drawn: u32,
}

fn elements(m: Mem, list: u32) -> Vec<Element> {
    // (The game's list has its length before its entries.)
    let n = if list == 0 { 0 } else { m.ld32(list - 0x10) };
    (0..n.min(256))
        .map(|i| m.ld32(list + 4 * i))
        .filter(|&at| at != 0)
        .map(|at| Element {
            at,
            shown: m.ld8(at + SHOWN) != 0,
            texture: m.ld32(at + TEXTURE),
            drawn: m.ld32(at + DRAWN),
        })
        .collect()
}

/// A window's elements are drawn (`this` in esi, its list at 0x48).
pub fn after_list(c: &mut Cpu) {
    let (m, b) = (c.mem(), build());
    let (ball, gloss) = (m.ld32(b.ball), m.ld32(b.gloss));
    if ball == 0 || gloss == 0 {
        return;
    }
    let list = m.ld32(c.r[ESI] + 0x48);
    for at in without(&elements(m, list), ball, gloss) {
        m.st32(at + TEXTURE, gloss);
        m.st32(at + DRAWN, ADDED);
        // (The ball's picture is upside down in its file, the gloss's is not.)
        let down = DOWN.map(|k| m.ld32(at + k));
        for (k, v) in DOWN.iter().zip(down) {
            m.st32(at + k, (1.0 - f32::from_bits(v)).to_bits());
        }
        call_member(c, b.element, at, &[NEAR]);
        for (k, v) in DOWN.iter().zip(down) {
            m.st32(at + k, v);
        }
        m.st32(at + TEXTURE, ball);
        m.st32(at + DRAWN, CUT_OUT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ball_with_its_gloss_gets_no_second() {
        const BALL: u32 = 100;
        const GLOSS: u32 = 200;
        let e = |at, texture, drawn, shown| Element {
            at,
            shown,
            texture,
            drawn,
        };
        let list = [
            e(1, BALL, CUT_OUT, true),
            e(2, 7, 0, true),
            e(3, GLOSS, ADDED, true),
            // The map's: without, and one that is hidden.
            e(4, BALL, CUT_OUT, true),
            e(5, 7, 0, true),
            e(6, BALL, CUT_OUT, false),
            e(7, 7, 0, false),
            e(8, BALL, CUT_OUT, true),
            e(9, 7, 0, true),
        ];
        assert_eq!(without(&list, BALL, GLOSS), [4, 8]);
        assert!(without(&list[..1], BALL, GLOSS).is_empty());
    }
}
