# Development

## Requirements

- Rust stable (`rust-toolchain.toml` installs `rustfmt`, `clippy` and the `wasm32-unknown-unknown` target).
- CMake (3.25) and Ninja for the everyday build and VS Code: a front end that calls cargo and lifts when needed;
  cargo alone does too. No C compiler, no SDL.
- On Linux Bevy needs the usual system libraries (Vulkan or GL driver, X11 or Wayland, ALSA or PulseAudio/PipeWire, udev for gamepads) and their development packages to build.
- For the difftests (M3): the `i686-unknown-linux-gnu` target.
- For the browser build (M8): `wasm-bindgen-cli` matching the crate version.

## Inputs

Put the media into `orig/` (git-ignored), or let the recompiler download them (M1):

```sh
cargo run -p rc-cli --release -- download --dest orig thesting de   # archive.org, checked by SHA-256
cargo run -p rc-cli --release -- extract orig/2003-07.BIN            # → orig/thesting/cd-de/ (about 5 s)
```

The other languages the same way (`en`, `fr`, `es`, `pl`, `hu`, `ru`; docs/TARGETS.md). `extract` reads the
data track (ISO 9660), unpacks the Wise installer, copies the executable from `Setup/`, the videos
(`Game/Movies/`) to `cd/` and the audio tracks to `cd/tracks/` (for the virtual CD drive's MCI `cdaudio`).

## Build and run

```sh
cargo run -p rc-cli --release -- lift orig/thesting/cd-de   # → generated/thesting/ (64 shard crates)
cargo build --release -p thesting -j 2
target/release/thesting --game-dir orig/thesting/cd-de
```

This is the long way (see "Quick builds" for the everyday one): about 170 MB of Rust, a clean release build 13 minutes on
8 cores with 19 GB of memory, far longer with little; `-j 2` keeps the memory down. English and Spanish run on the
French CD's executable, which `extract` takes from that CD (a supplement: have it in `orig/` too). A build without lifted code (`RC_NO_GENERATED=1`) is
the template the converter puts its Cranelift code beside; it runs a package's `data/code-<target>-….bin`.

### The mouse pointer

With a window the game's pointer is a hardware cursor (`patches::pointer`, `rc_platform::cursor`): the game's blit of
it is left out of the frame, so `RC_SCREENSHOT` shows none but writes it as `<file>.cursor.pam` (RGBA). It is always
smoothed (`patches::smooth_pointer`): made eight times as large by the textures' scaler, which the file shows, then
brought to its size by the window or the page.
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
| `RC_USER_DIR` | where saves and `config.json` go, in its folder `thestingrecomp` (default: the platform's data directory, on Linux `~/.local/share`). Set it for every trial run: without it the run uses the player's own |
| `RC_HEADLESS=1` | no window (same as `--headless`); frames only for screenshots |
| `RC_RENDERER=soft` | Direct3D in the software rasterizer instead of wgpu |
| `WGPU_BACKEND=vulkan` (or `gl`, `dx12`, `metal`) | the graphics backend, for the window and the headless renderer alike (headless otherwise takes any: OpenGL in a virtual machine); without it the window follows the settings' `"renderer": "auto"` (the default: Vulkan, Direct3D 12, Metal; on Windows Vulkan, Direct3D 12 only with DXC's `dxcompiler.dll`, else OpenGL) or `"renderer": "opengl"` in `config.json` |
| `RC_FRAMES=n` | end after `n` presented frames |
| `RC_SCREENSHOT=file.ppm`, `RC_SCREENSHOT_FRAME=n` | write frame `n` (default: the first); `RC_SCREENSHOT_FRAME=1700-2900/50` each fiftieth of a series, as `file.ppm.1700.ppm` and so on (to see what moves) |
| `RC_INPUT="frame:key …"` | scripted input: `esc enter space ctrl alt shift tab backspace up down left right pageup pagedown home end plus minus`, the letters, the digits, `f1` to `f12`; `click@x,y move@x,y press@b release@b wheel@n turn@dx,dy` (mouse button b: 0 left, 1 right, 2 middle; the wheel, 120 a notch; a raw movement), `close` (the window's close button) (`a-b:key` holds a key from frame a to b), the gamepad held four frames: `pad-square pad-triangle pad-cross pad-circle pad-l1 pad-l2 pad-r1 pad-r2 pad-select pad-start pad-left pad-right pad-up pad-down`, or as it stays until the next: `pad@cross+l1,x,y,rx,ry,l,r` (buttons, the sticks from -1 to 1, the triggers from 0 to 1; `pad@` lets go), an on-screen button at `tap@x,y`; `fullscreen` switches between window and full screen as F11 does; `point@x,y` moves the pointer to a point of the screen with its margins (`move@` and `click@` take the game's coordinates) |
| `RC_PAD_STYLE=playstation\|xbox\|nintendo`, `RC_TOUCH=1` | scripted runs: the gamepad's buttons as that maker's; touch as the input in use (the on-screen buttons shown) |
| `RC_RENDER_OUTPUT=WxH` | without a window: the window size native resolution and widescreen follow (scripted runs) |
| `RC_WINDOW_SIZE=WxH` | the window's size at the start, instead of the one kept |
| `RC_MOUSE=cursor` | the camera follows the cursor's way, not the mouse's raw movements ("The mouse pointer") |
| `RC_AUDIO_DUMP=file.wav` | the mixed sound into a file (to check sound without speakers) |
| `RC_AUDIO=alsa` | Linux: the sound through Bevy's audio (ALSA) rather than straight to PulseAudio or PipeWire's server for its clients (`libpulse-simple`, loaded at run time; ALSA when it is missing) |
| `RC_CLOCK=virtual` | the guest's clock advances by frames (reproducible runs; smooth textures and fonts are enlarged at once, not in the background); between frames it moves only where a game asks for the time over and over (2,000 times). The loading screen draws at each step with it: the first room comes at frame 12,300 or so |
| `RC_TRACE=imports,files,fps,debug,rumble` | trace import calls (every one, COM methods too, without a filter: `grep` the output for the function), file opens, frame rate and where its time goes, `OutputDebugString`, the force feedback's strength |
| `RC_TRACE=gpu` | per hundred frames: how long the GPU takes for the draws and for the picture shown (its own timestamps, where the driver has them: in a virtual machine's virgl the draws' are wrong), and how many draws, pipelines, vertices and bytes it is given |
| `RC_TRACE=d3d,cursor` | the Direct3D commands of a frame without the GPU; the pointer's images |
| `RC_TRACE=windows` | `ShowWindow` and window positions (and the WebBrowser's rectangles) |
| `RC_TRACE=eh,res,gdi` | exceptions as they are dispatched, caught and unwound (which frame takes the continuation); `FindResourceA`; GDI text and blits |
| `RC_WATCH=<hex address>` | a 32-bit guest value checked at every indirect call and import: each change logged with the call it came before (thread, `esp`, `ebp`, return address) |
| `RC_TRACE=profile` (`RC_PROFILE=file.csv`) | a frame profiler: per frame the time of each section (game code, Direct3D recording, the GPU batch's read, upload, wait and write-back, the picture with native resolution, presenting, copies, sleeps; `render_thread` is the frame before drawn beside the game and not part of the sum, `gpu_wait` then the wait for it), one CSV line a frame (`hle::profile`) |
| `RC_GPU_MESHES=0` | the still world's meshes worked out on the CPU in each frame, as the figures are, instead of kept on the GPU (to compare) |
| `RC_GPU_RESIDENT=0` | every Direct3D batch read back into guest memory and the frame shown from there, as before the frame stayed on the GPU (to compare) |
| `RC_DRAWER=0` | the game's draws made on its own thread as they come, not on the drawer's (to compare; the browser always does) |
| `RC_GPU_SYNC=1` | wait for the GPU at each frame's end (measuring its work with `RC_TRACE=profile`) |
| `RC_WINDOW_SHOT=frame:file.ppm` | the window's picture as Bevy rendered it, once that frame has been shown (under `xvfb-run` too, where a screen capture shows no Vulkan window) |
| `RC_FRAME_HASHES=file` | a line per frame shown: its size and a hash of its pixels; two scripted runs (virtual clock) before and after a change compared frame by frame show any change in the picture |
| `RC_FRAME_HASHES_OF=a-b/step` | of those frames only (reading one back takes ten times as long as drawing it) |

### Scripted runs

The way to see a change without a window or a hand at the mouse. This one skips the intro, closes the menu the game
starts with and stands in the first 3D room (German; seen 2026-12-13):

```sh
RC_HEADLESS=1 RC_USER_DIR=target/try RC_RENDER_OUTPUT=1280x720 RC_FRAMES=2000 RC_TRACE=fps \
  RC_SCREENSHOT=target/room.ppm RC_SCREENSHOT_FRAME=1900 \
  RC_INPUT="20:esc 60:esc 100:esc 140:esc 180:esc 220:esc 1500:move@480,552 1510:click@480,552 1520:move@150,150" \
  build/dev/bin/thesting --game-dir orig/thesting/cd-de
```

- Clicks are in the game's resolution. The native one, the default, is the largest 4:3 screen in `RC_RENDER_OUTPUT`:
  960x720 here. With another size the click misses, and the run stays in the menu without any error.
- The user directory keeps `config.json` between runs. Remove it for a run with the defaults, or write one with the
  settings to try, such as `{"graphics":{"antialiasing":false}}`, to `<RC_USER_DIR>/thestingrecomp/config.json`.
- The screenshot is a PPM; with a window the pointer is not in it.
- What needs a real window (pointer, full screen, closing) can be tried under `Xvfb` with a window manager such as
  openbox and events through XTest. Without a window manager full screen gets the wrong size.
- After a run look for `panicked` in its output: the exit code can be 0 all the same.

To the first burglary (German, a saved game in the hotel room, 960x720): the desk with the green screen is used by
holding the left button on it until three signs appear and letting go on the hand; its menu plans and starts. A saved
game's `burglaries_done` emptied with `stsave` makes a burglary possible again.

### Measuring

Add `RC_TRACE=fps,profile RC_PROFILE=target/p.csv` to the run above and average the columns over the frames in the
room (1700 on). `total_us` is the frame, `game_us` the game's own code with everything unnamed, `record_us` the draws
taken in, `gpu_wait_us` the game waiting for the frame before, `render_thread_us` that frame on its own thread, beside
the others. The slower of the two threads sets the frame rate.

- Compare the old and the new program back to back and at least twice: on a busy machine the same program differs by
  half. A menu over the room is a still picture and much faster than the room; look at the screenshot.
- `perf record -F 999 -g` names the game's functions only from a file it can read; Cranelift's code is shown as
  addresses. `perf` copies every program it sees into `~/.debug` (a gigabyte each) unless given `-N`.
- In a virtual machine its graphics card may set the time of a frame (15 ms here, for an empty one too): then compare what
  each thread computes, from `/proc/PID/task/TID/schedstat` at two frames (`RC_TRACE=fps` names each hundredth).
  Reference, German, the room at 1280x720 with all options on, the camera turning: 10.3 ms a frame the game's thread,
  6.8 the render thread (2026-12-14).
- The GPU's work can be compared with a Vulkan driver that draws on the processors (`WGPU_BACKEND=vulkan` where there is
  only Mesa's `lavapipe`): what its threads compute. It is slow (five frames a second), so over a hundred frames.
- Whether a change shows: the same script on the virtual clock with the old and the new program, and their
  `RC_FRAME_HASHES` compared. The film before the first room ends with the right mouse button, the camera turns once the
  first message is gone (some 600 frames on). The whole city has to come into the picture: what looks right from
  one side may have seams from another.

## The project's changes to the game

`games/thesting/src/patches.rs` (also compiled into the browser player) wraps functions of the game that
`[binary.patch] hooks` in `game.toml` lists: the lifter routes calls to them through the dispatcher, where
`patches::register` installs the wrappers, and a wrapper runs the game's own function with
`dispatch::call_original`. Changing the list needs a new lift: the lift writes what it applied
(`lift-inputs.txt` beside the lifted code), a cargo build stops when that is not what `game.toml` has
(`rc_manifest::stale_lifts`), and the CMake build lifts again by itself. `[binary.patch] points` run our code
before an instruction, with the CPU's state. The changes are the video options page's
(three switches of ours: widescreen, antialiasing, anisotropic filtering, two sliders we add: the frame rate's limit and
its display, and the resolutions) and the pointer.
The program's own settings (`renderer`: "auto" or "opengl", `widescreen`, `antialiasing`, `anisotropic`, `smooth_textures`, `frame_limit`: "unlimited", "30", "60", "90", "120" or
"vsync", `show_fps`: "off", "on" or "details") are in
`config.json` in the user directory, section `graphics` (`"resolution"`: "native", the default, or "1280x960", ...); the game's own settings are its section `registry` (the values
the game writes under its key; `rc_hle::config`, `rc_hle::advapi32`). `TheStingRecomp.cfg` and `registry.txt` of
older versions are read once, when there is no `config.json` yet. Section `window`: its size and whether it is full
screen, as it was left. Our own sections are written as soon as something changes (the page applied, a resolution chosen, the window
resized). The game writes its section when its window is destroyed, so closing ours does that first; a run that
`RC_FRAMES` ends does not (a script ends with `close` for that).

**The manual** is an entry of the options menu's first page (`information::add` makes it, `clicked` opens it) where the
release has one: `games/thesting/src/manual.rs` looks for `Manual.pdf` (from the German and the Polish CD, `from_cd` in
`game.toml`) and the Hungarian installer's. `viewer/` (`rc-viewer`, from TechnoMage) shows it over the game, as a video
is, on the game's thread until it is closed: `view.rs` is what is shown and how input moves it (tested without drawing),
`pages.rs` the pages as pixels (the crate `hayro`, plain Rust, on a thread of its own; in a browser between two frames),
`draw.rs` the picture, its buttons drawn like the game's steel balls and sliders. Meanwhile `rc_platform::capture` takes
the input. Scripted runs reach it with the same `RC_INPUT` (places are the picture's then, margins included), and
`pageup pagedown home end plus minus`.

**Another setting for the player.** The video page has three switches of the game's own, and all three are taken
(`patches::SWITCHES`: a setting in `config.json`, a function that sets it, its line's text in the seven languages in
their code pages, Russian in Windows-1251). More lines are elements we have the game's menu make (`patches::STEPPED`:
a slider with a name for each value; `add_rows` calls the functions that make a line and a slider, in all five
executables). `row_y` places all nine lines equally far apart, the game's own too (`make_slider`, `make_box`). They
fill the page, so a further one needs a closer spacing, or stays in `config.json` only. A text before a slider has
room for about 17 letters, then the game breaks the line (`SHORTER`). The resolutions are display modes of ours (`patches::RESOLUTIONS`), not switches.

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

**Several languages in one package.** `recomp convert` with several media (or `--download thesting --language all`, or
`de,en`) makes one package of them; all seven are 2.5 GB for Linux. The releases are different builds with different
data, so each language is an install of its own (`data/game/lang/<language>/`), but what their files have in common is
stored once: they are cut into chunks by their contents, a file keeps at its place only the bytes no earlier file has,
and `recomp-pieces.txt` says what it is made of (`rc_convert::pieces`; read by `rc_runtime::pieces` below
`host::File`, so nothing else knows). `recomp-languages.txt` names the languages and each one's code. Making it this way
needs 6 GB of memory (the packed CDs are unpacked there); the converter page takes one language after the other. The program takes the player's choice ("Game settings"), else the system's language
(`RC_SYSTEM_LANGUAGE` for trials), else English (`games/thesting/src/languages.rs`). Saved games are kept for each
language by itself, in a folder of the user directory. On iOS and the Switch the code is a part of the
program, which has room for 80 MiB (`thesting::CODE_SECTION_SIZE`): the five programs are linked as one code there, the
functions they have in common once (`rc_emit_native::link_programs`; 71 MiB instead of 97). For development `--game-dir orig/thesting` with its `cd-<language>` folders is such a package.

**Linux: AppStream and the desktop entry.** `games/thesting/linux/` holds both in the seven languages, named by the
application id `io.github.gamerecomp.thestingrecomp` (Android's package too; the window gives it to the desktop as
Wayland's app id and X11's `WM_CLASS`, `thesting::APP_ID`). `recomp template --runtime … --icon …` puts them into the
AppImage with the icon (`.DirIcon` and the hicolor theme) and adds `X-AppImage-Version`. No screenshots: they would show
the game's art. **A new version** needs its `<release>` there; a test (`rc-cli`, `the_linux_files_name_this_version`)
holds the newest one to the workspace's version. After a change: `appstreamcli validate --pedantic
games/thesting/linux/*.metainfo.xml` and `desktop-file-validate games/thesting/linux/*.desktop`.

**The app's name** is *Der Clou! 2* on a German system: `Name[de]` in the desktop entry, `android/res/values-de`,
`german_name` in `rc-convert` (iOS, macOS), `tools/build-switch`, the window's title in `games/thesting/src/lib.rs`,
`names` in `web/games.js`.

**Nintendo Switch** (homebrew; from TechnoMageRecomp). The shell is built in devkitPro's image, pinned by its digest:

```sh
mkdir -p target/switch-home
docker run --rm -v "$PWD":/src -w /src -u "$(id -u):$(id -g)" -e HOME=/src/target/switch-home \
  devkitpro/devkita64@sha256:1fc388c3a0d34bd2045a6dadcb1020e069d5f876a187fd705de14b4440c00282 \
  tools/build-switch build/TheSting-shell.nro
recomp template --game thesting --system switch --shell build/TheSting-shell.nro -o templates/TheSting-switch.zip
recomp convert orig/2003-07.BIN --templates templates --system switch          # → TheSting-switch.nro
```

An `env.txt` beside the game's `log.txt` sets the `RC_` options. The console has 768 MiB for the guest, the
code is a part of the program, antialiasing and anisotropic filtering are off at first. The
touch screen has the gestures of the others; its controllers are a gamepad by the place of their buttons (B, the lower
one, is what A is on an Xbox's).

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

## Saved games and plans: `stsave`

The game's saved games are JSON (`Savegame/gameNNN.json`), and so are the plans of burglaries
(`Savegame/CurrentPlans/planNNN.json`, `Savegame/gameNNN_plans/`), so a text editor is enough to change one: what is left out has
its usual value, a name that means nothing is told of in the log and left out, a file that cannot be read is not in the
game's list (`stsave check` says why) and is kept as `….unreadable.json` when its place is used again. Objects'
names are for the reader only, their numbers count. All values: `games/thesting-save/src/lib.rs` and `plan.rs`, RESEARCH.md,
"Saved games".

```sh
cargo build --release -p thesting-save
target/release/stsave show game001.json                  # the player's state, how many objects of each kind
target/release/stsave check game001.json                 # whether it can be read, names that mean nothing
target/release/stsave convert game001.json game001.gam   # into the original's form (.gam, .pln), or back (by the files' names;
                                                         # back with the code page, if not 1252: 1250 pl hu, 1251 ru)
target/release/stsave diff game001.json game002.json     # the lines that differ
```

## The browser (converter page and player)

```sh
tools/build-web out/site templates            # rc-web and thesting-web for wasm32, the page; templates optional
python3 -m http.server -d out/site 8000       # then http://localhost:8000/
```

The page converts in a worker and stores the game in the browser (OPFS); `play.html` plays it. The store is laid out as
a package of several languages (`thesting/game/lang/<language>/`, `recomp-pieces.txt`; `code-<id>.wasm` once for
releases that run the same program; `index-<n>`, the chunks the next language is compared with), so a language
converted later joins those there. "All languages" does that for each, in a worker of its own. A package of several
languages is made from such a store too (`thesting-package`, removed afterwards; `rc_web::package_store`). The player
page offers the languages and begins with the one `languages::find` would take. Before the game starts,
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

With `cfg=widescreen%3D0` the test page starts with that line in the old settings file, of which only `widescreen` and
`renderer` are still taken.
With `hashes=1` the test page writes a hash of every frame to `out/hashes` (a line a frame); a run with
`RC_GPU_RESIDENT=0&RC_CLOCK=virtual` beside one without compares the WebGL2 path kept on the GPU with the read-back one.

Node needs version 24 (JSPI behind `--experimental-wasm-jspi`), Firefox 139 or later. `tools/web-test/flow.html`
(started by `tools/web-test/flow SITE OUT "lang=en&RC_FRAMES=…"`) runs the page's own flow from a built site: the release from `orig/` converted by `worker.js` into the browser's
storage, then `play.html` started in a frame. With `PAGE=page.html` it uses the converter page itself, buttons and
all: `RC_ORIG=DIR PAGE=page.html tools/web-test/flow SITE OUT "system=web&langs=all&play=de,en&shot=60"` (DIR: the
releases' files, named as in `web/games.js`; all of them take 7 GB in the profile, so set `TMPDIR` or `PROFILE` to a
disk) (serve the site with `tools/web-test/serve.py SITE GAME OUT PORT`).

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
the debug configurations start: the game in German or English, the scripted run to the first room (`target/room.ppm`), `recomp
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
RC_NO_GENERATED=1 cargo clippy --all-targets -- -D warnings
RC_NO_GENERATED=1 cargo clippy -p thesting-web --target wasm32-unknown-unknown -- -D warnings
RC_NO_GENERATED=1 cargo test
```

Without `RC_NO_GENERATED=1` cargo compiles the lifted Rust in `generated/` along, for hours in a dev build. Tests marked
`ignored` need the media in `orig/`.
