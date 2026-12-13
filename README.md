# TheStingRecomp

<p align="center"><img src="tools/icons/thesting.svg" width="128" height="128" alt=""></p>

**Play *The Sting!* (*Der Clou! 2*) natively on Windows, Linux, macOS, Android and iOS, or right in your
browser.** The burglary strategy game by Neo Software (JoWooD, 2001) is abandonware and archived on archive.org; the
converter downloads the release in the language you choose and builds the game from it, on your machine.

**▶ [Open the converter page](https://gamerecomp.github.io/TheStingRecomp/)**: pick a language, and the page
fetches that release from archive.org and converts it in your browser, to play there or to download for your system.

TheStingRecomp is an unofficial project that rebuilds the game as a native program for today's systems,
without Wine. The game's own code is translated ahead of time ("static recompilation") into Rust and runs on a
small replacement for the parts of Windows, MFC's C runtime and DirectX (Direct3D 7, drawn with Bevy and wgpu) it
uses. It follows [TechnoMageRecomp](https://github.com/GameRecomp/TechnoMageRecomp) and shares its toolchain with
[TropicoRecomp](https://github.com/GameRecomp/TropicoRecomp),
[CulturesRecomp](https://github.com/GameRecomp/CulturesRecomp),
[HoMM4Recomp](https://github.com/GameRecomp/HoMM4Recomp) and
[SackedRecomp](https://github.com/GameRecomp/SackedRecomp).

> Unofficial fan project. Not affiliated with Neo Software, JoWooD or the game's publishers.
> This repository contains **no game code and no game data**.

## Supported releases

| Game | Languages |
|------|-----------|
| The Sting! / Der Clou! 2 | German (SCREENFUN 07/2003 full version, V1.0d), English, French, Spanish, Polish, Hungarian and Russian (Va-Bank!) |

Each is pinned by its checksum ([docs/TARGETS.md](docs/TARGETS.md)).

## State

**In progress (M7–M8).** Every release above reaches its menu. In German the city, the videos, the CD's music and
saving and loading are checked, in English the 2.x builds' tutorial. The converter makes Linux packages and converts
in the browser; the other systems' packages come from CI. Not yet played through by hand. The plan, with its milestones and
checklists, is [docs/PLAN.md](docs/PLAN.md).

## Playing

The simplest way is the [converter page](https://gamerecomp.github.io/TheStingRecomp/). Without a browser:

1. Download the converter for your system from the releases.
2. Run `recomp download --dest media thesting de`: it fetches the release from archive.org and checks it.
   Before it downloads it shows the notice on the game's copyright, to accept with `yes`.
3. Run `recomp convert media/2003-07.BIN --system linux` (or `windows`, `macos`, `android`, ...): it writes the
   game ready to run.

Or play in the browser on the [converter page](https://gamerecomp.github.io/TheStingRecomp/).

## For developers

How it works and how to build it: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md),
[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md); what is known about the game: [docs/RESEARCH.md](docs/RESEARCH.md).
The original game's own bugs, what causes them and which are fixed here: [docs/ORIGINAL-BUGS.md](docs/ORIGINAL-BUGS.md).

## License

[MIT](LICENSE) applies to the code in this repository. The fonts in `assets/fonts/` (DejaVu Sans) are under the
Bitstream Vera license ([assets/fonts/LICENSE](assets/fonts/LICENSE)). The game is the property of its rights
holders.
