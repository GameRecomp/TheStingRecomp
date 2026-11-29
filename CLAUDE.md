# TheStingRecomp – orientation for a new working session

Static recompilation of Neo Software's burglary strategy game *The Sting!* (German: *Der Clou! 2*, JoWooD, 2001)
into **Rust**, on a Rust runtime with a Bevy platform layer (Direct3D 8 on wgpu). Built from
`../TechnoMageRecomp` (github.com/GameRecomp/TechnoMageRecomp, imported at `48d90c3`), the same architecture and
conventions: **no C anywhere** (not even for lifted code) and **no SDL**. Start here, then read `docs/PLAN.md`
(milestones, checklists, decision log), `docs/RESEARCH.md` and `docs/TARGETS.md`.

## State (2026-11-29)

M0 nearly done: plan and docs, the workspace imported and renamed (`games/thesting`), the German medium and its
binaries pinned; everything builds and the tests pass with `RC_NO_GENERATED=1`. Next: M1 (the Wise installer,
the audio tracks), M2 (discovery without relocations), M3c (msvcrt, C++ exceptions, MFC lifted).

```sh
cargo run -p rc-cli --release -- extract orig/2003-07.BIN    # M1: → orig/thesting/cd-de/
cargo run -p rc-cli --release -- lift orig/thesting/cd-de    # M3: generated/ (16 shards)
cargo build --release -p thesting
target/release/thesting --game-dir orig/thesting/cd-de       # RC_* options: docs/DEVELOPMENT.md
tools/audit.sh                                               # what the pre-commit hook runs
```

## Facts that matter

- Inputs (git-ignored, in `orig/`): the archive.org media listed in `docs/TARGETS.md`, abandonware. German:
  SCREENFUN 07/2003 cover CD (`2003-07.BIN`: raw MODE1/2352 data track plus 11 audio tracks: the music), V1.0d,
  plain. The 2.x releases (English 2.0e and Spanish 2.0g inside **SecuROM**; Polish 2.0f, French 2.0j, Hungarian
  2.0h plain) are measured; which plain executable runs the SecuROM languages is open (PLAN, "Versions").
- The installer is **Wise** (raw deflate streams with CRC-32 in the overlay; the script's encoding is open); the
  executable is copied from the CD's `Setup/` folder; the videos (`Game/Movies/*.mpg`, MPEG-1) stay on the CD.
- `Clou2.exe`: MSVC 6, **MFC42 and MSVCRT as DLLs**, C++ exceptions, base `0x400000`, **no relocations**, not
  packed. Imports: MFC42 (241 by ordinal), MSVCRT, MSVCIRT, kernel32, user32, gdi32, winmm (MCI, mixer, timers),
  advapi32 (registry `Software\neoSoftware\DerClou!2`), shell32, shlwapi, ole32, DirectDraw 7, DirectInput,
  DirectSound, d3dxof; Direct3D 8 through `LoadLibraryA`.
- Shipped and lifted: `MFC42.DLL`, `MSVCIRT.DLL`. HLE: everything else, including `MSVCRT.DLL` (not shipped).

## Conventions (same as TechnoMageRecomp)

- **Rust only**: no C/C++/assembly sources, no SDL; `tools/audit.sh` refuses C sources.
- Shared recompiler and runtime code stays general; game-specific behaviour goes into `games/thesting/`.
- Never commit, upload or paste game files, generated code, disassembly or decompiled code. Addresses and
  behaviour described in our own words are fine.
- Every source file starts with `SPDX-License-Identifier: MIT`; no absolute home paths.
- Docs, code and comments in English (the maintainer writes in German).
- Commits in logical steps; author **and** committer `TerminShock <357108427+TerminShock@users.noreply.github.com>`
  (as in the initial commit). Never the local git identity. Messages describe the change only: no AI tools, models
  or attribution trailers (`tools/hooks/commit-msg` enforces it).
- No personal data anywhere in the repository.
- Keep the docs current: tick `docs/PLAN.md`, findings to `docs/RESEARCH.md` (unknowns **(open)**), decisions to
  the decision log, new builds to `docs/TARGETS.md` and the manifest first.
- `/tmp` may be a RAM disk and the disk is not large: big artifacts go under `target/` or `orig/`, and
  intermediate images are deleted after use.
