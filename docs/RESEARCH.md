# Research

Findings about the game, its releases and its formats, with their sources. Unknowns are marked **(open)**. Nothing
here is copied from the game: addresses, sizes and behaviour are described in our own words.

## The game

*The Sting!* (German *Der Clou! 2*, Polish *Kariera Gangstera*, Hungarian *A Nagy Balhé*, Russian *Ва-Банк!*),
developed by Neo Software (Vienna), published by JoWooD Productions; North America 2001-07-01, Europe 2001-07-19
(Wikipedia). A burglary strategy game, the sequel to *Der Clou!* (1994): the player plans and carries out
burglaries in a 3D city with a gang of up to four (keys 1 to 4 switch between them, the readme). Windows only;
the readme asks for DirectX 8, a Direct3D card with 16 MB, a Pentium II 300 and 64 MB.

## Versions

Measured 2026-11-29 from the archived media (TARGETS.md). The version string is in each executable (`V1.0d`,
`V2.0e`, ...; the German readme's title says "Der Clou!2 V1.0d", the English "The Sting! v2.0e").

- **1.x** is the German release (linked 2001-03-18, three months before the others). Its registry key is
  `Software\neoSoftware\DerClou!2`, its world file `clou2.wld`, its executable `Clou2.exe`.
- **2.x** is every other release: English 2.0e (2001-05-22), Polish 2.0f (07-23), Spanish 2.0g (08-16), French
  2.0j (08-24), Hungarian 2.0h (09-11), Russian 2.0k (08-06, `VaBank.exe`, with the German key). Key
  `Software\neoSoftware\TheSting!` (Hungarian: `ANagyBalhe!`), world `Sting.wld`, executable `Sting.exe` (Hungarian: `nagybalhe.exe`). The letters are builds, not a common
  sequence by date: the Hungarian 2.0h is newer than the French 2.0j.
- **SecuROM**: the English and the Spanish executables carry `.cms_t` and `.cms_d` and a separate `.idata`
  (SecuROM's wrapper); the others are plain. The German one is from a magazine's cover CD and plain.
  The wrapped executables' resource trees are intact and readable (checked on the English one).
- The plain 2.x builds have nearly the same `.text` (0x151f30 to 0x151fd0 bytes), the same `.rdata` size
  (0x16492) and `.data` sizes within 0x140 bytes of each other: one code base, built per language. Their `.rsrc`
  differs (8.3 to 8.6 MiB): the localised user interface. No string table among the resources (types: cursors,
  bitmaps, icons, menus, dialogs, version, MFC's dialog init data and two custom types holding TIFF pictures).
  The dialogue texts are a data file (`Data/Dialogs_Ger.txt`, bytes inverted; the installer section); whether
  the menus' texts are in the executable's dialogs and pictures is **(open)**.
- **Patches**: none found on archive.org (searched 2026-11-29). A German site lists a "servicepack #3" for
  *Der Clou! II* but refuses automated reads **(open, to check by hand)**; a "fixed EXE" for the German v1.0 is
  offered on a no-CD site (not a source for this project). Magazine CDs of 2001 may carry official patches
  **(open)**.
- The community has a widescreen FOV fix supporting the English, German, Spanish, Polish and Russian versions
  (PCGamingWiki's files): the 3D view stretches at wide aspect ratios.

## Media

- **German** (`2003-07.BIN`): one raw image (2352-byte sectors) of a mixed-mode CD: track 1 MODE1 data,
  260 343 sectors; tracks 2 to 12 audio (from 57:51:18 to the end, about 18 minutes in all). The data track is
  ISO 9660 (877 files): the SCREENFUN menu (`SCREENFUN-CD.exe`, `system/`, `xaudio.dll` and `ijl11.dll` belong to
  it, not to the game), the magazine's other games and extras, and the game: `Setup.exe` (Wise, 27 MB),
  `Setup/Clou2.exe`, `Game/Movies/Movie{0,1,2,4,6,9}.mpg`, `DerClou!2.exe` (start program), `DCOM95/`,
  `readme.txt`. 7-Zip opens the raw image wrongly as a cabinet (a Microsoft CAB of BDA drivers sits early on the
  disc); read as raw sectors it is a normal ISO.
- **English** (`sting-the-usa`): redump's zip of a cue and twelve track files; track 1 is MODE1, 172 799 sectors.
  The same layout without the magazine: `Setup.exe`, `setup/Sting.exe`, `Game/Movies/`, `TheSting!.exe`,
  `DirectX/` (the DirectX 8 redistributable), `DCOM95/`. The European upload (`the-sting_202609`) is the same disc.
- **French**: a raw Alcohol image (`.mdf`) inside a zip. **Spanish**: a 7z holding a raw `.bin`/`.cue` (11 audio
  tracks), a cover and a "fix" zip (not used). **Hungarian**: `.bin`/`.cue` (11 audio tracks). **Polish**: a Nero
  image (`.nrg`) with the data track in 2048-byte sectors and 11 audio tracks (a 2003 re-release with a DivX bundle and a PDF manual; its videos are
  MPEG-1 too, re-encoded smaller); InstallShield setup. **Russian (Va-Bank!)**: a RAR holding the raw image
  (`VABANK.bin`, 11 audio tracks), its world file again and a `Content.bin`; InstallShield with an early
  version-5 cabinet (its version field says 4) that holds its own header.
- **Manuals**: a PDF on the German CD (`Spiele/ClouHandbuch.pdf`, 26 double pages, 2002; the disc's other PDFs are the
  magazine's), the Polish one (`Instrukcja/Instrukcja.pdf`, 32 pages, 2003) and in the Hungarian installer
  (`Manual/A Nagy Balhe!.pdf`, 32 pages, 2001). Va-Bank! installs one as web pages (`Manual/index.htm`, Windows-1251).
  The English, French and Spanish CDs have none, nor have the other Russian discs a PDF (searched for byte by byte).
- The German audio tracks: 11, from sector 260 343 of the image to its end, 1:18 to 2:23 each (`cd_audio` in
  the manifest, from the cue sheet); `recomp extract` writes them as WAVs.
- Every release has **eleven audio tracks**.

## The installer (Wise)

- `Setup.exe` is a Wise installer ("Wise Installationsassistent"; `Wise0132.dll`). After the PE (overlay from
  0x3a00 in the German one) comes a header (the packed sizes of the first streams plus four, the fonts' and the
  title's strings), then raw deflate streams, each with the CRC-32 of its inflated bytes behind it: 66 in the
  German installer, 63 in the English one. In order: Wise's own picture, **the script** (stream 1, 12 855 bytes,
  plain), Wise's DLLs and dialogs, then the files: `Data/Dialogs_Ger.txt`, the world file, `Data/Sounds.txt`, the
  three shared DLLs, 40 WAVs; at the end two more of Wise's own.
- **The script** is a sequence of records, each an opcode byte and its fields (`rc-media::wise` documents the
  three it reads). Install a file (`0x00`): flags, the start and end of its stream relative to a base (the
  offset of stream 6 in the German installer: the streams before it are the installer's own), DOS date and
  time, size, 20 bytes (a version for the DLLs), CRC-32, the destination (`%MAINDIR%\Clou2.wld`). Copy from the
  medium (`0x12`): size, destination, source (`%INST%\Setup\Clou2.exe`, `%INST%\DerClou!2.exe`,
  `%INST%\readme.txt`). Registry (`0x0a`): root (2: HKLM), key, value, name. The script's head holds the
  installer's texts and a dummy file name (`%MAINDIR%\INSTALL.LOG`) that a loose search takes for a record.
- What it installs (German): `%PROGRAM_FILES%\neoSoftware\DerClou!2` (`MAINDIR`) with `Clou2.exe`,
  `Clou2.wld`, `DerClou!2.exe`, `readme.txt`, `Mfc42.dll`, `Msvcirt.dll`, `Shlwapi.dll` (in the game's folder,
  not the system's), `Data/Dialogs_Ger.txt`, `Data/Sounds.txt`, `Sounds/SFX_Loop/*.wav` (13),
  `Sounds/SFX_OneShot/*.wav` (27). Registry `HKLM\SOFTWARE\neoSoftware\DerClou!2`: `CdPath` =
  `<CD>\Game`, `InstallPath` = the folder, `UninstallCommand`.
- `Data/Dialogs_Ger.txt` (62 149 bytes) is stored with every byte inverted (`0xdf` is a space): the game's
  dialogue texts, decoded by the game. So the language's texts are data, not resources (Versions).
- The magazine replaced the CD's `readme.txt` (5 517 bytes; the script expects 5 454): copies from the CD are
  taken as they are; the manifest checks what matters by SHA-256.

## The executable

German `Clou2.exe` V1.0d (the plain 2.x builds alike):

- PE32, MSVC 6 (linker 6.0), base `0x400000`, entry `0x543e8a`, image 0x8c0000 bytes, **no relocations**
  (`IMAGE_FILE_RELOCS_STRIPPED`), not packed. Sections: `.text` 0x14d4a0, `.rdata` 0x15db2, `.data` 0x234cc
  (0x11000 in the file), `.rsrc` 0x736b58.
- Source paths in the executable name its parts (`Clou2.cpp`, `DirectX.cpp`, `Enumerate.cpp`, `Model.cpp`,
  `Texture.cpp`), a TIFF library (`loadTif-imagelib v1.5`) and a model format of Neo's own (`.nmf`, "Neo-Model
  Files"), besides Maya ASCII, Wavefront `.obj` and DirectX `.x` in a file dialog's filter (developer tools inside
  the game; not a target).
- **Imports** (504): MFC42.DLL 241 by ordinal; MSVCRT 81 (stdio, strings, multibyte, math, `_CxxThrowException`,
  `__CxxFrameHandler`, `_except_handler3`, `_initterm`, `__getmainargs`); MSVCIRT 14 (`ofstream`, `cout`,
  `cerr`); kernel32 41 (files, `FindFirstFileA`, critical sections, events, priorities, affinity,
  `QueryPerformanceCounter`, `LoadLibraryA`/`GetProcAddress`, resources, `CopyFileA`); user32 61 (window
  positions, menus, cursor, capture, timers, paint, `MessageBoxA`); gdi32 23 (DIB sections, compatible DCs,
  `StretchBlt`, fonts, `TextOutA`, pens and brushes, `Polygon`, `SetPixel`, the system palette); winmm 20 (MCI's
  `mciSendCommandA`, the mixer API, mmio, `timeSetEvent`/`timeKillEvent`, `timeGetTime`); advapi32 4 (registry
  reads and `RegFlushKey`); shell32 5 (drag and drop, folder browser); shlwapi 6 (path helpers,
  `StrFormatByteSizeA`); ole32 3 (`CoInitialize`, `CoCreateInstance`, `CoUninitialize`); `DDRAW.dll`
  (`DirectDrawCreateEx`, `DirectDrawEnumerateExA`); `DINPUT.dll` (`DirectInputCreateA`); `DSOUND.dll` (ordinal
  1, `DirectSoundCreate`); `d3dxof.dll` (`DirectXFileCreate`).
- `LoadLibraryA("D3D8.DLL")` is only the DirectX version check; the game **draws with Direct3D 7** through
  DirectDraw 7 (seen in runs). Messages for DirectDraw ("Couldn't QI DDraw2") and DirectInput loaded by name.
- **Videos**: `\movies\movie%d.mpg` (ten names, six on the CD), played through DirectShow's multimedia streams
  (`IAMMultiMediaStream`, `CoCreateInstance`) into a DirectDraw surface; 352×264 pictures.
- **Music**: the CD's audio tracks through MCI `cdaudio` (device type 516 opened on `D:\`) and the mixer's CD line.
- **Settings**: the registry key above (`\Settings` beneath it); the readme mentions video settings (mipmapping,
  high-resolution textures) in the in-game menu (F1 to F12), effective at the next start.
- **The options menu** (F1) is one object whose elements (lines, switches, sliders, buttons) are in an array at
  `+0x48`; the object keeps each element's index in a dword of its own (the video page's three switches: a line
  and a box each, and a note under them). An element is drawn and answers the mouse while its byte `+0x10` is
  set (virtual `+0x1c` sets it); a page shows and hides the elements whose mask (`+0x0c`) has its bit; a switch's
  state is the dword `+0x28`. The menu's frame (a virtual function) sets the video switches from three bytes of
  the game's settings when the page opens and writes them back when it is applied; the bytes come from and go to
  the registry values `Shadowmaps`, `MipMap` and `HighResTextures` (MFC's profile functions) at start and exit.
  The page's builder makes a line with one function (text, place, alignment, four letter sizes), a box with another
  (its two corners) and a slider with a third (its corners, the least and the greatest value, how many there are, two
  flags), all returning the element's index; a line's height is at `+0x5c`, a slider's value a float at `+0x2c`; places are relative to the screen, the middle 0. Any number
  of elements can be made, the builder's code is the same in all five builds.
  The menu's dwords `+0x6c` (the element under the mouse, clicked in this frame if the byte `+0x37` is set), `+0x74` (the page: 0 the main one, 1 video, 2 sound,
  3 game) and the masks (main 0x01, video 0x02, sound 0x04, game 0x40) are the same in all builds. Where the frame has
  found out what was clicked is 0x9c past its start: our information page is the game page with other elements.
  The addresses of each build are in `games/thesting/src/patches.rs`.
- **The interface's rectangles** (German: list at `[0x5793b0]`, how many at `0x5793b4`, 16 bytes each): the bar, its round
  ends, the map, the whole screen while a menu is open. The mouse is on the world where none of them is; nothing there
  is found either while `0x579a40` or `0x576ec8` is not 0 (a window). The options menu's first page is the only one
  Escape does not leave. The mouse's button held drags things in the planning menu, the wheel takes steps of any size
  (120 make the world 8 % larger).
- **Texts are asked for** in one window only (opened by `0x46fa60`, the byte `0x576ece` while it is there), for two
  things: the name of a saved game and of a plan. It takes letters as WM_CHAR, in the release's code page.
- **The action menu** (German: `0x482db0`): 122 × 60 pixels in every resolution, at the object, at least 60 and 30 pixels
  from the screen's edges. Eleven pictures while it opens, 50 ms each, then three pieces of one of twenty side by side (45,
  32 and 45 columns), the one chosen moving. An action is chosen while the mouse is within 20 pixels of its middle: 22,30
  talk, 61,20 use, 99,30 look. The same in all five builds. The
  button let go sends the action drawn as chosen last; with none (it still opens, the mouse is beside all three) the
  player only walks there, and over the interface's rectangles nothing happens.
- **A window's elements** are in a list at its 0x48 (its length 0x10 before it) and are drawn in order (German: to
  `0x42eece`, pictures by `0x43fce0`): shown at 0x10, the texture at 0xb0, how drawn at 0x134 (2 adding light, 4 what is
  transparent left out). A round button (`0x42f100`) is a ball, a mesh on it and, if its last argument says so, a gloss; the
  map asks for none. The map finds its elements by their number.
- **What is on the screen**: a list (German: `[0x5796f8]`, how many at `0x5796fc`, 20 bytes each, the object at 8) by which
  the object under the mouse is found (`0x577328`), if its properties say it can be clicked. `0x4bd280` draws an object
  lit up, once a frame for that one. `0x579290` is the thing of the inventory the pointer carries.
- **Where a thing is**: an object has the box around it in the world at `+0x4c` (least x, y, z, then greatest; its
  place at `+0x34`). As a frame is shown, the device's matrices are no longer the world's: the camera is that of the
  frame's first draw in perspective. Seen in V1.0d; the other builds **(open)**.
- **The options menu's elements** tell what they are at `+8` (5 a line, 6 a slider, 7 a switch), and have their place in
  parts of the screen from its middle: a line left, right `+0x60`, `+0x68`, top, bottom `+0x5c`, `+0x6c`; a slider with
  its arrows `+0x4c` to `+0x58` and its bar from `+0x5c`; a switch `+0x2c` to `+0x38`.
- **Windows and keys**: Escape opens the menu in the world and closes the bag; the windows that ask yes or no hear
  neither it nor Enter. The bag and the saved games are laid out alike (the window's dword is 2 for the bag, 0 for
  them), what is in them is drawn in perspective over a still picture of the world. The map opens after what is being
  said is over.
- **Saves**: `Savegame\gameNNN.gam` with a folder `gameNNN_plans\`, and `data\~TempGame.tmp`, in the install's
  folder; the runtime puts them into the user directory, the first as JSON ("Saved games" below).
- A screenshot key writes `c:\snapshot%05d.bmp` (to map into the user directory).

## Start-up (seen in runs)

- MFC42's `DllMain`, then the game's CRT start-up and MFC's `WinMain`. MFC tries the localised resource DLL
  `mfc42loc.dll` (absent, as on an English or German Windows without it) and loads advapi32, shell32 and the
  others late through `GetProcAddress`, raising `0xC06D007F` when a function is missing.
- The game reads `Software\neoSoftware\DerClou!2` (`InstallPath`, `CdPath`), checks its save folders
  (`<install>\Savegame`, `...\CurrentPlans`) and reads `Data\dialogs_ger.txt`.
- **DirectX version check**: the DirectX SDK's `GetDXVersion` way: DirectDraw, DirectInput, a DirectMusic object
  (`CoCreateInstance(CLSID_DirectMusic)`, DirectX 6.1), DirectDraw 7, `LoadLibraryA("D3D8.DLL")`; too old a
  version shows "Die auf Ihrem System installierte DirectX Version ist nicht ausreichend".
- **CD check**: `_access("<CdPath>\..\DerClou!2.exe")`: the start program in the CD's root; without it "Die
  "Der Clou!2" CD ist nicht eingelegt!". No volume label is checked (the cover CD's is `SCREENFUN_7_03`).
- Then DirectDraw 7: the display mode 640×480×16 and the primary surface's attached surfaces, Direct3D 7
  (`IDirect3DDevice7`, state blocks, `ComputeSphereVisibility`), textures loaded by the game's own image
  library (TIFF, `loadTif-imagelib v1.5`; 16 to 128 pixels, 24 and 32 bits), GDI text on DirectDraw surfaces.
- The intro: `IAMMultiMediaStream` (DirectShow, `CLSID_AMMultiMediaStream`) opens `D:\Game\movies\movie0.mpg`;
  without the class the game ends with "Es fehlen Systemkomponenten, die zum Abspielen der Filme benötigt
  werden". The music: MCI `cdaudio` (device type 516) on `D:\`.
- Headless, the game reaches its play screen: the HUD (compass, cash, rucksack) after a fade-in.
- **The mouse pointer** is one picture (17×19 pixels, a colour key, its tip the top left corner) on a surface made
  once (V1.0d: the global at 0x579724). The frame's function draws it last before the flip, at the mouse
  (0x578bb8, 0x578bbc), through the blit that draws the interface's pictures too (0x49f010), unless a flag hides
  it. Looking around with the mouse keeps its place and puts it back with `SetCursorPos` (0x478710). The two
  monochrome cursors among the resources are not the game's pointer.
- **Settings**: MFC's profile under `HKCU\Software\neoSoftware\DerClou!2\Settings` (TheSting! in 2.x), read at the start
  and written at a regular end only: the resolution `MainWnd-W`/`-H`, the view distance `FogStart`/`FogEnd` (text; the
  slider goes from 3.5 to 8.5, the begin half of it and 3 at most), `ToolTipDelay`, the volumes, `Shadowmaps` (the
  baked light: much of the room's darkness), `MipMap`, `HighResTextures`, `PlayIntro`.
- **Resolutions**: the video page offers every 16-bit display mode DirectDraw enumerates, by its size, and the
  interface grows with the mode (all of it but the pointer); the mode kept is set at the start.
- **Figures' shadows**: a 16×16 picture with a white edge (`Shadow`), multiplied onto the pieces of ground around a figure
  with the second texture coordinates, worked out for each and clamped by `D3DTSS_ADDRESS` (V1.0d: 0x4da390, 0x4da810).
  The static shadows are light maps made beforehand for 0, 6 and 12 o'clock. Vertex buffers are made only for a device
  with `HWTRANSFORMANDLIGHT`, up to 200,000 vertices (0x490cc0); see ORIGINAL-BUGS, 14.
- **The camera**: the right button held turns it, the middle one held looks through the hero's eyes, the wheel moves it
  nearer and farther. The buttons and the wheel are window messages (`WM_MBUTTONDOWN`, `WM_MOUSEWHEEL`, ...), the
  turning DirectInput's movements.

- **The loading screen** (V1.0d: 0x48d920, a bitmap's number and its colour) is called after each step of loading from a
  function that picks the bitmap by the time since loading began; it draws two pictures when the tenth of a second since
  then is another than the one it drew last. The code is the same in all builds.

### The 2.x builds (seen in runs of the French V2.0j)

- The same start-up with `Software\neoSoftware\TheSting!` and the CD check on `TheSting!.exe`. The language is
  compiled in: `\data\dialogs_<lang>.txt` chosen from a table by a build constant, and the loading screen's text
  is a bitmap per language (593 German, 599 English, 612 Polish, 614 Hungarian, 618 Spanish, 620 Italian,
  621 French; every 2.x build carries all of them, and the publishers' logos).
- The English executable differs from the French one in its resources only where the language shows: four font
  images (`IMAGES` 547–550: accented letters) and the version resource.
- At start the game creates a modeless dialog (resource 603) holding Internet Explorer's WebBrowser control
  (`{8856F961-340A-11D0-A96B-00C04FD705A2}`, `Shell.Explorer`): the tutorial (`Tutorial\Tutorial%d_1.htm`,
  `Index.htm` in the install). Without the control MFC's `DDX_Control` fails inside `UpdateData`, which reports
  "An unsupported operation was attempted" and goes on without the tutorial. MFC creates the control in
  `CWnd::HandleInitDialog`, so WM_INITDIALOG must reach the window procedure MFC subclassed. The game shows the
  window (at 326,33, 294×359, its own frame drawn around it) once the "?" symbol's animation ends after a click, and
  while it is shown blits to the screen instead of flipping (GDI over DirectDraw).
- One multimedia timer (`timeSetEvent(100, 100, …)`, periodic) from the start.

## Data formats (only as far as the HLE needs them)

- `clou2.wld` / `Sting.wld`: one file starting with `WRLD`, read by the game itself. Nothing in the HLE needs it.
- The sounds: plain RIFF WAVE (PCM) files.
- The videos: MPEG-1 system streams with MPEG-1 video (352×264) and Layer II audio, decoded by `rc-mpeg`.
- `.x` files through d3dxof: no run has asked for one (`DirectXFileCreate` is not implemented); probably only the
  developer tools inside the game load them **(open)**.

## Saved games (2026-12-13)

`Savegame\gameNNN.gam`, about 760 KB, the same form in all five builds. Every value was found in the code that writes
and reads it, named after the editor that is still in the program (its dialogs "Item - Werkzeug", "Character", ...),
the menu's texts and what the code does with it; `games/thesting-save` has them all, with their meaning. Files of five
releases come back from it to the byte, as JSON too, and a game changed by hand in its JSON (money, two things in the
inventory, accomplices) was loaded, seen and saved again with the same values.

- The file is a chain of chunks: a tag, the length (big-endian), the contents padded to four bytes. Numbers are
  little-endian; yes is 0xffffffff; a text ends with a zero and is padded. Order: `GAME` (empty), `INFO`, `HEAD`, an `OBJ `
  for each object, `CAM `, `EOF ` (empty). Most chunks begin with the version of their form.
- `INFO` (1): name and time of saving (`Name\n(dd/mm/yyyy  hh:mm)`), then `PREV` and 256 × 256 bytes of grey, or a 0.
- `HEAD` (4): the time of day in milliseconds (a new game begins at 0), the money (a new game: 15), the chapter of the
  story, which of the 18 burglaries are done, the accomplices known (objects), the player's cars (models; 315 the first
  one), the next number for a thing in the inventory, and the inventory: number, model, `OPTS`, `COND`, the player's
  share in it and three accomplices' with who they are.
- The burglaries' chapters are 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 5, 5, 5, 6, 7, 8, 9; the next chapter needs 2, 4, 4, 1, 3, 1, 1, 1, 1 of
  them.
- `OPTS` (9): a model's properties. Name, type (0 item, 1 loot, 2 tool, 3 "Immobilie", 4 to 6 characters, 7 door,
  8 window, 9 car), the chapter from which it is there, whether it can be clicked and when it is processed; for things
  one can carry weight and value; for tools what they are good for, on which material and how loud there.
- `OBJ ` (1): number (12345678 is the getaway car, wherever an object is named: the game puts it into the
  world when it is needed), type, place, heading, hidden (2), not there before a later chapter (4),
  taken away (8), whether its tasks are processed, its scripts' eight flags; the lists of tasks it has left for another,
  then the current one: since when, the places of the current and the default task, the action, its target and
  actor, the thing used. Then its state:
- `COND` (6), by type: a tool's condition; open, switched on, locked; a person's dialogs (active, lasting, the keys of the
  two texts, the numbers of the dialogs it switches on and off or makes lasting or not, chapter, coolness needed, the
  event it sets off) and, for those with abilities, age, skill, weight, picking locks and safes, fighting, strength,
  criminal record and coolness. Two words are always 0.
- `CAM ` (1): where the camera is, what it looks at, its direction, its offset and the zoom.

What was done to an object is a number, the action code: 0 use it, 1 talk to it, 2 look at it, 3 phone, 4 crack it,
5 sell it, 6 use a thing on it, 7 a dialog's event. A thing's weight is in units of 100 kg.

### Plans

`CurrentPlans\planNNN.pln`, copied to `gameNNN_plans\` when the game is saved and back when it is loaded; about 65 KB,
nearly all of it the picture. Chunks as in a saved game: `BURG` (empty), `INFO` as there, `HEAD`, `EOF `. Two plans
recorded in the game come back to the byte, and one was carried out from its JSON.

- `HEAD` (2): which burglary (from 1), the plan's length in milliseconds, the car's model, the people: number, whether the
  planning menu has chosen this one, the share of the loot, three tools (number in the inventory, model), then a `TALI`.
- `TALI` (0) is the form of all the objects' lists of tasks: `TASK`s, `DPND`s, then `END ` (empty).
- `TASK` (0): when it begins (milliseconds), its kind, default, critical, parameters. There are 86 kinds (the program's own
  list names them and their parameters: `names::ACTIONS`); recorded are only 54 "DoNothing", 53 "StopWalking",
  57 "WalkTo" (finish, until when, where to) and 55 "WalkAndDo" (finish, until when, the object, what is done to it).
- The 16 kinds of parameter: surface, position, radius, object, flag, name of an action, action code, number, time, thing,
  current action code, sound, recorded action code, recorded object, camera, text (`plan::Parameter`). A recorded one
  names the object by its number and the thing by its place in the people's bags: person × 256 + place, + 64 for loot.
- `DPND` (3): what makes an object leave the list for another one (which it contains): something done to it, a timer (with a
  tolerance, once or again), states of it (open, locked, broken, active, alarm), its scripts' flags, the chapter; and
  during which of the list's tasks. No recorded plan has one; whether any can is **(open)**.

## Platforms

- Windows, Direct3D 12 (from TechnoMageRecomp, 2026-11-30): wgpu compiles Direct3D 12's shaders with Microsoft's DXC
  when `dxcompiler.dll` is there (Windows has none of its own, the program brings none), else with the old FXC
  (`d3dcompiler_47`), which fails on the compute shaders wgpu and Bevy make ("the GPU device instance has been
  suspended" as the program starts). On Windows the window therefore takes Vulkan when it has an adapter,
  Direct3D 12 only with DXC there, else OpenGL (WGL), else Direct3D 12 all the same (`bevy_app::windows_backends`).

## The Nintendo Switch (2026-12-13)

How Bevy and wgpu got there is in TechnoMageRecomp's RESEARCH ("The Nintendo Switch"). Found with this game
(software graphics, 6 processors; not on a console):

- The game starts, loads (about four and a half minutes), shows its first room, menus, our information page; the touch
  screen and the + button work. One or two pictures a second in the room, seven in the menu.
- The still picture of the world behind the menu showed in its left quarter only. The game reads the shown picture back
  for it, and of each row of 1280 pixels 1280 bytes arrived, not 5120. On the Switch textures are therefore read through
  one of single bytes (`gpu::resident::as_bytes`; a test compares both ways on a desktop): the picture is whole. Whether
  a console needs this is **(open)**.
- The x87 operations in the code itself were tried on ARM64 for the first time: `rc-emit-native`'s `x87` test passes
  under qemu-aarch64, bit for bit.

## Lines (2026-12-13)

About 16 of the executable's direct draw calls pass a line list (primitive type 2), in all five builds. In the German one:

- The frames around menu pages (`0x43a530`) are lines only for a width of exactly 1.0, else strips. All 22 callers pass
  another width, so the game never takes that way. Made to for a trial (the width set to 1.0 by a hook), its frame came
  out whole, in its colour and a pixel wide.
- Others are in the drawing of a view (from `0x47dff0`) and in its helpers (`0x488eb0`, `0x489060`, `0x489260`, `0x4898d0`,
  `0x4b4620`): probably further views of an editor left in the program. Setting two of their switches (`0x579a28`,
  `0x579a2a`) in the first room drew none.
- Meshes with a line list of their own (`0x4bcc50`, `0x4c9b09`) and an object of a fan and lines (`0x4ca630`): whether
  any scene has one is **(open)**. The first room, the menu and the start of the tutorial draw none.

## What the seven releases have in common (2026-12-13)

Their files are 4,472 MiB; 3,794 MiB with files that are the same from end to end kept once; about 2,250 MiB with the
same chunks (8 KiB on average, cut by content) kept once:

- **The music** (1,980 → 330 MiB) is one recording: the tracks begin up to some thousand bytes earlier or later, and
  a few blocks differ. The German tracks are shorter, and all in the others'.
- **The worlds** (`.wld`, 597 → 115 MiB): the 2.x releases' are nearly the same, the German one is another.
- **The videos** (1,780 → 1,760 MiB) are different for each language, not only encoded anew: the narrator speaks it
  (a speech recogniser heard the release's own language in each of the seven `Movie1.mpg`), and the titles are part of the
  picture ("Wieder im Geschäft", "back to business"; the Russian one even has other lettering on a tin). Where nobody
  speaks, the sound is the same recording.
