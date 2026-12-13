// SPDX-License-Identifier: MIT
// Runs the converter (rc-web, WebAssembly) off the page's main thread. The
// medium and its supplements are read in pieces with FileReaderSync, which
// only workers have;
// the zip goes back to the page in pieces as it is written.
//
// For the browser ("web"), the game's files and its code (a WebAssembly
// module for the web shell) go into the origin's private file system
// (OPFS) under the game's id (thesting/), through synchronous
// access handles, which also
// only workers have; info.json, written last, marks a complete game. A
// language converted later joins the ones that are there: each has its folder
// (game/lang/<language>/), and what their files have in common is stored once
// (rc_convert::pieces). index-<n> is what the converter needs to go on.
//
// "package" makes a package of all the languages of such a store.
//
// "update" compiles the stored game's code again from its stored files
// when this converter makes different code (code_version), so that a game
// is converted from the CD only once.
import init, {
  code_version, convert, convert_web, package_store, plan_web, recompile_web, version,
} from './rc_web.js';
import { GAMES } from './games.js';

let NO_ROOM = 'the browser has no room left for the game';

/* Replace the file `name` in `dir` with `bytes`. */
async function writeFile(dir, name, bytes) {
  const h = await (await dir.getFileHandle(name, { create: true })).createSyncAccessHandle();
  try {
    h.truncate(0);
    if (h.write(bytes, { at: 0 }) !== bytes.length) throw new Error(NO_ROOM);
    h.flush();
  } finally {
    h.close();
  }
}

/* The stored game's directory and info, or null. */
async function stored(game) {
  try {
    const top = await (await navigator.storage.getDirectory()).getDirectoryHandle(game);
    const info = JSON.parse(await (await (await top.getFileHandle('info.json')).getFile()).text());
    return { top, info };
  } catch (_) {
    return null;
  }
}

/* A stored file. */
async function fileAt(top, path) {
  let dir = top;
  const parts = path.split('/');
  for (const d of parts.slice(0, -1)) dir = await dir.getDirectoryHandle(d);
  return (await dir.getFileHandle(parts.at(-1))).getFile();
}

/* The code that runs `language`, made again if it is another converter's. A store of before there
 * were several languages holds one, its files in game/ itself. */
async function updateCode(game, language, progress) {
  const s = await stored(game);
  if (!s) throw new Error('the game is not stored in this browser');
  const { top, info } = s;
  const lang = info.languages && info.languages.find((l) => l.code === language);
  const before = lang ? info.codes[lang.id] : info.codeVersion;
  if (before === code_version()) return { updated: false };
  // The executable and DLLs, which is all the code is made from.
  const dir = lang ? `game/lang/${language}/` : 'game/';
  const files = new Map();
  await Promise.all(info.files.map(async ([path]) => {
    if (!/\.(exe|dll|txt)$/i.test(path) || !path.startsWith(dir)) return;
    const f = await fileAt(top, path);
    files.set(path.slice(dir.length).toLowerCase(), new Uint8Array(await f.arrayBuffer()));
  }));
  const module = recompile_web((name) => files.get(name.replace(/\\/g, '/').toLowerCase()) ?? null, progress);
  await writeFile(top, lang ? `code-${lang.id}.wasm` : 'code.wasm', module);
  if (lang) info.codes[lang.id] = code_version();
  else info.codeVersion = code_version();
  info.converter = version();
  await writeFile(top, 'info.json', new TextEncoder().encode(JSON.stringify(info)));
  return { updated: true };
}

/* The directory `path` (slash-separated) under `top`, created. */
async function dirFor(cache, top, path) {
  if (cache.has(path)) return cache.get(path);
  const cut = path.lastIndexOf('/');
  const parent = cut < 0 ? top : await dirFor(cache, top, path.slice(0, cut));
  const d = await parent.getDirectoryHandle(path.slice(cut + 1), { create: true });
  cache.set(path, d);
  return d;
}

/* The medium's game (plan_web reads it), which must be the one chosen. */
function checkGame(plan, game) {
  if (game && plan.id !== game) {
    const chosen = GAMES[game] ? GAMES[game].name : game;
    throw new Error(`this is ${plan.title}, not ${chosen}: choose its tab above`);
  }
}

/* The saved games of a store of one language, which were the user folder's own, into the folder
 * of that language, where they are looked for now. The settings stay. */
async function moveSaves(game, language) {
  const root = await navigator.storage.getDirectory();
  let user;
  try {
    user = await root.getDirectoryHandle(`${game}-user`);
  } catch (_) { return; }
  const entries = [];
  for await (const e of user.entries()) entries.push(e);
  const copy = async (handle, to) => {
    if (handle.kind === 'file') {
      const f = await handle.getFile();
      await writeFile(to, handle.name, new Uint8Array(await f.arrayBuffer()));
      return;
    }
    const dir = await to.getDirectoryHandle(handle.name, { create: true });
    for await (const h of handle.values()) await copy(h, dir);
  };
  for (const [name, handle] of entries) {
    if (name.startsWith('config.json') || /^[a-z]{2}$/.test(name)) continue;
    await copy(handle, await user.getDirectoryHandle(language, { create: true }));
    await user.removeEntry(name, { recursive: true });
  }
}

/* Put the medium's language into the store `store` (by itself the game's id; another name: a store
 * to make a package of, without code for the browser). */
async function convertForBrowser(file, read, extra, progress, game, store) {
  // Reading the CD: for a packed one (Spanish) this takes its image out, a minute or two.
  progress('identify', 0, 1);
  const plan = JSON.parse(plan_web(file.size, read, extra));
  checkGame(plan, game);
  const name = store || plan.id;
  const root = await navigator.storage.getDirectory();
  const there = await stored(name);
  let before = there && there.info.languages ? there.info : null;
  if (before && before.languages.some((l) => l.code === plan.language)) {
    return `${plan.title} (${plan.variant}): stored already`;
  }
  if (!before) {
    if (there && !store) await moveSaves(name, there.info.release.replace(/^cd-/, ''));
    try {
      await root.removeEntry(name, { recursive: true });
    } catch (_) { /* nothing stored yet */ }
    before = { languages: [], codes: {}, dirs: [], files: [], index: null, generation: 0 };
  }
  const top = await root.getDirectoryHandle(name, { create: true });
  const index = before.index
    ? new Uint8Array(await (await fileAt(top, before.index)).arrayBuffer()) : undefined;

  // Every file is created and opened first: the converter writes
  // synchronously, and opening is not.
  const dirs = new Map([['', top]]);
  for (const d of plan.dirs) await dirFor(dirs, top, d);
  const handles = new Map();
  const PIECES = 'game/recomp-pieces.txt';
  const LIST = 'game/recomp-languages.txt';
  for (const path of [...plan.files.map((f) => f[0]), PIECES]) {
    if (handles.has(path)) continue;
    const cut = path.lastIndexOf('/');
    const dir = await dirFor(dirs, top, cut < 0 ? '' : path.slice(0, cut));
    const fh = await dir.getFileHandle(path.slice(cut + 1), { create: true });
    handles.set(path, await fh.createSyncAccessHandle());
  }
  // Releases that run the same program share its code.
  const wantCode = !store && before.codes[plan.code] !== code_version();
  const codeHandle = wantCode
    ? await (await top.getFileHandle(`code-${plan.code}.wasm`, { create: true })).createSyncAccessHandle() : null;

  // Writes are collected into 8 MiB pieces: each write to a handle is a
  // round trip, and Firefox is slow with many small ones.
  let current = null;
  let at = 0;
  const buf = new Uint8Array(8 << 20);
  let used = 0;
  const flush = () => {
    let off = 0;
    while (off < used) {
      const n = current.write(buf.subarray(off, used), { at: at + off });
      // A full quota shows as a write that stores nothing.
      if (!n) throw new Error(NO_ROOM);
      off += n;
    }
    at += used;
    used = 0;
  };
  const sizes = new Map();
  let currentPath = '';
  let newIndex = null;
  const sink = {
    dir() {},
    begin(path) {
      current = handles.get(path);
      if (!current) throw new Error(`unexpected file ${path}`);
      currentPath = path;
      current.truncate(0);
      at = 0;
      used = 0;
    },
    write(chunk) {
      let off = 0;
      while (off < chunk.length) {
        const n = Math.min(chunk.length - off, buf.length - used);
        buf.set(chunk.subarray(off, off + n), used);
        used += n;
        off += n;
        if (used === buf.length) flush();
      }
    },
    end() {
      flush();
      current.flush();
      sizes.set(currentPath, at);
    },
    code(bytes) {
      codeHandle.truncate(0);
      if (codeHandle.write(bytes, { at: 0 }) !== bytes.length) throw new Error(NO_ROOM);
      codeHandle.flush();
    },
    index(bytes) { newIndex = bytes; },
  };
  let summary;
  try {
    summary = convert_web(file.size, read, extra, progress, sink, wantCode, index);
  } finally {
    for (const h of handles.values()) h.close();
    if (codeHandle) codeHandle.close();
  }
  const languages = [...before.languages,
    { code: plan.language, title: plan.title, release: plan.variant, id: plan.code }];
  const list = new TextEncoder().encode(languages.map((l) => `${l.code} ${l.id}\n`).join(''));
  await writeFile(await dirFor(dirs, top, 'game'), LIST.slice(5), list);
  // A new name: until info.json is written, the store is what it was, with its index.
  const generation = before.generation + 1;
  const indexName = `index-${generation}`;
  await writeFile(top, indexName, newIndex);
  // The sizes are what is stored (the runtime knows those of the files made of pieces).
  const ours = new Set([...plan.files.map((f) => f[0]), PIECES, LIST]);
  const info = {
    id: plan.id,
    title: plan.title,
    converter: version(),
    converted: new Date().toISOString(),
    languages,
    codes: wantCode ? { ...before.codes, [plan.code]: code_version() } : before.codes,
    index: indexName,
    generation,
    dirs: [...new Set([...before.dirs, ...plan.dirs])],
    files: [
      ...before.files.filter(([p]) => !ours.has(p)),
      ...plan.files.map(([p]) => [p, sizes.get(p)]),
      [PIECES, sizes.get(PIECES)],
      [LIST, list.length],
    ],
  };
  await writeFile(top, 'info.json', new TextEncoder().encode(JSON.stringify(info)));
  if (before.index) await top.removeEntry(before.index).catch(() => {});
  return summary;
}

/* A package of all the languages of the store `name`. */
async function packageStore(name, template, progress, output) {
  const s = await stored(name);
  if (!s) throw new Error('the game is not stored in this browser');
  const below = (p) => p.slice('game/'.length);
  const handles = new Map();
  const reader = new FileReaderSync();
  for (const [path] of s.info.files) handles.set(below(path), await fileAt(s.top, path));
  const read = (path, offset, length) =>
    new Uint8Array(reader.readAsArrayBuffer(handles.get(path).slice(offset, offset + length)));
  return package_store(
    s.info.dirs.filter((d) => d.startsWith('game/')).map(below),
    s.info.files.map(([p, size]) => [below(p), size]),
    read,
    new Uint8Array(template),
    progress,
    output,
  );
}

self.onmessage = async (event) => {
  const { file, extras, template, mode, game, store, language } = event.data;
  if (GAMES[game]) NO_ROOM = `the browser has no room left for the game (about ${GAMES[game].size} is needed)`;
  try {
    await init();
    const reader = new FileReaderSync();
    const read = (offset, length) =>
      new Uint8Array(reader.readAsArrayBuffer(file.slice(offset, offset + length)));
    // The supplements' files, in games.js's order (the converter takes them in the manifest's).
    const extra = (extras || []).map((f) => ({
      size: f.size,
      read: (offset, length) => new Uint8Array(reader.readAsArrayBuffer(f.slice(offset, offset + length))),
    }));
    const progress = (stage, done, total) => self.postMessage({ type: 'progress', stage, done, total });
    const output = (chunk) => self.postMessage({ type: 'data', chunk }, [chunk.buffer]);
    let summary;
    if (mode === 'update') {
      const r = await updateCode(game || 'thesting', language, progress);
      self.postMessage({ type: 'done', ...r });
      return;
    }
    if (mode === 'web') {
      summary = await convertForBrowser(file, read, extra, progress, game, store);
    } else if (mode === 'package') {
      summary = await packageStore(store || game, template, progress, output);
    } else {
      summary = convert(file.size, read, extra, new Uint8Array(template), progress, output);
    }
    self.postMessage({ type: 'done', summary });
  } catch (err) {
    self.postMessage({ type: 'error', message: String(err && err.message ? err.message : err) });
  }
};
