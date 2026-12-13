// SPDX-License-Identifier: MIT
//! The converter for the browser, as in TropicoRecomp: rc-convert's pipeline on the game's medium
//! the page reads through a callback, so that nothing large is held in memory and nothing leaves
//! the machine. The page runs it in a Web Worker (web/worker.js).
//!
//! - `convert`: a package for a shell template (zip, or a signed APK), handed out in pieces.
//! - Each takes the medium and the supplements' media (`extra`: `[{size, read}]` in the
//!   manifest's order, or null); the medium is also read as a disc for the CD's own folders. A
//!   medium in parts comes joined (the page makes one file of them); a packed one (tar, 7z) has
//!   its CD image taken out into memory.
//! - `plan_web` and `convert_web`: for playing in the browser, the game's files and the
//!   WebAssembly module of its code, handed to callbacks that store them. The store is laid out
//!   as a package of several languages is (`rc_convert::install::Multi`) and holds one at first:
//!   each conversion adds its language, what it has in common with the others is not stored again.
//! - `recompile_web`: the code again from a stored game, when the converter makes different code.
//! - `package_store`: a package of all the languages of a store. Made that way, one after the
//!   other, they never are in memory together (seven CDs at once need 6 GB).

use std::io::{self, Read, Seek, SeekFrom, Write};

use js_sys::{Function, Reflect, Uint8Array};
use rc_convert::install::{Install, Placed, language_dir};
use rc_convert::lift::{
    Program, compile_functions, compile_native, compile_wasm, manifests, one_code,
};
use rc_convert::pieces::{Cutter, Pieces};
use rc_convert::rc_media::packed::Image;
use wasm_bindgen::prelude::*;

/// The installer, read through `read(offset, length) -> Uint8Array` in blocks of 4 MiB.
struct JsReader {
    read: Function,
    size: u64,
    pos: u64,
    block: Vec<u8>,
    block_at: u64,
}

const BLOCK: u64 = 4 << 20;

impl JsReader {
    fn new(size: f64, read: Function) -> JsReader {
        JsReader {
            read,
            size: size as u64,
            pos: 0,
            block: Vec::new(),
            block_at: 0,
        }
    }

    fn fill(&mut self, at: u64) -> io::Result<()> {
        let start = at - at % BLOCK;
        let len = BLOCK.min(self.size - start);
        let v = self
            .read
            .call2(
                &JsValue::NULL,
                &JsValue::from_f64(start as f64),
                &JsValue::from_f64(len as f64),
            )
            .map_err(|e| io::Error::other(format!("reading the installer: {e:?}")))?;
        let arr = Uint8Array::new(&v);
        if u64::from(arr.length()) != len {
            return Err(io::Error::other("reading the installer: short read"));
        }
        self.block.resize(len as usize, 0);
        arr.copy_to(&mut self.block);
        self.block_at = start;
        Ok(())
    }
}

impl Read for JsReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let end = self.block_at + self.block.len() as u64;
        if self.pos < self.block_at || self.pos >= end {
            self.fill(self.pos)?;
        }
        let off = (self.pos - self.block_at) as usize;
        let n = buf.len().min(self.block.len() - off);
        buf[..n].copy_from_slice(&self.block[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for JsReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let p = match to {
            SeekFrom::Start(p) => i128::from(p),
            SeekFrom::End(d) => i128::from(self.size) + i128::from(d),
            SeekFrom::Current(d) => i128::from(self.pos) + i128::from(d),
        };
        if p < 0 {
            return Err(io::Error::other("seek before the start"));
        }
        self.pos = p as u64;
        Ok(self.pos)
    }
}

/// The package, handed out through `output(Uint8Array)` in pieces of 8 MiB.
struct JsWriter {
    output: Function,
    buf: Vec<u8>,
}

impl JsWriter {
    fn send(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let arr = Uint8Array::new_with_length(self.buf.len() as u32);
        arr.copy_from(&self.buf);
        self.buf.clear();
        self.output
            .call1(&JsValue::NULL, &arr)
            .map_err(|e| io::Error::other(format!("writing the output: {e:?}")))?;
        Ok(())
    }
}

impl Write for JsWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= 8 << 20 {
            self.send()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send()
    }
}

fn tell(progress: &Function, stage: &str, done: f64, total: f64) {
    let _ = progress.call3(
        &JsValue::NULL,
        &JsValue::from_str(stage),
        &JsValue::from_f64(done),
        &JsValue::from_f64(total),
    );
}

fn err(e: String) -> JsValue {
    JsValue::from_str(&e)
}

/// The extra media the page has: an array of `{size, read}` (or null), the supplements' media in
/// the manifest's order (games.js lists them so).
fn extras(extra: &JsValue) -> Result<Vec<JsReader>, JsValue> {
    let mut out = Vec::new();
    if let Some(a) = extra.dyn_ref::<js_sys::Array>() {
        for v in a.iter() {
            let size = Reflect::get(&v, &JsValue::from_str("size"))?
                .as_f64()
                .ok_or_else(|| err("an extra medium without its size".into()))?;
            out.push(JsReader::new(size, method(&v, "read")?));
        }
    }
    Ok(out)
}

/// The CD image inside a packed medium (a tar or 7z archive, its parts joined by the page), taken
/// out once: `plan_web` and `convert_web` read the same medium one after the other.
fn packed_image(size: f64, read: &Function) -> Result<Option<Image>, JsValue> {
    thread_local! {
        static LAST: std::cell::RefCell<Option<(u64, Vec<u8>, Image)>> = const { std::cell::RefCell::new(None) };
    }
    let mut r = JsReader::new(size, read.clone());
    if !rc_convert::rc_media::packed::is_packed(&mut r) {
        return Ok(None);
    }
    let mut head = vec![0u8; 4096.min(size as usize)];
    r.read_exact(&mut head).map_err(|e| err(e.to_string()))?;
    r.seek(SeekFrom::Start(0)).map_err(|e| err(e.to_string()))?;
    let key = (size as u64, head);
    if let Some(i) = LAST.with_borrow(|l| {
        l.as_ref()
            .filter(|(s, h, _)| (*s, h) == (key.0, &key.1))
            .map(|(_, _, i)| i.clone())
    }) {
        return Ok(Some(i));
    }
    LAST.set(None);
    let image =
        rc_convert::rc_media::packed::unpack(vec![Box::new(r)]).map_err(|e| err(e.to_string()))?;
    if let Some(i) = &image {
        LAST.set(Some((key.0, key.1, i.clone())));
    }
    Ok(image)
}

/// Open the medium, give it its supplements and its own CD folders.
fn open_install(size: f64, read: &Function, extra: &JsValue) -> Result<Install, JsValue> {
    let ms = manifests().map_err(err)?;
    let image = packed_image(size, read)?;
    let medium = || -> Box<dyn rc_convert::rc_media::ReadSeek> {
        match &image {
            Some(i) => Box::new(i.reader()),
            None => Box::new(JsReader::new(size, read.clone())),
        }
    };
    let mut inst = Install::open_with(medium(), Vec::new(), &ms).map_err(err)?;
    let mut extra = extras(extra)?.into_iter();
    for (k, media) in inst.supplements_needed().into_iter().enumerate() {
        let mut readers: Vec<Box<dyn rc_convert::rc_media::ReadSeek>> = Vec::new();
        for m in &media {
            let r = extra
                .next()
                .ok_or_else(|| err(format!("{} is needed beside the medium", m.file)))?;
            readers.push(Box::new(r));
        }
        inst.supply(k, readers).map_err(err)?;
    }
    inst.add_cd(medium()).map_err(err)?;
    inst.add_audio(medium()).map_err(err)?;
    Ok(inst)
}

fn open(
    size: f64,
    read: Function,
    extra: &JsValue,
    progress: &Function,
) -> Result<(Install, Vec<Program>), JsValue> {
    let ms = manifests().map_err(err)?;
    tell(progress, "identify", 0.0, 1.0);
    let inst = open_install(size, &read, extra)?;
    tell(progress, "identify", 1.0, 1.0);
    tell(progress, "lift", 0.0, 1.0);
    let progs = inst.programs(&ms).map_err(err)?;
    tell(progress, "lift", 1.0, 1.0);
    Ok((inst, progs))
}

/// Compiles `p` for `target` into `blobs`, or for a program that holds the code itself into
/// `parts`, which are linked together when all are there (`one_code`).
fn compile_for(
    tpl: &rc_convert::Template<'_>,
    target: rc_convert::rc_emit_native::Target,
    name: String,
    p: &Program,
    blobs: &mut Vec<(rc_convert::rc_emit_native::Target, String, Vec<u8>)>,
    parts: &mut Vec<rc_convert::lift::Part>,
    progress: &mut dyn FnMut(usize),
) -> Result<(), JsValue> {
    if tpl.code_in_program() {
        let functions = compile_functions(target, p, progress).map_err(err)?;
        parts.push((target, name, functions, p.modules.clone()));
    } else {
        let blob = compile_native(target, p, progress).map_err(err)?;
        blobs.push((target, name, blob));
    }
    Ok(())
}

fn functions(progs: &[Program]) -> usize {
    progs.iter().map(|p| p.functions.len()).sum()
}

/// Convert the installer of `size` bytes read by `read(offset, length)` into a package (an APK
/// for an Android template, signed with the converter's built-in key) for the shell template
/// `template`, handed out through `output(chunk)`. `progress(stage, done, total)` hears the
/// stages: `identify`, `lift`, `compile` (functions), `package` (bytes of game files). Returns a
/// line describing the result.
#[wasm_bindgen]
pub fn convert(
    size: f64,
    read: Function,
    extra: JsValue,
    template: Vec<u8>,
    progress: Function,
    output: Function,
) -> Result<String, JsValue> {
    let tpl = rc_convert::template(&template).map_err(err)?;
    let (mut inst, progs) = open(size, read, &extra, &progress)?;
    let total = (functions(&progs) * tpl.targets.len()) as f64;
    let mut done = 0usize;
    let (mut blobs, mut parts) = (Vec::new(), Vec::new());
    for p in &progs {
        for &t in &tpl.targets {
            let name = p.exe.to_ascii_lowercase();
            compile_for(&tpl, t, name, p, &mut blobs, &mut parts, &mut |k| {
                done += k;
                if done.is_multiple_of(200) {
                    tell(&progress, "compile", done as f64, total);
                }
            })?;
        }
    }
    if !parts.is_empty() {
        blobs = one_code(parts).map_err(err)?;
    }
    tell(&progress, "compile", total, total);

    let listing = inst.plan();
    let files = &listing.1;
    let game: f64 = files.iter().map(|f| f.1 as f64).sum();
    let mut written = 0u64;
    let mut last = 0u64;
    let mut w = rc_convert::package(
        JsWriter {
            output,
            buf: Vec::with_capacity(9 << 20),
        },
        &tpl,
        &blobs,
        Some(&listing),
        &mut |sink| inst.files(sink),
        None,
        &mut |k| {
            written += k;
            if written - last >= 4 << 20 {
                last = written;
                tell(&progress, "package", written as f64, game);
            }
        },
    )
    .map_err(err)?;
    w.flush().map_err(|e| err(e.to_string()))?;
    tell(&progress, "package", game, game);
    Ok(format!(
        "{} ({}): {} files, {} functions for {}",
        inst.manifest.game.title,
        inst.variant,
        files.len(),
        functions(&progs),
        tpl.targets
            .iter()
            .map(|t| t.name())
            .collect::<Vec<_>>()
            .join(" and ")
    ))
}

/// A string as a JSON string literal.
fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The game in the installer of `size` bytes read by `read(offset, length)`, as JSON:
/// `{"id", "title", "variant", "language", "code", "dirs": [path...], "files": [[path, size]...]}`
/// with the paths in a store (`game/lang/<language>/…`) and the name of its code, the same for
/// releases that run the same program. The page creates the files with it before `convert_web`
/// fills them; what is stored of them then is less when other languages are there.
#[wasm_bindgen]
pub fn plan_web(size: f64, read: Function, extra: JsValue) -> Result<String, JsValue> {
    let inst = open_install(size, &read, &extra)?;
    let (dirs, files) = inst.plan();
    let at = format!("game/{}", language_dir(inst.language()));
    let dirs: Vec<String> = ["game".into(), "game/lang".into()]
        .into_iter()
        .chain([at.trim_end_matches('/').to_string()])
        .chain(dirs.iter().map(|d| format!("{at}{d}")))
        .map(|d: String| json_str(&d))
        .collect();
    let files: Vec<String> = files
        .iter()
        .map(|(p, n)| format!("[{},{n}]", json_str(&format!("{at}{p}"))))
        .collect();
    Ok(format!(
        "{{\"id\":{},\"title\":{},\"variant\":{},\"language\":{},\"code\":{},\"dirs\":[{}],\"files\":[{}]}}",
        json_str(&inst.manifest.game.id),
        json_str(&inst.manifest.game.title),
        json_str(&inst.variant),
        json_str(inst.language()),
        json_str(&inst.code_id()),
        dirs.join(","),
        files.join(",")
    ))
}

/// The game's files into `sink`, an object with `dir(path)`, `begin(path, size)`, `write(chunk)`
/// and `end()` (paths as `plan_web` lists them).
struct JsSink {
    sink: JsValue,
    dir: Function,
    begin: Function,
    write: Function,
    end: Function,
    progress: Function,
    written: u64,
    last: u64,
    total: f64,
}

fn method(o: &JsValue, name: &str) -> Result<Function, JsValue> {
    Reflect::get(o, &JsValue::from_str(name))?
        .dyn_into::<Function>()
        .map_err(|_| JsValue::from_str(&format!("the sink has no {name}()")))
}

fn sink_err(e: JsValue) -> rc_convert::rc_media::Error {
    rc_convert::rc_media::Error::Io(io::Error::other(format!("storing the game: {e:?}")))
}

impl rc_convert::rc_media::Sink for JsSink {
    fn dir(&mut self, path: &str) -> rc_convert::rc_media::Result<()> {
        self.dir
            .call1(&self.sink, &JsValue::from_str(&format!("game/{path}")))
            .map(|_| ())
            .map_err(sink_err)
    }
    fn begin(&mut self, path: &str, size: u64) -> rc_convert::rc_media::Result<()> {
        self.begin
            .call2(
                &self.sink,
                &JsValue::from_str(&format!("game/{path}")),
                &JsValue::from_f64(size as f64),
            )
            .map(|_| ())
            .map_err(sink_err)
    }
    fn write(&mut self, data: &[u8]) -> rc_convert::rc_media::Result<()> {
        let arr = Uint8Array::new_with_length(data.len() as u32);
        arr.copy_from(data);
        self.write.call1(&self.sink, &arr).map_err(sink_err)?;
        self.written += data.len() as u64;
        if self.written - self.last >= 4 << 20 {
            self.last = self.written;
            tell(&self.progress, "package", self.written as f64, self.total);
        }
        Ok(())
    }
    fn end(&mut self) -> rc_convert::rc_media::Result<()> {
        self.end.call0(&self.sink).map(|_| ()).map_err(sink_err)
    }
}

/// The WebAssembly module of the main program (the web shell runs one program).
fn web_module(progs: &[Program], progress: &Function) -> Result<Vec<u8>, JsValue> {
    let p = progs
        .first()
        .ok_or_else(|| err("no program to compile".into()))?;
    let n = p.functions.len() as f64;
    let mut done = 0usize;
    let module = compile_wasm(p, &mut |k| {
        done += k;
        if done.is_multiple_of(200) {
            tell(progress, "compile", done as f64, n);
        }
    })
    .map_err(err)?;
    tell(progress, "compile", n, n);
    Ok(module)
}

/// Convert the installer for playing in the browser, as a language of a store: its files go to the
/// sink's `dir`, `begin`, `write` and `end` (see `plan_web`), and with `code` the game's code as a
/// WebAssembly module for the web shell to `sink.code(bytes)`. `index` is what the last conversion
/// into this store gave to `sink.index(bytes)` (none: an empty store). The store's list of the
/// files made of pieces is written as a file too. `progress(stage, done, total)` hears `identify`,
/// `lift`, `compile` and `package`. Returns a line describing the result.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn convert_web(
    size: f64,
    read: Function,
    extra: JsValue,
    progress: Function,
    sink: JsValue,
    code: bool,
    index: Option<Vec<u8>>,
) -> Result<String, JsValue> {
    let mut pieces = match index {
        Some(data) => Pieces::load(&data).map_err(err)?,
        None => Pieces::default(),
    };
    let (keep_code, keep_index) = (method(&sink, "code")?, method(&sink, "index")?);
    let bytes = |data: &[u8]| {
        let arr = Uint8Array::new_with_length(data.len() as u32);
        arr.copy_from(data);
        arr
    };
    let (mut inst, what) = if code {
        let (inst, progs) = open(size, read, &extra, &progress)?;
        let module = web_module(&progs, &progress)?;
        keep_code.call1(&sink, &bytes(&module))?;
        let what = format!(
            ", {} functions as WebAssembly ({:.1} MB)",
            progs[0].functions.len(),
            module.len() as f64 / 1e6
        );
        (inst, what)
    } else {
        tell(&progress, "identify", 0.0, 1.0);
        (open_install(size, &read, &extra)?, String::new())
    };

    let (_, files) = inst.plan();
    let mut js = JsSink {
        dir: method(&sink, "dir")?,
        begin: method(&sink, "begin")?,
        write: method(&sink, "write")?,
        end: method(&sink, "end")?,
        sink: sink.clone(),
        progress: progress.clone(),
        written: 0,
        last: 0,
        total: files.iter().map(|f| f.1 as f64).sum(),
    };
    let dir = language_dir(inst.language());
    let to = &mut Cutter::new(&mut pieces, &mut js);
    inst.files(&mut Placed { to, dir }).map_err(err)?;
    {
        use rc_convert::rc_media::Sink as _;
        let table = pieces.table();
        js.begin(rc_convert::pieces::FILE, table.len() as u64)
            .and_then(|()| js.write(table.as_bytes()))
            .and_then(|()| js.end())
            .map_err(|e| err(e.to_string()))?;
    }
    keep_index.call1(&sink, &bytes(&pieces.save()))?;
    tell(&progress, "package", js.total, js.total);
    Ok(format!(
        "{} ({}): {} files{what}",
        inst.manifest.game.title,
        inst.variant,
        files.len(),
    ))
}

/// The main program of an install whose files `read(name)` gives.
fn main_program(read: &mut dyn FnMut(&str) -> Option<Vec<u8>>) -> Result<Program, JsValue> {
    let ms = manifests().map_err(err)?;
    let (game, variant, progs) = rc_convert::lift::lift_install(&ms, read).map_err(err)?;
    let main = ms
        .iter()
        .find(|m| m.game.id == game)
        .and_then(|m| {
            m.binaries.iter().find(|b| {
                matches!(b.role, rc_convert::rc_manifest::Role::Main)
                    && b.variants.contains(&variant)
            })
        })
        .map(|b| b.name.to_ascii_lowercase());
    let (mut main, others): (Vec<Program>, Vec<Program>) = progs
        .into_iter()
        .partition(|p| Some(p.exe.to_ascii_lowercase()) == main);
    main.extend(others);
    main.into_iter()
        .next()
        .ok_or_else(|| err("no program to compile".into()))
}

/// The files of a store as its `info.json` lists them, read by `read(path, offset, length)`.
struct Store {
    files: Vec<(String, u64)>,
    read: Function,
}

impl Store {
    fn part(&self, path: &str, at: u64, len: u64) -> Result<Vec<u8>, JsValue> {
        let v = self.read.call3(
            &JsValue::NULL,
            &JsValue::from_str(path),
            &JsValue::from_f64(at as f64),
            &JsValue::from_f64(len as f64),
        )?;
        let data = Uint8Array::new(&v).to_vec();
        if data.len() as u64 != len {
            return Err(err(format!("{path}: short read")));
        }
        Ok(data)
    }

    /// The whole file `path` (in any case), if there is one. Not one made of pieces.
    fn whole(&self, path: &str) -> Option<Vec<u8>> {
        let path = path.replace('\\', "/");
        let (p, n) = self
            .files
            .iter()
            .find(|f| f.0.eq_ignore_ascii_case(&path))?;
        self.part(p, 0, *n).ok()
    }
}

/// A package of a store's game, with all its languages, for the shell template `template`, handed
/// out through `output(chunk)`. `dirs` and `files` (`[[path, size]...]`) are the store's below
/// `game/`, `read(path, offset, length)` gives their bytes. `progress(stage, done, total)` hears
/// `lift`, `compile` and `package`. Returns a line describing the result.
#[wasm_bindgen]
pub fn package_store(
    dirs: Vec<String>,
    files: js_sys::Array,
    read: Function,
    template: Vec<u8>,
    progress: Function,
    output: Function,
) -> Result<String, JsValue> {
    let tpl = rc_convert::template(&template).map_err(err)?;
    let files = files
        .iter()
        .map(|f| {
            let path = Reflect::get_u32(&f, 0)?.as_string();
            let size = Reflect::get_u32(&f, 1)?.as_f64();
            let path = path.ok_or_else(|| err("a file without a name".into()))?;
            Ok((path, size.unwrap_or(0.0) as u64))
        })
        .collect::<Result<Vec<_>, JsValue>>()?;
    let store = Store { files, read };
    let list = store
        .whole(rc_convert::install::LANGUAGES_FILE)
        .ok_or_else(|| err("the store lists no languages".into()))?;
    let list = String::from_utf8_lossy(&list).into_owned();
    let languages: Vec<(&str, &str)> = list.lines().filter_map(|l| l.split_once(' ')).collect();
    // Each code once, by the first language that runs it; one program in memory at a time.
    let mut codes: Vec<(&str, &str)> = Vec::new();
    for (language, code) in &languages {
        if !codes.iter().any(|c| c.0 == *code) {
            codes.push((code, language));
        }
    }
    let (mut blobs, mut parts, mut functions) = (Vec::new(), Vec::new(), 0);
    let mut made = 0.0;
    let steps = (codes.len() * tpl.targets.len()) as f64;
    for (code, language) in &codes {
        tell(&progress, "lift", made, steps);
        let dir = language_dir(language);
        let p = main_program(&mut |name| store.whole(&format!("{dir}{name}")))?;
        functions += p.functions.len();
        let all = p.functions.len() as f64;
        for &t in &tpl.targets {
            let (before, mut done) = (made, 0);
            let name = code.to_string();
            compile_for(&tpl, t, name, &p, &mut blobs, &mut parts, &mut |k| {
                done += k;
                if done.is_multiple_of(200) {
                    let at = (before + done as f64 / all) / steps;
                    tell(
                        &progress,
                        "compile",
                        (at * all * steps).floor(),
                        all * steps,
                    );
                }
            })?;
            made += 1.0;
        }
    }
    if !parts.is_empty() {
        blobs = one_code(parts).map_err(err)?;
    }
    tell(&progress, "compile", 1.0, 1.0);

    let game: f64 = store.files.iter().map(|f| f.1 as f64).sum();
    let listing = (dirs, store.files.clone());
    let (mut written, mut last) = (0u64, 0u64);
    let mut w = rc_convert::package(
        JsWriter {
            output,
            buf: Vec::with_capacity(9 << 20),
        },
        &tpl,
        &blobs,
        Some(&listing),
        &mut |sink| {
            let failed = |e: rc_convert::rc_media::Error| e.to_string();
            for d in &listing.0 {
                sink.dir(d).map_err(failed)?;
            }
            for (path, size) in &store.files {
                sink.begin(path, *size).map_err(failed)?;
                let mut at = 0;
                while at < *size {
                    let n = BLOCK.min(*size - at);
                    let data = store.part(path, at, n).map_err(|e| format!("{e:?}"))?;
                    sink.write(&data).map_err(failed)?;
                    at += n;
                }
                sink.end().map_err(failed)?;
            }
            Ok(())
        },
        None,
        &mut |k| {
            written += k;
            if written - last >= 4 << 20 {
                last = written;
                tell(&progress, "package", written as f64, game);
            }
        },
    )
    .map_err(err)?;
    w.flush().map_err(|e| err(e.to_string()))?;
    tell(&progress, "package", game, game);
    let names: Vec<&str> = languages.iter().map(|l| l.0).collect();
    let targets: Vec<&str> = tpl.targets.iter().map(|t| t.name()).collect();
    Ok(format!(
        "{} ({}): {} files, {functions} functions for {}",
        manifests()
            .map_err(err)?
            .first()
            .map_or("", |m| &m.game.title),
        names.join(", "),
        listing.1.len(),
        targets.join(" and ")
    ))
}

/// The version of the game code the converter makes for the browser: when a stored game's
/// differs, its code is compiled again (`recompile_web`).
#[wasm_bindgen]
pub fn code_version() -> String {
    env!("RC_CODE_VERSION").to_string()
}

/// Compile the game's code for the browser again from its stored files: `file(name)` returns a
/// file of its language's folder (any case) as a Uint8Array, or null. `progress(stage, done,
/// total)` hears `lift` and `compile`. Returns the WebAssembly module.
#[wasm_bindgen]
pub fn recompile_web(file: Function, progress: Function) -> Result<Vec<u8>, JsValue> {
    let mut read = |name: &str| -> Option<Vec<u8>> {
        let v = file.call1(&JsValue::NULL, &JsValue::from_str(name)).ok()?;
        if v.is_null() || v.is_undefined() {
            return None;
        }
        Some(Uint8Array::new(&v).to_vec())
    };
    tell(&progress, "lift", 0.0, 1.0);
    let program = main_program(&mut read)?;
    tell(&progress, "lift", 1.0, 1.0);
    web_module(&[program], &progress)
}

/// The version of the converter, for the page to show.
#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
