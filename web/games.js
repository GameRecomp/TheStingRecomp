// SPDX-License-Identifier: MIT
// The game the converter makes builds of, as the page, the worker and the player name it. The id is
// the converter's (games/thesting/game.toml) and the directory the browser stores the game in.
// `languages` are the releases archived on archive.org (abandonware), each at a fixed URL: the page
// downloads the medium and checks it before converting it. They must match the manifest (a test in
// rc-manifest checks every medium's size and SHA-256). The page fetches them through archive.org's
// /cors/ path, which sends CORS headers (/download/ does not) but ignores Range: files come whole,
// so they are streamed, never held in memory. A file inside an archive on archive.org is served on
// its own (`<item>/<archive>/<member>`, the "view contents" link), so nothing is unpacked here.
// `parts` are the further parts of a medium split into files (`.002`, …): downloaded after it
// and joined to it.
const IA = 'https://archive.org/cors/';

export const GAMES = {
  thesting: {
    id: 'thesting',
    name: 'The Sting!',
    full: 'The Sting! (Der Clou! 2)',
    stem: 'TheSting',
    size: 'about 800 MiB',
    web: 'thesting',
    icon: 'thesting.svg',
    // The other languages follow once the executable that runs each is settled (docs/PLAN.md,
    // "Versions").
    languages: [
      { code: 'de', label: 'Deutsch', title: 'Der Clou! 2', file: '2003-07.BIN',
        url: `${IA}SF2003-07/2003-07.BIN`, size: 816520320,
        sha256: '42bc24faf07eea390915592d962cdb8ad35e7a86b4d5e55cab93536a27f77ea3' },
    ],
  },
};

/* The game's icon on the page: the tab's and every img.game-icon. */
export function showIcon(game) {
  for (const l of document.querySelectorAll('link[rel=icon]')) l.href = game.icon;
  for (const i of document.querySelectorAll('img.game-icon')) i.src = game.icon;
}

/* The game a page is for (?game=<id>); there is one. */
export function gameOf(location) {
  const p = new URLSearchParams(location.search).get('game');
  return GAMES[p] || GAMES.thesting;
}
