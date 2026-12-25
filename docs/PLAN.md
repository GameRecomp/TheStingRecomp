# Plan

**Where it stands (2026-12-13):** M1 and M3 to M6 reach what they were for, M7 and M8 are under way, M9 (the release)
has not begun, parts of M10 are done early. Next: play the German game through by hand, then start the other platforms'
packages. How to read this page: "Starting point" and the milestones' texts were written before the game ran, and some
expected things are not so (the game draws with **Direct3D 7**, not 8; its videos come through DirectShow's streams, not
MCI); items settled in another way than planned say so. The **decision log** at the end has the reasons, newest last,
and wins where the two disagree.

## Goals

1. **The Sting! runs natively** from its original executable: *The Sting!* / *Der Clou! 2* (Neo Software,
   published by JoWooD Productions, 2001), in **German and English** first, then the other releases archived on
   archive.org (French, Spanish, Polish, Hungarian, Russian; see [TARGETS.md](TARGETS.md)), each at the
   **newest official build** of its language, on an executable **without copy protection** (see "Versions").
2. **Platforms: Windows, Linux (x86-64 and ARM64), macOS, Android, iOS and the browser (WebAssembly)**, the same
   set as TechnoMageRecomp, with the same packaging (zip, one AppImage, app bundle, APK, IPA, the browser's
   storage).
3. **Rust only.** The recompiler, the runtime, the HLE layer, the platform layer, the converter **and the lifted
   game code** are Rust. No C, no C++, no assembly sources, no C compiler in any build. `tools/audit.sh` refuses C
   sources.
4. **Rust-native platform, no SDL: Bevy** on wgpu, winit and cpal (PulseAudio directly on Linux), as in
   TechnoMageRecomp. Direct3D 7 is drawn by our own renderer on wgpu (WebGL2 in the browser).
5. **Same architecture as TechnoMageRecomp** (github.com/GameRecomp/TechnoMageRecomp), which this project is
   built from: its recompiler crates (`recomp/`), runtime (`rc-runtime`, `rc-abi`), HLE layer (`rc-hle`), platform
   layer (`rc-platform`), shell, shard crates, converter (CLI and browser page), CI and packaging, imported at a
   pinned commit. Shared code stays general so fixes travel both ways.
6. **Faithful.** The game logic is the original code, at the game's own resolutions. Improvements (widescreen,
   native resolution, gamepad, touch) come last, as switches (M10), as TechnoMageRecomp did.
7. **Abandonware download built in.** The converter (CLI and page) fetches the medium of the chosen language from a
   **fixed archive.org URL** in the manifest, checks it by SHA-256 and converts it; a local copy works too.

Non-goals: shipping game code or data, remastering assets, undoing copy protection, the Wise and InstallShield
setup programs, the game's built-in developer tools (model and texture viewers behind its file dialogs), the
demos, the warez repacks.

## Starting point

(As planned on 2026-11-29; what came of it is in the milestones and the decision log.)

Upstream is **TechnoMageRecomp at `48d90c3`** (2026-11-29), imported in M0. What it brings and what changes here:

| Piece | From TechnoMageRecomp | Work here |
|-------|----------------------|-----------|
| `rc-pe`, `rc-manifest`, `rc-discover`, `rc-ir`, `rc-x86` | as is | engine `thesting`; **no relocations** in `Clou2.exe`: discovery by recursive descent plus the sister projects' pointer heuristics, MFC message maps, C++ vtables, RTTI and EH tables as pointer sources; DLLs with `.reloc` keep the exact path |
| `rc-media` (raw CD, ISO 9660, InstallShield 5/6/7, Inno, NSIS, MSI, zip, packed tar/7z) | as is | **Wise installer** (new, M1); **audio tracks** of a mixed-mode CD (raw, by the cue sheet); a zip of track files (redump); a **Nero `.nrg`** image (Polish); a **RAR** archive or archive.org's member download (Russian) |
| `rc-unpack` (UPX) | as is | not needed (no packer); kept shared |
| `rc-emit-rust`, `rc-emit-native`, `rc-emit-wasm`, `rc-convert`, `rc-web`, `rc-cli` | as is | the game's name and executables; several lifted binaries (the game, `MFC42.DLL`, `MSVCIRT.DLL`) |
| `rc-runtime`, `rc-abi` (memory, CPU, x87, MMX, dispatch, loader, SEH, threads, clock, VFS, native code) | as is | the game's root and executable as settings (M0); **C++ exceptions** (`_CxxThrowException`, `__CxxFrameHandler`) over the SEH machinery; multimedia timer threads; the registry |
| `rc-hle` kernel32, user32, gdi32, ole32, winmm, ddraw, dinput, dsound, d3d (Direct3D 7), raster, mixer | as is | **new: `msvcrt`, `advapi32` (registry), `shlwapi`, `shell32`, `d3d8`, `d3dxof`, MCI (`cdaudio`, `mpegvideo`)**; much more user32/gdi32 (MFC is a real window application) |
| `rc-hle` mss32, the TechnoMage-specific helpers (glyphs, enlarging, profile) | as is | kept (shared, unused by this game until M10) |
| `rc-platform` (Bevy window, input, gamepads, audio, the GPU renderer, Android, iOS) | as is | Direct3D 8's states on the same fixed-function pipeline; a CD audio stream; an MPEG video stream |
| `games/technomage*` | shell, web player, shards | **`games/thesting`**, **`games/thesting-web`**, 64 shards; no hooks yet |
| `web/`, `tools/`, `.github/`, `android/`, CMake, VS Code | as is | renamed; the language flags; our own icon |

The game, measured from the German cover CD (details in [RESEARCH.md](RESEARCH.md)):

- **Medium**: `2003-07.BIN`, the Bravo SCREENFUN 07/2003 cover CD: one raw image of a **MODE1/2352 data track and
  eleven audio tracks** (the game's music, about 18 minutes). The data track (ISO 9660) holds the magazine's menu
  and extras, the game's **Wise** installer `Setup.exe` (27 MB: the world file `clou2.wld` of 89.6 MB, 40 sound
  WAVs, the shared DLLs), the executable `Setup/Clou2.exe` (copied by the installer) and six **MPEG-1** videos
  (`Game/Movies/Movie*.mpg`, 289 MB, played from the CD).
- **`Clou2.exe`** (V1.0d): 9 097 216 bytes, PE32, MSVC 6 (linker 6.0), linked 2001-03-18, base `0x400000`, **no
  relocations**, not packed, **no copy protection**. `.text` 1.30 MiB, `.rdata` 87 KiB, `.data` 141 KiB, `.rsrc`
  7.2 MiB (the user interface's pictures and textures as resources).
- **Imports** (504): **MFC42.DLL (241 by ordinal)**, MSVCRT (81, including C++ exceptions), MSVCIRT (14, iostream),
  kernel32 (41), user32 (61, menus and window positions included), gdi32 (23: DIB sections, fonts, text), winmm
  (20: **MCI**, the **mixer**, mmio, multimedia timers), advapi32 (4: the registry), shell32 (5), shlwapi (6),
  ole32 (3), DirectDraw 7 (`DirectDrawCreateEx`, `DirectDrawEnumerateExA`), DirectInput (`DirectInputCreateA`),
  DirectSound (ordinal 1, `DirectSoundCreate`), **d3dxof** (`DirectXFileCreate`: DirectX `.x` files).
  **Direct3D 8** is loaded with `LoadLibraryA("D3D8.DLL")` ("DirectX 7.0 or higher is required", the readme asks
  for DirectX 8). Settings in the registry (`Software\neoSoftware\DerClou!2`).
- **Shipped DLLs** (in the installer, for the system folder): `MFC42.DLL` 6.00.8267.0, `MSVCIRT.DLL` 6.00.8168.0,
  `SHLWAPI.DLL` 4.72.3110.0. **Not shipped**: `MSVCRT.DLL`, `D3D8.DLL`, `d3dxof.dll` and the rest of Windows.

## Order of work

```
 M0 ─ M1 ─ M2 ─ M3 ─ M4 boots (CRT, MFC, window) ─ M5 picture (D3D8 + DDraw) ─ M6 sound, music, video ─ M7 in game ─ M9 release
                └──── M3c C++ runtime: msvcrt + C++ EH + MFC lifted (parallel from M2) ──┘          └─ M8 converter, platforms
                                                                                              M10 improvements
```

German leads (the only plain executable of the 1.x line); English follows from M7 with whatever executable the
research of M2 settles (Versions, below). The other languages follow English. The big new pieces compared with
TechnoMageRecomp are the **C++ runtime** (msvcrt, C++ exceptions, MFC as lifted code over a much wider user32),
**Direct3D 8**, **d3dxof**, **MCI** (CD audio, MPEG-1 video) and the **Wise** installer.

## Milestones

Status: ✅ done · 🔶 in progress · ⬜ not started

| #   | Milestone | Status | Exit criterion |
|-----|-----------|--------|----------------|
| M0  | Foundation | 🔶 | Plan and docs; TechnoMageRecomp's workspace imported at `48d90c3` and renamed (`games/thesting`); the game's root and executable as runtime settings; CI and audit hook; `games/thesting/game.toml` pins the German and English media and every binary; `recomp identify` recognises them. |
| M1  | Read the inputs | ✅ | `recomp extract` turns every pinned medium into `orig/thesting/<variant>/` without third-party tools: the data track, the Wise installer (every file by its CRC-32, then by the manifest's SHA-256), the executable, the videos and the audio tracks (`cd/`); the registry values the installer would write. |
| M2  | Find the code | 🔶 | Coverage report for `Clou2.exe`, `MFC42.DLL` and `MSVCIRT.DLL`: 100 % classified, every leftover settled by analysis or a manifest hint; the Direct3D 8 calls and the MCI commands listed; the versions measured against each other (`recomp codediff`). |
| M3  | Lift and build | ✅ | Every function lifts; no trap in reachable code; `rc-emit-rust` output compiles warning-free into `thesting`; difftests for every new instruction form (SSE, 3DNow! if used). |
| M3c | C++ runtime | ✅ | `rc-hle::msvcrt` covers the imports of the game, MFC42 and MSVCIRT; C++ exceptions thrown and caught across lifted code (tests with a hand-made guest program); MFC42 lifted, its `DllMain` and `AfxWinInit` run. |
| M4  | Boots | ✅ | MFC's `WinMain`: the application object, the main window (window classes, message maps through `AfxWndProc`), the registry read, the CD found, DirectDraw 7 enumerated, Direct3D created. |
| M5  | Picture and input | ✅ | The main menu (2D over Direct3D 7) and the city map render in the Bevy window; a burglary scene in 3D (meshes from `.x`/the world file, textures, alpha, z, fog, lights); mouse and keyboard; windowed and full screen. |
| M6  | Sound, music and video | ✅ | DirectSound buffers (the sounds), the music from the CD's audio tracks through MCI `cdaudio` (with the mixer's volume), the MPEG-1 intro and cut scenes through DirectShow's streams (our own decoder), timers. |
| M7  | In game | 🔶 | The German campaign can be played through: planning, the city, burglaries, the gang; saves load; English starts and plays a burglary; scripted soak runs without trap. |
| M8  | Converter and platforms | 🔶 | `recomp convert` and the browser page download (or take) the medium of the chosen language and produce Windows, Linux, macOS, Android, iOS and browser builds; all start and reach the city. |
| M9  | **Release v1.0.0** | ⬜ | Played through on Linux, Windows and in the browser; release notes with the known issues. |
| M10 | Improvements | 🔶 | Each a switch: widescreen without stretching, native resolution, antialiasing, a frame rate limit, gamepad, touch, the information page. |

### M0 – Foundation

- [x] Research: the archived releases (archive.org) found, downloaded and measured (TARGETS, RESEARCH)
- [x] Plan, architecture, research, target and development docs; `CLAUDE.md`, `CONTRIBUTING.md`, `README.md`
- [x] TechnoMageRecomp at `48d90c3` imported: `recomp/crates/*`, `runtime/`, `runtime/abi/`, `hle/`, `platform/`,
      `web/`, `tools/`, `.github/`, `android/`, CMake and VS Code; `games/technomage*` replaced by
      `games/thesting` (shell, 16 shards) and `games/thesting-web`; the TechnoMage-specific shell modules
      (patches, controls, icons, the save editor) left out
- [x] The game's install root (`C:\GAME`) and executable (`Clou2.exe`, `Sting.exe`) as runtime settings instead of
      TechnoMage's constants (`vfs::set_exe_name`); the shell finds either executable
- [x] Engine `thesting` in `rc-manifest`; the converter's package name `TheSting`; our own icon
      (`tools/icons/thesting.svg`, a safe's dial)
- [x] `games/thesting/game.toml`: the German and English media and their binaries by hash
- [x] The other media pinned: French, Spanish, Polish, Hungarian, Russian (seven variants in the manifest)
- [x] The German audio tracks' places in the image pinned in the manifest (`cd_audio`, written by `recomp cue` from
      `2003-07.CUE`), so the cue sheet is not downloaded
- [x] `recomp identify` recognises the German medium and every binary
- [x] The web page's game table (`web/games.js`): The Sting with the German release (the other flags follow
      their manifest entries)
- [ ] CI green on GitHub (audit, fmt, clippy, tests, wasm)
- [ ] Remove what only TechnoMage needs from the shared crates' tests (its fixtures and manifest names)

Binary treatment (German; the others in TARGETS):

| File | Role | Treatment | Why |
|------|------|-----------|-----|
| `Clou2.exe` | main | lift | the game |
| `MFC42.DLL` | library | **lift** | shipped with the game; faithful; 241 imports by ordinal and the window machinery behind them would be a second MFC in HLE |
| `MSVCIRT.DLL` | library | lift | shipped; 14 iostream imports (a log file); small, and it depends on MSVCRT like MFC |
| `SHLWAPI.DLL` | library | **hle** | shipped, but six path helpers are less than the library's own imports |
| `MSVCRT.DLL` | system | **hle** | not shipped; the C runtime of the game, MFC42 and MSVCIRT |
| `D3D8.DLL`, `d3dxof.dll`, `DDRAW.dll`, `DINPUT.dll`, `DSOUND.dll` | system | hle | DirectX, not shipped |
| `DerClou!2.exe`, `TheSting!.exe` | tool | skip | the CD's start program (install, DirectX setup) |
| `Setup.exe` (Wise) | installer | read | `rc-media` takes its files; never run |

### M1 – Read the inputs

- [x] `rc-media::cue`: cue sheets (`FILE`, `TRACK`, `INDEX 00/01`, `PREGAP`), the audio tracks' places in one
      image file and on the disc (LBA, pregaps not in the file counted); `recomp cue SHEET IMAGE` prints the
      manifest's `cd_audio` lines
- [x] `recomp extract` writes each audio track's PCM as `cd/tracks/NN.wav` (44.1 kHz, 16-bit stereo) and the table
      of contents as `cd/tracks/toc.txt` (track, LBA, sectors); German: 11 tracks, checked as music
- [x] ~~A medium with one file a track (the English redump zip)~~ Not needed: `cd-en` is the same disc in one image
- [x] `rc-media::wise`: the overlay's raw deflate streams with their CRC-32 (66 in the German installer), the
      script's file records (`0x00`) checked against the streams (base by majority, size, CRC, length), its copies
      from the medium (`0x12`) and registry values (`0x0a`); only `%MAINDIR%` files are the install's; a CD with a
      Wise `Setup.exe` in its root opens as the installed files plus the copies (`MediaType::IsoWise`); German:
      0.5 s to list, 5 s to extract
- [x] The executable copied from the CD's `Setup/` folder (the script's copy record), checked by the manifest
- [x] The videos (`Game/Movies/`) copied to `cd/Game` (`cd_dirs`), the disc's label to `cd/volume-label.txt`
- [x] The installer's registry values (`CdPath` = `{src}\Game`, `InstallPath` = `{app}`, the uninstaller) to
      `registry-install.txt`; read by the runtime's registry in M4
- [x] English: `the-sting_202609`, one raw image
- [x] Polish: the Nero image (`rc-media::nrg`), InstallShield 6
- [x] Russian: an early InstallShield 5 cabinet with its header inside `data1.cab`
- [x] Spanish: the `.7z`, French: the zip of the image, Hungarian: the raw image, Russian: the image through
      archive.org's member download (no RAR reader)
- [x] `recomp download thesting <lang>` from the fixed URLs, size and SHA-256 checked
- [ ] Ignored tests `orig_extract` for every medium in `orig/`

### M2 – Find the code

- [x] Discovery on `Clou2.exe` without relocations: 100 % of `.text` classified, 6 979 functions (call 2 168,
      data pointer 3 914, vtable 868, C++ EH 2 357, ...), 292 vtables, 679 EH `FuncInfo` tables, 145 jump tables,
      3 indirect jumps unresolved; CPU: integer and x87 only, `rdtsc` (no MMX, SSE or 3DNow!)
- [x] The heuristics checked: `MFC42.DLL` discovered with `--no-relocs` finds exactly the same 10 497 functions as
      with its relocations
- [ ] **MFC as a pointer source**: message maps (`AFX_MSGMAP_ENTRY`: the handler at +20), runtime classes
      (`CRuntimeClass`: `CreateObject`), the application object's vtable; **C++** vtables (`.rdata` arrays before
      RTTI complete-object locators), RTTI, the EH `FuncInfo` tables (`__CxxFrameHandler`: unwind actions and catch
      handlers are code), `atexit` and `_initterm` tables, `timeSetEvent` and thread start routines
- [x] `MFC42.DLL` (10 497 functions, 1 270 EH tables, 148 indirect jumps unresolved **(to settle)**) and
      `MSVCIRT.DLL` (579) with their relocations, 100 % classified
- [ ] The 3 + 148 unresolved indirect jumps settled (hints or analysis)
- [ ] `recomp codediff`: German 1.0d against English 2.0e (inside SecuROM: only what is plain) and Polish 2.0f
- [x] ~~The Direct3D 8 interface use~~ The game draws with Direct3D 7 (M5)
- [x] MCI: `cdaudio` by `mciSendCommandA`; the videos are DirectShow's (M6)
- [ ] x87 precision control (`_controlfp`), `SetThreadAffinityMask` and the `rdtsc` timing

### M3 – Lift and build

- [x] `recomp lift orig/thesting/cd-de` for the game and both DLLs: 7 016 + 10 603 + 579 functions, **no traps**,
      170 MB of Rust (TechnoMage: 82 MB), in 6 s
- [x] Build time measured: a clean release build of `thesting` in 13 minutes on 8 cores (19 GB of memory, no
      swapping), the binary 684 MB with line tables; a build after a runtime or HLE change in 15 seconds (the
      shards depend only on `rc-abi`)
- [x] `thesting --check`: the three binaries mapped and bound (546 imports not implemented at first)
- [ ] Missing instruction forms in `rc-x86` (difftests with the Rust reference side)
- [x] Cranelift for quick turns: `recomp lift --native host` and the shell without its `lifted` feature
      (`RC_CODE=native`, the `dev` preset), its functions named in gdb

### M3c – C++ runtime

- [x] Data imports in the runtime (`imports::register_data`: `_iob`, `__pioinfo`, `__badioinfo`, `_mbctype`,
      `_acmdln`, `_adjust_fdiv`)
- [x] `rc-hle::msvcrt` (all 151 imports of the three binaries): start-up and exit, heap and `operator new`,
      strings, single-byte `_mbs*`, conversions, math (doubles on the x87 stack, `_CIpow`, `_CIacos`, `_ftol`),
      time, `rand`, threads, `qsort`; `msvcrt_io`: descriptors on kernel32 handles, text mode, `FILE` in guest
      memory, `__pioinfo`; `crtfmt`: `printf`/`scanf` as MSVCRT formats (three-digit exponents), unit-tested
- [x] SEH and **C++ exceptions** in HLE (`cxx`): `_except_handler3` (scope tables, filters, `__finally`),
      `_CxxThrowException` (`0xE06D7363`, rethrow), `__CxxFrameHandler` (try blocks by state, catch types by
      descriptor name, the catch object copied, unwind map, the catch block called, continuation in its frame),
      `_EH_prolog`
- [ ] The exception paths tested with hand-written guest code (exceptions thrown and caught in the 2.x builds' start
      led to two fixes; there is no test of our own yet)
- [x] `MFC42.DLL` lifted and its `DllMain` run (CRT start-up, TLS, critical sections, atoms, resources)
- [x] Its imports from user32 and gdi32 (`thesting --check`: one import is missing, `d3dxof!DirectXFileCreate`)
- [x] `MSVCIRT.DLL` lifted (`ofstream`, `cout`, `cerr`)

### M4 – Boots

- [x] kernel32: the 84 missing for MFC, MSVCIRT and the game (`kernel32_mfc`: movable memory, TLS, critical
      sections, events, `WaitForMultipleObjects`, atoms, resources from the mapped images, INI files, file
      times, temporary files, `lstr*`); `LoadLibraryA` answers for msvcrt, shlwapi, shell32, d3d8, d3dxof
- [x] user32 as a window system (`user32`, `user32_ui`): classes, procedures, CBT hook, re-entrant
      `SendMessage`, queue with timers and `WM_PAINT`, window longs, properties, menus, accelerators, dialogs,
      scroll bars, `LoadString`, `wsprintf`
- [x] gdi32 in software (`gdi`): DCs, DIB sections, compatible bitmaps, fills, lines, polygons, blits with
      raster operations, text with DejaVu Sans
- [x] advapi32 (the registry over `registry-install.txt` and the user's `registry.txt`), shlwapi, shell32,
      winmm (mmio, mixer, multimedia timers), DirectSound by ordinal, MFC's late-loaded functions
      (`mfcdelay`)
- [x] The start runs through MFC's `WinMain`, the DirectX version check (DirectMusic object, `D3D8.DLL`), the
      CD check (`<CdPath>\..\DerClou!2.exe`) to the display mode 640×480×16
- [x] The game reaches its play screen headless: 300 frames without a trap, the HUD drawn (M5)
- [x] user32 window system, gdi32, advapi32, shell32, shlwapi (above)
- [x] The CD check: the start program in the CD's root (`cd_dirs`)
- [x] DirectDraw 7 surfaces as the game uses them (attached surfaces); `D3D8.DLL` only loaded by the version
      check

### M5 – Picture and input

- [x] **The game renders with Direct3D 7** (`IDirect3DDevice7` through DirectDraw 7), not Direct3D 8: the
      shared `d3d` module and GPU renderer draw it; added state blocks and `ComputeSphereVisibility`
- [x] GDI on DirectDraw surfaces (`IDirectDrawSurface7::GetDC`: the game's text), the HUD seen in screenshots
- [x] The 3D world: the city and the first room, textured, lit and fogged
- [ ] `rc-hle::d3dxof` (`.x` files): only if a run ever calls `DirectXFileCreate`; none has
- [x] DirectDraw 7: the screen, its back buffer, 2D surfaces, display modes
- [x] DirectInput keyboard and mouse; window messages for MFC's input; the middle button and the wheel as messages
- [x] The Bevy window shows the frames; full screen (Alt+Enter, F11); the game's resolutions
- [x] The pointer as a hardware cursor (`patches::pointer`), seen on X11 in a window and with the widescreen margins

### M6 – Sound, music and video

- [x] DirectSound buffers (static and streaming), volume, pan, frequency, duplicates; no 3D buffers used
- [x] winmm: mmio (the WAV reader), the **mixer** API (the CD's volume line), multimedia timers (`timeSetEvent`:
      callbacks on a guest thread of their own, as on Windows); no `waveOut`
- [x] **MCI `cdaudio`**: open, set time format (TMSF), play from/to, stop, pause, status (mode, position, number of
      tracks), `MM_MCINOTIFY` to the window; the audio tracks streamed into the mixer (heard in `RC_AUDIO_DUMP`)
- [x] The video API found: **DirectShow multimedia streaming** (`IAMMultiMediaStream` →
      `IDirectDrawMediaStream` → `IDirectDrawStreamSample::Update` into a DirectDraw surface); `amstream` opens
      the movies and reads their size (352×264), the first `Update` ends the stream (skipped)
- [x] An **MPEG-1 system stream** demuxer, video decoder and Layer II audio decoder of our own: `rc-mpeg`, a Rust
      port of pl_mpeg (MIT)
- [x] **Videos**: `amstream` decodes with `rc-mpeg`, pictures into the sample's surface (made by the stream when the
      game gives none) by the sound's clock, the sound through the mixer (the intro seen and its sound in
      `RC_AUDIO_DUMP`)
- [ ] Heard by ear on a machine with sound

### M7 – In game

- [ ] A new game in German: the intro, the tutorial, the city, the first burglary
- [ ] Scripted runs (`RC_INPUT`, `RC_FRAMES`, `RC_SCREENSHOT`, the virtual clock) and a soak without trap
- [x] Saves and loads: `Savegame\gameNNN.gam` and `gameNNN_plans\` (and `data\~TempGame.tmp`) in the user
      directory; saved from a new game and loaded in a fresh run (scripted: F1, the menu, the slot, Enter)
- [x] Saved games as JSON, every value named (`games/thesting-save`, `stsave`); seen natively and in Firefox: saved, loaded
      in a fresh run, changed by hand, an original's `.gam` read and replaced
- [x] Plans as JSON: recorded (the gas station), listed, carried out, copied with a saved game and back, renamed by hand,
      deleted
- [x] English: the English CD's data on the French CD's plain V2.0j (decision log), its loading text and fonts
      from the English executable's resources
- [x] The 2.x builds' tutorial: an HTML page in Internet Explorer's WebBrowser control (dialog 603,
      `Shell.Explorer`), a WebBrowser of ours (`hle::webbrowser`: MFC's control containment, a small HTML layout,
      drawn over the frame; links and the wheel); seen with its pictures and followed by a link
- [x] A soak: a new game, 8000 frames of clicks across the city, no trap
- [x] French (`cd-fr`, its own V2.0j) and Hungarian (`cd-hu`, its V2.0h lifted) to their menus
- [x] Spanish (`cd-es`): its data on the French V2.0j as the English (SecuROM), to its menu
- [x] Polish (`cd-pl`): a Nero image (read as a raw one), InstallShield 6, its executable copied from the CD
      (`from_cd`), its own MFC42 and MSVCIRT lifted; to its menu
- [x] Russian (`cd-ru`, Va-Bank!): the image taken from the RAR by archive.org's member download, an early
      InstallShield 5 cabinet holding its header, its own V2.0k lifted
- [ ] The unofficial Russian translations (7th Wolf, Triada, XXI vek): to check
- [ ] Played through by hand

### M8 – Converter and platforms

- [x] `recomp convert` for every pinned release (German, English with its supplement, French, Hungarian): Linux
      AppImages made and started
- [x] The converter page's flow in headless Firefox (`tools/web-test/flow`): the English CD and its French
      supplement converted by the worker in 33 s, stored and played
- [x] Windows, Linux (x86-64, ARM64), macOS, Android, iOS templates built by the Pages and release workflows
- [ ] Those packages started on their systems (so far recorded: Linux x86-64)
- [x] The browser player runs the game (Node 24, software rendering): MFC42 and MSVCIRT lifted at bases of ours
      below the browser's 768 MiB of guest memory, jumps between functions as WebAssembly tail calls
- [x] The browser player in headless Firefox: Direct3D 7 on WebGL2 (`web/gl.js`), 20 frames a second, the intro
      video
- [ ] The browser player by hand in Chrome and Firefox (sound, the CD's music, input)
- [ ] Android and iOS: touch as the mouse, the data unpacked on the first start
- [ ] Each platform started and the city reached (by hand where CI cannot)

- [x] **Upstream sync** with TechnoMageRecomp: its shared changes from `48d90c3` to `1d61f23` (its 1.0.0) taken over,
      later ones one by one (decision log)

### M9 – Release v1.0.0

- [ ] Played through on Linux, Windows and in the browser, German and English
- [ ] Release notes with the known issues (`docs/RELEASE-NOTES.md`); README for players
- [x] Tag `v1.0.0` (2026-12-14), the release workflow attaches the converter
- [x] Tag `v1.0.1`
- [x] Tag `v1.0.2`
- [x] Tag `v1.0.3`
- [ ] Tag `v1.0.4` (the version is set, dated 2026-12-25)

### M10 – Improvements

- [x] The video page's switches: the game's three (shadow maps, mipmaps, high-resolution textures) always on
      (their registry values fixed), its page shows one of ours instead, "Widescreen" in the release's language
      (`widescreen` in `config.json`), for the widescreen mode below
- [x] Widescreen without stretching, switched on the video page while the game runs: the world fills the
      window's proportions, the interface, menus and videos stay 4:3 in the middle
- [x] Antialiasing, anisotropic filtering, resolutions up to 1600x1200 and a native one, on the game's video page
      (tried with the German build; the two filters not in the browser yet)
- [x] Settings in `config.json`, the window's size and full screen kept, a click ends a video
- [x] The view distance at its farthest by default; a frame drawn on a thread of its own
- [ ] The new switches and resolutions tried in the other releases (their page is seen, with its texts)
- [x] The frame rate's limit (unlimited, 30, 60, 90, 120 FPS, the display's refresh) and the frame rate shown
      (off, on, with where a frame's time goes): two sliders we add to the video page, whose lines
      are all equally far apart now (`frame_limit`, `show_fps`; the page
      seen in all seven releases, the limit and the display tried in German; the limit does nothing in the browser, which paces its frames itself)
- [x] The information page (the program's version, build and commit, the system, the game's version, the picture's
      size): an entry of ours on the options menu's main page (`information.rs`; all seven releases)
- [x] Several languages in one package, started in the system's language (`languages.rs`; all seven in one AppImage,
      each install compared file by file with `recomp extract`'s), what they have in common stored once (2.5 GB)
- [x] All languages on the converter page too, for the browser and as a package; a language chosen before playing
- [x] Several languages in the packages for iOS and the Switch too (iOS: the package made and its program checked as a file,
      not started on a device)
- [x] The language chosen in the game, for the next start ("Game settings"): another language is another executable
- [x] Nintendo Switch packages (homebrew; from TechnoMageRecomp), up to the first room
- [x] Saving and loading with the renderer as it is now (German): the slot with its picture and time, the figure where it
      was, going on from there
- [x] The window drawn for new frames only: with the mouse moved 200 times a second and the game at 30 frames 633
      drawings for 633 frames, not 1,400 for 652, and a fifth less processor time (Xvfb, software graphics)
- [x] Direct3D's lines: a test draws them, and the game's own frame around a menu page did when made to for a trial
      (RESEARCH, "Lines"); no scene looked at so far draws any by itself
- [ ] The Switch package on a console
- [x] Touch: gestures (tap, hold, draw, pinch), scripted (`finger@`) natively and in Firefox; by hand on a device **open**
- [x] Gamepad: the left stick leads the pointer, buttons for what the mouse needs a way for, the accomplices on the
      directional buttons; scripted (`pad@`), compiled for each system; by hand on a device and the planning screen **open**
- [x] Smooth textures (four times as large, by the shared scaler), a switch on the video page, off at first; with
      mipmaps down to the texture's own size, or the finer texels glitter
- [ ] Smooth fonts if they help (the shared scaler)

## Versions

The builds measured so far (details in [TARGETS.md](TARGETS.md) and [RESEARCH.md](RESEARCH.md)):

| Language | Medium | Executable | Build | Linked | Copy protection |
|----------|--------|------------|-------|--------|-----------------|
| German | SCREENFUN 07/2003 cover CD | `Clou2.exe` | **V1.0d** | 2001-03-18 | none |
| English | English CD (`the-sting_202609`; the US retail CD, redump 107071, is the same disc) | `Sting.exe` | V2.0e | 2001-05-22 | **SecuROM** |
| Polish | *Kariera Gangstera* CD (Nero image) | `Sting.exe` | **V2.0f** | 2001-07-23 | none |
| Spanish | *El Golpe del Siglo* CD | `Sting.exe` | V2.0g | 2001-08-16 | **SecuROM** |
| French | CD | `Sting.exe` | **V2.0j** | 2001-08-24 | none |
| Hungarian | *A Nagy Balhé* CD | `nagybalhe.exe` | **V2.0h** | 2001-09-11 | none |
| Russian | *Va-Bank!* CD (and three unofficial translations) | `VaBank.exe` | **V2.0k** | 2001-08-06 | none |

- **German** has the 1.x engine only; no German patch is archived on archive.org (searched 2026-11-29). A
  "servicepack #3" for *Der Clou! 2* is listed on a patch site that refuses automated reads: to check by hand.
- **The 2.x line** (English, Polish, Spanish, French, Hungarian, Russian) is one code base: the plain builds' sections
  have nearly the same sizes, they differ mostly in the resources (the localised user interface). Four of them
  are plain (2.0f, 2.0h, 2.0j, 2.0k), two are inside SecuROM (English 2.0e, Spanish 2.0g).
- **English and Spanish**: their own executables are inside SecuROM, which is not undone here (as in
  TechnoMageRecomp). Both run on the **French CD's plain V2.0j** (a supplement) with their own data (`Sting.wld`,
  sounds, videos, dialogue); their own executable is kept beside it, never run, for its readable resources: the
  pictures with text and the fonts (decision log).
- The rule: each language at its newest official build without copy protection; a newer build is pinned like a
  medium (fixed archive.org URL, size, SHA-256) and applied by `recomp extract`.

## Platform: Bevy

As in TechnoMageRecomp (its PLAN, "Platform: Bevy"): natively Bevy owns the main thread and the frame loop and the
guest runs on its own thread, handing over frames and taking input; in the browser there is no Bevy, the guest is
a JSPI coroutine on the page's thread. Direct3D's triangles are drawn by the renderer on the window's wgpu device
(WebGL2 in the browser), DirectDraw and GDI surfaces live in guest memory, the window shows the finished frame.
Audio is one mixer (DirectSound buffers, the CD audio stream, the video's sound) as one Bevy source, or straight
to PulseAudio on Linux. What is new here: **GDI drawing into DIB sections** (MFC's and the game's own 2D) and the
**video frames** of MCI.

## Definition of done (per release)

- The game can be played to the end on Linux, Windows and in the browser, in German and English.
- No trap and no unimplemented import in a one-hour soak.
- The converter produces the builds from the archive.org media and from local copies.
- Docs current: PLAN ticked, RESEARCH answered, TARGETS and the manifest in sync.

## Risks

| Risk | Impact | Plan |
|------|--------|------|
| **MFC lifted** over a hand-written user32 | MFC relies on exact window message order, re-entrancy, CBT hooks, TLS and `CallWindowProc` subclassing; small differences hang or crash it | implement user32's window core properly once (classes, procedures, `SendMessage` re-entrancy, hooks), test with MFC's own start-up before the game |
| **C++ exceptions** across lifted code | wrong unwinding corrupts the guest stack | the MSVC EH model (`FuncInfo`, state, unwind map, catch funclets) in the runtime with focused tests; the lifter treats catch funclets as functions returning the continuation address |
| **No relocations** in `Clou2.exe` | missed functions (callbacks, vtables, message maps) trap at run time | MFC and C++ structures as pointer sources (M2), `RC_TRACE` of unknown targets, manifest seeds; the trap names its address |
| **MPEG-1** decoder in Rust | a codec of our own: work and correctness | the format is old and fully specified; video (I/P/B frames, IDCT) and Layer II audio; tested against frame hashes of a reference decode made by hand outside the repository |
| **English only with SecuROM** | no faithful English build | settled: the French 2.0j with the English data (Versions); never undo the protection |
| Wise installer's script | file names unknown | settled: the script's file records are read (`rc-media::wise`) |
| CD audio | the archived images differ (one file vs. a file a track, pregaps) | the cue sheet as the source of truth, pinned; tracks by sample count |
| archive.org items change or vanish | download fails | pinned SHA-256 refuses changed files; local media keep working |

## Research questions

Answered in [RESEARCH.md](RESEARCH.md), where what is still unknown is marked **(open)**: the builds ("Versions"),
the language (compiled into each 2.x build, the dialogue in a data file), Direct3D (7), the videos (DirectShow's
streams), the music (MCI `cdaudio`), the installer's script, the saves' place. Left: patches of 2001 not archived on
archive.org; the saves' format (only for an editor).

## Decision log

| Date | Decision |
|------|----------|
| 2026-11-29 | **The project follows TechnoMageRecomp** (the maintainer's call): the same architecture and conventions, its workspace imported at `48d90c3` (recompiler crates, Rust runtime, HLE, Bevy platform, converter, web page, CI, packaging) and renamed; game-specific code lives in `games/thesting/`. MIT license. Commits as TerminShock. |
| 2026-11-29 | **German leads with the SCREENFUN 07/2003 cover CD** (archive.org `SF2003-07`): the only archived German full version, V1.0d, its executable plain (no SecuROM, no packer). |
| 2026-11-29 | ~~English is the US retail CD's redump~~ Superseded the same day: the manifest pins the other upload, `the-sting_202609`, one image of the same disc, which needs no reader for a file a track. Before: (archive.org `sting-the-usa`, redump 107071), pinned by the zip's hash; the European English upload (`the-sting_202609`) is the same disc in another dump and is not targeted. Its SecuROM executable is not lifted; which executable runs the English data is research (Versions). |
| 2026-11-29 | **MFC42.DLL and MSVCIRT.DLL are lifted** (shipped with the game, faithful, relocations make discovery exact); **MSVCRT.DLL is HLE** (not shipped; the C runtime is a narrow, well-documented API, and C++ exceptions belong to the runtime's SEH anyway); SHLWAPI is HLE (six helpers). |
| 2026-11-29 | ~~Direct3D 8 as a new HLE module~~ Superseded the same day: the game draws with **Direct3D 7** through DirectDraw 7 (`D3D8.DLL` is only loaded by its DirectX version check), so TechnoMage's Direct3D 7 layer and GPU renderer draw it; no `d3d8` module. |
| 2026-11-29 | **CD audio from the archived images**: the audio tracks are read from the raw image by its cue sheet and played through an HLE MCI `cdaudio` from the virtual drive; nothing is converted to another format beyond PCM. |
| 2026-11-29 | **Videos with our own MPEG-1 decoder** behind an HLE of DirectShow's multimedia streams (`amstream`: what the game uses; MCI only plays the CD audio): no codec library in C, no system decoder. |
| 2026-11-29 | **No RAR reader** (as TechnoMageRecomp): the Russian media are taken through archive.org's member download of their RARs; a medium only reachable inside a RAR waits. |
| 2026-11-29 | The game's install root in the guest is `C:\GAME` and its executable's name a runtime setting (`rc_runtime::vfs::set_exe_name`), so the shared runtime no longer names a game. |
| 2026-11-29 | **English runs on the French CD's plain V2.0j** with the English CD's data: every 2.x build compiles its language in (the dialogue file's name, the loading text's bitmap), no plain English build is archived and the SecuROM one is not lifted. The manifest copies the English dialogue under the French name, keeps the English executable as a resource donor (its fonts are searched first) and maps the loading text (bitmap 621 → 599); the 2.x code is otherwise the same for every language. |
| 2026-11-29 | **The videos are decoded by `rc-mpeg`**, a Rust port of pl_mpeg (MIT, Dominic Szablewski): one small, well-tested decoder for exactly what the CD holds (MPEG-1 program streams, MP2 sound). |
| 2026-11-29 | **Exception continuations are taken by the frame that owns them only**: a function with known continuations takes exactly those, one without a frame of its own none, and only the rest fall back to their code's span (`rc_ir::Function::unwind_ranges`). MFC's frames are found through `_EH_prolog` too. The span alone let a frameless function of MFC, whose span reaches over a far chunk, take a continuation that was `CWnd::UpdateData`'s. |
| 2026-11-29 | **The WebBrowser control is ours** (`hle::webbrowser`): the 2.x tutorial is plain HTML 3 (text, lists, tables as rows, rules, JPEG pictures, links), so a small layout of ours draws it over the frame where the control's window is, rather than a browser engine. JPEGs through `zune-jpeg` (pure Rust, MIT/Apache/Zlib). |
| 2026-11-29 | **MFC42.DLL and MSVCIRT.DLL are lifted at bases of ours** (`base` in game.toml: 0x01000000 and 0x01100000, their relocations applied before lifting), for every target: their own bases (0x5f400000, 0x780a0000) are beyond the guest memory a browser gives (768 MiB), and one layout for all builds keeps the native, converted and browser code the same. A converted package names the base beside each DLL; the loaders map it there. |
| 2026-11-29 | **Jumps between lifted functions are WebAssembly tail calls** (`return_call`, WebAssembly 3.0: Chrome 112, Firefox 121, Safari 18.2, Node 20): a loop whose blocks are separate functions (the game's decompressor) overflowed the browser's stack as ordinary calls. |
| 2026-11-29 | **A medium inside an archive we do not read (RAR) is pinned as archive.org serves it on its own**: the item's member download (`…/file.rar/member`) gives the Russian CD's image as a plain file, pinned by its own hash; no RAR reader is written. |
| 2026-11-30 | **Windows: a window program, with an icon and file information, on Vulkan** (from TechnoMageRecomp's local commits dcadf3d and 5ed4cf9). The shell is built for the `windows` subsystem (no console window from Explorer); started from a command prompt it attaches to that console (`rc_platform::windows::attach_console`). Its icon (drawn from `tools/icons/thesting.svg`, 16 to 256 pixels) and version information are resources the build script writes as a COFF object in Rust (`games/thesting/build_res.rs`, no resource compiler; `resvg` draws the icon). The window's backend on Windows: Vulkan, Direct3D 12 only with DXC, else OpenGL (RESEARCH.md, "Platforms"). |
| 2026-11-30 | **The game's three video switches are always on; their place on the video page is our widescreen switch.** Shadow maps, mipmaps and high-resolution textures cost nothing on today's machines and our renderer draws them; their registry values are fixed (`rc_hle::advapi32::set_fixed`: reads get 1, writes are dropped). The page's first switch becomes ours (its text from a point where the page is built, its box set and read by points where the menu loads and applies the page), the other two and their note are hidden after each frame of the menu (a hook). Each build has its own addresses, told apart by the executable's link time. |
| 2026-11-30 | **Widescreen through the shared margins, no patch of the game's 3D code**: the game has Direct3D transform its world (untransformed vertices), so with `rc_platform::render::set_widescreen` the screen's surfaces get margins (`ddraw::margin`), the 2D (pre-transformed quads, blits, clears) lands in the middle as 4:3, and the world, projected through the viewport moved by the margin, runs on into the margins at the same scale. `ComputeSphereVisibility` (the game's culling) tests against a frustum as wide as the surfaces. Plain off-screen surfaces of the screen's size get the margins too (`ddraw::set_wide_copies`, this game's choice): the still picture of the world behind the menu is such a copy, blitted whole. Videos keep their 4:3 picture between black margins (no picture function). The switch takes effect at the next frame (the surfaces are made again at the new width). |
| 2026-11-30 | **The lifted shards at opt-level 1 in dev builds**, not 0: native jumps between lifted functions are `return f(c)`, which rustc turns into a jump only from opt-level 1 on; at 0 the decompressor's loop overflowed the stack as calls. Stepping through lifted code stays possible by line. |
| 2026-11-30 | **64 shard crates, not 16** (`rc_emit_rust::SHARDS`): a rustc process's memory grows with its crate, so a quarter of the code per crate lowers the build's peak at the same `-j`; the cost is more `extern` declarations between shards. |
| 2026-12-11 | **The page published even when a template failed** (from TechnoMageRecomp's 7e5ec36; a macOS or iOS runner may fail): the Pages workflow's site and deployment run unless cancelled, `tools/build-web` turns the systems without a template off in the site's `platforms.json` (the page offers them as off); re-running the failed jobs publishes again with them. |
| 2026-12-11 | **Downloading from archive.org accepted first** (from TechnoMageRecomp's 08569b6): a small red banner above the converter page's flags says that the game is abandonware but still under copyright, that its copies on archive.org were put there by others and that downloading them is at one's own risk; the flags and the files' addresses come only once it is accepted, on every visit (nothing is kept). One's own copies can be chosen without it. |
| 2026-12-11 | **The converter page and the player in the languages of the game's seven releases** (from TechnoMageRecomp's 442a7bd): German, English, French, Spanish, Polish, Russian and Hungarian in `web/i18n.js`, the browser's language, English where it is none of them (`?lang=` chooses one). The converter's summary is given in it around its numbers; the converter's and the downloads' error messages stay in English. |
| 2026-12-12 | **Downloads on the command line accepted first too** (as in TechnoMageRecomp): before the first download of a run `recomp` (`download`, `--download`) shows the converter page's notice (a test keeps the two texts the same) and goes on only when "yes" is typed. No input, as in a script without one, is a refusal, and no option skips it; media already there are not asked about. |
| 2026-12-12 | **Debug builds run Cranelift's code, not the lifted Rust** (`RC_CODE=native`, the `dev` preset): compiling the shards took far too long for a change in the runtime or the HLE. The shell's `lifted` feature (on by default) links the shards; without it the program loads what `recomp lift --native host` made, the converter's code, and describes it to gdb through its JIT interface (names by guest address, call stacks). The lifted Rust stays the way for `release` and, to step through it, `dev-rust`. |
| 2026-12-13 | **The game's pointer is a hardware cursor** where there is a window or a page (as in TechnoMageRecomp): it follows the mouse at once, whatever the game's frame rate. Our hook of the sprite blit takes it out, told from the interface's pictures by what it does (the small picture drawn right at the mouse in two places) rather than by an address for each build. Where the game puts the pointer itself (`SetCursorPos`) the system's cursor goes too; Wayland allows no such move, there the game is told where the cursor is. |
| 2026-12-13 | **Faster: 57 to 17 seconds to frame 1700 of a scripted run, 94 to 190 frames a second in the menu over the still world** (dev build). What took the time: guest threads that sleep got turns (two host thread switches each, 250,000 in 300 frames), as did every `WaitForSingleObject` with timeout 0; `heap_alloc` went through all free blocks (now by size, the same addresses as before); all of the game's lights, ever more of them, were gone through after each change of one; `FILE` streams wrote each `fwrite` through (now buffered, written at each frame's end at the latest); GDI looked up the nearest palette entry for each pixel. In dev builds also the decoder, the platform layer and the crates that are not ours, which ran unoptimised. |
| 2026-12-13 | **The world itself twice as fast: 31 to 60 frames a second** in the first room (dev build, a virtual machine's GPU; the menu over a still picture, measured before, is not the game). 1,300 draws a frame of a few triangles each, two thirds in the state of the one before: such draws go to the GPU as one, their rims after them (`gpu::native::joins`), triangles beside the screen not at all. Native code does the common x87 operations itself (`rc-emit-native::x87`, compared bit by bit with the runtime's in `tests/x87.rs`) instead of a call for each, which the converter's packages gain too. The device's state is arrays, not trees (`hle::table`), copied only when something changed. |
| 2026-12-13 | **The camera by the cursor's way where the mouse tells positions**: winit takes every mouse's raw X11 values for movements, but VMware's absolute mouse gives its place (0 to 65535), and the camera jumped about. Such a value (no movement is thousands of steps at once) makes the platform layer use the cursor's way for good, as it does when no raw movements come at all; and as such a mouse takes the cursor back, the pointer is not put anywhere then (as on Wayland). |
| 2026-12-13 | **One `config.json` for all settings** instead of `registry.txt` and `TheStingRecomp.cfg` (the maintainer's call): a section for ours, one for what the game keeps in the registry, in numbers and text that can be edited; the old files are read once. The game's settings had never been kept before: MFC opens `HKCU\\Software` first, which was missing. Until the player changes them the view distance is the farthest and widescreen is on. |
| 2026-12-13 | **Closing the window ends the game, not the process under it**: the main window is destroyed on the game's thread at its next look for messages (it writes its settings then), without `WM_CLOSE`, whose question nobody would see; the process ends by itself after three seconds at the latest. The window's size and full screen are kept (`rc_platform::window`); it opens 16:9 at first, for widescreen. A click ends a video as Escape does. |
| 2026-12-13 | **Resolutions are the game's own display modes** (640x480 to 1600x1200 and a native one, the default), not the same picture drawn larger: the game lays its interface out for each, sharp text and all. They come from `EnumDisplayModes`, so every release's slider has them; the native one is the window's largest 4:3 screen at the start (1600x1200 at most), named in the release's language by finding the slider's list in memory, and the renderer draws finer when the window is larger than it. |
| 2026-12-13 | **Antialiasing and anisotropic filtering as the page's second and third switch, on by default**, in the places of the game's mipmap and high-resolution switches (always on). Their texts go into the game's dictionary, found through the code before our one hook there, so no build needs new addresses; where that fails they stay hidden. Antialiasing is four samples a pixel; anisotropic filtering takes up to 16 samples from mipmaps the renderer makes for the world's textures only (not for pages of pieces, whose neighbours would run in). Not in the browser's renderer yet. |
| 2026-12-13 | **A frame is drawn on its own thread while the game goes on to the next** (`d3d::batch::flip_beside`): at a flip the collected draws, which hold all they need (no guest memory), go to the render thread with the present; the game is at most one frame ahead, and whatever needs the renderer (a surface read back, another way of showing, the process's end) waits for it first. Only where the picture stays on the GPU; a first frame, one the game looked into, `RC_GPU_SYNC` and the browser draw as before. In the room with the far view at 1280x720 34 ms a frame became 28 (headless, in the VM, its load varying). |
| 2026-12-13 | **The vertices of a batch stay on one thread**: made on several (rayon), they took 2.2 to 2.7 ms instead of about 4 (93,000 vertices, 970 runs, the far view), but no frame came sooner, as the render thread mostly waits for the GPU there (the VM's). Worth another look where the GPU is faster. |
| 2026-12-13 | **What the languages of a package have in common is stored once, by chunks cut where the contents say** (`rc_convert::pieces`, `rc_runtime::pieces`), instead of whole files in `shared/`: the seven CDs' music is one recording shifted by some thousand bytes, so no file was the same as another, and a package took 4 GB for 2.3 GB of contents. Each file stays at its place with the bytes it alone has, a list says what it is made of, and `host::File` puts it together, so no other code knows. The videos stay as they are: encoded anew for each release. |
| 2026-12-13 | **The converter page makes a package of several languages through a store of them** in the browser's storage: one language after the other, each in a worker of its own, then the package from the stored files. All CDs at once need 6 GB of memory, a page has 4. The player's store has the same layout, so languages can join it later, and its code is kept once for releases that run the same program. |
| 2026-12-13 | **The page brings the language's code, so it chooses the language** (the same order as `languages::find`: the player's choice, the system's, English) and tells the program (`RC_LANGUAGE`). |
| 2026-12-13 | **A program that holds the game's code itself (iOS, the Switch) gets one code for all languages**, functions the releases have in common in it once: two are the same if their code is and their calls lead to functions that are the same (begun with all that look alike, split until nothing changes). 71 MiB for the five programs instead of 97, so with 80 MiB reserved the program stays below the 128 MiB an ARM64 call reaches. Two shells, a small and a large one, would have doubled the build jobs; the empty room costs a package of one language 48 MiB, the templates nothing (their program is deflated). |
| 2026-12-13 | **Saved games are JSON** as in TechnoMageRecomp (its `vfs::Keeper`: the game reads and writes its own bytes, the keeper makes and takes them when a file is opened or closed). New here: the game finds its saved games by listing the folder, so the keeper also says what the game knows a file by. The numbers of objects come with their names from the running game, for the reader. A file with anything we do not know, or that would not come back to the byte, is kept in the original's form: never a lost game. The plans followed (below). |
| 2026-12-13 | **`localtime` knows the player's time zone** (`host::local_time` from TechnoMageRecomp), as saved games are named by it; with the virtual clock it stays UTC, so runs are the same everywhere. |
| 2026-12-13 | **The hardware cursor is always smoothed** (the maintainer's wish), without a switch: the game's 17 by 19 pixels eight times as large by our xBR-like scaler (`hle::upscale`), then averaged down to the size shown. Eight times, not four as for textures, as the scaler leaves an outline's pixel there or not, and only the averaging makes it soft. Where there is no hardware cursor (headless, the Switch, phones) the game draws its own as before. |
| 2026-12-13 | **Textures made are kept by their bytes, not their count** (`hle::kept`): decoded and enlarged ones were all thrown away once there were 1024, but a view over the city has 930 and a turn around the first room some 3000, most of them tiny light maps. With smooth textures a quarter to a half was drawn small while the others were made again, for as long as one turned. Beyond the limit (1 GiB enlarged; 384 MiB on phones and in the browser, 160 on the Switch) those used longest ago go, never one used in the last 120 frames. Turning round the room: none to one in a hundred small, and 19 to 25 frames a second instead of 13 to 20. |
| 2026-12-13 | **The plans of burglaries are JSON too** (`thesting_save::plan`), through the same keeper, which copies them between the folders as the game does. All 16 kinds of parameter and the dependencies are read, although recorded plans use few of them: the form is the world's. What names the original gives are used, and what a recorded task's parameters mean is written beside them for the reader. In a saved game 12345678 is the getaway car, not the player, as first written (`"player"` is still read). |
| 2026-12-13 | **Black beside a video in widescreen** (the maintainer's report): a video is blitted into the game's own width of the front surface, whose margins still held the frame before. They are black now once the frame shown is copied there, as in TechnoMageRecomp. What blits a whole screen (the picture behind the menu, the 2.x tutorial) brings its own margins. |
| 2026-12-13 | **The first pixels with antialiasing**, TechnoMageRecomp's correction taken over: where the picture is drawn larger than the game's screen, the strip at the left and upper edge takes the colour of the first pixel covered whole, not of one covered in part, which showed what lay under it. |
| 2026-12-13 | **The action menu is larger** (the maintainer's wish: at least twice): twice the original's pixels up to 720 lines, from there on with the screen's height. The game's function goes on finding its place and the action chosen: it is given the mouse as if the menu had its size. Its pictures are put together and laid over the frame, enlarged smoothly, rather than blitted larger into the game's surface, where they would be blocks. |
| 2026-12-13 | **What lies on something is pulled forward by half a 16-bit step of depth** (`gpu::lies_on`: the depth test "as near or nearer", nothing written): the game draws a chosen thing a second time to light it up, and works its place out another way, so the two differ in the last digit. 16 bits of depth did not show that; our 32 drew stripes that flickered (the car when a burglary is planned). Natively and in the browser. |
| 2026-12-13 | **Smooth textures without holding a frame**: they were made beside the game, but all that were done went to the GPU in the one frame they were first drawn in, up to 300, and each mipmap is an upload of its own (about 0.1 ms in the VM). Now a frame takes 8 textures or 8 MiB, the largest first (`enlarging::HANDED`); only the mipmaps drawn from are uploaded; textures of one colour share one; and light maps and shadows (what is laid over with the second coordinates) are not smoothed: the scaler made stripes of their soft slopes, and they were most of the work. Turning round the first room: no picture over 100 ms instead of 9, the worst 88 ms instead of 183 (63 without smooth textures). More worker threads or fewer made no difference. |
| 2026-12-13 | **Touch is gestures** (the maintainer's: a tap walks, held half a second the action menu, drawn the camera, pinched the zoom, Back and CASH the menu; ours: two fingers tapped go back where there is no Back key, held still they look through Matt's eyes). On the interface a finger is the mouse with its button held, which drags and drops. Told apart by the game's own list of its interface's rectangles, not by pictures. One place for all systems (`rc_platform::gestures`), fed by `touch::finger`; the browser's module had no such function at all, so fingers failed there. The pointer is not drawn for fingers. |
| 2026-12-13 | **A keyboard of our own on the screen** for the game's two texts, with fingers only (the maintainer's wish), rather than the systems': Android's does not reach a NativeActivity with all letters, the Switch's is a screen of its own, the Steam Deck's needs Steam. So it is the same everywhere, has each release's letters (its code page decides) and looks like the game. It covers the window's own yes and no and has both itself. The fonts in `assets/fonts` got the Polish, Hungarian and Russian letters (cut from DejaVu 2.37 as before), which the 2.x tutorial's pages lacked too. |
| 2026-12-13 | **Fades cover the margins too** (`d3d::set_wide_fades`): a pre-transformed surface without a texture that spans the game's whole screen is stretched over them (white when a plan starts, blue when one is made, black before a new game's video). Pictures and panels stay as they are. |
| 2026-12-13 | **Surfaces exactly on one another get layers** (`hle::layers`, `raster::set_still_layers`): at a corner the tops of two walls run into each other at the same height, lit differently, and the last digit of their depth decided which is seen: in 120 pictures of a slow turn it changed 48 and 50 times at two corners looked at, now never. The faces along the axes of what stands still are compared once, when they are first seen a second time; one that lies on another is an eighth of a 16-bit step farther away for good. (Not a pull forward as for what is drawn over a thing: neither of the two is the one that lies on top.) |
| 2026-12-13 | **Layers for all that lies on one another, not only along the axes** (`hle::layers`): the first version left slopes, what lies back to back (the game draws both sides of everything) and meshes it took for one another (told apart by four vertices), and its step outweighed what is really in front by a tenth of a millimetre, so there the distance to the camera decided. Now any two faces up to 3 mm apart are compared: the one in front stays there, back to back each is in front on its own side, the very same triangle drawn twice (with two light maps) stays as drawn. In a turn of the camera in the hotel room, of about 300 such places in the picture 117 were too near to tell without layers, 7 are with them, most of them for the few frames until a mesh that comes into sight is known to stand still. Compared are at most 50 000 faces a frame: all at once held a frame for 300 ms. |
| 2026-12-13 | **Smooth textures within a phone's memory**: on Android a turn of the camera fell from 60 to 5 frames a second. One view of the first room takes 450 MiB four times as large, a whole turn 740, and the budget there is 384: what one saw again had gone from the GPU, and only what was new was held to a few a frame (`HANDED`), so up to a thousand textures were uploaded in each (`RC_TEXTURE_BUDGET=384` shows it on a desktop: 260 ms a frame instead of 24). Now every upload of an enlarged one counts (`enlarging::Shown`), and what is not its turn or has no room is drawn plain; with a budget below 1 GiB textures over 128 texels are made twice as large, not four times (the average of the larger one, its first mipmap until now); and the renderer drops textures after a batch, not within it, where the next draw's went. Turning with 384 MiB: as fast as without smooth textures; with the Switch's 160 the median is 31 ms instead of 24. Not tried on a phone yet. |
| 2026-12-13 | **Fingers, after the maintainer's first try on a device.** *The action menu sometimes only walked*: the game takes the action it drew as chosen last, and a finger was too quick for it (the menu opens for 550 ms, or the last movement and the lifting came in one frame) or beside the symbol by a bit. The button now stays down until the menu is open and has been drawn with the finger's last place, the menu opens faster, stays where it came up, a finger means the nearest symbol, and the button goes up where it went down, as the game ignores it over the bar. *Things lit up untouched*: the pointer is put away after each gesture unless it carries something. *A slow pinch* was taken for two fingers lying still. Two fingers light up all that can be clicked (asked for), as the game does it for the one under the mouse. |
| 2026-12-13 | **What stands still stays on the GPU** (`raster::still`, `gpu::Mesh`). The GPU had next to nothing to do, while the game's and the render thread each worked 24 ms a frame: 97 of 100 draws of the city are to the last bit those of the frame before (vertices, place, light), and each was worked out anew. Seen so in eight frames, a draw's triangles are lit and put into the world once and go into one buffer; a frame sends the numbers of those drawn, and the vertex shader does the eye, the layers (`layers`) and the rims (`add_rims`; none for a triangle the near plane cuts). Figures, the interface, the browser and the software renderer go on as before; `RC_GPU_MESHES=0` has all do so. Turning round the first room 21.5 ms a frame instead of 25.0 (three pairs of runs), the pictures the same but for the figures, which move. Tried before and left out, as no frame came sooner in the virtual machine: the triangles worked out on all processors (the more threads, the slower the game's own), and the rims of all meshes drawn after them together. |
| 2026-12-14 | **The still world's meshes are drawn by their state**, not in the game's order (`gpu::native::steps`): being numbers in one buffer they cost nothing to put together, and of opaque ones that keep the nearest the depth test decides what shows. Those between two other draws go together, those in the same textures and state as one draw, all rims after them. The render thread takes 18.4 ms a frame instead of 20.0 (three pairs), which makes the game's own thread the slower one. |
| 2026-12-14 | **A draw that is known costs the game's thread little**: 4.6 ms a frame for 3,600 draws instead of 7.5, and the rest of the game 10.2 instead of 11.7. The device's state (two kilobytes) is lent to the draw rather than copied, up to twice, for nearly each; surfaces are in a list by their number, and a draw asks once for all it needs of them, not six times; what is read of guest memory goes into the memory of the draw before; the tables asked for each draw have a hash for numbers (`rc_platform::quick`); and `ComputeSphereVisibility` asked the environment for `RC_TRACE` for each sphere. Turning round the first room 18.6 ms a frame instead of 20.6 (three pairs), one in a hundred over 28 instead of 35. |
| 2026-12-14 | **A gamepad leads the pointer** (`rc_platform::gamepad`, the maintainer agreed to the layout), rather than the figure: the game knows places to go to, and the bag, the map and the planning are made for a pointer. Let go beside something the stick's pointer goes onto it; the shoulders go from thing to thing (held they light up all), by the box in the world the game has around each, seen through the camera it was drawn with; what does not light up there is behind something, and it goes on to the next. Held, the button's menu of actions is the stick's: left, up, right, as it lies. Square uses at once. In menus the directional buttons go from line to line and move sliders; buttons, saved games and things in the bag are found by how they are drawn (`raster::places`), as the windows have no list of them. Escape opens the menu in the world, so circle is not Escape there; a window that asks yes or no hears no key, so circle clicks its no. The pointer is laid over the frame by us, larger: a system's cannot be moved everywhere (Wayland), and phones and the Switch have none. One place for all systems, which only say what the gamepad's state is. |
| 2026-12-14 | **Two fingers tapped are no way back any more** (the maintainer's wish: it came when one meant to zoom or to see what can be clicked). CASH opens the menu, each menu has its own way out, a tap ends a video, and Android has Back. |
| 2026-12-14 | **Light maps share pages** (`gpu::native::Lights`). Nearly each wall and floor has one of its own, of 16 by 16 texels mostly, and each as a texture kept the draws apart: a view of the first room was drawn in 588 states, 139 without them (the wide ones 1,303 and 187). Those of meshes that stay on the GPU, up to 64 texels, clamped and seen in eight frames, go onto pages of 2048 texels; the mesh's copy there has its coordinates on the page, and the shader clamps them to the light map's own edge, so it looks as by itself. Turning round the first room 15.6 ms a frame instead of 18.6, the render thread 12.4 instead of 17.9 (three pairs); the pictures the same. |
| 2026-12-14 | **Calls into Windows by a table, a known mesh by its sphere, what is counted by one thread only**: an import's address found its function through two locks each time; a mesh was looked for on the screen by the eight corners of its box; and the render thread let go of a batch's textures and meshes while the game's took hold of the same ones for the next, so their counters went from one processor's cache to the other's. 15.8 ms a frame instead of 16.4 (three pairs). |
| 2026-12-14 | **The x87 registers are followed while translating** (`rc-emit-native::x87::Stack`). Each operation looked for the top of the stack, its register and the tag word in memory and wrote them back; in a straight piece of code it is known which finds what. Values stay in the host's registers now, and are written back before a jump to a place with other ways to it, a call, a return. What is left in a register that was emptied is not (no program asks for it). A product of two matrices, which The Sting makes thousands of a frame, is 7 kB of code instead of 17. `tests/x87.rs` runs 3,000 random pieces of code with jumps and calls of the runtime both ways: the same to the last bit, but for what is made of a NaN's sign. The game's own code takes 7.8 ms a frame instead of 9.2 (three pairs, the same program with either code); the packages gain it too, on ARM as well. |
| 2026-12-14 | **The app is *Der Clou! 2* on a German system**, elsewhere it keeps its name. The system's language decides, not the release's: a phone and a desktop name an app before it runs, and a package may hold several languages. Android has it as a resource, iOS and macOS in `InfoPlist.strings`, the Switch in its NACP's German entry, Linux had it in the desktop entry; the window's title and the converter's page follow. Files and folders stay `TheSting`. |
| 2026-12-14 | **The first release is 1.0.0**, not 0.1.0, as the maintainer decided; not tagged yet, and changes go into it until it is. |
| 2026-12-14 | **The gloss over the map's buttons is drawn after its list** (`gloss.rs`), not added to it by the flag the game's own function has for it: the map shows and hides its elements by their number, which one more would shift. |
| 2026-12-14 | **How the frame rate is measured now**: by what each thread computes a frame (`/proc/PID/task/TID/schedstat` between frames 1600 and 2400), as the virtual machine's graphics card takes 15 ms for any frame, an empty one too, and the time of a frame hides what is gained. And two programs are compared picture by picture on the virtual clock, which had to be made the same in each run first. |
| 2026-12-14 | **A draw of the still world is a number** (`rc_platform::gpu::kept`). 3,600 draws a frame were put together from their states and textures each time, though 97 of 100 were as before. Now a draw is handed over once; the batch has its number, and the renderer keeps it with all it works out for it (the shader's constants, its state's number, its vertices, its light map). Tried first with a counted reference to a shared draw, which was slower than making it anew: the count lies beside what the other thread reads, so each took the memory from the other's cache for each draw. What both go through in a frame is not shared therefore. The game's thread computes 12.3 ms a frame instead of 13.5, with two smaller things: what is looked up of each mesh fits a cache line or two, and a layer for GDI (`GetDC`), which The Sting asks for in each frame and draws nothing into, is neither cleared nor looked through. |
| 2026-12-14 | **The x87's precision is asked once for a piece of code** (`rc-emit-native::x87`, `piece`). Each operation asked whether its result is to be rounded to single precision; first the rounding went beside the way (10.0 ms of the game's own code instead of 10.5), then a piece of straight code with two operations or more is made twice, once for each, and asked once at its beginning. Again 0.9 ms a frame less; the code is 1.4 % larger. 180,000 random runs of such pieces are what the runtime does, in each precision and rounding. |
| 2026-12-14 | **A known mesh is told by its vertices where they are**: they were copied out of guest memory first, for nearly all draws only to be hashed; the hash takes four steps at once now, and a draw's lights are one number kept up as they are set. What an address calls is in one table without a lock for all guest threads, as they run one at a time. 10.7 ms a frame instead of 11.0. |
| 2026-12-14 | **A frame is one pass of draws and the one that shows it.** The Sting clears picture and depth first in each frame; the picture's clear is drawn as a rectangle, which was not seen to cover everything. So each frame the last one was copied whole, brought into the four samples a pixel, drawn over, and the pass ended for the depth's clear, the samples going through memory once more. Now such a beginning is how the pass begins (`gpu::cleared`). The pass that rounds the picture to the surface's 16 bits is only done when somebody needs its pixels (`Resident::unrounded`): a frame shown is rounded by the one that shows it. And the depth is not kept after a frame, once 60 in a row began with clearing it (`native::Depths`). Measured with a Vulkan driver that draws on the processors, where the GPU's work is computing time (`WGPU_BACKEND=vulkan` without a graphics card's): 1,138 ms a frame instead of 1,231; what a GPU that draws in tiles saves of its memory's bandwidth is not in that. With that driver the render thread computes 5 ms a frame, not 9 as with the virtual machine's OpenGL: on real machines the game's thread is the slower one. |
| 2026-12-14 | **Rims only for triangles with an edge of their own** (`gpu::open`). Each opaque triangle of a mesh was drawn twice, the second time as a rim that closes gaps between meshes: a third of the GPU's work. None at all was tried first and looked well in the first room, but a turn over the whole city had light seams between walls and floors, so they are needed here as well. What no other triangle of its mesh joins at some edge can border a gap, half of them (47 of 100) cannot. 1,050 ms a frame with the Vulkan driver that draws on the processors instead of 1,154; the seams stay closed, 8 of 1,000 pixels differ a little at the outlines of closed things, half a pixel thinner. Tried and left out: the nearest meshes first (1 % less), link-time optimisation (1 % for the game's thread). |
| 2026-12-14 | **The pipelines made at the start are those that are used** (`gpu::native::usual`). The twelve before were none of them any more (another depth test, no antialiasing), and 53 were compiled as they came, a dozen while one plays, each a frame that stands still. Now 49 at the start (0.14 s here), and none in the middle of the city. |
| 2026-12-14 | **Two draws of the same triangles do not rely on the same last digit** (the maintainer saw the map's cross hollow; not seen here). The Sting draws a button and the thing on it twice: first its depth alone, then its colours where it is as near. Each goes through a shader of its own, and a GPU may work out another last digit of the depth for the second, which then fails all over but at the rims. One step of a float more for the second draw shows just that picture here too. The first is put back by half a step of 16-bit depth now (`gpu::only_depth`), as what lies on something is pulled forward already, and the place is `@invariant` in all pipelines. With 60 steps more it is whole. |
| 2026-12-14 | **The manual in the options menu** (asked for by the maintainer), where a release has one as a PDF: de, pl, hu. The viewer is TechnoMage's (`viewer/`), its buttons, scroll bar and page number drawn anew after this game's steel balls, sliders and windows, not taken from its textures: those are small, and their addresses differ in each build. What it needs of the input is a module of its own here (`platform/src/capture.rs`): what is pressed for the manual is let go for it too, so that the click, key or gamepad button that closes it does nothing in the menu behind. Other languages have no entry rather than a manual in another language; Va-Bank's web pages are not shown **(open)**. The element in the menu's `+0x6c` is the one under the mouse, clicked only if `+0x37` is set: without that the manual opened again at once. |
| 2026-12-15 | **The window draws the game's frame in one pass** (`bevy_screen::draw_window`, the camera's own schedule `Shown`). Bevy's 2D camera drew the frame as a sprite into a picture of its own and copied that into the window: two passes over the whole window besides ours. Measured with the GPU's own timestamps (`RC_TRACE=gpu`, new) on this machine's Intel Iris Plus 655 through virgl: at 2560x1440 a pass over the picture costs about 1 ms, the draws of the turning first room 1.7 (3.2 at 1280x720 with antialiasing, 1.9 without), the picture shown 1.9, now 1.5 without its integer divisions. In the window with a GPU that draws on the processors (llvmpipe) 7 % less of its work. The window's picture is the same (alike to the pixel in a run with the virtual clock), and so are the frames' hashes. What was looked at and left: the draws' shading (15 % of them), their vertices (5 %), the state changes (265 in 450 draws). The frame rate is the game's thread's, about 10 ms a frame here; the GPU, even this one, could do 200 or more. |
| 2026-12-15 | **The still world's groups are drawn by pipeline, then by texture** (`Groups::end`). Looked at with the camera far out over the city (the farthest view, the game's default; up to 110,000 vertices and 1,900 draws a frame): the render thread took 10.4 ms a frame, nearly as much as the game's (11.6), on OpenGL (virgl) twice what it takes on Vulkan: each change of state is many calls there. The groups of what may be drawn in any order went in the order they came, so nearly each changed the pipeline (835 of 1,149 draws); now 506, the render thread 8.75 ms instead of 9.95 (two pairs). 11 of 921,600 pixels differ a little at the edges of surfaces equally near, which of two the depth test lets win. The GPU itself (this machine's Iris Plus 655, `RC_TRACE=gpu` with the draws repeated in a trial build) draws such a frame in 2.5 ms at 1280x720 with antialiasing, 1.9 without. |
| 2026-12-15 | **Where the game's thread goes, looked at with the city far into the distance** (a sampling profiler; a build with frame pointers for the callers, not kept): 43 % the game's own code, which spends its time on its world (`0x4bb530`, `0x4b95a0`, houses, floors, stairs, a 4x4 matrix product `0x4ac330`) and waits on memory, not on our translation (SSE, no x87 stack in memory); 29 % its 4,400 draws a frame, 0.7 µs each, a third of it telling a still one by a hash of its vertices (memory too: a faster hash, 16 bytes a multiplication, gained nothing); 4 % the indirect calls; the rest the states it sets around each draw and its C library. Two things changed: `ComputeSphereVisibility` keeps the frustum of its matrices (3.0 % to 2.1 %, bit for bit the same), and the heap hands small blocks freed out again by their size (`vm::Space::small`, `malloc` and `free` 1.6 % to 0.9 %); together 10.79 ms to 10.61 a frame (four pairs). With the heap's other addresses 3 or 4 pixels a frame differ where two surfaces are equally near (the game draws by them in some order). Not changed, as they measured nothing: the state copied for each draw (the GPU's way does not take it), reads of the device that kept the copy. What would be more: the draws' work on a thread of its own beside the game, the imports called directly by the translated code, writes to guest memory watched so that unchanged vertices need no hash. |
| 2026-12-15 | **The game's draws are made on a thread of their own** (`d3d::drawer`, asked for by the maintainer). Measured first: with nothing done for a draw the game's thread took 6.2 ms a frame instead of 10.6 (the far view), so 40 % was its 4,400 draws; to hand one over, the vertices and indices are copied (0.56 ms a frame), its textures and target looked up (0.33) and the state copied (1.65, its kilobytes of tables: now shared until one changes, `table::Shared`, and copied as a whole only where they differ). The game's thread reads what a draw needs of guest memory, decodes its textures (a small cache of its own, as the drawer's thread uses the shared one), and queues it; the drawer's thread finds the still ones and makes the rest, in order, and adds them to the batch. The batch's other readers and writers on the game's thread wait for it (`drain`, in `batch` and `settle`); a target is flushed before its pixels are a texture again, as before. The first trials were slower than without: a wake into the system for each draw (now only when the thread sleeps, all that waits taken at once), states and vectors made and let go on two threads (now kept and given back), the same counters counted on both (now left where unchanged). The far view 10.02 ms instead of 10.81 for the game's thread, the first room 8.95 instead of 9.95 (pairs of runs); the drawer's thread takes 6.5. The frames' hashes are the same, with and without it (`RC_DRAWER=0`, which the browser's runtime always is, and which is as fast as before). Not done: decoding on the drawer's thread too (6 % more), which needs every way that writes a surface's pixels to wait for it. |
| 2026-12-25 | **A triangle seen from its edge no longer flares up** (the maintainer saw now and then a polygon explode for a few frames). The rims of the meshes that stay on the GPU (`vs_mesh_rim`, since 1.0.0; not the drawer's thread nor the heap) leave out a triangle without an area on the screen, and each corner decided that by itself and put itself away, at the middle of the picture beyond the farthest. Each works out the area from another corner, so of a triangle within a rounding's width of its edge one corner could go and the others stay: drawn was a large triangle towards the middle of the picture, as long as the camera stood just so. Worked out in single precision, of triangles whose third corner is within a thousandth of a pixel of the line through the others 0.4 % (300 pixels large) to 2 % (1500) are so, near the camera many more. A corner without a rim stays where it is now, so that it does not matter whether all three agree: the triangle is then drawn once more behind itself. `a_rim_stays_at_its_triangle` draws 20,000 such triangles: 12,633 pixels away from them before, none now. In the first room, the camera put by fractions of a degree to where such a triangle is, 1 of 151 pictures showed it (8,873 pixels), none with the fix; the other 150 are alike to the pixel. The CPU's `add_rims` decides once for a triangle and never had it. |
