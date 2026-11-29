// SPDX-License-Identifier: MIT
//! The project's changes to the game: hooks at guest addresses, listed in `game.toml`
//! (`[binary.patch] hooks`) and installed here into the dispatcher. None yet: the game runs as
//! shipped (docs/PLAN.md, M10). Also compiled into the browser player.

/// The program's own settings file in the user directory (the window's renderer and, later, the
/// switches of our option pages). The game keeps its own settings in the registry.
pub const SETTINGS: &str = "TheStingRecomp.cfg";

/// The settings' line that picks the window's graphics (`renderer=auto` or `renderer=opengl`).
pub const RENDERER: &str = "renderer";

/// Installs the hooks. Called once before the game's entry point runs.
pub fn register() {}
