// SPDX-License-Identifier: MIT
//! Packages that run without a compiler, as TropicoRecomp's converter makes them: a shell template
//! (the game's program without lifted code, built by CI for a system) with the game's native code
//! and its files in the template's `data/` directory.
//!
//! - [`make_template`]: a shell and the targets it runs, as a template zip.
//! - [`template`]: read one.
//! - [`package`]: the template's files, `data/code-<target>-<exe>.bin` for each program and target,
//!   and the game's files under `data/game/`: a zip, an APK (Android) or an AppImage (Linux, one
//!   file holding everything: the AppImage runtime, then a SquashFS image of the program, the
//!   code and the game's files) or an IPA (iOS: the code in the program itself, [`macho`]).
//!
//! Nothing here touches the file system: the caller reads and writes, so the crate can run in a
//! browser later as TropicoRecomp's does.

pub mod apk;
pub mod install;
pub mod lift;
pub mod macho;
pub mod nro;
pub mod pieces;
pub mod squashfs;
pub mod zip;

pub use rc_emit_native;
pub use rc_manifest;
pub use rc_media;

use std::io::Write;

use rc_emit_native::Target;

pub type Error = String;

/// A game's files as they are listed before they are written: its directories, and its files
/// with their sizes (`Install::plan`, [`folder_plan`]).
pub type Listing = (Vec<String>, Vec<(String, u64)>);

/// The target names a template lists for each system (TropicoRecomp's).
pub fn default_targets(system: &str) -> Option<&'static [&'static str]> {
    match system {
        "windows" => Some(&["x86_64-windows"]),
        "windows-arm64" => Some(&["arm64-windows"]),
        "linux" => Some(&["x86_64-sysv"]),
        "linux-arm64" => Some(&["arm64-linux"]),
        "macos" => Some(&["arm64-apple", "x86_64-sysv"]),
        // iOS has Apple's ARM64 ABI too: the same code as a Mac's.
        "ios" => Some(&["arm64-apple"]),
        "android" => Some(&["arm64-linux", "x86_64-sysv"]),
        // The Switch: ARM64 with the standard calling convention, as Linux's (`nro`).
        "switch" => Some(&["arm64-linux"]),
        _ => None,
    }
}

/// How a game's packages are named: the folder (and file stem) in the zip.
pub fn stem(game: &str) -> &'static str {
    match game {
        "technomage" => "TechnoMage",
        "thesting" => "TheSting",
        "sacked" => "Sacked",
        "crazyschool" => "CrazySchool",
        _ => "Game",
    }
}

/// What a game is called on a German system, where that is another name: the app's on iOS and
/// macOS ([`app_names`]). Linux has it in the desktop entry, Android in `android/res/values-de`,
/// the Switch from `tools/build-switch`.
fn german_name(game: &str) -> Option<&'static str> {
    match game {
        "thesting" => Some("Der Clou! 2"),
        _ => None,
    }
}

/// An Apple app's name by the system's language, as files for its resources: `Info.plist`'s name
/// in `en.lproj` (for every language but German, as the development region) and the German one.
fn app_names(game: &str) -> Vec<(String, String)> {
    let Some(german) = german_name(game) else {
        return Vec::new();
    };
    [("en", stem(game)), ("de", german)]
        .map(|(language, name)| {
            (
                format!("{language}.lproj/"),
                format!("CFBundleName = \"{name}\";\nCFBundleDisplayName = \"{name}\";\n"),
            )
        })
        .into()
}

/// What an AppImage template holds besides the shell: the AppImage runtime for its machine (the
/// type2-runtime's `runtime-<arch>`), the game's icon (SVG, and a PNG of 256 pixels for
/// `.DirIcon`) and the game's desktop integration.
pub struct AppImageParts<'a> {
    pub runtime: &'a [u8],
    pub icon_svg: &'a [u8],
    pub icon_png: Option<&'a [u8]>,
    pub desktop: Option<DesktopFiles<'a>>,
}

/// A game's desktop entry and AppStream metadata (`games/<game>/linux/`), named by its
/// application id (reverse DNS). Without them a template gets a plain desktop entry named after
/// the game.
pub struct DesktopFiles<'a> {
    pub app_id: &'a str,
    pub desktop: &'a [u8],
    pub metainfo: &'a [u8],
}

/// The AppDir's files besides `AppRun` (paths relative to it, modes, contents): the desktop
/// entry (at the top, as the AppImage specification wants, and in `usr/share/applications/`),
/// with `X-AppImage-Version` the converter's version; the icon (at the top, in the hicolor theme,
/// and as `.DirIcon`); the AppStream metadata in `usr/share/metainfo/`.
fn appdir_files(game: &str, a: &AppImageParts<'_>) -> Vec<(String, u32, Vec<u8>)> {
    let version = env!("CARGO_PKG_VERSION");
    let mut files = Vec::new();
    let (id, desktop) = match &a.desktop {
        Some(d) => {
            let mut text = String::from_utf8_lossy(d.desktop).into_owned();
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("X-AppImage-Version={version}\n"));
            files.push((
                format!("usr/share/metainfo/{}.metainfo.xml", d.app_id),
                0o644,
                d.metainfo.to_vec(),
            ));
            (d.app_id.to_string(), text)
        }
        None => {
            let id = stem(game).to_ascii_lowercase();
            let text = format!(
                "[Desktop Entry]\nType=Application\nName={}\nComment={} on this computer, recompiled from your own copy\n\
                 Exec=AppRun\nIcon={id}\nCategories=Game;\nTerminal=false\nX-AppImage-Version={version}\n",
                stem(game),
                stem(game)
            );
            (id, text)
        }
    };
    files.push((format!("{id}.desktop"), 0o644, desktop.clone().into_bytes()));
    if a.desktop.is_some() {
        files.push((
            format!("usr/share/applications/{id}.desktop"),
            0o644,
            desktop.into_bytes(),
        ));
    }
    files.push((format!("{id}.svg"), 0o644, a.icon_svg.to_vec()));
    files.push((
        format!("usr/share/icons/hicolor/scalable/apps/{id}.svg"),
        0o644,
        a.icon_svg.to_vec(),
    ));
    match a.icon_png {
        Some(png) => {
            files.push((
                format!("usr/share/icons/hicolor/256x256/apps/{id}.png"),
                0o644,
                png.to_vec(),
            ));
            files.push((".DirIcon".into(), 0o644, png.to_vec()));
        }
        None => files.push((".DirIcon".into(), 0o644, a.icon_svg.to_vec())),
    }
    files
}

/// Where an AppImage template keeps the runtime (outside the AppDir).
const APPIMAGE_RUNTIME: &str = "appimage/runtime";

/// A template: the shell `shell_name` (its bytes) and the targets it runs, in `<stem>/`. With
/// `appimage` (Linux) the package becomes an AppImage: `<stem>/` is its AppDir, the shell its
/// `AppRun` (it finds `data/` beside itself), with a desktop entry and the icon. `data` are more
/// files for `data/` (the Switch's licences, which go into the package's RomFS beside `game/`).
pub fn make_template(
    game: &str,
    system: &str,
    shell_name: &str,
    shell: &[u8],
    appimage: Option<AppImageParts<'_>>,
    icons: &[(String, Vec<u8>)],
    data: &[(String, Vec<u8>)],
) -> Result<Vec<u8>, Error> {
    let targets = default_targets(system).ok_or_else(|| format!("unknown system {system:?}"))?;
    let io = |e: std::io::Error| e.to_string();
    if system == "android" {
        // The shell is an APK (tools/build-android): its entries, and assets/data/ for the code
        // and the game's files.
        let entries = zip::read_stored(shell)?;
        let mut z = zip::ZipWriter::new(Vec::new());
        for e in &entries {
            if e.is_dir {
                z.dir(&e.name).map_err(io)?;
            } else {
                z.file(&e.name, e.mode, &e.data).map_err(io)?;
            }
        }
        z.dir("assets/").map_err(io)?;
        z.dir("assets/data/").map_err(io)?;
        z.file(
            "assets/data/targets",
            0o644,
            format!("{}\n", targets.join(" ")).as_bytes(),
        )
        .map_err(io)?;
        return z.finish().map_err(io);
    }
    let root = format!("{}/", stem(game));
    let mut z = zip::ZipWriter::new(Vec::new());
    if let Some(a) = &appimage {
        if !system.starts_with("linux") {
            return Err(format!("an AppImage is for Linux, not {system}"));
        }
        z.dir("appimage/").map_err(io)?;
        z.file(APPIMAGE_RUNTIME, 0o755, a.runtime).map_err(io)?;
        z.dir(&root).map_err(io)?;
        z.file(&format!("{root}AppRun"), 0o755, shell).map_err(io)?;
        for (path, mode, data) in appdir_files(game, a) {
            z.file(&format!("{root}{path}"), mode, &data).map_err(io)?;
        }
    } else if system == "ios" {
        // An IPA: Payload/<stem>.app with the shell, its Info.plist and data/ beside it. The
        // shell must have the section the code goes into.
        if macho::find_section(shell, macho::SEGMENT, macho::SECTION).is_none() {
            return Err("an iOS shell needs its code section (__TEXT,__rcode)".into());
        }
        let app = format!("Payload/{}.app/", stem(game));
        z.dir("Payload/").map_err(io)?;
        z.dir(&app).map_err(io)?;
        z.file(
            &format!("{app}Info.plist"),
            0o644,
            ios_info_plist(game, shell_name, !icons.is_empty()).as_bytes(),
        )
        .map_err(io)?;
        for (dir, names) in app_names(game) {
            z.dir(&format!("{app}{dir}")).map_err(io)?;
            z.file(
                &format!("{app}{dir}InfoPlist.strings"),
                0o644,
                names.as_bytes(),
            )
            .map_err(io)?;
        }
        // (Packed: its code section is empty.)
        z.file_packed(&format!("{app}{shell_name}"), 0o755, shell)
            .map_err(io)?;
        for (name, png) in icons {
            z.file(&format!("{app}{name}"), 0o644, png).map_err(io)?;
        }
        return finish_data(z, &app, targets, data);
    } else if system == "switch" {
        // The homebrew program (`.nro`) with its code section, data/ beside it in the template;
        // the package is the program alone, data/ in its RomFS (`nro`).
        nro::code_space(shell)?;
        if !shell_name.to_ascii_lowercase().ends_with(".nro") {
            return Err(format!("{shell_name}: a Switch shell is a .nro"));
        }
        z.dir(&root).map_err(io)?;
        z.file_packed(&format!("{root}{shell_name}"), 0o644, shell)
            .map_err(io)?;
    } else if system == "macos" {
        // An app bundle: the shell in Contents/MacOS/, data/ beside it (where it looks).
        let app = format!("{}.app/", stem(game));
        z.dir(&app).map_err(io)?;
        z.dir(&format!("{app}Contents/")).map_err(io)?;
        z.file(
            &format!("{app}Contents/Info.plist"),
            0o644,
            info_plist(game, shell_name).as_bytes(),
        )
        .map_err(io)?;
        let names = app_names(game);
        if !names.is_empty() {
            z.dir(&format!("{app}Contents/Resources/")).map_err(io)?;
        }
        for (dir, names) in names {
            let dir = format!("{app}Contents/Resources/{dir}");
            z.dir(&dir).map_err(io)?;
            z.file(&format!("{dir}InfoPlist.strings"), 0o644, names.as_bytes())
                .map_err(io)?;
        }
        let macos = format!("{app}Contents/MacOS/");
        z.dir(&macos).map_err(io)?;
        z.file(&format!("{macos}{shell_name}"), 0o755, shell)
            .map_err(io)?;
        return finish_data(z, &macos, targets, data);
    } else {
        z.dir(&root).map_err(io)?;
        z.file(&format!("{root}{shell_name}"), 0o755, shell)
            .map_err(io)?;
    }
    finish_data(z, &root, targets, data)
}

/// A template's `data/` below `root`, with the targets it runs and the files `data`.
fn finish_data(
    mut z: zip::ZipWriter<Vec<u8>>,
    root: &str,
    targets: &[&str],
    data: &[(String, Vec<u8>)],
) -> Result<Vec<u8>, Error> {
    let io = |e: std::io::Error| e.to_string();
    z.dir(&format!("{root}data/")).map_err(io)?;
    for (name, bytes) in data {
        z.file(&format!("{root}data/{name}"), 0o644, bytes)
            .map_err(io)?;
    }
    z.file(
        &format!("{root}data/targets"),
        0o644,
        format!("{}\n", targets.join(" ")).as_bytes(),
    )
    .map_err(io)?;
    z.finish().map_err(io)
}

/// A macOS app bundle's `Info.plist`: the program to start and the game's name.
fn info_plist(game: &str, program: &str) -> String {
    let name = stem(game);
    let id = name.to_ascii_lowercase();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>{program}</string>
  <key>CFBundleIdentifier</key><string>io.github.gamerecomp.{id}</string>
  <key>CFBundleName</key><string>{name}</string>
  <key>CFBundleDisplayName</key><string>{name}</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSHasLocalizedDisplayName</key><true/>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.games</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#,
        version = env!("CARGO_PKG_VERSION"),
    )
}

/// The iOS app's icons (PNG, with `IOS_ICON_SIZES`' names): the iPhone's 60 points at 2x and 3x,
/// the iPad's 76 and 83.5 points at 2x.
pub const IOS_ICON_SIZES: [(&str, u32); 4] = [
    ("AppIcon60x60@2x.png", 120),
    ("AppIcon60x60@3x.png", 180),
    ("AppIcon76x76@2x~ipad.png", 152),
    ("AppIcon83.5x83.5@2x~ipad.png", 167),
];

/// An iOS app's `Info.plist`: full screen in landscape on iPhone and iPad, the saved games
/// (Documents) shown in the Files app, the icons (`IOS_ICON_SIZES`) if the template has them.
fn ios_info_plist(game: &str, program: &str, icons: bool) -> String {
    let name = stem(game);
    let id = name.to_ascii_lowercase();
    let icons = if icons {
        "  <key>CFBundleIcons</key><dict><key>CFBundlePrimaryIcon</key><dict>\
         <key>CFBundleIconFiles</key><array><string>AppIcon60x60</string></array>\
         </dict></dict>\n  <key>CFBundleIcons~ipad</key><dict><key>CFBundlePrimaryIcon</key><dict>\
         <key>CFBundleIconFiles</key><array><string>AppIcon60x60</string>\
         <string>AppIcon76x76</string><string>AppIcon83.5x83.5</string></array>\
         </dict></dict>\n"
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>{program}</string>
  <key>CFBundleIdentifier</key><string>io.github.gamerecomp.{id}</string>
  <key>CFBundleName</key><string>{name}</string>
  <key>CFBundleDisplayName</key><string>{name}</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleSupportedPlatforms</key><array><string>iPhoneOS</string></array>
  <key>LSRequiresIPhoneOS</key><true/>
  <key>MinimumOSVersion</key><string>14.0</string>
  <key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
  <key>UIRequiredDeviceCapabilities</key><array><string>arm64</string></array>
  <key>UILaunchScreen</key><dict/>
  <key>UIRequiresFullScreen</key><true/>
  <key>UIStatusBarHidden</key><true/>
  <key>UISupportedInterfaceOrientations</key><array><string>UIInterfaceOrientationLandscapeLeft</string><string>UIInterfaceOrientationLandscapeRight</string></array>
  <key>UISupportedInterfaceOrientations~ipad</key><array><string>UIInterfaceOrientationLandscapeLeft</string><string>UIInterfaceOrientationLandscapeRight</string></array>
  <key>GCSupportsControllerUserInteraction</key><true/>
  <key>GCSupportedGameControllers</key><array><dict><key>ProfileName</key><string>ExtendedGamepad</string></dict></array>
  <key>UIFileSharingEnabled</key><true/>
  <key>LSSupportsOpeningDocumentsInPlace</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.games</string>
{icons}</dict>
</plist>
"#,
        version = env!("CARGO_PKG_VERSION"),
    )
}

/// A read template.
#[derive(Debug)]
pub struct Template<'a> {
    pub entries: Vec<zip::StoredEntry<'a>>,
    /// The `data/` directory's path in the zip, ending in `/`.
    pub data: String,
    pub targets: Vec<Target>,
    /// An Android package: the output is a signed APK, its data under `assets/data/`.
    pub apk: bool,
    /// An AppImage template (it holds the runtime the package starts with).
    pub appimage: bool,
    /// An iOS template: the package is an IPA, the code goes into the program (`macho`).
    pub ios: bool,
    /// A Switch template: the package is the `.nro` alone, the code in its code section and
    /// `data/` in its RomFS (`nro`).
    pub nro: bool,
}

impl Template<'_> {
    /// Whether the game's code is written into the program itself (iOS, the
    /// Switch): `lift::one_code` makes it.
    pub fn code_in_program(&self) -> bool {
        self.ios || self.nro
    }
}

/// A target by its name in a template's `targets`.
pub fn target_named(name: &str) -> Option<Target> {
    Target::from_name(name)
}

pub fn template(bytes: &[u8]) -> Result<Template<'_>, Error> {
    let entries = zip::read_stored(bytes)?;
    let data = entries
        .iter()
        .find(|e| e.is_dir && (e.name == "data/" || e.name.ends_with("/data/")))
        .map(|e| e.name.clone())
        .ok_or("shell template: no data/ directory")?;
    let list = entries
        .iter()
        .find(|e| e.name == format!("{data}targets"))
        .ok_or("shell template: no data/targets")?;
    let targets = String::from_utf8_lossy(&list.data)
        .split_whitespace()
        .map(|t| target_named(t).ok_or_else(|| format!("shell template: target {t}")))
        .collect::<Result<Vec<_>, _>>()?;
    if targets.is_empty() {
        return Err("shell template: no targets".into());
    }
    let apk = entries.iter().any(|e| e.name == "AndroidManifest.xml");
    let appimage = entries.iter().any(|e| e.name == APPIMAGE_RUNTIME);
    let ios = data.starts_with("Payload/") && data.ends_with(".app/data/");
    let nro = nro_program(&entries, &data).is_some();
    Ok(Template {
        entries,
        data,
        targets,
        apk,
        appimage,
        ios,
        nro,
    })
}

/// A template's Switch program: the `.nro` beside its `data/`.
fn nro_program<'t, 'a>(
    entries: &'t [zip::StoredEntry<'a>],
    data: &str,
) -> Option<&'t zip::StoredEntry<'a>> {
    let root = data.strip_suffix("data/")?;
    entries.iter().find(|e| {
        !e.is_dir
            && e.name
                .strip_prefix(root)
                .is_some_and(|n| !n.contains('/') && n.to_ascii_lowercase().ends_with(".nro"))
    })
}

/// Write the package: the template's files (but `targets`), `data/code-<target>-<exe>.bin` for
/// each blob (`blobs`: target, executable's lower-case name, bytes), then the game's files under
/// `data/game/`, which `game` hands to the sink it gets (directories first, then one file after
/// the other). For an Android template the result is an APK signed with `key` (the converter's
/// built-in one if none), entries aligned as zipalign does, without directory entries, and an
/// index `files.txt` (a line per file: its size and path; directories end in `/`) that the app
/// unpacks from on its first start (rc_plat_bundled_data). `progress` hears the bytes of each
/// game file written.
///
/// For an AppImage template `plan` must list the game's files the sink will get (directories and
/// files with their sizes, as `Install::plan` gives them): the image's tables are laid out first.
#[allow(clippy::too_many_arguments)]
pub fn package<W: Write>(
    out: W,
    tpl: &Template<'_>,
    blobs: &[(Target, String, Vec<u8>)],
    plan: Option<&Listing>,
    game: &mut dyn FnMut(&mut dyn rc_media::Sink) -> Result<(), Error>,
    key: Option<&apk::ApkKey>,
    progress: &mut dyn FnMut(u64),
) -> Result<W, Error> {
    let io = |e: std::io::Error| e.to_string();
    if tpl.appimage {
        let plan = plan.ok_or("an AppImage needs the game's files listed first")?;
        return appimage(out, tpl, blobs, plan, game, progress);
    }
    if tpl.nro {
        let plan = plan.ok_or("a Switch package needs the game's files listed first")?;
        return switch(out, tpl, blobs, plan, game, progress);
    }
    if !tpl.apk {
        let mut z = zip::ZipWriter::new(out);
        write_contents(&mut z, tpl, blobs, game, 1, progress)?;
        return z.finish().map_err(io);
    }
    let builtin;
    let key = match key {
        Some(k) => k,
        None => {
            builtin = apk::ApkKey::builtin();
            &builtin
        }
    };
    let mut z = zip::ZipWriter::new(apk::Chunked::new(out));
    let list = write_contents(&mut z, tpl, blobs, game, 4, progress)?;
    z.file_aligned(&format!("{}files.txt", tpl.data), 0o644, list.as_bytes(), 4)
        .map_err(io)?;
    apk::finish(z, key).map_err(io)
}

/// A Switch package: the template's `.nro` with the code in its code section and a RomFS of the
/// template's `data/` (but `targets`) and the game's files below `game/` (`nro`).
fn switch<W: Write>(
    out: W,
    tpl: &Template<'_>,
    blobs: &[(Target, String, Vec<u8>)],
    (dirs, files): &Listing,
    game: &mut dyn FnMut(&mut dyn rc_media::Sink) -> Result<(), Error>,
    progress: &mut dyn FnMut(u64),
) -> Result<W, Error> {
    let program = nro_program(&tpl.entries, &tpl.data).ok_or("Switch template: no program")?;
    let code: Vec<(String, &[u8])> = blobs
        .iter()
        .map(|(_, exe, blob)| (exe.clone(), blob.as_slice()))
        .collect();
    let targets = format!("{}targets", tpl.data);
    let extra: Vec<(String, &[u8])> = tpl
        .entries
        .iter()
        .filter(|e| !e.is_dir && e.name != targets)
        .filter_map(|e| Some((e.name.strip_prefix(&tpl.data)?.to_string(), &e.data[..])))
        .collect();
    let mut rom_dirs: Vec<String> = dirs.iter().map(|d| format!("game/{d}")).collect();
    rom_dirs.push("game".into());
    let mut rom_files: Vec<(String, u64)> = files
        .iter()
        .map(|(p, n)| (format!("game/{p}"), *n))
        .collect();
    rom_files.extend(extra.iter().map(|(p, d)| (p.clone(), d.len() as u64)));
    let mut w = nro::NroWriter::new(out, &program.data, &code, &rom_dirs, &rom_files)?;
    for (path, data) in &extra {
        w.begin(path, data.len() as u64)?;
        w.write(data)?;
        w.end()?;
    }
    /// The game's files into the RomFS below `game/`.
    struct RomSink<'w, 'p, W: Write> {
        w: &'w mut nro::NroWriter<W>,
        progress: &'p mut dyn FnMut(u64),
    }
    fn media_err(e: Error) -> rc_media::Error {
        rc_media::Error::Io(std::io::Error::other(e))
    }
    impl<W: Write> rc_media::Sink for RomSink<'_, '_, W> {
        fn dir(&mut self, _: &str) -> rc_media::Result<()> {
            Ok(())
        }
        fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
            self.w
                .begin(&format!("game/{path}"), size)
                .map_err(media_err)
        }
        fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
            self.w.write(data).map_err(media_err)?;
            (self.progress)(data.len() as u64);
            Ok(())
        }
        fn end(&mut self) -> rc_media::Result<()> {
            self.w.end().map_err(media_err)
        }
    }
    game(&mut RomSink {
        w: &mut w,
        progress,
    })?;
    w.finish()
}

/// The game's files into the zip below `prefix`, each collected whole first (the zip writer
/// needs its size and CRC up front); the APK's index on the side.
struct ZipSink<'z, 'p, W: Write> {
    z: &'z mut zip::ZipWriter<W>,
    prefix: String,
    align: u32,
    path: String,
    data: Vec<u8>,
    list: String,
    progress: &'p mut dyn FnMut(u64),
}

fn media_err(e: std::io::Error) -> rc_media::Error {
    rc_media::Error::Io(e)
}

impl<W: Write> rc_media::Sink for ZipSink<'_, '_, W> {
    fn dir(&mut self, path: &str) -> rc_media::Result<()> {
        if self.align == 1 {
            self.z
                .dir(&format!("{}{path}/", self.prefix))
                .map_err(media_err)?;
        }
        self.list.push_str(&format!("0 game/{path}/\n"));
        Ok(())
    }
    fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
        self.path = path.to_string();
        self.data.clear();
        self.data.reserve(size as usize);
        Ok(())
    }
    fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
        self.data.extend_from_slice(data);
        Ok(())
    }
    fn end(&mut self) -> rc_media::Result<()> {
        self.z
            .file_aligned(
                &format!("{}{}", self.prefix, self.path),
                0o644,
                &self.data,
                self.align,
            )
            .map_err(media_err)?;
        self.list
            .push_str(&format!("{} game/{}\n", self.data.len(), self.path));
        (self.progress)(self.data.len() as u64);
        Ok(())
    }
}

/// The template's entries, the code and the game's files; returns the APK's index.
fn write_contents<W: Write>(
    z: &mut zip::ZipWriter<W>,
    tpl: &Template<'_>,
    blobs: &[(Target, String, Vec<u8>)],
    game: &mut dyn FnMut(&mut dyn rc_media::Sink) -> Result<(), Error>,
    align: u32,
    progress: &mut dyn FnMut(u64),
) -> Result<String, Error> {
    let io = |e: std::io::Error| e.to_string();
    let apk = align > 1;
    // iOS: the code into the program (the executable beside data/), not beside it.
    let app = tpl.data.strip_suffix("data/").unwrap_or(&tpl.data);
    let program = |e: &zip::StoredEntry<'_>| {
        tpl.ios
            && !e.is_dir
            && e.mode & 0o111 != 0
            && e.name.strip_prefix(app).is_some_and(|n| !n.contains('/'))
    };
    for e in &tpl.entries {
        if e.name == format!("{}targets", tpl.data) || (apk && e.is_dir) {
            continue;
        }
        if program(e) {
            let code: Vec<(String, &[u8])> = blobs
                .iter()
                .map(|(_, exe, blob)| (exe.clone(), blob.as_slice()))
                .collect();
            let filled = macho::fill(&e.data, &code)?;
            z.file_aligned(&e.name, e.mode, &filled, align)
                .map_err(io)?;
            continue;
        }
        if e.is_dir {
            z.dir(&e.name).map_err(io)?;
        } else {
            // Native libraries page-aligned, everything else to 4 bytes, as zipalign does.
            let a = if apk && e.name.ends_with(".so") {
                4096
            } else {
                align
            };
            z.file_aligned(&e.name, e.mode, &e.data, a).map_err(io)?;
        }
    }
    let mut list = String::new();
    for (t, exe, blob) in blobs.iter().filter(|_| !tpl.ios) {
        let name = format!("code-{}-{exe}.bin", t.name());
        z.file_aligned(&format!("{}{name}", tpl.data), 0o644, blob, align)
            .map_err(io)?;
        list.push_str(&format!("{} {name}\n", blob.len()));
    }
    let prefix = format!("{}game/", tpl.data);
    if !apk {
        z.dir(&prefix).map_err(io)?;
    }
    list.push_str("0 game/\n");
    let mut sink = ZipSink {
        z,
        prefix,
        align,
        path: String::new(),
        data: Vec::new(),
        list,
        progress,
    };
    game(&mut sink)?;
    Ok(sink.list)
}

/// The AppImage: the runtime, then a SquashFS image of the template's AppDir (its `<stem>/`, but
/// `data/targets`), the code under `data/` and the game's files under `data/game/`, the files
/// streamed straight into the image.
fn appimage<W: Write>(
    mut out: W,
    tpl: &Template<'_>,
    blobs: &[(Target, String, Vec<u8>)],
    (dirs, files): &Listing,
    game: &mut dyn FnMut(&mut dyn rc_media::Sink) -> Result<(), Error>,
    progress: &mut dyn FnMut(u64),
) -> Result<W, Error> {
    use squashfs::Node;
    use std::collections::BTreeMap;
    let io = |e: std::io::Error| e.to_string();
    let runtime = tpl
        .entries
        .iter()
        .find(|e| e.name == APPIMAGE_RUNTIME)
        .ok_or("AppImage template: no runtime")?;
    out.write_all(&runtime.data).map_err(io)?;
    // The AppDir is the folder holding data/.
    let root = tpl
        .data
        .trim_end_matches('/')
        .rsplit_once('/')
        .map_or("", |(r, _)| r);
    let root = if root.is_empty() {
        String::new()
    } else {
        format!("{root}/")
    };
    let targets = format!("{}targets", tpl.data);
    let mut tree: BTreeMap<String, Node> = BTreeMap::new();
    let add_dirs = |tree: &mut BTreeMap<String, Node>, path: &str| {
        let mut at = String::new();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            if !at.is_empty() {
                at.push('/');
            }
            at.push_str(part);
            tree.entry(at.clone()).or_insert(Node::Dir);
        }
    };
    let mut ours = Vec::new();
    for e in &tpl.entries {
        let Some(rel) = e.name.strip_prefix(&root) else {
            continue;
        };
        if e.name == targets || rel.is_empty() {
            continue;
        }
        if e.is_dir {
            add_dirs(&mut tree, rel);
        } else {
            if let Some((parent, _)) = rel.rsplit_once('/') {
                add_dirs(&mut tree, parent);
            }
            let mode = (e.mode & 0o777) as u16;
            let mode = if mode == 0 { 0o644 } else { mode };
            tree.insert(
                rel.to_string(),
                Node::File {
                    size: e.data.len() as u64,
                    mode,
                },
            );
            ours.push((rel.to_string(), &e.data[..]));
        }
    }
    add_dirs(&mut tree, "data/game");
    let code: Vec<(String, &[u8])> = blobs
        .iter()
        .map(|(t, exe, blob)| (format!("data/code-{}-{exe}.bin", t.name()), &blob[..]))
        .collect();
    for (path, blob) in &code {
        tree.insert(
            path.clone(),
            Node::File {
                size: blob.len() as u64,
                mode: 0o644,
            },
        );
    }
    for d in dirs {
        add_dirs(&mut tree, &format!("data/game/{d}"));
    }
    for (f, size) in files {
        let path = format!("data/game/{f}");
        if let Some((parent, _)) = path.rsplit_once('/') {
            add_dirs(&mut tree, parent);
        }
        tree.insert(
            path,
            Node::File {
                size: *size,
                mode: 0o644,
            },
        );
    }
    let mut sq = squashfs::SquashWriter::new(out, tree).map_err(io)?;
    for (path, data) in ours.iter().chain(code.iter()) {
        sq.file(path, data).map_err(io)?;
    }
    struct Sink<'s, 'p, W: Write> {
        sq: &'s mut squashfs::SquashWriter<W>,
        size: u64,
        progress: &'p mut dyn FnMut(u64),
    }
    impl<W: Write> rc_media::Sink for Sink<'_, '_, W> {
        fn dir(&mut self, _: &str) -> rc_media::Result<()> {
            Ok(())
        }
        fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
            self.size = size;
            self.sq
                .begin(&format!("data/game/{path}"))
                .map_err(media_err)
        }
        fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
            self.sq.write(data).map_err(media_err)
        }
        fn end(&mut self) -> rc_media::Result<()> {
            self.sq.end().map_err(media_err)?;
            (self.progress)(self.size);
            Ok(())
        }
    }
    game(&mut Sink {
        sq: &mut sq,
        size: 0,
        progress,
    })?;
    let (out, _) = sq.finish().map_err(io)?;
    Ok(out)
}

/// The game's files of an installed folder as `Install::plan` lists them: its directories and
/// its files with their sizes, relative to it.
pub fn folder_plan(root: &std::path::Path) -> Result<Listing, Error> {
    struct Plan(Vec<String>, Vec<(String, u64)>);
    impl rc_media::Sink for Plan {
        fn dir(&mut self, path: &str) -> rc_media::Result<()> {
            self.0.push(path.to_string());
            Ok(())
        }
        fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
            self.1.push((path.to_string(), size));
            Ok(())
        }
        fn write(&mut self, _: &[u8]) -> rc_media::Result<()> {
            Ok(())
        }
        fn end(&mut self) -> rc_media::Result<()> {
            Ok(())
        }
    }
    let mut p = Plan(Vec::new(), Vec::new());
    folder_files(root, &mut p)?;
    Ok((p.0, p.1))
}

/// The game's files of an installed folder into `sink`, sorted, directories first in each.
pub fn folder_files(root: &std::path::Path, sink: &mut dyn rc_media::Sink) -> Result<(), Error> {
    fn walk(root: &std::path::Path, rel: &str, sink: &mut dyn rc_media::Sink) -> Result<(), Error> {
        let dir = root.join(rel);
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            if e.path().is_dir() {
                sink.dir(&path).map_err(|e| e.to_string())?;
                walk(root, &path, sink)?;
            } else {
                let data =
                    std::fs::read(e.path()).map_err(|x| format!("{}: {x}", e.path().display()))?;
                let err = |e: rc_media::Error| e.to_string();
                sink.begin(&path, data.len() as u64).map_err(err)?;
                sink.write(&data).map_err(err)?;
                sink.end().map_err(err)?;
            }
        }
        Ok(())
    }
    walk(root, "", sink)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Switch package is the template's program alone: the code in its code section, the
    /// game's files below `game/` and the template's licences in its RomFS.
    #[test]
    fn a_switch_package_is_one_program_with_everything_inside() {
        let shell = nro::tests::program(0x4000, 0x2000);
        assert!(
            make_template("technomage", "switch", "technomage", &shell, None, &[], &[]).is_err()
        );
        assert!(
            make_template(
                "technomage",
                "switch",
                "technomage.nro",
                b"MZ",
                None,
                &[],
                &[]
            )
            .is_err()
        );
        let licences = vec![("LICENSES-Switch.txt".to_string(), b"ISC".to_vec())];
        let zip = make_template(
            "technomage",
            "switch",
            "technomage.nro",
            &shell,
            None,
            &[],
            &licences,
        )
        .unwrap();
        let t = template(&zip).unwrap();
        assert!(t.nro && !t.apk && !t.appimage && !t.ios);
        let target = t.targets[0];
        let blobs = vec![(target, "technomage.exe".to_string(), vec![5u8; 64])];
        let plan: Listing = (
            vec!["cd".to_string(), "cd/Mov".to_string()],
            vec![
                ("TechnoMage.exe".to_string(), 2),
                ("cd/Mov/Intro.bik".to_string(), 3),
            ],
        );
        let out = package(
            Vec::new(),
            &t,
            &blobs,
            Some(&plan),
            &mut |sink| {
                for (path, data) in [("cd/Mov/Intro.bik", &b"BIK"[..]), ("TechnoMage.exe", b"MZ")] {
                    sink.begin(path, data.len() as u64)
                        .map_err(|e| e.to_string())?;
                    sink.write(data).map_err(|e| e.to_string())?;
                    sink.end().map_err(|e| e.to_string())?;
                }
                Ok(())
            },
            None,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(&out[0x1000..0x1008], b"RCCODES\0");
        let rom_at = u64::from_le_bytes(out[0x4000 + 40..0x4000 + 48].try_into().unwrap()) as usize;
        let fs = &out[0x4000 + rom_at..];
        assert_eq!(nro::romfs_file(fs, "game/TechnoMage.exe"), Some(&b"MZ"[..]));
        assert_eq!(
            nro::romfs_file(fs, "game/cd/Mov/Intro.bik"),
            Some(&b"BIK"[..])
        );
        assert_eq!(
            nro::romfs_file(fs, "LICENSES-Switch.txt"),
            Some(&b"ISC"[..])
        );
    }

    #[test]
    fn an_ios_package_has_the_code_in_its_program() {
        let shell = macho::tests::program(1 << 16);
        let zip = make_template("technomage", "ios", "technomage", &shell, None, &[], &[]).unwrap();
        let t = template(&zip).unwrap();
        assert!(t.ios);
        assert_eq!(t.data, "Payload/TechnoMage.app/data/");
        assert_eq!(t.targets.len(), 1);
        let blob = vec![9u8; 3000];
        let blobs = vec![(t.targets[0], "technomage.exe".to_string(), blob.clone())];
        let out = package(
            Vec::new(),
            &t,
            &blobs,
            None,
            &mut |_| Ok(()),
            None,
            &mut |_| {},
        )
        .unwrap();
        let entries = zip::read_stored(&out).unwrap();
        assert!(!entries.iter().any(|e| e.name.contains("code-")));
        let program = entries
            .iter()
            .find(|e| e.name == "Payload/TechnoMage.app/technomage")
            .unwrap();
        let (off, _) = macho::find_section(&program.data, macho::SEGMENT, macho::SECTION).unwrap();
        assert_eq!(&program.data[off..off + 8], b"RCCODES\0");
        assert!(program.data.windows(blob.len()).any(|w| w == &blob[..]));
        // A shell without the section is no iOS shell.
        assert!(
            make_template("technomage", "ios", "technomage", b"shell", None, &[], &[]).is_err()
        );
        // With icons: in the app, named in its Info.plist.
        let icons: Vec<(String, Vec<u8>)> = IOS_ICON_SIZES
            .iter()
            .map(|(n, _)| (n.to_string(), b"png".to_vec()))
            .collect();
        let zip =
            make_template("technomage", "ios", "technomage", &shell, None, &icons, &[]).unwrap();
        let entries = zip::read_stored(&zip).unwrap();
        for (n, _) in IOS_ICON_SIZES {
            assert!(
                entries
                    .iter()
                    .any(|e| e.name == format!("Payload/TechnoMage.app/{n}"))
            );
        }
        let plist = entries
            .iter()
            .find(|e| e.name.ends_with("Info.plist"))
            .unwrap();
        let plist = String::from_utf8_lossy(&plist.data);
        assert!(plist.contains("<string>AppIcon60x60</string>"));
        assert_eq!(
            plist.matches("<dict>").count(),
            plist.matches("</dict>").count()
        );
    }

    #[test]
    fn an_apple_app_has_its_german_name() {
        let shell = macho::tests::program(1 << 16);
        for (system, shell, resources) in [
            ("ios", &shell[..], "Payload/TheSting.app/"),
            ("macos", b"shell", "TheSting.app/Contents/Resources/"),
        ] {
            let zip = make_template("thesting", system, "thesting", shell, None, &[], &[]).unwrap();
            let entries = zip::read_stored(&zip).unwrap();
            for (language, name) in [("en", "TheSting"), ("de", "Der Clou! 2")] {
                let path = format!("{resources}{language}.lproj/InfoPlist.strings");
                let file = entries.iter().find(|e| e.name == path).expect(&path);
                assert_eq!(
                    String::from_utf8_lossy(&file.data),
                    format!("CFBundleName = \"{name}\";\nCFBundleDisplayName = \"{name}\";\n")
                );
            }
        }
    }

    #[test]
    fn a_macos_template_is_an_app() {
        let zip = make_template(
            "technomage",
            "macos",
            "technomage",
            b"shell",
            None,
            &[],
            &[],
        )
        .unwrap();
        let t = template(&zip).unwrap();
        assert_eq!(t.data, "TechnoMage.app/Contents/MacOS/data/");
        assert_eq!(t.targets.len(), 2);
        let names: Vec<&str> = t.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"TechnoMage.app/Contents/Info.plist"));
        let shell = t
            .entries
            .iter()
            .find(|e| e.name == "TechnoMage.app/Contents/MacOS/technomage")
            .unwrap();
        assert_eq!(shell.mode & 0o777, 0o755);
        let plist = t
            .entries
            .iter()
            .find(|e| e.name.ends_with("Info.plist"))
            .unwrap();
        let plist = String::from_utf8_lossy(&plist.data);
        assert!(plist.contains("<key>CFBundleExecutable</key><string>technomage</string>"));
    }
}
