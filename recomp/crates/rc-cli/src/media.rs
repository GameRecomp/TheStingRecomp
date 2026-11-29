// SPDX-License-Identifier: MIT
//! `recomp list` and `recomp extract`.

use rc_manifest::{Manifest, Treatment};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

pub fn list(paths: &[PathBuf]) -> Result<ExitCode, String> {
    let [media] = paths else {
        return Err("list needs exactly one MEDIA".into());
    };
    let (kind, ar) = rc_media::open(media).map_err(|e| format!("{}: {e}", media.display()))?;
    let mut total = 0u64;
    for e in ar.entries() {
        println!("{:>12}  {}", e.size, e.path);
        total += e.size;
    }
    println!("{kind}: {} files, {total} bytes", ar.entries().len());
    Ok(ExitCode::SUCCESS)
}

/// The manifest variant a medium belongs to, by SHA-256.
pub(crate) fn find_variant<'a>(ms: &'a [Manifest], sha: &str) -> Option<(&'a Manifest, &'a str)> {
    ms.iter().find_map(|m| {
        m.variants
            .iter()
            .find(|v| v.media.iter().any(|md| md.sha256 == sha))
            .map(|v| (m, v.id.as_str()))
    })
}

pub(crate) fn is_empty_dir(p: &Path) -> bool {
    fs::read_dir(p)
        .map(|mut d| d.next().is_none())
        .unwrap_or(true)
}

/// Find `name` (ASCII case-insensitive) directly in `dir` or one level below.
fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        for e in fs::read_dir(&d).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() && depth < 1 {
                stack.push((p, depth + 1));
            } else if e.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
                return Some(p);
            }
        }
    }
    None
}

/// What the installer writes into the registry (GOG: settings, Cultures 2's serial), as
/// `registry-install.txt` in the unpacked folder, where the runtime reads it before the player's
/// own registry.
fn write_registry(ar: &dyn rc_media::Archive, dest: &Path) -> Result<(), String> {
    let reg = rc_media::registry_file(ar.registry());
    if !reg.is_empty() {
        let path = dest.join("registry-install.txt");
        fs::write(&path, reg).map_err(|e| format!("{}: {e}", path.display()))?;
        println!("installer registry entries → {}", path.display());
    }
    Ok(())
}

/// The same for a folder unpacked before (only the setup header is read).
/// `recomp-variant.txt`: which release this is (several share an executable), for the runtime's
/// language and code page, as the converter writes it.
fn write_variant(dest: &Path, variant: &str) -> Result<(), String> {
    let path = dest.join(rc_convert::install::VARIANT_FILE);
    fs::write(&path, variant).map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn write_installer_registry(media: &Path, dest: &Path) -> Result<(), String> {
    if dest.join("registry-install.txt").exists() {
        return Ok(());
    }
    let (_, ar) = rc_media::open(media).map_err(|e| format!("{}: {e}", media.display()))?;
    write_registry(ar.as_ref(), dest)
}

/// `recomp extract --game ID FOLDER`: unpack game `id` from one of its media in `folder` (the
/// variants in manifest order), unless `orig/<id>/` already holds an unpacked variant. Files are
/// matched by size first, so only likely candidates are hashed.
pub fn extract_game(
    games: &Path,
    id: &str,
    force: bool,
    paths: &[PathBuf],
) -> Result<ExitCode, String> {
    let [folder] = paths else {
        return Err("extract --game needs exactly one FOLDER".into());
    };
    let ms = rc_manifest::load_dir(games).map_err(|e| e.to_string())?;
    let m = ms
        .iter()
        .find(|m| m.game.id == id)
        .ok_or_else(|| format!("no game {id:?} in {}", games.display()))?;
    let orig = games
        .parent()
        .unwrap_or(Path::new("."))
        .join("orig")
        .join(id);
    if !force {
        if let Some(v) = m
            .variants
            .iter()
            .find(|v| orig.join(&v.id).is_dir() && !is_empty_dir(&orig.join(&v.id)))
        {
            println!("{id}: already unpacked in {}", orig.join(&v.id).display());
            return Ok(ExitCode::SUCCESS);
        }
    }
    let mut files: Vec<(PathBuf, u64)> = fs::read_dir(folder)
        .map_err(|e| format!("{}: {e}", folder.display()))?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            meta.is_file().then(|| (e.path(), meta.len()))
        })
        .collect();
    files.sort();
    for v in &m.variants {
        // The medium that is opened: the only one, the installer beside its data slices, or the
        // first of a file's parts (`extract` finds the others next to it).
        let opened: Vec<_> = v
            .media
            .iter()
            .filter(|m| {
                !matches!(
                    m.kind,
                    rc_manifest::MediaKind::Slice | rc_manifest::MediaKind::Part
                )
            })
            .collect();
        let [medium] = opened.as_slice() else {
            continue;
        };
        for (path, _) in files.iter().filter(|(_, size)| *size == medium.size) {
            let sha =
                rc_manifest::sha256_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
            if sha == medium.sha256 {
                return extract(games, None, true, std::slice::from_ref(path));
            }
        }
    }
    Err(format!(
        "{}: none of the media of {} ({id})",
        folder.display(),
        m.game.title
    ))
}

/// A file of the medium written under another name (`keep`).
fn keep_file(
    ar: &mut dyn rc_media::Archive,
    dest: &Path,
    k: &rc_manifest::Keep,
) -> Result<(), String> {
    struct Renamed<'a> {
        inner: rc_media::DirSink<'a>,
        to: &'a str,
    }
    impl rc_media::Sink for Renamed<'_> {
        fn dir(&mut self, path: &str) -> rc_media::Result<()> {
            self.inner.dir(path)
        }
        fn begin(&mut self, _path: &str, size: u64) -> rc_media::Result<()> {
            self.inner.begin(self.to, size)
        }
        fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
            self.inner.write(data)
        }
        fn end(&mut self) -> rc_media::Result<()> {
            self.inner.end()
        }
    }
    let want = k.path.to_ascii_lowercase();
    let mut sink = Renamed {
        inner: rc_media::DirSink::new(dest),
        to: &k.as_path,
    };
    let n = ar
        .extract_to(&mut sink, &|e| e.path.to_ascii_lowercase() == want)
        .map_err(|e| format!("keeping {}: {e}", k.path))?;
    if n != 1 {
        return Err(format!("{}: not on the medium, cannot keep it", k.path));
    }
    println!("kept {} as {}", k.path, k.as_path);
    Ok(())
}

/// Take a supplement's files from its media (found in `beside`, where `recomp download` puts
/// them) into `dest`, each checked by size and SHA-256.
fn extract_supplement(
    s: &rc_manifest::Supplement,
    beside: &Path,
    dest: &Path,
) -> Result<(), String> {
    let paths: Vec<PathBuf> = s.media.iter().map(|m| beside.join(&m.file)).collect();
    for (p, m) in paths.iter().zip(&s.media) {
        if !p.is_file() {
            return Err(format!(
                "{} is needed beside the medium for {} files it supplies ({}); `recomp download` fetches it",
                m.file,
                s.files.len(),
                m.url.as_deref().unwrap_or("no address")
            ));
        }
    }
    let kinds: Vec<_> = s.media.iter().map(|m| m.kind).collect();
    let mut ar: Box<dyn rc_media::Archive> = match kinds.first() {
        Some(rc_manifest::MediaKind::Iscab) => {
            let hdr = fs::read(&paths[0]).map_err(|e| format!("{}: {e}", paths[0].display()))?;
            let mut vols = Vec::new();
            for p in &paths[1..] {
                let f = fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
                vols.push(Some(
                    Box::new(std::io::BufReader::new(f)) as Box<dyn rc_media::ReadSeek>
                ));
            }
            Box::new(
                rc_media::iscab::Cabinet::open_volumes(&hdr, vols)
                    .map_err(|e| format!("{}: {e}", paths[0].display()))?,
            )
        }
        _ => {
            rc_media::open(&paths[0])
                .map_err(|e| format!("{}: {e}", paths[0].display()))?
                .1
        }
    };
    let want: Vec<String> = s
        .files
        .iter()
        .map(|f| f.path.to_ascii_lowercase())
        .collect();
    let n = ar
        .extract(dest, &|e| want.contains(&e.path.to_ascii_lowercase()))
        .map_err(|e| format!("extracting the supplement: {e}"))?;
    for f in &s.files {
        let p = find_path(dest, &f.path).ok_or_else(|| format!("{}: not supplied", f.path))?;
        let sha = rc_manifest::sha256_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let size = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        if sha != f.sha256 || size != f.size {
            return Err(format!(
                "{}: the supplied file differs from the manifest's",
                f.path
            ));
        }
    }
    println!("{n} files supplied by {} (verified)", s.media[0].file);
    Ok(())
}

/// `rel` (a `/`-separated path) below `dir`, matching each name case-insensitively.
fn find_path(dir: &Path, rel: &str) -> Option<PathBuf> {
    let mut p = dir.to_path_buf();
    for part in rel.split('/') {
        p = fs::read_dir(&p)
            .ok()?
            .filter_map(Result::ok)
            .find_map(|e| {
                e.file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(part)
                    .then(|| e.path())
            })?;
    }
    Some(p)
}

/// `recomp cue`: the audio tracks of a raw image by its cue sheet, as `cd_audio` lines for the
/// manifest.
pub fn cue(sheet: &Path, image: &Path) -> Result<ExitCode, String> {
    let text = fs::read(sheet).map_err(|e| format!("{}: {e}", sheet.display()))?;
    let tracks = rc_media::cue::parse(&String::from_utf8_lossy(&text))
        .map_err(|e| format!("{}: {e}", sheet.display()))?;
    let size = fs::metadata(image)
        .map_err(|e| format!("{}: {e}", image.display()))?
        .len();
    let audio = rc_media::cue::audio_tracks(&tracks, size)
        .map_err(|e| format!("{}: {e}", sheet.display()))?;
    println!("cd_audio = [");
    for a in &audio {
        println!(
            "  {{ track = {}, start = {}, sectors = {}, lba = {} }},",
            a.track, a.start, a.sectors, a.lba
        );
    }
    println!("]");
    Ok(ExitCode::SUCCESS)
}

/// `recomp tracks`: the audio tracks of a raw image without a cue sheet, as `cd_audio` lines.
pub fn tracks(medium: &Path) -> Result<ExitCode, String> {
    // A Nero image lists its tracks: they are taken as it lists them, in the sectors of the raw
    // image it reads as.
    {
        let mut f = std::io::BufReader::new(
            fs::File::open(medium).map_err(|e| format!("{}: {e}", medium.display()))?,
        );
        if let Some(t) = rc_media::nrg::tracks(&mut f) {
            let raw = rc_media::nrg::Nrg::new(f, &t).map_err(|e| e.to_string())?;
            println!("# from the Nero image's track list (recomp tracks)");
            println!("cd_audio = [");
            for (n, start, sectors) in raw.audio_tracks(&t) {
                println!(
                    "  {{ track = {n}, start = {start}, sectors = {sectors}, lba = {start} }},"
                );
            }
            println!("]");
            return Ok(ExitCode::SUCCESS);
        }
    }
    let mut r = rc_media::cd_reader(medium).map_err(|e| format!("{}: {e}", medium.display()))?;
    let audio = rc_media::cue::guess_audio_tracks(&mut *r, 60)
        .map_err(|e| format!("{}: {e}", medium.display()))?;
    println!("# worked out from the image's silences (recomp tracks): no cue sheet is archived");
    println!("cd_audio = [");
    for a in &audio {
        println!(
            "  {{ track = {}, start = {}, sectors = {}, lba = {} }},",
            a.track, a.start, a.sectors, a.lba
        );
    }
    println!("]");
    Ok(ExitCode::SUCCESS)
}

/// The audio tracks of the medium's raw image, each as `dest/tracks/NN.wav`, and their table of
/// contents as `dest/tracks/toc.txt` (a line a track: number, LBA, sectors).
fn copy_cd_audio(
    media: &Path,
    dest: &Path,
    tracks: &[rc_manifest::CdAudioTrack],
) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let dir = dest.join("tracks");
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // The image (taken out of a packed medium first).
    let mut f = rc_media::cd_reader(media).map_err(|e| format!("{}: {e}", media.display()))?;
    let len = f
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("{}: {e}", media.display()))?;
    let mut toc = String::new();
    let mut buf = vec![0u8; 1 << 20];
    for t in tracks {
        let (start, bytes) = (
            t.start * rc_media::cue::SECTOR,
            t.sectors * rc_media::cue::SECTOR,
        );
        if start + bytes > len {
            return Err(format!(
                "{}: track {} lies outside the image",
                media.display(),
                t.track
            ));
        }
        let path = dir.join(format!("{:02}.wav", t.track));
        let mut out = std::io::BufWriter::new(
            fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?,
        );
        let io = |e: std::io::Error| format!("{}: {e}", path.display());
        out.write_all(&rc_media::cue::wav_header(t.sectors))
            .map_err(io)?;
        f.seek(SeekFrom::Start(start)).map_err(io)?;
        let mut left = bytes;
        while left > 0 {
            let n = buf.len().min(left as usize);
            f.read_exact(&mut buf[..n]).map_err(io)?;
            out.write_all(&buf[..n]).map_err(io)?;
            left -= n as u64;
        }
        out.flush().map_err(io)?;
        toc.push_str(&format!("{} {} {}\n", t.track, t.lba, t.sectors));
    }
    fs::write(dir.join("toc.txt"), toc).map_err(|e| format!("{}: {e}", dir.display()))?;
    println!("{} audio tracks → {}", tracks.len(), dir.display());
    Ok(())
}

/// The folders a game reads from its CD at run time, copied from the image into `dest`, and the
/// disc's label into `dest/volume-label.txt`.
fn copy_cd_dirs(media: &Path, dest: &Path, dirs: &[String]) -> Result<(), String> {
    use rc_media::Archive as _;
    let r = rc_media::cd_reader(media).map_err(|e| format!("{}: {e}", media.display()))?;
    let mut iso = rc_media::open_cd_files(r).map_err(|e| format!("{}: {e}", media.display()))?;
    let wanted = |path: &str| {
        let top = path.split('/').next().unwrap_or("");
        dirs.iter().any(|d| d.eq_ignore_ascii_case(top))
    };
    let n = iso
        .extract(dest, &|e| wanted(&e.path))
        .map_err(|e| format!("copying the CD's files: {e}"))?;
    fs::write(
        dest.join("volume-label.txt"),
        format!("{}\n", iso.volume_id()),
    )
    .map_err(|e| format!("{}: {e}", dest.display()))?;
    println!(
        "{n} files of the CD ({}) → {}",
        dirs.join(", "),
        dest.display()
    );
    Ok(())
}

/// Files an installer copies from the CD itself (the variant's `from_cd`), into the install.
fn copy_from_cd(media: &Path, dest: &Path, files: &[rc_manifest::CopyFile]) -> Result<(), String> {
    let r = rc_media::cd_reader(media).map_err(|e| format!("{}: {e}", media.display()))?;
    let mut iso = rc_media::open_cd_files(r).map_err(|e| format!("{}: {e}", media.display()))?;
    for c in files {
        let i = iso
            .find(&c.from)
            .ok_or_else(|| format!("{}: not on the CD", c.from))?;
        let data = iso.read_entry(i).map_err(|e| format!("{}: {e}", c.from))?;
        let to = dest.join(rc_media::safe_relative(&c.to).map_err(|e| e.to_string())?);
        if let Some(d) = to.parent() {
            fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        fs::write(&to, data).map_err(|e| format!("{}: {e}", to.display()))?;
        println!("{} from the CD → {}", c.from, c.to);
    }
    Ok(())
}

pub fn extract(
    games: &Path,
    dest: Option<&Path>,
    force: bool,
    paths: &[PathBuf],
) -> Result<ExitCode, String> {
    let [media] = paths else {
        return Err("extract needs exactly one MEDIA".into());
    };
    let ms = rc_manifest::load_dir(games).map_err(|e| e.to_string())?;
    let t0 = Instant::now();
    let sha = rc_manifest::sha256_file(media).map_err(|e| format!("{}: {e}", media.display()))?;
    let variant = find_variant(&ms, &sha);

    let dest = match (dest, variant) {
        (Some(d), _) => d.to_path_buf(),
        (None, Some((m, v))) => games
            .parent()
            .unwrap_or(Path::new("."))
            .join("orig")
            .join(&m.game.id)
            .join(v),
        (None, None) => {
            return Err(format!(
                "{} is not in any manifest (unsupported build); pass --dest to unpack it anyway",
                media.display()
            ))
        }
    };
    if !force && dest.exists() && !is_empty_dir(&dest) {
        // Unpacked before: add what newer versions write besides the files (the installer's
        // registry entries, e.g. Cultures 2's serial), but leave the files alone.
        let had = dest.join("registry-install.txt").exists();
        write_installer_registry(media, &dest)?;
        if let Some((_, v)) = variant {
            write_variant(&dest, v)?;
        }
        if had || !dest.join("registry-install.txt").exists() {
            println!(
                "{}: already unpacked, nothing to add (--force unpacks again)",
                dest.display()
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;

    match variant {
        Some((m, v)) => println!("{}: {}/{v} ({})", media.display(), m.game.id, m.game.title),
        None => println!("{}: not in any manifest", media.display()),
    }
    let (kind, mut ar) = rc_media::open(media).map_err(|e| format!("{}: {e}", media.display()))?;
    println!("{kind}, {} files → {}", ar.entries().len(), dest.display());
    // Files a supplement supplies are not taken from this medium (it lacks them or holds them
    // damaged).
    let supplied: Vec<String> = variant
        .and_then(|(m, v)| m.variants.iter().find(|x| x.id == v))
        .map(|var| {
            var.supplements
                .iter()
                .flat_map(|s| s.files.iter().map(|f| f.path.to_ascii_lowercase()))
                .collect()
        })
        .unwrap_or_default();
    let n = ar
        .extract(&dest, &|e| !supplied.contains(&e.path.to_ascii_lowercase()))
        .map_err(|e| format!("extracting {}: {e}", media.display()))?;
    if let Some((m, v)) = variant {
        if let Some(var) = m.variants.iter().find(|x| x.id == v) {
            for k in &var.keep {
                keep_file(ar.as_mut(), &dest, k)?;
            }
            let beside = media.parent().unwrap_or(Path::new("."));
            for s in &var.supplements {
                extract_supplement(s, beside, &dest)?;
            }
            if !var.resource_map.is_empty() {
                let text: String = var
                    .resource_map
                    .iter()
                    .map(|r| format!("{} {} {}\n", r.type_name(), r.from, r.to))
                    .collect();
                let p = dest.join("resource-map.txt");
                fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
            }
            for c in &var.copies {
                let from = find_path(&dest, &c.from)
                    .ok_or_else(|| format!("{}: not in the install, cannot copy it", c.from))?;
                let to = dest.join(rc_media::safe_relative(&c.to).map_err(|e| e.to_string())?);
                fs::copy(&from, &to).map_err(|e| format!("{}: {e}", to.display()))?;
                println!("copied {} → {}", c.from, c.to);
            }
        }
    }
    println!("{n} files written in {:.1}s", t0.elapsed().as_secs_f64());
    if let Some((m, v)) = variant {
        if let Some(var) = m.variants.iter().find(|x| x.id == v) {
            if !var.cd_audio.is_empty() {
                copy_cd_audio(media, &dest.join("cd"), &var.cd_audio)?;
            }
            if !var.cd_dirs.is_empty() {
                copy_cd_dirs(media, &dest.join("cd"), &var.cd_dirs)?;
            }
            if !var.from_cd.is_empty() {
                copy_from_cd(media, &dest, &var.from_cd)?;
            }
        }
    }
    write_registry(ar.as_ref(), &dest)?;
    if let Some((_, v)) = variant {
        write_variant(&dest, v)?;
    }

    let Some((m, v)) = variant else {
        return Ok(ExitCode::SUCCESS);
    };
    // Verify every binary the manifest pins for this variant.
    let mut bad = 0;
    for b in m
        .binaries
        .iter()
        .filter(|b| b.variants.iter().any(|x| x == v))
    {
        let status = match find_file(&dest, &b.name) {
            None if b.treatment == Treatment::Ignore => continue,
            None => {
                bad += 1;
                "MISSING".to_string()
            }
            Some(p) => match rc_manifest::sha256_file(&p) {
                Ok(h) if h == b.sha256 => "ok".to_string(),
                // A binary the game does not use, replaced by a supplement (the English CD's
                // SecuROM executable by the cover CD's plain one).
                Ok(_) if b.treatment == Treatment::Ignore => "replaced".to_string(),
                Ok(h) => {
                    bad += 1;
                    format!("MISMATCH ({})", &h[..16])
                }
                Err(e) => {
                    bad += 1;
                    format!("unreadable: {e}")
                }
            },
        };
        println!(
            "  {:<20} {:<12} {status}",
            b.name,
            format!("{:?}", b.role).to_lowercase()
        );
    }
    if bad > 0 {
        eprintln!("{bad} pinned binaries missing or different");
        return Ok(ExitCode::from(1));
    }
    println!("all pinned binaries verified");
    Ok(ExitCode::SUCCESS)
}
