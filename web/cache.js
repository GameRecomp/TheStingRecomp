// SPDX-License-Identifier: MIT
// The converter page's downloads of the archived CD images: checked by their SHA-256 as they come
// (computed piece by piece) and kept in this origin's private storage (OPFS, a folder of its own
// beside the game's), so that a later conversion uses them instead of downloading them again.

import { t } from './i18n.js';

/* SHA-256 fed piece by piece (WebCrypto hashes only whole buffers): a download is checked as it
 * comes, without holding the whole file in memory. */
export class Sha256 {
  constructor() {
    this.h = new Uint32Array([0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c,
      0x1f83d9ab, 0x5be0cd19]);
    this.block = new Uint8Array(64);
    this.used = 0;
    this.length = 0;
    this.w = new Uint32Array(64);
  }

  update(data) {
    let off = 0;
    this.length += data.length;
    if (this.used) {
      const n = Math.min(64 - this.used, data.length);
      this.block.set(data.subarray(0, n), this.used);
      this.used += n;
      off = n;
      if (this.used < 64) return;
      this.compress(this.block, 0);
      this.used = 0;
    }
    for (; off + 64 <= data.length; off += 64) this.compress(data, off);
    this.block.set(data.subarray(off), 0);
    this.used = data.length - off;
  }

  compress(b, o) {
    const w = this.w;
    for (let i = 0; i < 16; i += 1) {
      w[i] = (b[o + 4 * i] << 24) | (b[o + 4 * i + 1] << 16) | (b[o + 4 * i + 2] << 8) | b[o + 4 * i + 3];
    }
    for (let i = 16; i < 64; i += 1) {
      const x = w[i - 15];
      const y = w[i - 2];
      const s0 = ((x >>> 7) | (x << 25)) ^ ((x >>> 18) | (x << 14)) ^ (x >>> 3);
      const s1 = ((y >>> 17) | (y << 15)) ^ ((y >>> 19) | (y << 13)) ^ (y >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) | 0;
    }
    const H = this.h;
    let a = H[0]; let bb = H[1]; let c = H[2]; let d = H[3];
    let e = H[4]; let f = H[5]; let g = H[6]; let h = H[7];
    for (let i = 0; i < 64; i += 1) {
      const s1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const t1 = (h + s1 + ((e & f) ^ (~e & g)) + SHA256_K[i] + w[i]) | 0;
      const s0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const t2 = (s0 + ((a & bb) ^ (a & c) ^ (bb & c))) | 0;
      h = g; g = f; f = e; e = (d + t1) | 0; d = c; c = bb; bb = a; a = (t1 + t2) | 0;
    }
    H[0] += a; H[1] += bb; H[2] += c; H[3] += d; H[4] += e; H[5] += f; H[6] += g; H[7] += h;
  }

  hex() {
    const bits = this.length * 8;
    const pad = new Uint8Array(((this.used < 56 ? 56 : 120) - this.used) + 8);
    pad[0] = 0x80;
    const view = new DataView(pad.buffer);
    view.setUint32(pad.length - 8, Math.floor(bits / 2 ** 32));
    view.setUint32(pad.length - 4, bits >>> 0);
    this.update(pad);
    return [...this.h].map((x) => x.toString(16).padStart(8, '0')).join('');
  }
}

const SHA256_K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

/* The downloaded CD images, in this origin's private storage (not the game's folder): each
 * under its SHA-256, kept once it is checked (the `.ok` beside it), so a later conversion uses it
 * instead of downloading it again. Null where the browser cannot write such files from the page
 * (then downloads are kept in memory, for this visit). */
const CACHE_DIR = 'downloads';

async function mediaCache() {
  try {
    if (!navigator.storage?.getDirectory || !('createWritable' in FileSystemFileHandle.prototype)) return null;
    const root = await navigator.storage.getDirectory();
    return await root.getDirectoryHandle(CACHE_DIR, { create: true });
  } catch (_) {
    return null;
  }
}

/* A checked download of `item` from the cache, as a File (read from disk as it is used), or null. */
async function cached(dir, item) {
  try {
    await dir.getFileHandle(`${item.sha256}.ok`);
    const f = await (await dir.getFileHandle(item.sha256)).getFile();
    return f.size === item.size ? new File([f], item.file) : null;
  } catch (_) {
    return null;
  }
}

/* The bytes the cache holds. */
export async function cacheSize() {
  const dir = await mediaCache();
  let total = 0;
  if (dir) {
    for await (const [name, handle] of dir.entries()) {
      if (handle.kind === 'file' && !name.endsWith('.ok')) total += (await handle.getFile()).size;
    }
  }
  return total;
}

/* Forget the download of `item` (the browser's storage is short). */
export async function forget(item) {
  const dir = await mediaCache();
  if (!dir) return;
  for (const name of [`${item.sha256}.ok`, item.sha256]) {
    try { await dir.removeEntry(name); } catch (_) { /* not there */ }
  }
}

/* Empty the cache. */
export async function clearCache() {
  const root = await navigator.storage.getDirectory();
  try {
    await root.removeEntry(CACHE_DIR, { recursive: true });
  } catch (err) {
    if (err && err.name !== 'NotFoundError') throw err;
  }
}

/* Download one archived file (`item`: its file, url, size and sha256), check its size and
 * SHA-256, and give it as a File: from this browser's cache when it is there, else from
 * archive.org into the cache as it comes (or into memory without one). `note(text)` hears how
 * it goes. */
export async function download(item, note, signal) {
  const dir = await mediaCache();
  if (dir) {
    const hit = await cached(dir, item);
    if (hit) {
      note(t('already_downloaded'));
      return hit;
    }
    // The cache asks the browser to keep it (and the game) when space runs low.
    navigator.storage?.persist?.().catch(() => {});
    try {
      return await downloadTo(dir, item, note, signal);
    } catch (err) {
      try { await dir.removeEntry(item.sha256); } catch (_) { /* not written */ }
      // No room left in the storage: as before, into memory.
      if (!(err && err.name === 'QuotaExceededError')) throw err;
    }
  }
  return downloadToMemory(item, note, signal);
}

/* The download written into the cache as it comes, its SHA-256 computed meanwhile. */
async function downloadTo(dir, item, note, signal) {
  note(t('connecting'));
  const r = await fetch(item.url, { signal });
  if (!r.ok || !r.body) throw new Error(`archive.org answered ${r.status} for ${item.file}`);
  const handle = await dir.getFileHandle(item.sha256, { create: true });
  const out = await handle.createWritable();
  const sha = new Sha256();
  const reader = r.body.getReader();
  let got = 0;
  const t0 = performance.now();
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      sha.update(value);
      await out.write(value);
      got += value.length;
      const rate = got / Math.max(1, performance.now() - t0);
      const left = rate > 0 ? (item.size - got) / rate : 0;
      note(t('downloading', { got: mib(got), total: mib(item.size), left: clock(left) }));
    }
    await out.close();
  } catch (err) {
    try { await out.abort(); } catch (_) { /* closed */ }
    throw err;
  }
  if (got !== item.size) throw new Error(`${item.file}: the download has ${got} bytes, not ${item.size}`);
  if (sha.hex() !== item.sha256) throw new Error(`${item.file} is not the archived file (its SHA-256 differs)`);
  await (await dir.getFileHandle(`${item.sha256}.ok`, { create: true })).getFile();
  return new File([await handle.getFile()], item.file);
}

/* Download one archived file into memory (no cache), check it, give it as a File. */
async function downloadToMemory(item, note, signal) {
  note(t('connecting'));
  const r = await fetch(item.url, { signal });
  if (!r.ok || !r.body) throw new Error(`archive.org answered ${r.status} for ${item.file}`);
  const reader = r.body.getReader();
  const sha = new Sha256();
  const parts = [];
  let got = 0;
  const t0 = performance.now();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    sha.update(value);
    parts.push(value);
    got += value.length;
    const rate = got / Math.max(1, performance.now() - t0);
    const left = rate > 0 ? (item.size - got) / rate : 0;
    note(t('downloading', { got: mib(got), total: mib(item.size), left: clock(left) }));
  }
  if (got !== item.size) throw new Error(`${item.file}: the download has ${got} bytes, not ${item.size}`);
  if (sha.hex() !== item.sha256) throw new Error(`${item.file} is not the archived file (its SHA-256 differs)`);
  return new File(parts, item.file);
}

function mib(n) {
  return n < 1 << 20 ? `${Math.ceil(n / 1024)} KiB` : `${(n / (1 << 20)).toFixed(0)} MiB`;
}

function clock(ms) {
  const s = Math.round(ms / 1000);
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${String(s % 60).padStart(2, '0')} s`;
}
