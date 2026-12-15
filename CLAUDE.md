# TheStingRecomp – orientation for a new working session

Static recompilation of Neo Software's burglary strategy game *The Sting!* (German: *Der Clou! 2*, JoWooD, 2001)
into **Rust**: the original 32-bit Windows executable is translated ahead of time, and the translated code runs on a
Rust runtime, our own reimplementation of the Windows and DirectX calls it makes (the "HLE" layer), and a Bevy/wgpu
platform layer. Built from `../TechnoMageRecomp` (github.com/GameRecomp/TechnoMageRecomp, imported at `48d90c3`, its
shared changes taken up to its 1.0.0): the same architecture and conventions, **no C anywhere**, **no SDL**.

This page is enough to build, run, check and find the right file. Then, as needed:

| Question | Read |
|---|---|
| How do the parts work together? Which module does what? | `docs/ARCHITECTURE.md` |
| Commands, environment variables, scripted runs, measuring, packaging, VS Code | `docs/DEVELOPMENT.md` |
| What is done, what is open, **why something is as it is** (decision log, newest last) | `docs/PLAN.md` |
| How the game behaves, guest addresses, formats, the builds | `docs/RESEARCH.md` |
| Media, executables, hashes | `docs/TARGETS.md`, `games/thesting/game.toml` |
| What the original itself gets wrong; what a release says | `docs/ORIGINAL-BUGS.md`, `docs/RELEASE-NOTES.md` |

Older entries of the plan describe what was expected before the game ran (Direct3D 8, MCI videos, a `.x` parser).
Where they disagree with this page or the decision log, the later one holds.

## State (2026-12-14)

- **Works, seen in runs**: all seven releases (de, en, fr, es, pl, hu, ru) reach their menus. In German the 3D city,
  videos, CD music, sounds, saving and loading; in English the 2.x tutorial. The converter makes Linux packages (of
  several languages too) and one for the Nintendo Switch (not tried on a console); the game also runs in the browser
  (Firefox).
- **Our additions**: widescreen, antialiasing and anisotropic filtering (switches on the game's own video page),
  smooth textures, a frame rate limit and the frame rate shown (added to it), an information page, the manual (where a CD has
  one as a PDF: de, pl, hu), several languages
  in one package and the choice among them,
  resolutions up to 1600x1200 and a native one, a hardware cursor, `config.json`, saved games and plans as JSON, the
  window as it was left, gestures and a keyboard for touch screens, a pointer led by a
  gamepad (the planning of a burglary not tried with it).
- **Open**: playing it through by hand; the other platforms' packages (CI
  builds them; no start on a real system is recorded);
  M9 (release) and the rest of M10. The options pages were seen in all seven releases, what they set was tried in
  German; antialiasing and anisotropic filtering do nothing in the browser yet.

## Build, run, check

```sh
# Once: the game from its medium (orig/ is git-ignored; another language: docs/DEVELOPMENT.md, "Inputs")
cargo run -p rc-cli --release -- extract orig/2003-07.BIN                # → orig/thesting/cd-de/

# Every day: the game's code as machine code by Cranelift (lifts by itself when needed; seconds after a change)
cmake --preset dev && cmake --build --preset dev                         # → build/dev/bin/thesting
build/dev/bin/thesting --game-dir orig/thesting/cd-de

# Before each commit
cargo fmt --all
RC_NO_GENERATED=1 cargo clippy --all-targets -- -D warnings
RC_NO_GENERATED=1 cargo clippy -p thesting-web --target wasm32-unknown-unknown -- -D warnings
RC_NO_GENERATED=1 cargo test -p rc-hle -p rc-platform -p rc-runtime      # and the crates you touched
tools/audit.sh                                                           # what the pre-commit hook and CI run
```

The other way, the lifted **Rust** compiled in (presets `release`, `dev-rust`), builds about 170 MB of source in 64
shard crates: many minutes to hours and much memory, so use `-j 2`. It is needed only to step through lifted code
or for a release build. `RC_NO_GENERATED=1` leaves the lifted code out.

**Look at the result yourself**, without a window: this run ends in the first 3D room (checked 2026-12-13).

```sh
RC_HEADLESS=1 RC_USER_DIR=target/try RC_RENDER_OUTPUT=1280x720 RC_FRAMES=2000 RC_TRACE=fps \
  RC_SCREENSHOT=target/room.ppm RC_SCREENSHOT_FRAME=1900 \
  RC_INPUT="20:esc 60:esc 100:esc 140:esc 180:esc 220:esc 1500:move@480,552 1510:click@480,552 1520:move@150,150" \
  build/dev/bin/thesting --game-dir orig/thesting/cd-de
```

Always set `RC_USER_DIR`, or the run uses the player's own saves and settings. Clicks are in the game's resolution,
which the native setting takes from `RC_RENDER_OUTPUT` (1280x720 gives 960x720): another size needs other
coordinates. More in `docs/DEVELOPMENT.md`, "Scripted runs" and "Measuring".

## Where to change what

| Task | Place |
|---|---|
| A Windows or DirectX function | `hle/src/<dll>.rs` (`kernel32`, `user32`, `gdi`, `msvcrt`, `ddraw`, `d3d`, `dinput`, `dsound`, ...) |
| Something only this game needs, guest addresses | `games/thesting/src/patches.rs`, its hooks listed per build in `games/thesting/game.toml` |
| Touch: gestures / what is where / the keyboard | `platform/src/gestures.rs` / `games/thesting/src/fingers.rs` / `hle/src/screen_keyboard.rs`, `typing.rs` |
| Gamepad: what its buttons do / what is where | `platform/src/gamepad.rs` / `games/thesting/src/fingers.rs` |
| The manual: its entry and files / the viewer over the game / input for it | `games/thesting/src/manual.rs`, `information.rs` / `viewer/` / `platform/src/capture.rs` |
| Saved games and plans (JSON, every value) | `games/thesting-save/`, `games/thesting/src/saves.rs` |
| The program's start, settings, window defaults | `games/thesting/src/lib.rs`, `hle/src/config.rs` |
| Window, mouse, keyboard, gamepads, full screen | `platform/src/bevy_app.rs`; scripted input and video skipping: `hle/src/lib.rs` |
| The picture: a draw's vertices / batches, flips, render thread / wgpu | `hle/src/raster.rs` / `hle/src/d3d.rs` / `platform/src/gpu/` (browser: `gpu/web.rs`, `web/gl.js`) |
| Videos / CD music / sounds | `hle/src/amstream.rs` and `mpeg/` / `hle/src/mci.rs` / `hle/src/dsound.rs`, `mixer.rs` |
| Guest memory, threads, calls, files, gdb | `runtime/src/` |
| The translation itself | `recomp/crates/` (`rc-discover` → `rc-x86` → `rc-ir` → `rc-emit-*`) |
| The converter page and player | `web/`, `games/thesting-web/` |

## Facts that matter

- **The game draws with Direct3D 7** through DirectDraw 7. `D3D8.DLL` is only loaded by its DirectX version check.
  Its videos (MPEG-1) come through DirectShow's multimedia streams, its music from the CD's audio tracks (MCI).
- The executable (`Clou2.exe` German V1.0d; 2.x: `Sting.exe`, Hungarian `nagybalhe.exe`, Russian `VaBank.exe`): MSVC 6, C++ exceptions, base `0x400000`, **no relocations**. Lifted:
  the executable, `MFC42.DLL` (at `0x01000000`) and `MSVCIRT.DLL` (at `0x01100000`). Everything else is HLE, `MSVCRT`
  too. The only import without an implementation is `d3dxof!DirectXFileCreate`, which no run has reached.
- **Five executables run the seven releases**: English and Spanish run on the French V2.0j, as their own are inside
  SecuROM, which is never undone here. An address in `patches.rs` must be found for all five, and usually only the
  German game is on disk. So find things by behaviour or by a checked search in memory, with "hidden" or "off" as
  the fallback, rather than by a new address.
- **Guest threads are cooperative**: one runs at a time. The game's draws are made on the drawer's thread
  (`d3d::drawer`) and a frame is drawn on the render thread while the game goes on to the next
  (`d3d::batch::flip_beside`); whatever touches the batch or the renderer on the game's thread goes through `batch`,
  `renderer()` or `settle()` first (they wait for both), and a job for either thread must not read guest memory.
- **Settings** are in `config.json` in the user directory: `graphics` and `window` are ours, `registry` is what the game
  keeps in the registry. The game writes its settings only when its window is destroyed.
- Inputs are abandonware from archive.org; `docs/TARGETS.md` lists them with hashes.

## Traps

- Changing `hooks` or `points` in `game.toml` needs a new lift. The CMake build does it; a plain cargo build stops.
- `RC_CLOCK=virtual` makes runs reproducible, also past the loading screen, but that takes some 12,000 frames with it
  (four minutes): `RC_FRAME_HASHES_OF` from there on. Two programs are the same if all hashes are.
- With the real clock two runs never give the same picture: the figure moves and the lanterns flicker. Compare
  against a second run of the **old** program before calling a difference a bug.
- Frame times depend on what else the machine does. Measure old and new back to back, more than once.
- Headless the pointer is in the picture; with a window it is the system's cursor, missing from screenshots.
- The process can end with code 0 although a thread panicked: look for `panicked` in the log too.
- The power lines stay jagged with antialiasing: they are alpha-tested textures, not edges.

## Conventions (same as TechnoMageRecomp)

- **Rust only**: no C/C++/assembly sources, no SDL; `tools/audit.sh` refuses C sources.
- Shared recompiler and runtime code stays general; game-specific behaviour goes into `games/thesting/`.
- Never commit, upload or paste game files, generated code, disassembly or decompiled code. Addresses and
  behaviour described in our own words are fine.
- Every source file starts with `SPDX-License-Identifier: MIT`; no absolute home paths.
- Docs, code and comments in English (the maintainer writes in German).
- Commits in logical steps, each finished and checked step at once; push only when asked. Author **and** committer
  `TerminShock <357108427+TerminShock@users.noreply.github.com>` (as in the initial commit), set through
  `GIT_AUTHOR_NAME`, `GIT_AUTHOR_EMAIL`, `GIT_COMMITTER_NAME` and `GIT_COMMITTER_EMAIL`. Never the local git identity.
  Messages describe the change only: no AI tools, models or attribution trailers. `tools/hooks/` enforces both the
  message and the audit, once switched on for the clone: `git config core.hooksPath tools/hooks`.
- No personal data anywhere in the repository.
- Keep the docs current: tick `docs/PLAN.md`, findings to `docs/RESEARCH.md` (unknowns **(open)**), decisions to
  the decision log, new builds to `docs/TARGETS.md` and the manifest first. Keep "State" and "Traps" here true.
- `/tmp` may be a RAM disk and the disk is not large (`target/` alone grows past 20 GB): big artifacts go under
  `target/` or `orig/`, and intermediate images are deleted after use.
