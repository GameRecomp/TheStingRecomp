# Development

## Requirements

- Rust stable (`rust-toolchain.toml` installs `rustfmt`, `clippy` and the `wasm32-unknown-unknown` target).
- Nothing else: no C compiler, no SDL. CMake (3.25) and Ninja only for the optional IDE front end below. On Linux Bevy needs the usual system libraries (Vulkan or GL driver,
  X11 or Wayland, ALSA or PulseAudio/PipeWire, udev for gamepads) and their development packages to build.
- For the difftests (M3): the `i686-unknown-linux-gnu` target.
- For the browser build (M8): `wasm-bindgen-cli` matching the crate version.

## Inputs

Put the media into `orig/` (git-ignored), or let the recompiler download them (M1):

```sh
cargo run -p rc-cli --release -- download --dest orig thesting de   # archive.org, checked by SHA-256
cargo run -p rc-cli --release -- extract orig/2003-07.BIN            # → orig/thesting/cd-de/ (about 5 s)
```

The other languages the same way (`en`, and those docs/TARGETS.md lists once they are pinned). `extract` reads the
data track (ISO 9660), unpacks the Wise installer, copies the executable from `Setup/`, the videos
(`Game/Movies/`) to `cd/` and the audio tracks to `cd/tracks/` (for the virtual CD drive's MCI `cdaudio`).

## Build and run

```sh
cargo run -p rc-cli --release -- lift orig/thesting/cd-de   # → generated/thesting/ (64 shard crates)
cargo build --release -p thesting                      # build time measured in M3
target/release/thesting --game-dir orig/thesting/cd-de
```

Which executable the English variant runs is open (docs/RESEARCH.md, "Versions"). A build without lifted code (`RC_NO_GENERATED=1`) is
the template the converter puts its Cranelift code beside; it runs a package's `data/code-<target>-….bin`.

### The mouse pointer

With a window the game's pointer is a hardware cursor (`patches::pointer`, `rc_platform::cursor`): the game's blit of
it is left out of the frame, so `RC_SCREENSHOT` shows none but writes it as `<file>.cursor.pam` (RGBA).
`RC_TRACE=cursor` counts its images. Headless runs have the pointer in the frame, as the game draws it.

The right button turns the camera by the mouse's raw movements (DirectInput). A virtual machine's mouse tells
positions instead, which the window library hands on as movements: `bevy_app::Movement` notices ("[input] the mouse
tells positions") and takes the way of the cursor, which then ends at the screen's edge. `RC_MOUSE=cursor` asks for
this from the start.

### Quick builds: machine code instead of Rust

```sh
cargo run -p rc-cli --release -- lift --native host orig/thesting/cd-de   # → generated/thesting/native/, 7 s
cargo build -p thesting --no-default-features --features window,gpu        # no shard crates
target/debug/thesting --game-dir orig/thesting/cd-de
```

Compiling the lifted Rust is what takes long. Without the shell's `lifted` feature it is left out, and the program
loads the code that Cranelift made (`rc-emit-native`, as in the converter's packages), found by the executable's hash.
A clean `dev` build takes nine minutes instead (the crates that are not ours are optimised in dev builds too, or the
game runs at half its speed; they are compiled once), one after a change in the runtime or the HLE 18 seconds. In CMake this
is `RC_CODE=native`, the `dev` preset. Both kinds keep their objects side by side in `target/`.

gdb knows the functions by their guest addresses (`rc_runtime::gdb`, x86-64 Linux): `break f_0053fe41`, and the call
stack goes through them. There are no lines or variables of lifted code; the registers are in the HLE functions'
`c` (`p/x c.r`). To step through lifted code use the `dev-rust` preset.

### Options of the program (environment)

| Variable | Effect |
|---|---|
| `RC_GAME_DIR` | the installed game (same as `--game-dir`) |
| `RC_USER_DIR` | where saves and `the game's registry key` go (default: the platform's data directory) |
| `RC_HEADLESS=1` | no window (same as `--headless`); frames only for screenshots |
| `RC_RENDERER=soft` | Direct3D in the software rasterizer instead of wgpu |
| `WGPU_BACKEND=vulkan` (or `gl`, `dx12`, `metal`) | the graphics backend, for the window and the headless renderer alike (headless otherwise takes any: OpenGL in a virtual machine with llvmpipe, which misses some copies, docs/RESEARCH.md); without it the window follows the settings' `"renderer": "auto"` (the default: Vulkan, Direct3D 12, Metal; on Windows Vulkan, Direct3D 12 only with DXC's `dxcompiler.dll`, else OpenGL) or `"renderer": "opengl"` in `config.json` |
| `RC_FRAMES=n` | end after `n` presented frames |
| `RC_SCREENSHOT=file.ppm`, `RC_SCREENSHOT_FRAME=n` | write frame `n` (default: the first) |
| `RC_INPUT="frame:key …"` | scripted input: `esc enter space ctrl alt z x m i s q tab f11 f12 up down left right click@x,y move@x,y press@b release@b wheel@n turn@dx,dy` (mouse button b: 0 left, 1 right, 2 middle; the wheel, 120 a notch; a raw movement), `close` (the window's close button) (`a-b:key` holds a key from frame a to b), the gamepad held four frames: `pad-square pad-triangle pad-cross pad-circle pad-l1 pad-l2 pad-r1 pad-r2 pad-select pad-start pad-left pad-right pad-up pad-down`, an on-screen button at `tap@x,y`; `fullscreen` switches between window and full screen as F11 does; `point@x,y` moves the pointer to a point of the screen with its margins (`move@` and `click@` take the game's coordinates) |
| `RC_PAD_STYLE=playstation\|xbox\|nintendo`, `RC_TOUCH=1` | scripted runs: the gamepad's buttons as that maker's; touch as the input in use (the on-screen buttons shown) |
| `RC_RENDER_OUTPUT=WxH` | without a window: the window size native resolution and widescreen follow (scripted runs) |
| `RC_AUDIO=alsa` | Linux: the sound through Bevy's audio (ALSA) rather than straight to PulseAudio or PipeWire's server for its clients (`libpulse-simple`, loaded at run time; ALSA when it is missing) |
| `RC_CLOCK=virtual` | the guest's clock advances by frames (reproducible runs; smooth textures and fonts are enlarged at once, not in the background); it stands still between frames, so the game waits for ever where it polls `QueryPerformanceCounter` without drawing (after loading, frame 1600 or so of a scripted run): the real clock for anything longer |
| `RC_TRACE=imports,files,fps,debug,rumble` | trace import calls, file opens, frame rate and where its time goes, `OutputDebugString`, the force feedback's strength |
| `RC_TRACE=windows` | `ShowWindow` and window positions (and the WebBrowser's rectangles) |
| `RC_TRACE=eh,res,gdi` | exceptions as they are dispatched, caught and unwound (which frame takes the continuation); `FindResourceA`; GDI text and blits |
| `RC_WATCH=<hex address>` | a 32-bit guest value checked at every indirect call and import: each change logged with the call it came before (thread, `esp`, `ebp`, return address) |
| `RC_TRACE=profile` (`RC_PROFILE=file.csv`) | a frame profiler: per frame the time of each section (game code, Direct3D recording, the GPU batch's read, upload, wait and write-back, the picture with native resolution, presenting, copies, sleeps; `render_thread` is the frame before drawn beside the game and not part of the sum, `gpu_wait` then the wait for it), one CSV line a frame (`hle::profile`) |
| `RC_GPU_RESIDENT=0` | every Direct3D batch read back into guest memory and the frame shown from there, as before the frame stayed on the GPU (to compare) |
| `RC_GPU_SYNC=1` | wait for the GPU at each frame's end (measuring its work with `RC_TRACE=profile`) |
| `RC_WINDOW_SHOT=frame:file.ppm` | the window's picture as Bevy rendered it, once that frame has been shown (under `xvfb-run` too, where a screen capture shows no Vulkan window) |
| `RC_FRAME_HASHES=file` | a line per frame shown: its size and a hash of its pixels; two scripted runs (virtual clock) before and after a change compared frame by frame show any change in the picture |

A scripted run (the keys and frames to the first scene are worked out in M5):

```sh
RC_HEADLESS=1 RC_INPUT="20:esc 60:esc 100:enter" RC_FRAMES=600 RC_SCREENSHOT=menu.ppm RC_SCREENSHOT_FRAME=590 \
  RC_TRACE=fps target/release/thesting --game-dir orig/thesting/cd-de
```

## The project's changes to the game

`games/thesting/src/patches.rs` (also compiled into the browser player) wraps functions of the game that
`[binary.patch] hooks` in `game.toml` lists: the lifter routes calls to them through the dispatcher, where
`patches::register` installs the wrappers, and a wrapper runs the game's own function with
`dispatch::call_original`. Changing the list needs a new lift: the lift writes what it applied
(`lift-inputs.txt` beside the lifted code), a cargo build stops when that is not what `game.toml` has
(`rc_manifest::stale_lifts`), and the CMake build lifts again by itself. `[binary.patch] points` run our code
before an instruction, with the CPU's state. The changes are the video options page's
(three switches of ours: widescreen, antialiasing, anisotropic filtering, and the resolutions) and the pointer.
The program's own settings (`renderer`: "auto" or "opengl", `widescreen`, `antialiasing`, `anisotropic`) are in
`config.json` in the user directory, section `graphics` (`"resolution"`: "native", the default, or "1280x960", ...); the game's own settings are its section `registry` (the values
the game writes under its key; `rc_hle::config`, `rc_hle::advapi32`). `TheStingRecomp.cfg` and `registry.txt` of
older versions are read once, when there is no `config.json` yet. Section `window`: its size and whether it is full
screen, as it was left. The game writes its settings when its window is destroyed, so closing ours does that first.

## Convert (what players run)

```sh
RC_NO_GENERATED=1 CARGO_TARGET_DIR=target/template cargo build --release -p thesting
curl -fsSL -o target/appimage-runtime \
  https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-$(uname -m)
cargo run -p rc-cli --release -- template --game thesting --system linux \
  --shell target/template/release/thesting --runtime target/appimage-runtime \
  --icon tools/icons/thesting.svg -o templates/TheSting-linux.zip
cargo run -p rc-cli --release -- convert orig/2003-07.BIN --templates templates --system linux
```

`convert` reads the medium (and its supplements beside it), lifts and compiles the code with Cranelift, and
writes a package that runs on its own: the program, `data/game/` (the installed files and the CD's folders) and
the code; a zip, for Android an APK, and for Linux one AppImage holding everything (the converter page makes
the same). The AppImage is the AppImage runtime (type2-runtime, static, MIT; the template carries the one for
its machine) followed by a SquashFS image that `rc_convert::squashfs` writes itself, uncompressed (the game's
files are mostly compressed already, and a browser needs no compressor): `AppRun` (the shell, which finds
`data/` beside it), `thesting.desktop`, `thesting.svg`, `data/code-*.bin` and `data/game/`. The image's
tables are laid out from the file list first, so the files stream straight in. It needs FUSE to start;
without it `--appimage-extract-and-run`. A template made without `--runtime` gives a zip as before.

The systems are `windows`, `linux` (x86-64), `windows-arm64`, `linux-arm64`, `macos`, `android` and `ios` (macOS: an
app bundle, `TheSting.app`, its shell universal and signed ad hoc on the macOS runner; iOS: an unsigned IPA, the
game's code written into the shell program's section `__TEXT,__rcode` (`rc_convert::macho`), for a sideloading
tool such as AltStore or Sideloadly to sign and install; the iOS shell is built with
`cargo build --profile dist -p thesting --target aarch64-apple-ios` on a Mac with Xcode, its template made with
`recomp template --system ios --icon tools/icons/thesting.svg`, which draws the app's icons from the SVG). A template is
the shell built on that machine (CI builds the ARM64 ones on GitHub's `ubuntu-22.04-arm` and `windows-11-arm`
runners); the converter itself compiles the code for any of them on any machine (Cranelift's targets
`x86_64-sysv`, `x86_64-windows`, `arm64-linux`, `arm64-windows`, `arm64-apple`).

**Linux builds on the oldest Ubuntu runner.** A Linux program needs the glibc it was linked against or a
newer one: built on `ubuntu-latest` it refuses older systems ("GLIBC_2.xx not found"). The Pages and release
workflows build the Linux shells and the converter on the oldest Ubuntu GitHub still offers (`ubuntu-22.04`,
`ubuntu-22.04-arm`, glibc 2.35); when GitHub retires it, move to the next oldest, never to `ubuntu-latest`.

**Caches.** Every Rust job restores `~/.cargo` and `target/` with `Swatinem/rust-cache` (keyed by the toolchain,
the host and `Cargo.lock`). Only runs on `main` save them, so branches and pull requests do not crowd out the
10 GB the repository gets. The Pages and release builds of the shells share a key (`dist`), as do their
Android jobs (`android`): a version tag restores what the last Pages run on `main` built and saves nothing.

**Superseded runs.** A new CI run cancels the one still running for the same branch or pull request
(`concurrency`, keyed by the workflow and the ref); a new Pages run cancels the one before. Release runs are
never cancelled.

### Windows under Wine

A Windows shell can be built and tried on Linux without Windows' SDK: the GNU target with MinGW, then a template
and a package as above, run with 64-bit Wine (`wine64`; Debian's packages can be unpacked with `dpkg-deb -x`
where there is no root, with `zlib1.dll` from `libz-mingw-w64` beside Wine's DLLs).

```sh
rustup target add x86_64-pc-windows-gnu
RC_NO_GENERATED=1 CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
  cargo build --release -p thesting --target x86_64-pc-windows-gnu
cargo run -p rc-cli --release -- template --game thesting --system windows \
  --shell target/x86_64-pc-windows-gnu/release/thesting.exe -o templates/TheSting-windows.zip
cargo run -p rc-cli --release -- convert orig/2003-07.BIN --templates templates --system windows
```

The releases are built with MSVC on GitHub's Windows runners; the program is the same apart from the C runtime.
`WGPU_BACKEND` picks the backend there too (under Wine, Direct3D 12 goes through vkd3d).

### Android

```sh
export ANDROID_HOME=~/Android/Sdk ANDROID_NDK_HOME=$ANDROID_HOME/ndk/<version>
tools/build-android build/TheSting-shell.apk          # arm64-v8a and x86_64, unsigned
cargo run -p rc-cli --release -- template --game thesting --system android \
  --shell build/TheSting-shell.apk -o templates/TheSting-android.zip
cargo run -p rc-cli --release -- convert orig/2003-07.BIN --templates templates --system android
```

The shell is the same program built as `libthesting.so` (`cargo rustc --crate-type cdylib`, without lifted
code) in Android's `NativeActivity`; `tools/build-android` needs the SDK's `platforms/android-*` and
`build-tools/*` (aapt2) and the NDK (its clang links), no JDK. `convert` writes `TheSting.apk`: the shell,
the code for arm64 and x86-64 and the game's files under `assets/data/`, signed with the converter's built-in
key. On its first start the app unpacks them into its storage (`rc_platform::android`), and again when an
update brings a different `files.txt`. The program's log (stderr) goes to `log.txt` in
`Android/data/io.github.gamerecomp.thestingrecomp/files/`; `adb logcat` has Bevy's. Settings and saves are
in the app's private storage.

## The browser (converter page and player)

```sh
tools/build-web out/site templates            # rc-web and thesting-web for wasm32, the page; templates optional
python3 -m http.server -d out/site 8000       # then http://localhost:8000/
```

The page converts in a worker and stores the game in the browser (OPFS); `play.html` plays it. Before it starts,
`play.html` has the worker make the game's code again from the stored files when the site's converter makes
different code (`code_version`; a new version, new hooks). The game's mouse pointer is the canvas's cursor there
(`cursor_js`). Settings in the player's address are the runtime's (`?RC_TRACE=fps`, `?RC_RENDERER=soft`).

Without a browser, the player runs in Node (software rendering) or in headless Firefox (WebGL2) on a game
converted for the browser (a directory with `game/…` and `code.wasm`):

```sh
cargo build --release --target wasm32-unknown-unknown -p thesting-web
RC_FRAMES=1100 RC_INPUT="…" RC_SCREENSHOT=room.ppm RC_SCREENSHOT_FRAME=1090 \
  node --experimental-wasm-jspi tools/play-node.mjs \
  target/wasm32-unknown-unknown/release/thesting_web.wasm GAME_DIR
tools/web-test/run GAME_DIR out "RC_FRAMES=1100&RC_TRACE=fps&shots=1090&RC_INPUT=…"
```

With `cfg=smooth_fonts%3D1%3Bwidescreen%3D1` the test page starts with those lines in the project's settings file.
With `hashes=1` the test page writes a hash of every frame to `out/hashes` (a line a frame); a run with
`RC_GPU_RESIDENT=0&RC_CLOCK=virtual` beside one without compares the WebGL2 path kept on the GPU with the read-back one.

Node needs version 24 (JSPI behind `--experimental-wasm-jspi`), Firefox 139 or later. `tools/web-test/flow.html`
(started by `tools/web-test/flow SITE OUT "lang=en&RC_FRAMES=…"`) runs the page's own flow from a built site: the release from `orig/` converted by `worker.js` into the browser's
storage, then `play.html` started in a frame (serve the site with `tools/web-test/serve.py SITE GAME OUT PORT`).

## VS Code (CMake)

`CMakeLists.txt` is a front end over cargo for IDEs; it compiles nothing itself (`LANGUAGES NONE`) and the
commands above stay the reference. With the CMake Tools and C/C++ extensions (`.vscode/extensions.json`),
VS Code picks a preset from `CMakePresets.json`, and `.vscode/` has the tasks and debug configurations:

| Preset | Cargo profile | For |
|---|---|---|
| `release` | `release` (optimised, line tables) | playing, profiling, stepping by line |
| `dev` | `dev` (full debug information), `RC_CODE=native`: the game's code by Cranelift | debugging the runtime and HLE, quick to build |
| `dev-rust` | `dev`, the lifted Rust compiled in (the shards at opt-level 1, see `Cargo.toml`) | stepping through lifted code; slow to build |
| `release-en` | `release` | the English game (`orig/thesting/cd-en`) |
| `template` | `release`, `RC_NO_GENERATED=1`, `target/template/` | the converter's shell template |

| Target | Does |
|---|---|
| `thesting` (default) | `cargo build -p thesting`; lifts first when the executables, `game.toml` or the recompiler changed (only the changed files are written, so only those shards are compiled again) |
| `lift` | `recomp lift RC_GAME_DIR` again (writes only the files that changed) |
| `recomp` | the recompiler, always `--release` |
| `inputs` | `recomp download` (asks in the terminal to accept its notice) and `recomp extract` for `RC_LANGUAGE` into `orig/` |
| `run`, `web` | play `RC_GAME_DIR`; `tools/build-web out/site` |
| `audit`, `fmt`, `clippy`, `cargo-test` | the checks, also CTest tests (`ctest --preset release`) |

The builds land in cargo's `target/` as usual and are linked (copied on Windows) into `build/<preset>/bin/`, which
the debug configurations start: the game in German or English, the scripted run to the first room, `recomp
lift`, and attaching to a running game. They use gdb through `rust-gdb` on Linux (from rustup; VS Code must find
it on `PATH`) and the Visual Studio debugger on Windows. From a terminal:

```sh
cmake --preset release
cmake --build --preset release                 # lift if needed, build the game
cmake --build --preset release --target lift   # lift again
```

## Checks

```sh
tools/audit.sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```
