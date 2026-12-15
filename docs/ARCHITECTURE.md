# Architecture

## Overview

```
 your game files              recompiler (Rust, recomp/)                       build (cargo, Rust only)
 ─────────────────            ───────────────────────────────────              ─────────────────────────────
 CD image (.BIN, zip,  ─┐
 .mdf, .nrg, 7z)        ├─ extract ─► orig/thesting/<variant>/                 generated/thesting/<bin>-<variant>/*.rs
 (archive.org)         ─┘      (Wise installer, Setup/Clou2.exe,                         │
                                Movies/ and audio tracks → cd/)                          ▼
                                     │                                     + runtime/ + hle/ + platform/
                       load ─► discover ─► lift ─► emit Rust ────────────► + games/thesting/ (shell, patches)
                      rc-pe  rc-discover  rc-x86  rc-emit-rust                           │
                                 ▲                                                       ▼
            games/thesting/game.toml (hashes, seeds, hints, patches)            native program (cargo build)

 end users (no compiler):  medium ─► recomp convert ─► Cranelift (rc-emit-native) ─► shell template + code blob
                           medium ─► converter page ─► WebAssembly (rc-emit-wasm) ─► browser player
```

The same pipeline as TechnoMageRecomp, from which this repository was built (decision log in
[PLAN.md](PLAN.md)). The recompiler runs **ahead of time** and turns the pinned executable and each DLL marked
`lift` (`MFC42.DLL`, `MSVCIRT.DLL`) into code. The program links that code against the runtime, which provides
guest memory, the dispatcher and the HLE implementations of every import that is not lifted. At run time the game
reads its own data files from the user's install. Assets are never converted or redistributed.

## What is different from TechnoMageRecomp

| TechnoMage | The Sting | Consequence |
|------------|-----------|-------------|
| static CRT, no MFC | **MFC42 and MSVCRT as DLLs**, C++ with exceptions | MFC42 (shipped) lifted; `msvcrt` in HLE with the **C++ exception model** in the runtime; user32 becomes a real window system (classes, procedures, re-entrant messages, hooks) |
| UPX 1.07, with `.reloc` | not packed, **no relocations** | discovery by recursive descent and pointer heuristics, with MFC message maps, vtables, RTTI and EH tables as pointer sources; the DLLs keep the exact path (they have `.reloc`) |
| Direct3D 7 | Direct3D 7 too (Direct3D 8 is only looked for by its DirectX version check) | the shared `d3d` module, with state blocks and `ComputeSphereVisibility` added |
| Miles (mss32), Bink (lifted binkw32) | **DirectSound**, **MCI** (`cdaudio`), the winmm **mixer**, **DirectShow's multimedia streams** (videos) | new HLE modules; an MPEG-1 decoder of our own (`mpeg/`, crate `rc-mpeg`); CD audio from the image's audio tracks |
| InstallShield 7/5 | **Wise** (and InstallShield 6 for Polish, an early 5 for Russian, Nero `.nrg`) | new readers in `rc-media` |
| `TechnoMage.ini` | the **registry** | `advapi32` HLE, kept in `config.json` in the user directory beside our own settings |

## Pipeline (recomp/)

| Stage    | Crate | Job |
|----------|-------|-----|
| identify | `rc-manifest` | Load `games/thesting/game.toml`, match files by SHA-256 against all variants. |
| extract  | `rc-media` | Read the CD image (raw 2352-byte sectors or cooked; one file or a file per track; inside a zip or 7z), its ISO 9660 data track, the **Wise** installer on it (raw deflate streams with CRC-32, named by its script), the executable from `Setup/`, the videos, and the **audio tracks** by the cue sheet into `cd/`. Every file checked (CRC-32 from the installer, SHA-256 from the manifest). `recomp download` fetches a release from archive.org first. |
| load     | `rc-pe` | Parse the PE: sections, imports (by ordinal for MFC), exports, relocations, resources. Refuse any binary whose hash is not in a manifest. |
| discover | `rc-discover` | The code map: recursive descent from the entry points, exports and manifest seeds; `switch` tables; for DLLs the relocations as the exact pointer list; for the executable the heuristics and the C++/MFC structures (message maps, vtables, `FuncInfo` unwind and catch entries, `_initterm` tables). Gap filling, no-return functions, the coverage report. |
| lift     | `rc-x86` → `rc-ir` | Decode with `iced-x86`; integer, string, x87 (fast mode), MMX (and SSE if M2 finds it) into IR; unmodelled instructions become named traps. |
| emit     | `rc-emit-native` | **What dev builds run** (`recomp lift --native host`, preset `dev`): machine code by Cranelift, in seconds, loaded at the start and described to gdb. |
| emit     | `rc-emit-rust` | What release builds compile in (feature `lifted`): one Rust function per guest function, grouped per 64 KiB, spread over 64 shard crates, a sorted dispatch table and the binary record. Deterministic. |
| convert  | `rc-convert`, `rc-emit-native`, `rc-emit-wasm`, `rc-web` | Without a compiler: medium → identify → lift → native code (Cranelift) into a shell template, or WebAssembly into the browser's storage. |
| CLI      | `rc-cli` (`recomp`) | `identify`, `info`, `list`, `cue`, `tracks`, `extract`, `unpack`, `download`, `discover`, `codediff`, `lift`, `convert`, `template`, `package`. |

## Runtime model (runtime/, crates `rc-runtime`, `rc-abi`)

As in TechnoMageRecomp: a 4 GiB guest reservation natively (768 MiB in the browser), the `Cpu` layout of the
sister projects, direct calls as Rust calls, indirect ones through the dispatcher, HLE functions with the
signature of lifted code, COM objects in guest memory with vtables of reserved addresses, cooperative guest
threads (a baton natively, JSPI in the browser), a real or virtual clock, a case-insensitive VFS with a virtual CD
drive. New or widened here:

- **Process**: the executable is mapped at `0x400000` (it cannot move: no relocations); `MFC42.DLL`
  (`0x01000000`) and `MSVCIRT.DLL` (`0x01100000`) at bases of ours (`base` in `game.toml`: their own are beyond the browser's guest
  memory), their `DllMain` run before the game's entry point; the game's install is `C:\GAME`, its executable's name set by the shell (`vfs::set_exe_name`).
- **C++ exceptions** on top of SEH: `_CxxThrowException` raises the MSVC exception (`0xE06D7363`) with its throw
  info; `__CxxFrameHandler` reads the function's `FuncInfo` (try blocks, unwind map, catch handlers), matches by
  type descriptor, runs the unwind actions and the catch funclet and continues where it returns.
- **Thread-local storage** for MFC (`TlsAlloc`, `TlsGetValue`, ...), multimedia timers (`timeSetEvent`) as guest
  threads that call back, MFC worker threads.

## HLE layer (hle/, crate `rc-hle`)

One module per DLL or subject. An HLE function has the signature of lifted code (`fn(&mut Cpu)`), reads its arguments
with `c.arg(i)` and returns with `ret_stdcall` or `ret_cdecl`. `thesting --check` lists the imports without an
implementation: one, `d3dxof!DirectXFileCreate` (no run has reached it).

| Module | Does |
|--------|------|
| `lib` | the table of modules, input from the platform (scripted input too, a click that ends a video), each frame's end |
| `kernel32`, `kernel32_mfc` | files, heap, threads, synchronisation, TLS, resources, modules; what MFC needs beyond TechnoMage |
| `user32`, `user32_ui` | the window system as MFC needs it: classes, procedures, queue, re-entrant `SendMessage`, hooks, timers; menus, dialogs, scroll bars |
| `gdi` | gdi32 in software: DCs, DIB sections, blits, shapes, text; on DirectDraw surfaces too |
| `msvcrt`, `msvcrt_io`, `crtfmt`, `cxx` | the C runtime, its files, `printf`/`scanf`, SEH and C++ exceptions |
| `advapi32`, `config` | the registry; `config.json`, where it and our settings are kept |
| `ddraw` | DirectDraw 7: surfaces in guest memory, display modes, `Flip` (where a frame ends), the widescreen margins |
| `d3d`, `drawer`, `table` | Direct3D 7: device state, the draws made beside the game and collected into batches, the render thread, native resolution |
| `raster` | a draw's transform, lighting and clipping on the CPU (`gpu_draw`); the software renderer (`RC_RENDERER=soft`) |
| `dinput` | DirectInput keyboard and mouse |
| `dsound`, `mixer`, `winmm`, `mci` | sound buffers; the mixer behind all sound; timers, mmio, the mixer API; the CD's audio tracks |
| `amstream` | DirectShow's multimedia streams: the videos, decoded by `rc-mpeg` |
| `screen_keyboard` | A keyboard on the screen for fingers, drawn over the frame; its letters are the window's messages |
| `ole`, `webbrowser`, `com` | COM; the WebBrowser control of the 2.x tutorial; COM objects in guest memory |
| `mfcdelay`, `shell`, `small`, `dmusic`, `codepage` | MFC's late-loaded functions; shell32 and shlwapi; small modules (the gamma ramp, ole32); the DirectX version check's DirectMusic; Windows-1252 |
| `profile` | the frame profiler (`RC_TRACE=profile`) |
| `layers` | surfaces of the still world (almost) on one another: which is in front, decided once, so they do not flicker |
| `still` (in `raster`) | the still world's meshes, lit and put into the world once and kept on the GPU (`rc_platform::gpu::Mesh`); a draw of one that is all as before is only a number in the batch (`rc_platform::gpu::kept`) |
| `lights` | Direct3D's lights by their index |
| `enlarging`, `upscale`, `kept` | smooth textures: made in the background, the scaler, and what keeps them (and the decoded ones) within a limit of bytes |
| `mss32`, `glyphs` | from TechnoMageRecomp (Miles, smooth fonts), kept shared |

## A frame's way to the window

1. The game's draw calls reach `d3d`. The game's thread reads what a draw needs of guest memory (its vertices and
   indices, its textures decoded, its state) and queues it for the **drawer's thread** (`hle/src/drawer.rs`), which finds
   the still ones (`raster::seek`), makes the others (`raster::gpu_draw`: transformed, lit, a `gpu::Draw`) and adds
   them to the batch, in order. Whatever reads the batch or adds to it on the game's thread waits for it first
   (`drawer::drain`; in `batch` and `settle`). Without threads (the browser, `RC_DRAWER=0`) each is made at once.
2. `IDirectDrawSurface7::Flip` (`ddraw::s_Flip`) ends the frame. `batch::flip_beside` gives the batch to the **render
   thread** and returns: the game goes on with its next frame, at most one ahead.
3. The render thread draws (`gpu/native.rs`: draws in the same state become one; antialiasing; mipmaps), keeps the
   picture on the GPU (`gpu/resident.rs`) and hands the frame to the platform (`rc_platform::submit_gpu_frame_as`).
4. Bevy, on the main thread, copies it into the window (`bevy_app::copy_gpu_frame`).

When the game reads or writes a surface whose picture is on the GPU, it is read back first (`batch::flush_if`,
`to_guest`; from other modules `d3d::flush_if_target`), which is slow; regular play does not. `batch::flip` without the render thread is the fallback: a first
frame, a frame the game looked into, `RC_GPU_SYNC`, the browser. Code on the game's thread takes the renderer with
`renderer()`, which waits for the render thread; before the process ends `d3d::settle()` does.

Threads of the host: the main thread (Bevy), one per guest thread of which one runs at a time, the render thread, and
the audio's.

## Platform layer (platform/, crate `rc-platform`)

As in TechnoMageRecomp: a thin Rust API between the HLE layer and the host (the frame sink, input, the audio
mixer), the Bevy app natively (window, keyboard, mouse, gamepads, audio; PulseAudio directly on Linux), the GPU
renderer on wgpu (WebGL2 through `web/gl.js` in the browser), Android and iOS shells, a null backend for scripted
runs. Fingers become gestures in `gestures.rs`, the same on every system (a game chooses them: `gestures::set`). A gamepad leads the
pointer in `gamepad.rs`, likewise (`gamepad::set`).
Nothing above it names Bevy or wgpu types.

## Games (games/thesting/)

| File | Purpose |
|------|---------|
| `game.toml` | Manifest: variants and media (URL, size, SHA-256), binaries with role, treatment and hashes; per binary `[binary.discover]` seeds and hints; patches. |
| `Cargo.toml`, `src/main.rs`, `src/lib.rs` | The shell: arguments, locating the install (by the executable of any release), the hash check, mapping the lifted DLLs and the executable, boot; Android's entry. |
| `src/patches.rs` | Hooks and points at guest addresses (per build, listed in `game.toml`): our switches on the video page, the resolutions, the pointer as a hardware cursor; the defaults of the game's settings. |
| `src/action_menu.rs` | The action menu, larger: the mouse as the game's small one has to see it, its pictures as one over the frame. |
| `src/fingers.rs` | What fingers and a gamepad's pointer find on the screen, for `rc_platform::gestures` and `gamepad`: the interface's rectangles (the game's own list), whether a menu is open, CASH as the menu's button. |
| `src/typing.rs` | The keyboard on the screen while the game asks for a name and fingers are used: each release's letters. |
| `src/saves.rs` | The saved games and plans as JSON: `vfs::Keeper` for `Savegame\game*.gam` and the `plan*.pln`, so the game reads, lists and writes its own form. |
| `lifted/` | The 64 shard crates the lifted Rust is built in. |
| `../thesting-web/` | The player's runtime module for the browser. |
| `../thesting-save/` | The saved games' and plans' form, as bytes and as JSON (the game uses it), and the `stsave` command (DEVELOPMENT.md). |

## Generated code (generated/, git-ignored)

`generated/thesting/<binary>-<variant>/`: `codemap.json`, `code_XXXX.rs`, the shards' parts, `mod.rs`;
`generated/thesting/native/<binary>-<variant>/`: Cranelift's code, found by the executable's hash. Derived
from copyrighted code: **never committed**, never uploaded, never put into issues.

## Repository layout

```
.github/workflows/   CI: audit, fmt/clippy/test, builds for every platform, Pages (the converter page), releases
Cargo.toml           the workspace
docs/                PLAN, ARCHITECTURE, DEVELOPMENT, TARGETS, RESEARCH
android/             the Android shell's manifest and icon
games/thesting/      game.toml, the shell crate, the lifted-code shards
games/thesting-web/  the browser player's runtime module
games/thesting-save/ the saved games' form and stsave
hle/                 Win32/DirectX/C runtime reimplementations (crate rc-hle, one module per DLL)
platform/            the Bevy app, the GPU renderer, the frame sink (crate rc-platform)
recomp/crates/       the recompiler and the `recomp` CLI
runtime/             guest memory, CPU, dispatch, loader, SEH, threads, clock, files (crates rc-runtime, rc-abi)
tools/               audit.sh, git hooks, build-web, build-android, the headless player tests, the icon
web/                 the converter page and the player
orig/                YOUR game files (git-ignored)
mpeg/                the MPEG-1 video and MP2 audio decoder (crate rc-mpeg)
viewer/              a document (PDF) shown over the game: the manual (crate rc-viewer)
generated/           lifted Rust, and Cranelift's code in native/ (git-ignored)
```
