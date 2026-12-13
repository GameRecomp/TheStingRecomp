# Bugs of the original game

What players and the game's own readme say about *The Sting!* (*Der Clou! 2*), and what turned up in this project
(2026-12-13). Faults of this port are not listed here; they are in the [release notes](RELEASE-NOTES.md).

The game has not been played through in this project yet, so the list is short, and few reports from players are
archived: no official patch or patch notes were found. "Seen" means in a run of this port, which executes the original's
code; "from the code" means read there; "not looked at" means just that. New findings go to the end, with how they
were found.

## Overview

| # | Where | Report | A bug? | Here |
| --- | --- | --- | --- | --- |
| 1 | Video page | Stretched on a wide screen | **Yes**, every mode is drawn as 4:3 | **fixed**: 4:3 with margins, or widescreen |
| 2 | Video page | Other resolutions do not fit the screen or end the game | Reported for Windows' own list of modes | not possible: the modes offered are ours, up to 1600x1200 |
| 3 | Everywhere | The pointer stays 17 by 19 pixels whatever the resolution | **Yes**, seen | **fixed**: as large as on 640x480 |
| 4 | Video page | Mipmaps and high-resolution textures take effect at the next start only | By design (readme) | both always on |
| 5 | City | The view distance is short at first | By design | farthest by default |
| 6 | Everywhere | Settings are lost when the game does not end by itself | **Yes**, from the code: written at a regular end only | partly: closing the window ends the game regularly; a crash still loses them. Our own settings are kept at once |
| 7 | Cameras and alarms | Show the player's figure instead of what they are connected to | Reported for newer Windows, gone with dgVoodoo2 | not looked at |
| 8 | Dialogues, objects | Texts missing on Windows 11 | Reported once | not seen in the rooms and menus looked at |
| 9 | Music | Stops after the first track, or is not there | Reported with CD images without or with badly imitated audio tracks | does not apply: the tracks are files; that one follows another has not been listened to |
| 10 | Start | "The CD is not in the drive" with the CD there | Reported often: the game trusts the path its installer wrote | does not apply: the CD is a folder |
| 11 | Everywhere | Switching to another program can hang the game | **Yes**, the readme warns of it | not seen: the game is never told |
| 12 | Start program | Twice its size with Windows' large fonts | **Yes**, the readme says so | the start program is not used |
| [13](#13-loading-that-never-ends) | Loading | Found here: never ends where drawing a picture takes over a tenth of a second | **Yes**, reproduced (a desktop slowed down) | **fixed** |
| [14](#14-shadows-all-over-the-street) | City | Found here: the street gets darker and lighter while one stands still, figures have no shadow at their feet | **Yes**, on graphics cards with hardware transform and lighting only; from the code, and seen | **fixed** |
| [15](#15-the-ground-disappears) | City, burglaries | Reported here: a large surface of one colour at some camera angles | **Yes**, reproduced, from the code | **fixed** |

## Bugs

The ones found or looked into here; the others are told in the table.

### 13. Loading that never ends

*Found here.* Where drawing a picture takes long, the loading screen stays for ever.

**A bug, reproduced.** After each little step of loading the game calls its loading screen, which draws when a new tenth
of a second has begun. It notes the time from *before* it draws, and it draws twice. Where the two pictures take longer
than a tenth of a second, the next tenth has begun when they are done, so it draws again after the next step, and after
each of the thousands that follow. Computers of 2001 drew the screen fast enough.

| | Original |
| --- | --- |
| A desktop | done after 25 pictures |
| The same, slowed down to 80 ms a picture | not done after 400 |
| Software rendering | not done after 15,000 pictures and 20 minutes |

**Fixed here**: at least four times as long as the drawing took is left for loading. In the code: the loading screen
`0x48d920` (V1.0d); the fix is `loading` in `games/thesting/src/patches.rs`.

### 14. Shadows all over the street

*Reported here: in the street the shadows sway a little when one stands still for some seconds.* The ground jumps a
little darker and lighter, in steps, though nothing near moves. And the figures have no shadow at their feet.

**A bug, reproduced, on graphics cards with hardware transform and lighting only** (new at the time: the GeForce 256 is
of late 1999). A figure's shadow is a round picture of 16 by 16 pixels, darkest in the middle and white at its edge, with
which the pieces of ground around the figure are drawn once more. For each piece the game works out where on it the
shadow lies, writes that into its own copy of the piece as texture coordinates, draws it, and puts the old coordinates
back. On such a card, though, many of the pieces are also kept in vertex buffers, made once when the world is loaded,
and then the game draws from those. They still hold the coordinates of the baked light, which run over the whole piece.
So each piece within reach of a figure gets a whole shadow of its own size, wherever the figure stands, and one more for
each further figure. Whoever walks past, also out of the picture, takes the street's brightness along.

Seen at one place of the street, over 600 to 1200 pictures without moving:

| | Original, such a card | Original, a card without | Here |
| --- | --- | --- | --- |
| Shadows over one spot with nobody on it | 2 to 5, changing | none | none |
| The street's brightness there (of 255) | jumps between 12 and 16 | 21, steady | 21, steady |
| Shadow at a figure's feet | none | there | there |

(Both columns of the original are this port telling the game of the one card or the other. No card of the time was
tried.)

**Fixed here**: the game is told of a card without hardware transform and lighting. It asks for nothing else with that,
and it costs nothing here, where vertices are transformed on the CPU anyway: the frame rate is the same. A fault of this
port had to go with it: the shadow's picture must not repeat beyond its edge, which the game asks for with
`D3DTSS_ADDRESS`, and that was not heeded.

The lanterns' flicker is the game's own and stays. Looked at in the German release only; the others are told of the same
card, so if they have the bug, it is gone there too. In the code (V1.0d): a figure's shadow `0x4da390`, its pieces of ground `0x4da810` (the buffer instead of the copy at `0x4dae51`),
the vertex buffers `0x490cc0` and `0x4c2cb0`; the fix is `d3d::set_transform_light`, called in
`games/thesting/src/patches.rs`.

### 15. The ground disappears

*Reported here: when planning the first burglary, without moving, turning the camera shows a huge surface of one colour
without a texture.* It is no surface: the ground is missing, and what shows is the colour behind it, blue while planning.

**A bug, reproduced** at the start of the filling station's burglary, the camera turned and looking down steeply. The
game asks Direct3D which parts of the world are in sight, and tells it a sphere around each part and each group of
parts. For every part it works out two radii when the world is loaded: half the diagonal of its box, which is right, and
half its longest side, which is too small by up to the root of three. It asks with the second. A flat square of
ground 2 by 2 large gets a radius of 1.0 where its corners are 1.41 away. The groups' are as small: the one of that place
has 4.1, and its parts reach 5.6. So when a group's sphere has just left the picture, all in it is left out,
though some of it is still in plain sight. Mostly that is a corner at the edge; looking down it is the ground one stands on.

| One turn of the camera, looking down | Original | Here |
| --- | --- | --- |
| Pictures without the ground (two tilts) | 2 of 51, 2 of 26 | none |
| The blue surface in them | 42 to 47 % of the picture | - |

**Fixed here**: each sphere is taken larger by the root of three, which is enough for a box of any shape. The frame rate is
the same. Looked at in the German release only; the others get the same. In the code (V1.0d): the two radii at
`0x4c3142` (the diagonal) and `0x4c32b2` (the longest side), the question at `0x4b9dad`; the fix is
`d3d::set_sphere_scale`, called in `games/thesting/src/patches.rs`.

## Sources

- The readme files on the CDs (4, 11, 12).
- Players' comments at [My Abandonware](https://www.myabandonware.com/game/the-sting-bam) (2, 7, 8, 9, 10), 2019 to 2026.
- [PCGamingWiki](https://www.pcgamingwiki.com/wiki/The_Sting!) (1).
- A player's wish at [GOG](https://www.gog.com/dreamlist/game/the-sting) speaks of "MANY bugs" without naming one.
- This project's runs and the code (1, 3, 5, 6, 13, 14, 15; [RESEARCH.md](RESEARCH.md)).

## To look at when playing through

- 7: a burglary with cameras. The picture of a camera is drawn into a texture; whether it is the camera's view decides.
- 9: standing in the city until the first track has ended.
