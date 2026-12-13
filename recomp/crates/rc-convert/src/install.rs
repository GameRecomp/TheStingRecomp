// SPDX-License-Identifier: MIT
//! A GOG installer or a zip of an installed copy (the Saga) as the converter reads it, from any
//! reader (in a browser: the chosen file in pieces): which game it holds, its lifted programs, and
//! its files, streamed to a sink.

use std::collections::BTreeMap;

use rc_manifest::Manifest;
use rc_media::{Archive, Entry, ReadSeek, Sink};
use std::io::Read as _;

use crate::Error;
use crate::lift::Program;

/// The file the runtime reads the installer's registry entries from (advapi32).
pub const REGISTRY_FILE: &str = "registry-install.txt";
/// The file that names the release (its variant id: "cd-de", "pl"), for the runtime's language
/// and code page.
pub const VARIANT_FILE: &str = "recomp-variant.txt";

/// Where the install keeps the variant's resource map (`games/*/game.toml`'s `resource_map`), as
/// the game project reads it.
pub const RESOURCE_MAP_FILE: &str = "resource-map.txt";

pub struct Install {
    pub installer: Box<dyn Archive>,
    pub manifest: Manifest,
    pub variant: String,
    /// The manifest's binaries found in the installer, by lower-case name.
    binaries: BTreeMap<String, Vec<u8>>,
    registry: String,
    /// Supplements given so far ([`Install::supply`]): their archives and the paths taken.
    supplements: Vec<(Box<dyn Archive>, Vec<String>)>,
    /// The CD's own files ([`Install::add_cd`]): the folders the game reads from the disc.
    cd: Option<(rc_media::iso::Iso, Vec<String>, String)>,
    /// The raw image with the CD's audio tracks ([`Install::add_audio`]): the game's music.
    audio: Option<Box<dyn ReadSeek>>,
    /// Files the installer copies from the CD (the variant's `from_cd`): where they go, their bytes.
    from_cd: Vec<(String, Vec<u8>)>,
}

/// The table of contents of the CD's audio tracks.
const TOC_FILE: &str = "cd/tracks/toc.txt";

fn track_file(t: &rc_manifest::CdAudioTrack) -> String {
    format!("cd/tracks/{:02}.wav", t.track)
}

/// Prefixes every path (the CD's files go to `cd/`).
struct Prefixed<'a>(&'a mut dyn Sink, &'a str);

impl Sink for Prefixed<'_> {
    fn dir(&mut self, _: &str) -> rc_media::Result<()> {
        Ok(())
    }
    fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
        self.0.begin(&format!("{}{path}", self.1), size)
    }
    fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
        self.0.write(data)
    }
    fn end(&mut self) -> rc_media::Result<()> {
        self.0.end()
    }
}

/// Writes the one file it is given under another path.
struct Renamed<'a>(&'a mut dyn Sink, &'a str);

impl Sink for Renamed<'_> {
    fn dir(&mut self, _: &str) -> rc_media::Result<()> {
        Ok(())
    }
    fn begin(&mut self, _: &str, size: u64) -> rc_media::Result<()> {
        self.0.begin(self.1, size)
    }
    fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
        self.0.write(data)
    }
    fn end(&mut self) -> rc_media::Result<()> {
        self.0.end()
    }
}

/// Collects selected files in memory.
struct MemSink<'a> {
    files: &'a mut BTreeMap<String, Vec<u8>>,
    current: String,
}

impl Sink for MemSink<'_> {
    fn dir(&mut self, _: &str) -> rc_media::Result<()> {
        Ok(())
    }
    fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
        self.current = path.to_ascii_lowercase();
        self.files
            .insert(self.current.clone(), Vec::with_capacity(size as usize));
        Ok(())
    }
    fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
        if let Some(f) = self.files.get_mut(&self.current) {
            f.extend_from_slice(data);
        }
        Ok(())
    }
    fn end(&mut self) -> rc_media::Result<()> {
        Ok(())
    }
}

impl Install {
    /// Read the installer (or zip) and identify its game: the manifests' binaries are unpacked into
    /// memory and hashed.
    pub fn open(reader: Box<dyn ReadSeek>, ms: &[Manifest]) -> Result<Install, Error> {
        Self::open_with(reader, Vec::new(), ms)
    }

    /// [`Install::open`] for an installer whose data is in external slices (`setup_….exe` and
    /// its `-1.bin`, …), given in slice order.
    pub fn open_with(
        reader: Box<dyn ReadSeek>,
        slices: Vec<Box<dyn ReadSeek>>,
        ms: &[Manifest],
    ) -> Result<Install, Error> {
        let (_, mut installer) =
            rc_media::open_readers(reader, slices).map_err(|e| e.to_string())?;
        let names: std::collections::BTreeSet<String> = ms
            .iter()
            .flat_map(|m| m.binaries.iter().map(|b| b.name.to_ascii_lowercase()))
            .collect();
        let mut binaries = BTreeMap::new();
        let select = |e: &Entry| names.contains(&e.path.to_ascii_lowercase());
        installer
            .extract_to(
                &mut MemSink {
                    files: &mut binaries,
                    current: String::new(),
                },
                &select,
            )
            .map_err(|e| e.to_string())?;
        let (m, variant) = crate::lift::identify(ms, &mut |name| {
            binaries.get(&name.to_ascii_lowercase()).cloned()
        })
        .ok_or("this installer holds none of the games the converter knows")?;
        let registry = rc_media::registry_file(installer.registry());
        Ok(Install {
            manifest: m.clone(),
            variant,
            installer,
            binaries,
            registry,
            supplements: Vec::new(),
            cd: None,
            audio: None,
            from_cd: Vec::new(),
        })
    }

    /// The variant's language (`de`, `en`).
    pub fn language(&self) -> &str {
        self.variant_entry().map_or("", |v| v.language.as_str())
    }

    fn is_lifted(&self, name: &str) -> bool {
        self.manifest.binaries.iter().any(|b| {
            b.treatment == rc_manifest::Treatment::Lift && b.name.eq_ignore_ascii_case(name)
        })
    }

    /// The variant's manifest entry.
    fn variant_entry(&self) -> Option<&rc_manifest::Variant> {
        self.manifest.variants.iter().find(|v| v.id == self.variant)
    }

    /// The media each supplement needs (the caller downloads them and hands their readers to
    /// [`Install::supply`], in this order).
    pub fn supplements_needed(&self) -> Vec<Vec<rc_manifest::Media>> {
        self.variant_entry()
            .map(|v| v.supplements.iter().map(|s| s.media.clone()).collect())
            .unwrap_or_default()
    }

    /// Paths (lower case) a supplement provides instead of the medium.
    fn supplied(&self) -> Vec<String> {
        self.variant_entry()
            .map(|v| {
                v.supplements
                    .iter()
                    .flat_map(|s| s.files.iter().map(|f| f.path.to_ascii_lowercase()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Supplement `index`'s media, in the manifest's order: its files replace or add to the
    /// medium's, and a binary among them is the one lifted.
    pub fn supply(
        &mut self,
        index: usize,
        mut readers: Vec<Box<dyn ReadSeek>>,
    ) -> Result<(), Error> {
        let Some(sup) = self
            .variant_entry()
            .and_then(|v| v.supplements.get(index))
            .cloned()
        else {
            return Err(format!("no supplement {index}"));
        };
        if readers.is_empty() {
            return Err("a supplement needs its media".into());
        }
        let mut ar: Box<dyn Archive> = if sup.media[0].kind == rc_manifest::MediaKind::Iscab {
            let mut hdr = Vec::new();
            readers[0]
                .read_to_end(&mut hdr)
                .map_err(|e| e.to_string())?;
            let vols = readers.drain(1..).map(Some).collect();
            Box::new(rc_media::iscab::Cabinet::open_volumes(&hdr, vols).map_err(|e| e.to_string())?)
        } else if sup.media[0].kind == rc_manifest::MediaKind::Packed {
            // A packed CD (a zip, 7z or tar of its image): the image, read as the medium.
            let image = rc_media::packed::unpack(readers)
                .map_err(|e| e.to_string())?
                .ok_or("a packed supplement holds no CD image")?;
            rc_media::open_readers(Box::new(image.reader()), Vec::new())
                .map_err(|e| e.to_string())?
                .1
        } else {
            let first = readers.remove(0);
            rc_media::open_readers(first, readers)
                .map_err(|e| e.to_string())?
                .1
        };
        let paths: Vec<String> = sup
            .files
            .iter()
            .map(|f| f.path.to_ascii_lowercase())
            .collect();
        // Binaries among them (the English variant's executable) go to the lifter.
        let names: std::collections::BTreeSet<String> = self
            .manifest
            .binaries
            .iter()
            .map(|b| b.name.to_ascii_lowercase())
            .collect();
        let mut found = BTreeMap::new();
        let select = |e: &Entry| {
            let p = e.path.to_ascii_lowercase();
            paths.contains(&p) && names.contains(&p)
        };
        ar.extract_to(
            &mut MemSink {
                files: &mut found,
                current: String::new(),
            },
            &select,
        )
        .map_err(|e| e.to_string())?;
        for (name, data) in found {
            let want = sup
                .files
                .iter()
                .find(|f| f.path.eq_ignore_ascii_case(&name));
            if want.is_some_and(|f| rc_manifest::sha256_hex(&data) != f.sha256) {
                return Err(format!(
                    "{name}: the supplied file differs from the manifest's"
                ));
            }
            self.binaries.insert(name, data);
        }
        self.supplements.push((ar, paths));
        Ok(())
    }

    /// The CD image itself (the medium again, read as ISO 9660): the folders the game reads from
    /// its disc (`cd_dirs`) go to `cd/`, with the disc's label.
    pub fn add_cd(&mut self, reader: Box<dyn ReadSeek>) -> Result<(), Error> {
        let supplied = self.supplied();
        let wanted: Vec<rc_manifest::CopyFile> = self
            .manifest
            .variants
            .iter()
            .flat_map(|v| v.from_cd.iter().cloned())
            // Not what a supplement gave: an executable inside a copy protection lies there on the
            // discs whose releases run on another's.
            .filter(|c| !supplied.contains(&c.to.to_ascii_lowercase()))
            .collect();
        let has_dirs = self.variant_entry().is_some_and(|v| !v.cd_dirs.is_empty());
        if wanted.is_empty() && !has_dirs {
            return Ok(());
        }
        let mut iso = rc_media::open_cd_files(reader).map_err(|e| e.to_string())?;
        // Files an installer copies from the CD (any variant's: the executable among them tells
        // which variant this is, the installer's own files did not).
        if !wanted.is_empty() {
            let names: std::collections::BTreeSet<String> = self
                .manifest
                .binaries
                .iter()
                .map(|b| b.name.to_ascii_lowercase())
                .collect();
            for c in &wanted {
                let Some(i) = iso.find(&c.from) else {
                    continue;
                };
                let data = iso.read_entry(i).map_err(|e| e.to_string())?;
                let name =
                    c.to.rsplit('/')
                        .next()
                        .unwrap_or(&c.to)
                        .to_ascii_lowercase();
                if names.contains(&name) {
                    self.binaries.insert(name, data.clone());
                }
                self.from_cd.push((c.to.clone(), data));
            }
            let binaries = &self.binaries;
            if let Some((_, v)) =
                crate::lift::identify(std::slice::from_ref(&self.manifest), &mut |n| {
                    binaries.get(&n.to_ascii_lowercase()).cloned()
                })
            {
                self.variant = v;
            }
            let mine: Vec<String> = self
                .variant_entry()
                .map(|v| v.from_cd.iter().map(|c| c.to.clone()).collect())
                .unwrap_or_default();
            self.from_cd.retain(|(to, _)| mine.contains(to));
        }
        let dirs = self
            .variant_entry()
            .map(|v| v.cd_dirs.clone())
            .unwrap_or_default();
        if !dirs.is_empty() {
            let label = iso.volume_id().to_string();
            self.cd = Some((iso, dirs, label));
        }
        Ok(())
    }

    /// The CD image again: its audio tracks, where the manifest has them (`cd_audio`), go to
    /// `cd/tracks/NN.wav` with their table of contents, which the runtime's CD drive plays.
    pub fn add_audio(&mut self, reader: Box<dyn ReadSeek>) -> Result<(), Error> {
        let tracks = self.tracks();
        let Some(end) = tracks.iter().map(|t| t.start + t.sectors).max() else {
            return Ok(());
        };
        let mut raw = rc_media::raw_image(reader).map_err(|e| e.to_string())?;
        let len = raw.seek(std::io::SeekFrom::End(0));
        if len.map_err(|e| e.to_string())? < end * rc_media::cue::SECTOR {
            return Err("the CD image ends before its audio tracks do".into());
        }
        self.audio = Some(raw);
        Ok(())
    }

    fn tracks(&self) -> Vec<rc_manifest::CdAudioTrack> {
        self.variant_entry()
            .map(|v| v.cd_audio.clone())
            .unwrap_or_default()
    }

    /// The audio tracks' files with their sizes, and the table of contents (a line a track: its
    /// number, LBA and sectors).
    fn audio_files(&self) -> (Vec<(String, u64)>, String) {
        let tracks = match self.audio {
            Some(_) => self.tracks(),
            None => Vec::new(),
        };
        let size = |sectors: u64| {
            rc_media::cue::wav_header(sectors).len() as u64 + sectors * rc_media::cue::SECTOR
        };
        let files = tracks.iter().map(|t| (track_file(t), size(t.sectors)));
        let toc = tracks
            .iter()
            .map(|t| format!("{} {} {}\n", t.track, t.lba, t.sectors))
            .collect();
        (files.collect(), toc)
    }

    /// The audio tracks into `sink`.
    fn write_audio(&mut self, sink: &mut dyn Sink) -> Result<(), Error> {
        let (files, toc) = self.audio_files();
        let tracks = self.tracks();
        let Some(raw) = &mut self.audio else {
            return Ok(());
        };
        let err = |e: rc_media::Error| e.to_string();
        let io = |e: std::io::Error| e.to_string();
        let mut buf = vec![0u8; 1 << 20];
        for (t, (path, size)) in tracks.iter().zip(files) {
            sink.begin(&path, size).map_err(err)?;
            sink.write(&rc_media::cue::wav_header(t.sectors))
                .map_err(err)?;
            raw.seek(std::io::SeekFrom::Start(t.start * rc_media::cue::SECTOR))
                .map_err(io)?;
            let mut left = t.sectors * rc_media::cue::SECTOR;
            while left > 0 {
                let n = buf.len().min(left as usize);
                raw.read_exact(&mut buf[..n]).map_err(io)?;
                sink.write(&buf[..n]).map_err(err)?;
                left -= n as u64;
            }
            sink.end().map_err(err)?;
        }
        sink.begin(TOC_FILE, toc.len() as u64).map_err(err)?;
        sink.write(toc.as_bytes()).map_err(err)?;
        sink.end().map_err(err)
    }

    fn in_cd_dirs(dirs: &[String], path: &str) -> bool {
        let top = path.split('/').next().unwrap_or("");
        dirs.iter().any(|d| d.eq_ignore_ascii_case(top))
    }

    /// The game's lifted programs (the main one first).
    pub fn programs(&self, ms: &[Manifest]) -> Result<Vec<Program>, Error> {
        let (_, _, mut progs) = crate::lift::lift_install(ms, &mut |name| {
            self.binaries.get(&name.to_ascii_lowercase()).cloned()
        })?;
        let main = self
            .manifest
            .binaries
            .iter()
            .find(|b| {
                matches!(b.role, rc_manifest::Role::Main) && b.variants.contains(&self.variant)
            })
            .map(|b| b.name.to_ascii_lowercase());
        progs.sort_by_key(|p| Some(p.exe.to_ascii_lowercase()) != main);
        Ok(progs)
    }

    /// Files of the installer written once more under another name: the variant's `keep`
    /// (a file a supplement replaces, kept as well) and `copies`: (from, to, size).
    fn renamed(&self) -> Vec<(String, String, u64)> {
        let Some(v) = self.variant_entry() else {
            return Vec::new();
        };
        let pairs: Vec<(&str, &str)> = v
            .keep
            .iter()
            .map(|k| (k.path.as_str(), k.as_path.as_str()))
            .chain(v.copies.iter().map(|c| (c.from.as_str(), c.to.as_str())))
            .collect();
        let entries = self.installer.entries();
        pairs
            .into_iter()
            .filter_map(|(from, to)| {
                let e = entries.iter().find(|e| e.path.eq_ignore_ascii_case(from))?;
                Some((e.path.clone(), to.to_string(), e.size))
            })
            .collect()
    }

    /// The variant's resource map as the runtime reads it (`resource-map.txt`), if it has one.
    fn resource_map(&self) -> Option<String> {
        let v = self.variant_entry()?;
        (!v.resource_map.is_empty()).then(|| {
            v.resource_map
                .iter()
                .map(|r| format!("{} {} {}\n", r.type_name(), r.from, r.to))
                .collect()
        })
    }

    /// The installer's files that a later one of the same path replaces (the path in lower case and
    /// the size): InstallShield's own libraries are in the Polish installer twice, empty at first.
    fn replaced(&self) -> std::collections::BTreeSet<(String, u64)> {
        let mut last: BTreeMap<String, u64> = BTreeMap::new();
        let mut out = std::collections::BTreeSet::new();
        for e in self.installer.entries() {
            let path = e.path.to_ascii_lowercase();
            if let Some(size) = last.insert(path.clone(), e.size)
                && size != e.size
            {
                out.insert((path, size));
            }
        }
        out
    }

    /// The game's directories and files (path, size) as [`Install::files`] writes them.
    pub fn plan(&self) -> (Vec<String>, Vec<(String, u64)>) {
        let dirs = self.dirs();
        let (supplied, replaced) = (self.supplied(), self.replaced());
        let mut files: Vec<(String, u64)> = self
            .installer
            .entries()
            .iter()
            .filter(|e| !supplied.contains(&e.path.to_ascii_lowercase()))
            .filter(|e| !replaced.contains(&(e.path.to_ascii_lowercase(), e.size)))
            .map(|e| (e.path.clone(), e.size))
            .collect();
        for (ar, paths) in &self.supplements {
            files.extend(
                ar.entries()
                    .iter()
                    .filter(|e| paths.contains(&e.path.to_ascii_lowercase()))
                    .map(|e| (e.path.clone(), e.size)),
            );
        }
        if let Some((iso, cd_dirs, label)) = &self.cd {
            files.extend(
                iso.entries()
                    .iter()
                    .filter(|e| Self::in_cd_dirs(cd_dirs, &e.path))
                    .map(|e| (format!("cd/{}", e.path), e.size)),
            );
            files.push(("cd/volume-label.txt".into(), label.len() as u64 + 1));
        }
        let (tracks, toc) = self.audio_files();
        if !tracks.is_empty() {
            files.extend(tracks);
            files.push((TOC_FILE.into(), toc.len() as u64));
        }
        for (_, to, size) in self.renamed() {
            files.push((to, size));
        }
        for (to, data) in &self.from_cd {
            files.push((to.clone(), data.len() as u64));
        }
        if let Some(map) = self.resource_map() {
            files.push((RESOURCE_MAP_FILE.into(), map.len() as u64));
        }
        if !self.registry.is_empty() {
            files.push((REGISTRY_FILE.into(), self.registry.len() as u64));
        }
        files.push((VARIANT_FILE.into(), self.variant.len() as u64));
        (dirs, files)
    }

    /// Every directory the files need, and those the installer creates.
    fn dirs(&self) -> Vec<String> {
        let mut dirs: std::collections::BTreeSet<String> =
            self.installer.directories().iter().cloned().collect();
        let mut add = |path: &str| {
            let mut p = path;
            while let Some(cut) = p.rfind('/') {
                p = &p[..cut];
                dirs.insert(p.to_string());
            }
        };
        for e in self.installer.entries() {
            add(&e.path);
        }
        for (ar, paths) in &self.supplements {
            for e in ar
                .entries()
                .iter()
                .filter(|e| paths.contains(&e.path.to_ascii_lowercase()))
            {
                add(&e.path);
            }
        }
        if let Some((iso, cd_dirs, _)) = &self.cd {
            for e in iso
                .entries()
                .iter()
                .filter(|e| Self::in_cd_dirs(cd_dirs, &e.path))
            {
                add(&format!("cd/{}", e.path));
            }
            add("cd/x");
        }
        if self.audio.is_some() {
            add(TOC_FILE);
        }
        dirs.into_iter().collect()
    }

    /// The game's files into `sink`: the directories, the installer's files, then the registry
    /// entries the runtime reads (`registry-install.txt`) and the release's name
    /// (`recomp-variant.txt`).
    pub fn files(&mut self, sink: &mut dyn Sink) -> Result<(), Error> {
        let err = |e: rc_media::Error| e.to_string();
        for d in self.dirs() {
            sink.dir(&d).map_err(err)?;
        }
        let (supplied, replaced) = (self.supplied(), self.replaced());
        self.installer
            .extract_to(&mut NoDirs(sink), &|e| {
                let path = e.path.to_ascii_lowercase();
                !supplied.contains(&path) && !replaced.contains(&(path, e.size))
            })
            .map_err(err)?;
        for (ar, paths) in &mut self.supplements {
            let paths = paths.clone();
            ar.extract_to(&mut NoDirs(sink), &|e| {
                paths.contains(&e.path.to_ascii_lowercase())
            })
            .map_err(err)?;
        }
        if let Some((iso, cd_dirs, label)) = &mut self.cd {
            let dirs = cd_dirs.clone();
            iso.extract_to(&mut Prefixed(sink, "cd/"), &|e| {
                Self::in_cd_dirs(&dirs, &e.path)
            })
            .map_err(err)?;
            let text = format!("{label}\n");
            sink.begin("cd/volume-label.txt", text.len() as u64)
                .map_err(err)?;
            sink.write(text.as_bytes()).map_err(err)?;
            sink.end().map_err(err)?;
        }
        self.write_audio(sink)?;
        for (to, data) in &self.from_cd {
            sink.begin(to, data.len() as u64).map_err(err)?;
            sink.write(data).map_err(err)?;
            sink.end().map_err(err)?;
        }
        for (from, to, _) in self.renamed() {
            self.installer
                .extract_to(&mut Renamed(sink, &to), &|e| e.path == from)
                .map_err(err)?;
        }
        if let Some(map) = self.resource_map() {
            sink.begin(RESOURCE_MAP_FILE, map.len() as u64)
                .map_err(err)?;
            sink.write(map.as_bytes()).map_err(err)?;
            sink.end().map_err(err)?;
        }
        if !self.registry.is_empty() {
            sink.begin(REGISTRY_FILE, self.registry.len() as u64)
                .map_err(err)?;
            sink.write(self.registry.as_bytes()).map_err(err)?;
            sink.end().map_err(err)?;
        }
        sink.begin(VARIANT_FILE, self.variant.len() as u64)
            .map_err(err)?;
        sink.write(self.variant.as_bytes()).map_err(err)?;
        sink.end().map_err(err)?;
        Ok(())
    }
}

/// In a package of several languages ([`Multi`]): a line for each, the language and the name of
/// its executable's native code (`code-<target>-<name>.bin`).
pub const LANGUAGES_FILE: &str = "recomp-languages.txt";
/// Where the files are that several languages have in common.
const SHARED_DIR: &str = "shared/";

/// Where a language's install is in a package of several.
pub fn language_dir(language: &str) -> String {
    format!("lang/{language}/")
}

/// Several languages of a game in one package. Each is an install of its own, with its own
/// executable, below [`language_dir`]; the large files some of them have in common (sounds, music,
/// the world of two releases) are there once, in `shared/`, where the runtime looks last. Files
/// the program itself looks for in an install (executables, libraries, what the converter adds)
/// are never shared.
pub struct Multi {
    installs: Vec<Install>,
    /// The shared files (the path in lower case): the install they are taken from, and all that
    /// have them.
    shared: BTreeMap<String, (usize, Vec<usize>)>,
    /// The code's name for each install, and the install whose programs it is made of.
    code: Vec<(String, usize)>,
}

/// Files of at least this size are shared: a package is made of few large ones.
const SHARED_SIZE: u64 = 64 << 10;

fn may_be_shared(path: &str, size: u64) -> bool {
    size >= SHARED_SIZE
        && ![".exe", ".dll", ".res", ".txt"]
            .iter()
            .any(|e| path.ends_with(e))
}

impl Multi {
    /// The installs (with their supplements and the CD's folders), one for each language.
    pub fn new(mut installs: Vec<Install>) -> Result<Multi, Error> {
        use sha2::{Digest, Sha256};
        let mut languages = std::collections::BTreeSet::new();
        for i in &installs {
            if !languages.insert(i.language().to_string()) {
                return Err(format!("{:?} is given twice", i.language()));
            }
        }
        let code = (0..installs.len())
            .map(|k| {
                let hash = |i: &Install| {
                    let mut h = Sha256::new();
                    // Only what is lifted: English, French and Spanish run the same executable.
                    for (name, data) in i.binaries.iter().filter(|b| i.is_lifted(b.0)) {
                        h.update(name.as_bytes());
                        h.update(data);
                    }
                    h.finalize()
                };
                let mine = hash(&installs[k]);
                let first = (0..k).find(|&j| hash(&installs[j]) == mine).unwrap_or(k);
                (installs[first].language().to_string(), first)
            })
            .collect();
        // What several have at the same place with the same size, told apart by its hash.
        let mut places: BTreeMap<(String, u64), Vec<usize>> = BTreeMap::new();
        for (k, i) in installs.iter().enumerate() {
            for (path, size) in i.plan().1 {
                let path = path.to_ascii_lowercase();
                if may_be_shared(&path, size) {
                    places.entry((path, size)).or_default().push(k);
                }
            }
        }
        places.retain(|_, v| v.len() > 1);
        let mut alike: BTreeMap<String, BTreeMap<String, Vec<usize>>> = BTreeMap::new();
        for (k, i) in installs.iter_mut().enumerate() {
            let mut sink = Hashes {
                wanted: &|p, n| {
                    places
                        .get(&(p.to_string(), n))
                        .is_some_and(|v| v.contains(&k))
                },
                current: None,
                out: Vec::new(),
            };
            i.files(&mut sink)?;
            for (path, hash) in sink.out {
                alike
                    .entry(path)
                    .or_default()
                    .entry(hash)
                    .or_default()
                    .push(k);
            }
        }
        // One content a place: the one most have.
        let shared = alike
            .into_iter()
            .filter_map(|(path, by_hash)| {
                let who = by_hash.into_values().max_by_key(Vec::len)?;
                (who.len() > 1).then(|| (path, (who[0], who)))
            })
            .collect();
        Ok(Multi {
            installs,
            shared,
            code,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.installs[0].manifest
    }

    pub fn languages(&self) -> Vec<&str> {
        self.installs.iter().map(Install::language).collect()
    }

    /// The programs to compile: the name of the code, and the lifted programs.
    pub fn programs(&self, ms: &[Manifest]) -> Result<Vec<(String, Program)>, Error> {
        let mut out = Vec::new();
        for (k, (name, first)) in self.code.iter().enumerate() {
            if *first == k {
                let main = self.installs[k].programs(ms)?.into_iter().next();
                out.push((name.clone(), main.ok_or("no program to lift")?));
            }
        }
        Ok(out)
    }

    fn list(&self) -> String {
        let lines = self.installs.iter().zip(&self.code);
        lines
            .map(|(i, (code, _))| format!("{} {code}\n", i.language()))
            .collect()
    }

    /// Where a file of install `k` goes; `None`: it is there already.
    fn place(&self, k: usize, path: &str) -> Option<String> {
        match self.shared.get(&path.to_ascii_lowercase()) {
            Some((first, who)) if who.contains(&k) => {
                (*first == k).then(|| format!("{SHARED_DIR}{path}"))
            }
            _ => Some(format!(
                "{}{path}",
                language_dir(self.installs[k].language())
            )),
        }
    }

    /// The directories and files (path, size) [`Multi::files`] writes.
    pub fn plan(&self) -> (Vec<String>, Vec<(String, u64)>) {
        let (mut dirs, mut files) = (std::collections::BTreeSet::new(), Vec::new());
        let mut add = |path: &str| {
            let mut at = path;
            while let Some(cut) = at.rfind('/') {
                at = &at[..cut];
                dirs.insert(at.to_string());
            }
        };
        for (k, i) in self.installs.iter().enumerate() {
            let (own, theirs) = i.plan();
            // The folders too that all files of are shared: the game looks into them.
            for d in own {
                add(&format!("{}{d}/", language_dir(i.language())));
            }
            for (path, size) in theirs {
                if let Some(to) = self.place(k, &path) {
                    add(&to);
                    files.push((to, size));
                }
            }
        }
        files.push((LANGUAGES_FILE.into(), self.list().len() as u64));
        (dirs.into_iter().collect(), files)
    }

    /// The package's game files into `sink`: the directories, the languages' files, then
    /// [`LANGUAGES_FILE`].
    pub fn files(&mut self, sink: &mut dyn Sink) -> Result<(), Error> {
        let err = |e: rc_media::Error| e.to_string();
        for d in self.plan().0 {
            sink.dir(&d).map_err(err)?;
        }
        for k in 0..self.installs.len() {
            let places: BTreeMap<String, Option<String>> = self.installs[k]
                .plan()
                .1
                .into_iter()
                .map(|(p, _)| (p.clone(), self.place(k, &p)))
                .collect();
            self.installs[k].files(&mut Placed {
                to: sink,
                places: &places,
                writing: false,
            })?;
        }
        let list = self.list();
        sink.begin(LANGUAGES_FILE, list.len() as u64).map_err(err)?;
        sink.write(list.as_bytes()).map_err(err)?;
        sink.end().map_err(err)
    }
}

/// Takes the hashes of the files `wanted` (the path in lower case, the size).
struct Hashes<'a> {
    wanted: &'a dyn Fn(&str, u64) -> bool,
    current: Option<(String, sha2::Sha256)>,
    out: Vec<(String, String)>,
}

impl Sink for Hashes<'_> {
    fn dir(&mut self, _: &str) -> rc_media::Result<()> {
        Ok(())
    }
    fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
        let path = path.to_ascii_lowercase();
        self.current = (self.wanted)(&path, size).then(|| (path, sha2::Digest::new()));
        Ok(())
    }
    fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
        if let Some((_, h)) = &mut self.current {
            sha2::Digest::update(h, data);
        }
        Ok(())
    }
    fn end(&mut self) -> rc_media::Result<()> {
        if let Some((path, h)) = self.current.take() {
            let hash = sha2::Digest::finalize(h);
            self.out
                .push((path, hash.iter().map(|b| format!("{b:02x}")).collect()));
        }
        Ok(())
    }
}

/// Puts each file where `places` says, and leaves out those it has no place for.
struct Placed<'a> {
    to: &'a mut dyn Sink,
    places: &'a BTreeMap<String, Option<String>>,
    writing: bool,
}

impl Sink for Placed<'_> {
    fn dir(&mut self, _: &str) -> rc_media::Result<()> {
        Ok(())
    }
    fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
        let place = self.places.get(path).and_then(Option::as_ref);
        self.writing = place.is_some();
        place.map_or(Ok(()), |p| self.to.begin(p, size))
    }
    fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
        if self.writing {
            self.to.write(data)?;
        }
        Ok(())
    }
    fn end(&mut self) -> rc_media::Result<()> {
        if self.writing {
            self.to.end()?;
        }
        Ok(())
    }
}

/// A sink that has had its directories already.
struct NoDirs<'a>(&'a mut dyn Sink);

impl Sink for NoDirs<'_> {
    fn dir(&mut self, _: &str) -> rc_media::Result<()> {
        Ok(())
    }
    fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
        self.0.begin(path, size)
    }
    fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
        self.0.write(data)
    }
    fn end(&mut self) -> rc_media::Result<()> {
        self.0.end()
    }
}
