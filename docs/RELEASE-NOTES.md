# Release notes

## v1.0.4 (2026-12-25)

How to get it and what is new beside the original: see v1.0.0 below.

### Fixes

- Now and then a large triangle shot across the picture for a few frames, mostly near the camera while it moved. It
  came from a surface seen almost exactly from its edge, and had been there since v1.0.0.

## v1.0.3 (2026-12-15)

How to get it and what is new beside the original: see v1.0.0 below.

### Faster

- The graphics card copies each frame once less into the window, and the copy before it is cheaper: on a laptop's
  graphics (Intel Iris Plus 655) at 2560x1440 about 2.5 ms a frame less, at 1280x720 about 0.7.
- With the city far into the distance the thread that hands the frames to the graphics card has 12 % less to do: it
  changes the card's state about half as often.
- The game's own thread, which sets the frame rate on most machines, does 7 to 10 % less: what it draws is made on a
  thread of its own beside it. 2 % more: a test of what can be seen that it asks for before nearly everything it
  draws, and its small blocks of memory.
- The pictures are the same, but for 3 or 4 pixels a frame where two surfaces are equally near.

## v1.0.2 (2026-12-15)

How to get it and what is new beside the original: see v1.0.0 below.

### New

- **The manual** in the options menu, in the releases that have one as a PDF: German, Polish and Hungarian. Its pages
  are scrolled, moved, zoomed and turned with keyboard, mouse, gamepad and fingers; the buttons and the scroll bar look
  like the game's own. The converter takes it from the CD: convert the game again to get it.

## v1.0.1 (2026-12-14)

How to get it and what is new beside the original: see v1.0.0 below.

### Faster

- The game's own thread, which sets the frame rate on most machines, computes 10.3 ms a frame instead of 14.9 in the first
  room and the city around it, the thread that draws 6.8 instead of 8.3 (a virtual machine; by how much the frame
  rate rises depends on the machine).
- The graphics card has about 15 % less to do, and on phones and tablets fewer ways through their memory: a frame is
  drawn in one go, and what closes gaps between walls is drawn only where there can be one.
- No more frames that stand still because a shader is compiled while one plays: they are made at the start.
- The pictures are the same, but for outlines here and there that are half a pixel thinner.

### Fixes

- On some graphics cards the things on the round buttons (the cross of the city map) were hollow: only their outlines
  were there.
- The round buttons of the city map (its cross, its glasses) have the gloss over them that all others have; without it the
  ball looked half white and half black. The original leaves it out.

## v1.0.0 (2026-12-14)

The first version: *The Sting!* / *Der Clou! 2* (neo Software, JoWooD, 2001) as a native program, recompiled from your
own copy or the one on archive.org. No Wine.

**It has not been played through yet.** All seven releases (German, English, French, Spanish, Polish, Hungarian,
Russian) start, reach their menus and the first rooms; how far each has been tried is in [PLAN.md](PLAN.md).

### How to get it

- **In the browser**: the [converter page](https://gamerecomp.github.io/TheStingRecomp/). Choose a system and a
  language, or all languages at once; the page downloads the releases and converts them. Languages can be added to a
  game stored in the browser later. It keeps the downloaded CD images for the next time, until
  you remove them.
- **With the converter program**: `recomp convert --download thesting --language de --system linux` (`windows`,
  `linux-arm64`, `windows-arm64`, `macos`, `android`, `ios`, `switch`). `--language all`, or `de,en`, makes one package
  of several languages.
- **Linux**: one AppImage (without FUSE: `--appimage-extract-and-run`). **Windows**: unzip it, start `thesting.exe`.
  **macOS**: not signed, so open it the first time with right-click → Open. **Android**: an APK. **iOS**: an IPA to
  sideload. **Nintendo Switch** (homebrew): copy the `.nro` to `/switch/` and start it from the homebrew menu opened
  over a game; it is played on the touch screen, + opens the menu.

Alt+Enter or F11 switches to full screen. Saved games and settings (`config.json`) are in your user directory
(`~/.local/share/thestingrecomp`, `%APPDATA%\thestingrecomp`).

### New beside the original

On the game's own options pages, in its seven languages:

- **Video settings**: resolutions up to 1600x1200 and the window's own, widescreen without stretching, antialiasing,
  anisotropic filtering, smooth textures (off at first), a frame rate limit (30, 60, 90, 120 or the display's) and the
  frame rate shown, also with where a frame's time goes.
- **Gamepad**: the left stick leads the pointer, the right one turns the camera, the triggers zoom. A (cross) goes and
  clicks, held it opens the actions (the stick chooses), X (square) uses at once, Y (triangle) is the bag, View
  (Create) the map, Menu (Options) the menu, B (circle) goes back; LB and RB (L1, R1) go from thing to thing, held
  they light up all that can be clicked; the directional buttons are Matt and his accomplices, in menus the lines; the
  right stick pressed looks through Matt's eyes, the left one brings the pointer to him.
- **Game settings**: the language, in a package of several; it begins with the next start. The first start takes the
  system's language. Each language keeps its own saved games.
- **Information**: the program's version, build and commit, the system, the game's version (no longer in the corner of
  the menu), the picture's size.

**Saved games and plans are JSON** (`Savegame/gameNNN.json`, `CurrentPlans/planNNN.json`): everything the game keeps, under
readable names, the picture as a PNG in base64; in a plan who does what when, with which tool. Files of the original
(`.gam`, `.pln`) are read as before; saved again, the JSON takes their place.

**The action menu** (talk, use, look, while the mouse button is held on something) is at least twice as large, and grows
with the screen; the original's is 122 pixels wide in every resolution.

**Touch screens** (Android, iOS, the Switch, a browser, a touch screen on a desktop):

| Finger | Does |
|---|---|
| Tap | walks there, clicks |
| Hold (half a second), then onto a symbol | the action menu, larger and above the finger |
| Draw one finger, or two side by side | turns the camera |
| Two fingers on the screen | light up everything that can be clicked |
| Two fingers apart or together | zooms |
| Two fingers held still | looks through Matt's eyes; drawn, they look around |
| Tap CASH, or Android's Back | the menu (Back: in a menu a step back) |
| In menus and on the bar | the mouse: things are dragged and dropped, sliders drawn |

For the names of saved games and plans a keyboard comes up on the screen, in the game's language, while fingers are used;
not with a keyboard, a mouse or a gamepad.

On a German system the app is called *Der Clou! 2*.

Also: a hardware cursor, smoothed and as large as it should be, the window kept as it was left (size, maximized, full
screen), a click ends a video, figures have their shadows at their feet, not all over the street, and the ground no
longer disappears at some camera angles.

### Known issues

- Not played through; loading a saved game has been tried in German only, saving in German, French and
  Russian.
- Systems other than Linux are built, but no start on a real one is recorded.
  The Switch package was not tried on a console.
- In the browser the frame rate limit, antialiasing and anisotropic filtering do nothing.
- Gamepads have been tried in scripted runs only, not by hand, and not in the planning of a burglary.

Bugs of the original game: [ORIGINAL-BUGS.md](ORIGINAL-BUGS.md).

### Fixes

- A bug of the original: where drawing the loading screen took long, loading never ended.
- The German release ended in the city ("not a lifted function", issue #1): two of its functions were not translated.
- The time in a saved game's name is the player's, not UTC.
- Widescreen: beside a video it is black, not the picture before it.
- A video's sound went on after Escape had ended the video (issue #1).
- All releases but the German one began with 640x480 at their first start, whatever the window.
- Packages made by the converter had no music; the English one had no game code; the Polish one could not be made;
  the Polish and the Russian one asked for the CD and ended.

The game is the property of its rights holders. This project contains no game code and no game data.
