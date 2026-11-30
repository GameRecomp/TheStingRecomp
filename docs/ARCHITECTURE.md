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
| Direct3D 7 | **Direct3D 8** (+ DirectDraw 7 enumeration) | a `d3d8` HLE module on the shared fixed-function pipeline |
| Miles (mss32), Bink (lifted binkw32) | **DirectSound**, **MCI** (`cdaudio`, video), the winmm **mixer**, **d3dxof** | new HLE modules; an MPEG-1 decoder of our own; CD audio from the image's audio tracks |
| InstallShield 7/5 | **Wise** (and InstallShield 4 for Russian, Nero `.nrg`, redump zips) | new readers in `rc-media` |
| `TechnoMage.ini` | the **registry** | `advapi32` HLE backed by a file in the user directory |

## Pipeline (recomp/)

| Stage    | Crate | Job |
|----------|-------|-----|
| identify | `rc-manifest` | Load `games/thesting/game.toml`, match files by SHA-256 against all variants. |
| extract  | `rc-media` | Read the CD image (raw 2352-byte sectors or cooked; one file or a file per track; inside a zip or 7z), its ISO 9660 data track, the **Wise** installer on it (raw deflate streams with CRC-32, named by its script), the executable from `Setup/`, the videos, and the **audio tracks** by the cue sheet into `cd/`. Every file checked (CRC-32 from the installer, SHA-256 from the manifest). `recomp download` fetches a release from archive.org first. |
| load     | `rc-pe` | Parse the PE: sections, imports (by ordinal for MFC), exports, relocations, resources. Refuse any binary whose hash is not in a manifest. |
| discover | `rc-discover` | The code map: recursive descent from the entry points, exports and manifest seeds; `switch` tables; for DLLs the relocations as the exact pointer list; for the executable the heuristics and the C++/MFC structures (message maps, vtables, `FuncInfo` unwind and catch entries, `_initterm` tables). Gap filling, no-return functions, the coverage report. |
| lift     | `rc-x86` → `rc-ir` | Decode with `iced-x86`; integer, string, x87 (fast mode), MMX (and SSE if M2 finds it) into IR; unmodelled instructions become named traps. |
| emit     | `rc-emit-rust` | One Rust function per guest function, grouped per 64 KiB, spread over 64 shard crates, a sorted dispatch table and the binary record. Deterministic. |
| convert  | `rc-convert`, `rc-emit-native`, `rc-emit-wasm`, `rc-web` | Without a compiler: medium → identify → lift → native code (Cranelift) into a shell template, or WebAssembly into the browser's storage. |
| CLI      | `rc-cli` (`recomp`) | `identify`, `info`, `list`, `extract`, `download`, `discover`, `codediff`, `lift`, `convert`, `template`, `package`. |

## Runtime model (runtime/, crates `rc-runtime`, `rc-abi`)

As in TechnoMageRecomp: a 4 GiB guest reservation natively (768 MiB in the browser), the `Cpu` layout of the
sister projects, direct calls as Rust calls, indirect ones through the dispatcher, HLE functions with the
signature of lifted code, COM objects in guest memory with vtables of reserved addresses, cooperative guest
threads (a baton natively, JSPI in the browser), a real or virtual clock, a case-insensitive VFS with a virtual CD
drive. New or widened here:

- **Process**: the executable is mapped at `0x400000` (it cannot move: no relocations); `MFC42.DLL`
  (`0x5f400000`) and `MSVCIRT.DLL` (`0x780a0000`) at their preferred bases, their `DllMain` run before the game's
  entry point; the game's install is `C:\GAME`, its executable's name set by the shell (`vfs::set_exe_name`).
- **C++ exceptions** on top of SEH: `_CxxThrowException` raises the MSVC exception (`0xE06D7363`) with its throw
  info; `__CxxFrameHandler` reads the function's `FuncInfo` (try blocks, unwind map, catch handlers), matches by
  type descriptor, runs the unwind actions and the catch funclet and continues where it returns.
- **Thread-local storage** for MFC (`TlsAlloc`, `TlsGetValue`, ...), multimedia timers (`timeSetEvent`) as guest
  threads that call back, MFC worker threads.

## HLE layer (hle/, crate `rc-hle`)

Modules from TechnoMageRecomp are kept and widened; new ones are marked.

| Module | Backed by | Used by | Notes |
|--------|-----------|---------|-------|
| `kernel32` | runtime | game, MFC, MSVCIRT | files, heap, threads, sync, TLS, resources, `LoadLibraryA` for DirectX |
| `user32` | platform window and input | game, MFC | window classes and procedures, message queue and re-entrant `SendMessage`, CBT hooks (MFC), menus, timers, cursor, capture, paint |
| `gdi32` | guest memory | game, MFC | DCs, DIB sections, `StretchBlt`, fonts and text, pens, brushes, polygons |
| **`msvcrt`** (new) | runtime | game, MFC, MSVCIRT | the C runtime: stdio, strings, multibyte, math, heap, start-up, `atexit`; C++ EH entry points |
| **`advapi32`** (new) | a file in the user directory | game, MFC | the registry (`Software\neoSoftware\...`) |
| **`shell32`, `shlwapi`** (new) | runtime | game | path helpers; the folder browser refuses |
| `ole32` | runtime | game | `CoInitialize`, `CoCreateInstance` → HLE classes |
| `winmm` | runtime clock, platform audio | game | `timeGetTime`, timers, mmio, the **mixer** API, **MCI** |
| **`mci`** (new) | platform audio, the video decoder | winmm | `cdaudio` from the audio tracks, the video device with our **MPEG-1** decoder |
| `ddraw` | guest memory | game | DirectDraw 7: enumeration (and 2D surfaces if the game uses them) |
| **`d3d8`** (new) | platform `gpu` or software (`raster`) | game | Direct3D 8: device, resources, states, draws; transform and lighting on the CPU, pixels on the shared renderer |
| **`d3dxof`** (new) | runtime | game | DirectX file parsing (`.x` text, binary, compressed) |
| `dinput` | platform input | game | DirectInput keyboard and mouse |
| `dsound` | platform audio | game | DirectSound buffers |
| `mss32`, glyphs, enlarging, `d3d` (7) | – | – | from TechnoMageRecomp, unused by this game (kept shared) |

## Platform layer (platform/, crate `rc-platform`)

As in TechnoMageRecomp: a thin Rust API between the HLE layer and the host (the frame sink, input, the audio
mixer), the Bevy app natively (window, keyboard, mouse, gamepads, audio; PulseAudio directly on Linux), the GPU
renderer on wgpu (WebGL2 through `web/gl.js` in the browser), Android and iOS shells, a null backend for scripted
runs. Nothing above it names Bevy or wgpu types.

## Games (games/thesting/)

| File | Purpose |
|------|---------|
| `game.toml` | Manifest: variants and media (URL, size, SHA-256), binaries with role, treatment and hashes; per binary `[binary.discover]` seeds and hints; patches. |
| `Cargo.toml`, `src/main.rs`, `src/lib.rs` | The shell: arguments, locating the install (`Clou2.exe` or `Sting.exe`), the hash check, mapping the lifted DLLs and the executable, boot; Android's entry. |
| `src/patches.rs` | Hooks at guest addresses (none yet), the program's settings file. |
| `lifted/` | The 64 shard crates the lifted Rust is built in. |
| `../thesting-web/` | The player's runtime module for the browser. |

## Generated code (generated/, git-ignored)

`generated/thesting/<binary>-<variant>/`: `codemap.json`, `code_XXXX.rs`, the shards' parts, `mod.rs`. Derived
from copyrighted code: **never committed**, never uploaded, never put into issues.

## Repository layout

```
.github/workflows/   CI: audit, fmt/clippy/test, builds for every platform, Pages (the converter page), releases
Cargo.toml           the workspace
docs/                PLAN, ARCHITECTURE, DEVELOPMENT, TARGETS, RESEARCH
android/             the Android shell's manifest and icon
games/thesting/      game.toml, the shell crate, the lifted-code shards
games/thesting-web/  the browser player's runtime module
hle/                 Win32/DirectX/C runtime reimplementations (crate rc-hle, one module per DLL)
platform/            the Bevy app, the GPU renderer, the frame sink (crate rc-platform)
recomp/crates/       the recompiler and the `recomp` CLI
runtime/             guest memory, CPU, dispatch, loader, SEH, threads, clock, files (crates rc-runtime, rc-abi)
tools/               audit.sh, git hooks, build-web, build-android, the headless player tests, the icon
web/                 the converter page and the player
orig/                YOUR game files (git-ignored)
generated/           lifted Rust (git-ignored)
```
