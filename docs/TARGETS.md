# Targets

The releases this project supports, pinned by hash. The manifest (`games/thesting/game.toml`) is the machine
source; this page is the overview and also lists what is measured but not pinned yet. All are abandonware archived
on archive.org; the converter downloads the pinned ones from the fixed URLs below. Measured 2026-11-29.

## Media

| Variant | Release | archive.org item | File | Size | SHA-256 | Build | Copy protection | State |
|---------|---------|------------------|------|------|---------|-------|-----------------|-------|
| `cd-de` | Bravo SCREENFUN 07/2003 cover CD (German full version *Der Clou! 2*) | [`SF2003-07`](https://archive.org/details/SF2003-07) | `2003-07.BIN` (raw: MODE1/2352 data + 11 audio tracks) | 816 520 320 | `42bc24faf07eea390915592d962cdb8ad35e7a86b4d5e55cab93536a27f77ea3` | **V1.0d** | none | **pinned** |
| – | US retail CD, redump 107071 (mastered 2001-05-31) | [`sting-the-usa`](https://archive.org/details/sting-the-usa) | `Sting!, The (USA).zip` (cue + 12 track files) | 597 262 339 | `7ca814e341f02d22cb341ec3bd9390aedeeca3caddaa83e63ba5be95c3d4be50` | V2.0e | **SecuROM** | measured; the same disc as `cd-en` |
| `cd-en` | English CD (the same disc in one image) | [`the-sting_202609`](https://archive.org/details/the-sting_202609) | `TheSting!.bin` + `.cue` | 715 104 432 | `e8e68b0ff4f9822f7b06dce81ea5bb62846c81237a4871920e47d3190380b29d` | V2.0e (runs on `cd-fr`'s V2.0j, a supplement) | SecuROM | **pinned** |
| `cd-fr` | French CD (2001-09) | [`the-sting_202510`](https://archive.org/details/the-sting_202510) | `TheSting!.zip` holding `TheSting!.mdf` (raw MODE1/2352, 720 471 696 bytes) | 601 949 216 | `6ee3896aced4f4c2440788819274488cc7e02141208252829c5ca28f18cc4043` | **V2.0j** | none | **pinned** (tracks from the silences) |
| `cd-es` | Spanish CD *El Golpe del Siglo* | [`videogame_gfr3gr2`](https://archive.org/details/videogame_gfr3gr2) | `The_Sting!_pc_cd_es.7z` holding `CD/TheSting!.iso.bin` + `.cue` (11 audio tracks), a cover, a "fix" zip | 498 314 013 | `53a0e7c310f6cc93597b2c20b4cca974abafa9afdd8f7faf55e58d81d563b58f` | V2.0g (runs on `cd-fr`'s V2.0j, a supplement) | **SecuROM** | **pinned** |
| `cd-pl` | Polish CD *Kariera Gangstera* (re-release 2003) | [`the-sting-pl`](https://archive.org/details/the-sting-pl) | `The Sting!.nrg` (Nero image: the data track in 2048-byte sectors and 11 audio tracks) | 526 239 146 | `5ab76c36efb891f024d221da248c386207d90491a08fc338d087eda352d13dfd` | **V2.0f** | none | **pinned** (its own MFC 6.00.8665 lifted too) |
| `cd-hu` | Hungarian CD *A Nagy Balhé* | [`the-sting_202308`](https://archive.org/details/the-sting_202308) | `The Sting!.bin` + `.cue` (11 audio tracks) | 674 076 144 | `52f603783ffda58f347f3b69d849734505b525e6e7e23d0231dbf05935fc8d6d` | **V2.0h** | none | **pinned** |
| `cd-ru` | Russian CD *Va-Bank!* (2001-09) | [`sting-iso-rus-va-bank`](https://archive.org/details/sting-iso-rus-va-bank) | `VABANK.bin` (843 008 544, raw MODE1/2352 + 11 audio tracks; its `.cue` beside it), taken from `Sting_ISO_RUS (Va-Bank).rar` by archive.org's member download (the RAR: 694 910 573, `e698f2002d21fa13e5964e2e35b236a88d6741327793e879688cf795f7bc9ef5`) | 843 008 544 | `17c231c7e576c0c5a5c5de24d309146edaefae66fed8ca17d573b848952968f8` | **V2.0k** | none | **pinned** (an early InstallShield 5 cabinet with its header inside) |
| – | Russian *7th Wolf* | [`the-sting-russian-7th-wolf`](https://archive.org/details/the-sting-russian-7th-wolf) | `The_Sting!_[Russian_(7th_Wolf)].rar` | 502 982 909 | `5f5c2be092a1be12659932da369659289508d194f5c3eba706db5f7660d9c628` | – | – | downloaded; an unofficial translation (to check) |
| – | Russian *Triada* | [`sting_202406`](https://archive.org/details/sting_202406) | `Sting Триада.rar` | 410 266 303 | `ddfabe2ef979b64c3f72a010bb384dd23b63a408bc0c3ddff1320e26b0907614` | – | – | downloaded; an unofficial translation (to check) |
| – | Russian *XXI vek* | [`sting-21`](https://archive.org/details/sting-21) | `Sting 21 век.rar` | 260 378 133 | `0c6941999c4704a38338038e5f354ecd50c610a38921c0a210cc8b42ecfdcc69` | – | – | downloaded; an unofficial translation (to check) |

The download URLs of the pinned media are fixed, in the manifest (`url`) and in `web/games.js` (there `/cors/` instead of
`/download/`).

The German cue sheet (`2003-07.CUE`, 775 bytes, SHA-256
`a863e034b300602dbc4d469848ec19c9751316bf5ed7198b01b472921fc0eddf`) carries the audio tracks' positions in the one
image file (track 2 at 57:51:18 after a two-second pregap, track 12 at 75:27:60); its track table is in the manifest
(`cd_audio`, written by `recomp cue`), so the sheet is not downloaded. The Hungarian one: 527 bytes,
`73515c40380d7287ff98c44e1a5c11c6cd97088378d8e30907b644cb3e4708e0`.

## Executables

| File | Release | Size | SHA-256 | Linked (UTC) | Notes |
|------|---------|------|---------|--------------|-------|
| `Setup/Clou2.exe` | `cd-de` | 9 097 216 | `da36f32f2eb0a1e7d1a61c615f65fd733d1e6276d6a1475694c9d159d8ee9f51` | 2001-03-18 12:53:22 | V1.0d; registry `Software\neoSoftware\DerClou!2`; world `clou2.wld` |
| `setup/Sting.exe` | `cd-en` | 9 513 091 | `961705f8eed3f74bcc6d8def97bce0a6d336431f94fdbb5fa1b8ab0b2e3e79d4` | 2001-05-22 13:41:37 | V2.0e; SecuROM (`.cms_t`, `.cms_d`, `.idata`); `Software\neoSoftware\TheSting!` |
| `Setup/Sting.exe` | `cd-pl` | 10 219 520 | `866867868588748383fbd2eae76b7b2d023f2fba284bba5763ccebc373cc14d0` | 2001-07-23 16:18:40 | V2.0f; plain; `Software\neoSoftware\TheSting!` |
| `Setup/Sting.exe` | `cd-fr` | 10 448 896 | `f5402a55911ec001e416bdc1993a30d2c2bf0b5f0fd516122e06567fd42fc713` | 2001-08-24 15:45:56 | V2.0j; plain |
| `Setup/Sting.exe` | `cd-es` | 10 725 507 | `2b159b6d7d74898a49b9ed1716a2a112ab346316014d1660fa6a6a489388f6bb` | 2001-08-16 09:21:49 | V2.0g; SecuROM |
| `VaBank.exe` | `cd-ru` | 11 251 712 | `2b068f30745e19a9a53085a3eed22c6b2c6aa2ed4d61f8cf682054cb96b09197` | 2001-08-06 | V2.0k; plain; `Software\neoSoftware\DerClou!2` |
| `Setup/nagybalhe.exe` | `cd-hu` | 10 522 624 | `df701e3da07b497c90288f014941f2023545c3a71a80a1ddf5da4352290e234b` | 2001-09-11 14:47:04 | V2.0h; plain; `Software\neoSoftware\ANagyBalhe!` |

All are MSVC 6 (linker 6.0), base `0x400000`, without relocations, with MFC42 and MSVCRT as DLLs. The plain 2.x
builds have the same section layout (`.text` 0x151f30–0x151fd0 bytes, `.rdata` 0x16492, `.data` about 0x23c00);
they differ mostly in `.rsrc` (8.3 to 8.6 MiB: the localised user interface).

## Shipped libraries and other binaries (German installer)

| File | Size | SHA-256 | Version | Treatment |
|------|------|---------|---------|-----------|
| `MFC42.DLL` | 995 383 | `0bd4d2b2fab316e2b6167cba5029721eb5848087645ef44f2ccb09f1108383fd` | 6.00.8267.0 (1998-09-26) | lift |
| `MSVCIRT.DLL` | 77 878 | `647f7534aaaedffa93534e4cb9b24bfcf91524828ff0364d88973be58139e255` | 6.00.8168.0 | lift |
| `SHLWAPI.DLL` | 131 856 | `2ea7e3a82eb859f0f97012f68719e0f8f0a7d57a881da7c403fe74cf8c37f5bb` | 4.72.3110.0 | hle |
| `Setup.exe` (Wise) | 27 057 969 | `2642149482535dcd1eff96411a3989cd4245eda98f8a9a101eb2523ea0365f9a` | – | read by `rc-media` |
| `DerClou!2.exe` (CD start program) | 114 688 | `04f37bb142f4d72e405f920c42d440df63d2f94ca5bc4b165be1985960b111b9` | – | ignore |
| `clou2.wld` (inside the installer) | 89 582 520 | `6a951779ca4d8a8a72c91c2713b86ca1fab94ebc2c36b93afc6dc283b699ad18` | – | data |

The US installer (`Setup.exe`, 27 499 910 bytes, `0b5a098e…`) holds the same three DLLs (identical hashes) and
`Sting.wld` (89 446 924 bytes). The French, Spanish and Hungarian `Setup.exe` (27.6–27.7 MB, linked 2000-04-25) are
the same Wise stub with other contents; the Polish and Russian CDs use InstallShield (`Setup.inx`; the Polish
version 6, the Russian an early version-5 `data1.cab` with the header inside).

## Demos (not targeted)

| File | archive.org item | Size | SHA-256 |
|------|------------------|------|---------|
| `clou2demo.exe` (German) | `clou2demo` | 62 741 983 | `8d691429803a8a549ac7c07f44c437a8ca508cf118e6634663470d4835af495d` |
| `Clou2DemoSmall.exe` (German) | `clou-2-demo-small` | 21 869 718 | `c22137e01ec004b9740866bcd4b36da594f4d438de81109343aec225a593d230` |
| `StingDemoANG.exe` (English) | `sting-demo-ang` | 43 952 487 | `37e1d7e281ed36530808b4f27d2a9e8f6f64802d9ee58311b89bcb548db983f4` |
| `sting_demo_small.exe` (English) | `sting_demo_small` | 21 865 011 | `968aafc94ba9218abf9f287018c228b6e6aa5b5193721ad9b3f1ff170f467eca` |

Wise installers like the full versions'. Possibly useful as small test inputs for the Wise reader.

## Not targeted

- Magazine cover CDs with demos (PC Action 05/2001, PC Games 08/2001, Game On! 06/2001, Game.EXE 06/2001, ...);
  they may carry patches (to check by hand).
- Trailers and videos about the game (`clou-2-new-trailer-2000-thq`, `sting-trailer-*`, `neo-software-visit-*`).
