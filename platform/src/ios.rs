// SPDX-License-Identifier: MIT
//! iOS: the gamepads through Apple's GameController framework (gilrs, Bevy's gamepads, has no
//! iOS backend), read each frame as one PlayStation pad, as Bevy's gamepads are elsewhere.

use crate::pad;
use objc2_game_controller::{
    GCController, GCControllerButtonInput, GCControllerDirectionPad, GCDevice,
};

/// The connected controllers as one: their buttons together, the sticks of the first that pushes
/// them, with the style of the one whose buttons are held.
pub fn pads() -> pad::PadState {
    let mut buttons = 0u16;
    let (mut stick, mut right, mut triggers) = ((0.0, 0.0), (0.0, 0.0), (0.0f32, 0.0f32));
    // SAFETY: GameController's class and instance methods, called as documented; the objects
    // are retained for as long as they are used.
    unsafe {
        for c in GCController::controllers().iter() {
            let Some(g) = c.extendedGamepad() else {
                continue;
            };
            let held = |b: &GCControllerButtonInput| b.isPressed();
            let d = g.dpad();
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
                (d.up(), pad::UP),
                (d.right(), pad::RIGHT),
                (d.down(), pad::DOWN),
                (d.left(), pad::LEFT),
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
            // (Apple's y points up, ours down.)
            let way = |s: &GCControllerDirectionPad| (s.xAxis().value(), -s.yAxis().value());
            if stick == (0.0, 0.0) {
                stick = way(&g.leftThumbstick());
            }
            if right == (0.0, 0.0) {
                right = way(&g.rightThumbstick());
            }
            triggers.0 = triggers.0.max(g.leftTrigger().value());
            triggers.1 = triggers.1.max(g.rightTrigger().value());
        }
    }
    pad::PadState::new(buttons, stick, right, triggers)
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
