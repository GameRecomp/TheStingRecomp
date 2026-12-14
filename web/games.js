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
    names: { de: 'Der Clou! 2' }, // where a language calls it something else
    full: 'The Sting! (Der Clou! 2)',
    stem: 'TheSting',
    size: '800 MiB',
    sizeAll: '2.4 GiB', // all the languages together
    web: 'thesting',
    icon: 'thesting.svg',
    // Which executable runs each language: docs/PLAN.md, "Versions".
    languages: [
      { code: 'de', label: 'Deutsch', title: 'Der Clou! 2', file: '2003-07.BIN',
        url: `${IA}SF2003-07/2003-07.BIN`, size: 816520320,
        sha256: '42bc24faf07eea390915592d962cdb8ad35e7a86b4d5e55cab93536a27f77ea3' },
      // The English data runs on the French CD's plain executable (games/thesting/game.toml).
      { code: 'en', flag: 'gb', label: 'English', title: 'The Sting!', file: 'TheSting!.bin',
        url: `${IA}the-sting_202609/TheSting%21.bin`, size: 715104432,
        sha256: 'e8e68b0ff4f9822f7b06dce81ea5bb62846c81237a4871920e47d3190380b29d',
        supplements: [
          { file: 'TheSting!.zip', size: 601949216, url: `${IA}the-sting_202510/TheSting%21.zip`,
            sha256: '6ee3896aced4f4c2440788819274488cc7e02141208252829c5ca28f18cc4043' },
        ] },
      { code: 'fr', label: 'Français', title: 'The Sting!', file: 'TheSting!.zip',
        url: `${IA}the-sting_202510/TheSting%21.zip`, size: 601949216,
        sha256: '6ee3896aced4f4c2440788819274488cc7e02141208252829c5ca28f18cc4043' },
      // The Spanish data runs on the French CD's plain executable, as the English does.
      { code: 'es', label: 'Español', title: 'The Sting! El Golpe del Siglo', file: 'The_Sting!_pc_cd_es.7z',
        url: `${IA}videogame_gfr3gr2/The_Sting%21_pc_cd_es.7z`, size: 498314013,
        sha256: '53a0e7c310f6cc93597b2c20b4cca974abafa9afdd8f7faf55e58d81d563b58f',
        supplements: [
          { file: 'TheSting!.zip', size: 601949216, url: `${IA}the-sting_202510/TheSting%21.zip`,
            sha256: '6ee3896aced4f4c2440788819274488cc7e02141208252829c5ca28f18cc4043' },
        ] },
      { code: 'pl', label: 'Polski', title: 'The Sting! Kariera Gangstera', file: 'The Sting!.nrg',
        url: `${IA}the-sting-pl/The%20Sting%21.nrg`, size: 526239146,
        sha256: '5ab76c36efb891f024d221da248c386207d90491a08fc338d087eda352d13dfd' },
      // The image as archive.org serves it out of the item's RAR.
      { code: 'ru', label: 'Русский', title: 'Ва-банк!', file: 'VABANK.bin',
        url: `${IA}sting-iso-rus-va-bank/Sting_ISO_RUS%20%28Va-Bank%29.rar/Sting_ISO_RUS%2FVABANK.bin`, size: 843008544,
        sha256: '17c231c7e576c0c5a5c5de24d309146edaefae66fed8ca17d573b848952968f8' },
      { code: 'hu', label: 'Magyar', title: 'A Nagy Balhé!', file: 'The Sting!.bin',
        url: `${IA}the-sting_202308/The%20Sting%21.bin`, size: 674076144,
        sha256: '52f603783ffda58f347f3b69d849734505b525e6e7e23d0231dbf05935fc8d6d' },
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
