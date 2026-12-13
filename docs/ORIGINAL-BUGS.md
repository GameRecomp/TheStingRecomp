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
| 13 | Loading | Found here: never ends where drawing a picture takes over a tenth of a second | **Yes**, reproduced (a desktop slowed down) | **fixed** |
| 14 | City | Found here: the street gets darker and lighter while one stands still, figures have no shadow at their feet | **Yes**, on graphics cards with hardware transform and lighting only; from the code, and seen | **fixed** |

## Found here

**13. Loading that never ends.** After each little step of loading the game calls its loading screen, which draws when a
new tenth of a second has begun. It notes the time from *before* it draws, and it draws twice. Where the two pictures
take longer than a tenth of a second, the next tenth has begun when they are done, so it draws again after the next
step, and after each of the thousands that follow. With software rendering it had not finished after 15,000 pictures and 20
minutes; with 80 ms a picture a desktop had not after 400 pictures, where it needs 25. Computers of 2001 drew the
screen fast enough. Now at least four times as long as the drawing took is left for loading (`patches::loading`).

**14. Shadows all over the street.** A figure's shadow is a small round picture laid over the pieces of ground around it.
For each piece the game works out where on it the shadow lies, writes that into its own copy of the piece, draws, and
puts the old values back. On a card with hardware transform and lighting (new in 2000) the largest pieces are also kept in
vertex buffers, and then it draws from those, where the old values still are: each piece gets a whole shadow of its own
size, wherever the figure stands, and another for each further figure. Someone walking past out of sight made the street
jump darker and back. The game is told of a card without it now (`d3d::set_transform_light`), which costs nothing here.

## Sources

- The readme files on the CDs (4, 11, 12).
- Players' comments at [My Abandonware](https://www.myabandonware.com/game/the-sting-bam) (2, 7, 8, 9, 10), 2019 to 2026.
- [PCGamingWiki](https://www.pcgamingwiki.com/wiki/The_Sting!) (1).
- A player's wish at [GOG](https://www.gog.com/dreamlist/game/the-sting) speaks of "MANY bugs" without naming one.
- This project's runs and the code (1, 3, 5, 6; [RESEARCH.md](RESEARCH.md)).

## To look at when playing through

- 7: a burglary with cameras. The picture of a camera is drawn into a texture; whether it is the camera's view decides.
- 9: standing in the city until the first track has ended.
