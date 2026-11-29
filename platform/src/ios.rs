// SPDX-License-Identifier: MIT
//! iOS: the gamepads through Apple's GameController framework (gilrs, Bevy's gamepads, has no
//! iOS backend), read each frame as one PlayStation pad, as Bevy's gamepads are elsewhere.

use crate::pad;
use objc2_game_controller::{GCController, GCControllerButtonInput, GCDevice};

/// The connected controllers' buttons together (`pad`'s bits) and the direction the first of
/// them is pushed in (x right, y up, -1 to 1), with the style of the one whose buttons are held.
pub fn pads() -> (u16, f32, f32) {
    let mut buttons = 0u16;
    let (mut x, mut y) = (0.0f32, 0.0f32);
    // SAFETY: GameController's class and instance methods, called as documented; the objects
    // are retained for as long as they are used.
    unsafe {
        for c in GCController::controllers().iter() {
            let Some(g) = c.extendedGamepad() else {
                continue;
            };
            let held = |b: &GCControllerButtonInput| b.isPressed();
            let mut mine = 0u16;
            for (b, bit) in [
                (g.buttonA(), pad::CROSS),
                (g.buttonB(), pad::CIRCLE),
                (g.buttonX(), pad::SQUARE),
                (g.buttonY(), pad::TRIANGLE),
                (g.leftShoulder(), pad::L1),
                (g.rightShoulder(), pad::R1),
                (g.leftTrigger(), pad::L2),
                (g.rightTrigger(), pad::R2),
                (g.buttonMenu(), pad::START),
            ] {
                if held(&b) {
                    mine |= bit;
                }
            }
            for (b, bit) in [
                (g.buttonOptions(), pad::SELECT),
                (g.leftThumbstickButton(), pad::L3),
                (g.rightThumbstickButton(), pad::R3),
            ] {
                if b.is_some_and(|b| held(&b)) {
                    mine |= bit;
                }
            }
            if mine != 0 {
                pad::set_style(style_of(&c));
            }
            buttons |= mine;
            // The directional buttons push all the way; the stick as far as it is pushed.
            let d = g.dpad();
            let s = g.leftThumbstick();
            let (dx, dy) = (d.xAxis().value(), d.yAxis().value());
            let (v, w) = if dx != 0.0 || dy != 0.0 {
                (dx, dy)
            } else {
                (s.xAxis().value(), s.yAxis().value())
            };
            if x == 0.0 && y == 0.0 {
                (x, y) = (v, w);
            }
        }
    }
    (buttons, x, y)
}

/// Whose buttons a controller has, by its product category ("DualSense", "Xbox One", "Switch
/// Pro Controller", …); Xbox-like for others.
fn style_of(c: &GCController) -> pad::Style {
    // SAFETY: a property of a live controller.
    let name = unsafe { c.productCategory() }.to_string();
    if name.contains("DualShock") || name.contains("DualSense") {
        pad::Style::PlayStation
    } else if name.contains("Switch") || name.contains("Joy-Con") {
        pad::Style::Nintendo
    } else {
        pad::Style::Xbox
    }
}

/// The app's audio session: playback, active. An app that sets none gets the "solo ambient"
/// category, which the ring/silent switch mutes; a game's sound plays regardless of it, as
/// videos do. Before the audio starts.
pub fn audio_session() {
    use objc2_avf_audio::{AVAudioSession, AVAudioSessionCategoryPlayback};
    // SAFETY: AVFAudio's documented calls on the shared session, from the main thread before
    // anything plays.
    unsafe {
        let session = AVAudioSession::sharedInstance();
        if let Some(category) = AVAudioSessionCategoryPlayback {
            if let Err(e) = session.setCategory_error(category) {
                eprintln!("ios: the audio session's category: {e:?}");
            }
        }
        if let Err(e) = session.setActive_error(true) {
            eprintln!("ios: the audio session not active: {e:?}");
        }
    }
}
