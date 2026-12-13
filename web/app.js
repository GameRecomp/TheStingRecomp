// SPDX-License-Identifier: MIT
// The converter page: choose the system and a language, whose release is
// downloaded from archive.org and checked, with the files it needs beside it
// (its supplements; or the user's own copies of them), then run the worker and
// write what it produces to a file. Nothing is uploaded. For the browser, the
// worker stores the game in this origin's private storage instead, and
// play.html runs it.

import { GAMES, gameOf, showIcon } from './games.js';
import { summary as localSummary, t, translatePage } from './i18n.js';
import { cacheSize, clearCache as clearMediaCache, download as fetchMedium, forget } from './cache.js';

const $ = (id) => document.getElementById(id);

// The page in the browser's language (before the systems' notes are read from it, below).
translatePage();

/* The game (there is one). */
const game = gameOf(window.location);

const STAGES = [
  { id: 'identify', label: t('stage_identify'), weight: 2 },
  { id: 'lift', label: t('stage_lift'), weight: 4 },
  { id: 'compile', label: t('stage_compile'), web: t('stage_compile_web'), weight: 14 },
  { id: 'package', label: t('stage_package'), web: t('stage_package_web'), weight: 80 },
];
let webMode = false;

/* The systems, with what to do with the result, for the chosen game (`one`: their packages hold
 * one language, the game's code being a part of the program). */
function systems() {
  const g = game;
  const app = g.stem;
  return {
    windows: { label: 'Windows', after: t('after_windows', { app }) },
    linux: {
      label: 'Linux',
      ext: 'AppImage',
      type: { description: 'AppImage', accept: { 'application/vnd.appimage': ['.AppImage'] } },
      after: t('after_linux'),
    },
    macos: {
      label: 'macOS',
      after: t('after_macos', { app }),
    },
    ios: {
      label: 'iOS',
      file: `${app}.ipa`,
      type: { description: 'iOS app', accept: { 'application/octet-stream': ['.ipa'] } },
      one: true,
      after: t('after_ios', { app }),
    },
    switch: {
      label: 'Nintendo Switch',
      file: `${app}.nro`,
      type: { description: 'Switch homebrew', accept: { 'application/octet-stream': ['.nro'] } },
      one: true,
      after: t('after_switch', { app }),
    },
    web: {
      label: 'Browser',
      web: true,
      after: t('after_web'),
    },
    android: {
      label: 'Android',
      file: `${app}.apk`,
      type: { description: 'Android app', accept: { 'application/vnd.android.package-archive': ['.apk'] } },
      after: t('after_android', { app }),
    },
  };
}

/* The processor chosen in a system's row (Windows and Linux have x86-64 and ARM64). */
function archOf(system) {
  const s = document.querySelector(`select.arch[data-system=${system}]`);
  return s ? s.value : 'x86_64';
}

/* The build a system and its processor name: the template's name (TheSting-windows-arm64). */
function buildOf(system) {
  return archOf(system) === 'arm64' ? `${system}-arm64` : system;
}

/* The processor, where the browser tells it (Chromium's client hints, Linux's platform string). */
async function guessArch() {
  try {
    const h = await navigator.userAgentData?.getHighEntropyValues?.(['architecture']);
    if (h && h.architecture) return /arm/i.test(h.architecture) ? 'arm64' : 'x86_64';
  } catch (_) { /* not told */ }
  return /aarch64|arm64|armv8/i.test(`${navigator.platform} ${navigator.userAgent}`) ? 'arm64' : 'x86_64';
}

function guessSystem() {
  const p = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || navigator.userAgent;
  if (/android/i.test(p) || /android/i.test(navigator.userAgent)) return 'android';
  if (/win/i.test(p)) return 'windows';
  if (/iphone|ipad/i.test(p) || /iphone|ipad/i.test(navigator.userAgent)) return 'ios';
  if (/mac/i.test(p)) return 'macos';
  return 'linux';
}

/* What playing in this browser needs: stack switching (JSPI) and the
 * origin's private file system with synchronous access in workers. */
function browserCanPlay() {
  return typeof WebAssembly === 'object' && 'Suspending' in WebAssembly && 'promising' in WebAssembly
    && !!(navigator.storage && navigator.storage.getDirectory);
}

/* The game stored in this browser (its info.json), or null; `name`: another store's. */
async function storedGame(name = game.id) {
  try {
    const root = await navigator.storage.getDirectory();
    const top = await root.getDirectoryHandle(name);
    const f = await (await top.getFileHandle('info.json')).getFile();
    return JSON.parse(await f.text());
  } catch (_) {
    return null;
  }
}

let storedInfo = null;
let reconvert = false;

/* With Browser chosen and the game stored, the player takes the place of
 * the installer and convert steps (unless the user converts again). */
function updateView() {
  const web = chosenSystem() === 'web';
  const player = web && !!storedInfo && !reconvert && !running && !downloading;
  $('stored').hidden = !player;
  $('step-file').hidden = player;
  $('step-convert').hidden = player;
  document.body.classList.toggle('playing', player);
  if (storedInfo) {
    const when = new Date(storedInfo.converted).toLocaleDateString();
    $('stored-head').textContent = t('stored_head', { title: storedInfo.title });
    const release = storedInfo.languages ? storedInfo.languages.map((l) => labelOf(l.code)).join(', ') : storedInfo.release;
    $('stored-info').textContent = t('stored_info', { release, when });
  }
  $('reconvert').hidden = !!storedInfo && missingLanguages().length === 0;
  languageButtons(running || !!downloading);
}

function labelOf(code) {
  return game.languages.find((l) => l.code === code)?.label || code;
}

function chosenSystem() {
  return document.querySelector('input[name=system]:checked')?.value;
}

/* The languages this browser's store does not have yet. */
function missingLanguages() {
  const there = (storedInfo && storedInfo.languages) || [];
  return game.languages.filter((l) => !there.some((x) => x.code === l.code));
}

async function showStored() {
  storedInfo = await storedGame();
  updateView();
}

async function removeStored() {
  if (!window.confirm(t('confirm_remove'))) return;
  try {
    const root = await navigator.storage.getDirectory();
    await root.removeEntry(game.id, { recursive: true });
  } catch (err) {
    showError(t('cannot_remove_it', { err }));
  }
  reconvert = false;
  showStored();
}

function updateNote() {
  const web = chosenSystem() === 'web';
  const size = t('about', { size: media.length > 1 ? game.sizeAll : game.size });
  $('convert-note').textContent = web ? t('note_web_convert', { size }) : t('note_zip', { size });
  updateView();
}

function mib(n) {
  return `${(n / (1 << 20)).toFixed(0)} MiB`;
}

function clock(ms) {
  const s = Math.round(ms / 1000);
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${String(s % 60).padStart(2, '0')} s`;
}

let running = false;

/* What is converted: for each language its medium (a File) and the files it needs beside it, in
 * games.js's order (`title`: what it is called). */
let media = [];

/* The language whose medium has this size. */
function languageOf(f) {
  return game.languages.find((l) => l.size === f.size) || null;
}

/* What a language needs beside its medium: the medium's further parts, then the supplements. */
function besides(lang) {
  return [...(lang.parts || []), ...(lang.supplements || [])];
}

/* A medium and its further parts as one file (the converter reads them joined). */
function joined(first, parts) {
  return parts.length ? new File([first, ...parts], first.name) : first;
}

/* The files chosen or dropped: the medium, its parts and its supplements, told apart by their
 * sizes (a .cue only lists a CD image's tracks and is skipped). When languages share a file (the
 * English and Spanish releases need the French CD), the medium is the one whose other files are
 * there too. */
function setFiles(list) {
  const all = [...(list || [])].filter((f) => !/\.cue$/i.test(f.name));
  const known = all.filter((f) => languageOf(f));
  const complete = (m) => besides(languageOf(m)).every((s) => all.some((f) => f !== m && f.size === s.size));
  const first = known.find(complete) || known.find((m) => languageOf(m).code !== 'de') || known[0] || null;
  const chosen = [];
  const extras = [];
  const missing = [];
  media = [];
  if (first) {
    const lang = languageOf(first);
    const parts = [];
    for (const s of besides(lang)) {
      const f = all.find((x) => x !== first && x.size === s.size);
      if (!f) missing.push(s.file);
      else if ((lang.parts || []).includes(s)) parts.push(f);
      else extras.push(f);
      if (f) chosen.push(f);
    }
    media = [{ file: joined(first, parts), extras, title: lang.title }];
  }
  const names = [first, ...chosen].filter(Boolean).map((f) => `${f.name} (${mib(f.size)})`);
  let note = names.length ? names.join(' + ') : (all.length ? t('not_archived') : t('no_file'));
  if (missing.length) note += t('choose_too', { files: missing.join(` ${t('and')} `) });
  $('file-name').textContent = note;
  $('start').disabled = !media.length || missing.length > 0;
  updateNote();
}

/* ---- the archived releases ---- */

let downloading = null; /* an AbortController while a download runs */

/* Download one archived file (or take it from this browser's cache), checked, as a File. */
function download(item, shown, signal) {
  const note = (text) => { $('download-note').textContent = `${shown}: ${text}`; };
  return fetchMedium(item, note, signal).finally(showCache);
}

/* The cache's size, and the line that offers to empty it. */
async function showCache() {
  const total = await cacheSize();
  $('cache-note').hidden = total === 0;
  $('cache-size').textContent = t('cache_size', { size: mib(total) });
}

async function clearCache() {
  if (running || downloading) return;
  try {
    await clearMediaCache();
  } catch (err) {
    showError(t('cannot_remove_them', { err }));
  }
  showCache();
}

/* Whether the browser's storage has room for the downloads of `langs` beside what is made of them. */
async function roomForAll(langs) {
  try {
    const { quota, usage } = await navigator.storage.estimate();
    const items = new Map(langs.flatMap((l) => [l, ...besides(l)]).map((i) => [i.sha256, i.size]));
    return quota - usage > [...items.values()].reduce((n, x) => n + x, 0) + 3 * 2 ** 30;
  } catch (_) {
    return true;
  }
}

/* Download the releases `langs` and what they need beside them, check them, and convert. For the
 * browser each is stored before the next is downloaded. */
async function fetchReleases(langs) {
  if (running || downloading || !langs.length || !riskAccepted()) return;
  const note = $('download-note');
  $('error').hidden = true;
  $('result').hidden = true;
  downloading = new AbortController();
  languageButtons(true);
  const web = chosenSystem() === 'web';
  const keep = langs.length === 1 || await roomForAll(langs);
  let lang = langs[0];
  let current = lang;
  let total = 0;
  const counted = new Set();
  media = [];
  try {
    for (const [n, l] of langs.entries()) {
      lang = l;
      const items = [lang, ...besides(lang)];
      const files = [];
      for (const [k, item] of items.entries()) {
        current = item;
        const which = langs.length > 1 ? `${lang.label} (${n + 1}/${langs.length}) · ` : '';
        const shown = which + (items.length > 1
          ? t('part_of', { title: lang.title, k: k + 1, n: items.length, file: item.file })
          : lang.title);
        files.push(await download(item, shown, downloading.signal));
        if (!counted.has(item.sha256)) total += item.size;
        counted.add(item.sha256);
      }
      const nparts = (lang.parts || []).length;
      const medium = {
        file: joined(files[0], files.slice(1, 1 + nparts)), extras: files.slice(1 + nparts), title: lang.title,
      };
      if (web && langs.length > 1) {
        // Converting for the browser starts at once.
        note.textContent = '';
        media = [medium];
        if (!await start({ at: n, of: langs.length, label: lang.label })) return;
        media = [];
        const needed = new Set(langs.slice(n + 1).flatMap((x) => [x, ...besides(x)]).map((x) => x.sha256));
        if (!keep) for (const i of items) if (!needed.has(i.sha256)) await forget(i);
        showCache();
      } else {
        media.push(medium);
      }
    }
    if (!media.length) return;
    $('file-name').textContent = media.flatMap((m) => [m.file, ...m.extras])
      .filter((f, k, all) => all.findIndex((g) => g.name === f.name && g.size === f.size) === k)
      .map((f) => `${f.name} (${mib(f.size)})`).join(' + ');
    $('start').disabled = false;
    updateNote();
    // A package asks where to save it, which a browser allows only right after a click (not
    // minutes later, at the end of a download).
    const title = langs.length > 1 ? t('all_languages') : lang.title;
    note.textContent = t('downloaded', { title, size: mib(total) }) + (web ? '' : t('press_convert'));
    if (web) start();
  } catch (err) {
    media = [];
    if (err && err.name === 'AbortError') return;
    note.textContent = '';
    showError(t('cannot_download', {
      what: lang.title, err: err.message || err, url: current.url.replace('/cors/', '/download/'),
    }));
  } finally {
    downloading = null;
    updateView();
  }
}

/* Downloading from archive.org is the user's own risk: the language buttons and the files'
 * addresses only once the banner above them is accepted, on every visit (nothing is kept).
 * Copies of one's own can be chosen without it. */
let accepted = false;

function riskAccepted() {
  return accepted;
}

/* The language buttons enabled unless a download or conversion runs, or the note is not accepted;
 * for the browser those it has are ticked; all at once where a package can hold them. */
function languageButtons(busy) {
  const system = chosenSystem();
  const missing = system === 'web' ? missingLanguages() : game.languages;
  for (const b of document.querySelectorAll('#languages button')) {
    const { code } = b.dataset;
    const there = code ? !missing.some((l) => l.code === code) : missing.length === 0;
    const one = !code && !!(system && systems()[system].one);
    b.classList.toggle('there', there);
    b.disabled = busy || !riskAccepted() || there || one;
    if (!code) b.title = one ? t('one_language', { system: systems()[system].label }) : t('all_button', { size: allSize(missing) });
  }
}

/* What the downloads of `langs` take together (some share a file). */
function allSize(langs) {
  const items = new Map(langs.flatMap((l) => [l, ...besides(l)]).map((i) => [i.sha256, i.size]));
  return `${([...items.values()].reduce((n, x) => n + x, 0) / 2 ** 30).toFixed(1)} GiB`;
}

/* The game's languages as flags. */
function showLanguages() {
  const box = $('languages');
  box.replaceChildren();
  for (const lang of game.languages) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'language';
    b.dataset.code = lang.code;
    const total = [lang, ...besides(lang)].reduce((n, i) => n + i.size, 0);
    b.title = t('language_button', { title: lang.title, label: lang.label, size: mib(total) });
    const img = document.createElement('img');
    img.src = `flags/${lang.flag || lang.code}.svg`;
    img.alt = '';
    img.height = 24;
    const label = document.createElement('span');
    label.textContent = lang.label;
    b.append(img, label);
    b.addEventListener('click', () => fetchReleases([lang]));
    box.append(b);
  }
  const all = document.createElement('button');
  all.type = 'button';
  all.className = 'language all';
  all.textContent = t('all_languages');
  all.addEventListener('click', () => fetchReleases(chosenSystem() === 'web' ? missingLanguages() : game.languages));
  box.append(all);
  languageButtons(running || !!downloading);
  showNeeds();
  // The footer names the releases from the same list.
  const titles = game.languages.map((l) => `${l.label} (${l.title})`);
  const supported = titles.length > 1
    ? `${titles.slice(0, -1).join(', ')} ${t('and')} ${titles[titles.length - 1]}`
    : titles.join('');
  $('footer-text').textContent = t('footer', { supported });
}

/* The files of every language as a table, each linked where archive.org keeps it (its download
 * address, not the /cors/ one the page fetches through). */
function showNeeds() {
  const link = (item) => {
    // The address only once the note on archive.org is accepted; the name and size always.
    const a = document.createElement(riskAccepted() ? 'a' : 'span');
    if (riskAccepted()) {
      a.href = item.url.replace('/cors/', '/download/');
      a.rel = 'noopener';
    }
    a.textContent = item.file;
    const code = document.createElement('code');
    code.append(a);
    const size = document.createElement('small');
    size.textContent = item.size < 1 << 20 ? ` ${Math.ceil(item.size / 1024)} KiB` : ` ${mib(item.size)}`;
    const line = document.createElement('div');
    line.append(code, size);
    return line;
  };
  const body = $('needs').querySelector('tbody');
  body.replaceChildren();
  for (const lang of game.languages) {
    const tr = document.createElement('tr');
    const name = document.createElement('th');
    name.scope = 'row';
    const img = document.createElement('img');
    img.src = `flags/${lang.flag || lang.code}.svg`;
    img.alt = '';
    img.height = 16;
    name.append(img, ` ${lang.label}`);
    const medium = document.createElement('td');
    for (const item of [lang, ...(lang.parts || [])]) medium.append(link(item));
    const beside = document.createElement('td');
    for (const item of lang.supplements || []) beside.append(link(item));
    if (!(lang.supplements || []).length) beside.textContent = '–';
    tr.append(name, medium, beside);
    body.append(tr);
  }
}

function buildStageList() {
  const list = $('stages');
  list.replaceChildren();
  for (const s of STAGES) {
    const li = document.createElement('li');
    li.id = `stage-${s.id}`;
    li.dataset.state = 'waiting';
    const label = document.createElement('span');
    label.textContent = (webMode && s.web) || s.label;
    const detail = document.createElement('span');
    detail.className = 'detail';
    li.append(label, detail);
    list.append(li);
  }
}

/* Where the zip goes: a file the user picked (streamed to disk), or parts
 * kept until the end and offered as a download. */
async function openOutput(name, type) {
  if (window.showSaveFilePicker) {
    const handle = await window.showSaveFilePicker({
      suggestedName: name,
      types: [type || { description: 'Zip archive', accept: { 'application/zip': ['.zip'] } }],
    });
    const stream = await handle.createWritable();
    let chain = Promise.resolve();
    return {
      write: (chunk) => { chain = chain.then(() => stream.write(chunk)); return chain; },
      close: async () => { await chain; await stream.close(); return null; },
      abort: async () => { try { await stream.abort(); } catch (_) { /* already closed */ } },
    };
  }
  const parts = [];
  return {
    write: (chunk) => { parts.push(new Blob([chunk])); return Promise.resolve(); },
    close: async () => URL.createObjectURL(new Blob(parts, { type: type ? Object.keys(type.accept)[0] : 'application/zip' })),
    abort: async () => { parts.length = 0; },
  };
}

function showError(text) {
  $('error').textContent = text;
  $('error').hidden = false;
}

/* Run a worker on `message`: resolves with its summary, rejects with its error. */
function runWorker(message, transfer, progress, data) {
  return new Promise((resolve, reject) => {
    const worker = new Worker(new URL('./worker.js', import.meta.url), { type: 'module' });
    const end = (f, x) => { worker.terminate(); f(x); };
    worker.onmessage = (e) => {
      const m = e.data;
      if (m.type === 'progress') progress(m);
      else if (m.type === 'data') data(m.chunk);
      else if (m.type === 'done') end(resolve, m.summary);
      else if (m.type === 'error') end(reject, new Error(m.message));
    };
    worker.onerror = (e) => end(reject, new Error(e.message || t('converter_stopped')));
    worker.postMessage(message, transfer);
  });
}

/* A store of its own for a package of several languages, gone when the package is there. */
const PACKAGE_STORE = `${game.id}-package`;
async function removePackageStore() {
  try {
    await (await navigator.storage.getDirectory()).removeEntry(PACKAGE_STORE, { recursive: true });
  } catch (_) { /* none */ }
}

/* Convert `media`: into this browser, or to a package, of several languages through a store of
 * them (a conversion a language, each in a worker of its own: seven CDs are more than a browser's
 * memory). `part`: this is one of several conversions ({at, of, label}). Whether it worked. */
async function start(part = null) {
  if (!media.length || running) return false;
  const system = chosenSystem();
  if (!system) return false; /* (every system is off on this site) */
  const sys = systems()[system];
  const build = buildOf(system);
  const forGame = game;
  const jobs = media;
  const several = jobs.length > 1;
  if (several && sys.one) {
    showError(t('one_language', { system: sys.label }));
    return false;
  }
  const arch = build === system ? '' : '-ARM64';
  const outName = sys.file || `${forGame.stem}-${sys.label.replace(/\s/g, '')}${arch}.${sys.ext || 'zip'}`;
  $('error').hidden = true;
  $('result').hidden = true;
  webMode = !!sys.web;

  let out;
  if (webMode) {
    // Nothing to save: the worker stores the game. Ask the browser to keep
    // it (and the saved games) rather than clear it when space runs low.
    out = { write: () => Promise.resolve(), close: async () => null, abort: async () => {} };
    // Not awaited: Firefox asks the user, who may not answer.
    navigator.storage?.persist?.().catch(() => {});
  } else {
    try {
      out = await openOutput(outName, sys.type);
    } catch (err) {
      if (err && err.name === 'AbortError') return false;
      showError(t('cannot_write', { err }));
      return false;
    }
  }

  running = true;
  languageButtons(true);
  $('start').disabled = true;
  $('choose').disabled = true;
  $('progress-card').hidden = false;
  buildStageList();
  const t0 = performance.now();
  const timer = setInterval(() => { $('elapsed').textContent = clock(performance.now() - t0); }, 500);

  // The steps: each language into the store and then the package, or one conversion.
  const steps = several
    ? [...jobs.map((m) => ({ ...m, mode: 'web', store: PACKAGE_STORE })), { mode: 'package', store: PACKAGE_STORE }]
    : [{ ...jobs[0], mode: webMode ? 'web' : undefined }];
  const of = part ? part.of : steps.length;
  let at = part ? part.at : 0;
  let what = part ? part.label : '';
  let current = null;
  let packStart = 0;

  function stageDone(id) {
    const li = $(`stage-${id}`);
    if (li) { li.dataset.state = 'done'; li.querySelector('.detail').textContent = ''; }
  }

  function overall(stage, frac) {
    let before = 0;
    for (const s of STAGES) {
      if (s.id === stage) break;
      before += s.weight;
    }
    const w = STAGES.find((s) => s.id === stage).weight;
    const pct = Math.min(100, (100 * at + before + w * frac) / of);
    $('bar').value = pct;
    $('bar-label').textContent = of > 1 ? `${Math.floor(pct)} % · ${at + 1}/${of} ${what}` : `${Math.floor(pct)} %`;
  }

  const progress = (m) => {
    if (m.stage !== current) {
      if (current) stageDone(current);
      current = m.stage;
      const li = $(`stage-${current}`);
      if (li) li.dataset.state = 'active';
    }
    const frac = m.total > 0 ? m.done / m.total : 0;
    overall(m.stage, frac);
    const detail = $(`stage-${m.stage}`)?.querySelector('.detail');
    if (!detail) return;
    if (m.stage === 'compile') detail.textContent = t('functions_of', { done: m.done, total: m.total });
    else if (m.stage === 'package') {
      if (!packStart) packStart = performance.now();
      const rate = m.done / Math.max(1, performance.now() - packStart);
      const left = rate > 0 ? (m.total - m.done) / rate : 0;
      detail.textContent = t('pack_of', { done: mib(m.done), total: mib(m.total), left: clock(left) });
    }
  };

  try {
    let template;
    if (!webMode) {
      const r = await fetch(`templates/${forGame.stem}-${build}.zip`);
      if (!r.ok) {
        const which = build === system ? sys.label : `${sys.label} ARM64`;
        throw new Error(t('no_template', { which, name: forGame.name, status: r.status }));
      }
      template = await r.arrayBuffer();
    }
    if (several) await removePackageStore();
    let summary = '';
    for (const [k, step] of steps.entries()) {
      if (k > 0) {
        at += 1;
        current = null;
        packStart = 0;
        buildStageList();
      }
      if (several) what = step.title || sys.label;
      const last = k === steps.length - 1;
      const { title, ...job } = step;
      if (last && template) job.template = template;
      summary = await runWorker({ ...job, game: forGame.id }, job.template ? [job.template] : [], progress, (c) => out.write(c));
    }
    for (const s of STAGES) stageDone(s.id);
    overall('package', 1);
    const url = await out.close();
    finish();
    if (webMode) {
      reconvert = false;
      await showStored();
    }
    if (part && part.at + 1 < part.of) return true;
    $('result-summary').textContent = localSummary(summary);
    $('result-after').textContent = sys.after;
    $('play').hidden = !webMode;
    $('result-warn').hidden = webMode;
    const link = $('download');
    if (url) {
      link.href = url;
      link.download = outName;
      link.hidden = false;
      link.click();
    } else {
      link.hidden = true;
    }
    $('result').hidden = false;
    return true;
  } catch (err) {
    await out.abort();
    const li = current && $(`stage-${current}`);
    if (li) li.dataset.state = 'failed';
    finish();
    showError(String(err.message || err));
    return false;
  } finally {
    if (several) await removePackageStore();
  }

  function finish() {
    clearInterval(timer);
    running = false;
    $('start').disabled = !media.length;
    $('choose').disabled = false;
    languageButtons(!!downloading);
  }
}

window.addEventListener('beforeunload', (e) => {
  if (running) { e.preventDefault(); e.returnValue = ''; }
});

$('choose').addEventListener('click', () => $('file').click());
$('file').addEventListener('change', (e) => setFiles(e.target.files));
$('start').addEventListener('click', () => start());
const drop = $('drop');
drop.addEventListener('dragover', (e) => { e.preventDefault(); drop.classList.add('over'); });
drop.addEventListener('dragleave', () => drop.classList.remove('over'));
drop.addEventListener('drop', (e) => {
  e.preventDefault();
  drop.classList.remove('over');
  if (!running && e.dataTransfer.files.length) setFiles(e.dataTransfer.files);
});
/* The systems' notes as the page has them, to put back when a system is
 * offered again. */
const NOTES = new Map([...document.querySelectorAll('input[name=system]')].map(
  (i) => [i.value, i.closest('label').querySelector('small').textContent],
));

/* Why each system cannot be chosen, for every game (the browser, the site)
 * and for the chosen one (a site without its web shell). */
const offAlways = new Map();
const offForGame = new Map(Object.keys(GAMES).map((id) => [id, new Map()]));

/* Grey out what cannot be chosen, with the reason, and keep a choice. */
function applyChoices() {
  for (const input of document.querySelectorAll('input[name=system]')) {
    const why = offAlways.get(input.value) || offForGame.get(game.id).get(input.value);
    input.disabled = !!why;
    input.closest('label').classList.toggle('off', !!why);
    input.closest('label').querySelector('small').textContent = why || NOTES.get(input.value);
    if (why && input.checked) input.checked = false;
    const arch = input.closest('label').querySelector('select.arch');
    if (arch) arch.disabled = !!why;
  }
  if (!document.querySelector('input[name=system]:checked')) {
    const first = document.querySelector('input[name=system]:not(:disabled)');
    if (first) first.checked = true;
  }
  updateNote();
}

/* Whether this site has the web shell for a game (built per game). */
const playerChecked = new Map();
function checkPlayer(g) {
  if (!playerChecked.has(g.id)) {
    playerChecked.set(g.id, fetch('player/thesting.wasm', { method: 'HEAD' })
      .then((r) => { if (!r.ok) offForGame.get(g.id).set('web', t('not_yet')); })
      .catch(() => {}));
  }
  return playerChecked.get(g.id);
}

/* The page for the chosen game: its texts, tab, address and stored copy. */
function showGame() {
  document.title = t('converter_title', { name: game.name });
  showIcon(game);
  $('game-name').textContent = game.full || game.name;
  $('download-note').textContent = '';
  showLanguages();
  for (const a of document.querySelectorAll('a.play')) a.href = `play.html?game=${game.id}`;
  const url = new URL(window.location.href);
  url.hash = '';
  url.searchParams.set('game', game.id);
  window.history.replaceState(null, '', url);
  applyChoices();
  storedInfo = null;
  reconvert = false;
  updateView();
  const g = game;
  Promise.all([storedGame(), checkPlayer(g)]).then(([info]) => {
    if (g !== game) return;
    applyChoices();
    storedInfo = info;
    const web = document.querySelector('input[name=system][value=web]');
    if (info && !web.disabled) {
      web.checked = true;
      updateNote();
    }
    updateView();
  });
}

const guessed = document.querySelector(`input[name=system][value=${guessSystem()}]`);
guessed.checked = true;
for (const r of document.querySelectorAll('input[name=system]')) r.addEventListener('change', updateNote);
// Choosing a processor chooses its system too.
for (const s of document.querySelectorAll('select.arch')) {
  s.addEventListener('change', () => {
    const radio = document.querySelector(`input[name=system][value=${s.dataset.system}]`);
    if (!radio.disabled) radio.checked = true;
    updateNote();
  });
}
guessArch().then((arch) => {
  for (const s of document.querySelectorAll('select.arch')) {
    const option = s.querySelector(`option[value=${arch}]`);
    if (option && !option.disabled) s.value = arch;
  }
});
$('remove').addEventListener('click', removeStored);
$('accept-risk').addEventListener('click', () => {
  accepted = true;
  $('risk').hidden = true;
  languageButtons(running || !!downloading);
  showNeeds();
});
$('clear-cache').addEventListener('click', clearCache);
showCache();
$('reconvert').addEventListener('click', () => { reconvert = true; updateView(); });
if (!browserCanPlay()) {
  offAlways.set('web', t('needs_jspi'));
}
// The systems this site is built for (platforms.json, the same file CI
// reads); a site without it offers all of them.
fetch('platforms.json', { cache: 'no-cache' })
  .then((r) => (r.ok ? r.json() : {}))
  .catch(() => ({}))
  .then((on) => {
    for (const system of ['windows', 'linux', 'macos', 'android', 'ios', 'switch', 'web']) {
      if (on[system] === false) offAlways.set(system, t('off_site'));
    }
    // ARM64 builds of Windows and Linux (windows-arm64, linux-arm64).
    for (const s of document.querySelectorAll('select.arch')) {
      const option = s.querySelector('option[value=arm64]');
      option.disabled = on[`${s.dataset.system}-arm64`] === false;
      if (option.disabled && s.value === 'arm64') s.value = 'x86_64';
    }
    showGame();
  });
setFiles([]);
showGame();
