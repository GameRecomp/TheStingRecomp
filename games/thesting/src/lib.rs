// SPDX-License-Identifier: MIT
//! TheSting shell: finds the install (`--game-dir`, `$RC_GAME_DIR`), checks the executable
//! against the lifted builds' hashes, maps it (restored from its UPX packing) into guest memory
//! and runs its entry point on the runtime.
//!
//! `--check` lists the imports the HLE layer does not implement yet, without running the game.
//!
//! A library, so that Android can load it (`libthesting.so`, tools/build-android, entered at
//! [`android_main`]); `src/main.rs` is the desktop program around [`main`].

mod languages;
mod patches;
mod saves;
#[cfg(all(target_os = "horizon", feature = "window"))]
mod switch;

use rc_platform::window::State;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

// The shards hold the lifted functions; naming them links them in.
#[cfg(feature = "lifted")]
mod shards {
    use thesting_shard_00 as _;
    use thesting_shard_01 as _;
    use thesting_shard_02 as _;
    use thesting_shard_03 as _;
    use thesting_shard_04 as _;
    use thesting_shard_05 as _;
    use thesting_shard_06 as _;
    use thesting_shard_07 as _;
    use thesting_shard_08 as _;
    use thesting_shard_09 as _;
    use thesting_shard_10 as _;
    use thesting_shard_11 as _;
    use thesting_shard_12 as _;
    use thesting_shard_13 as _;
    use thesting_shard_14 as _;
    use thesting_shard_15 as _;
    use thesting_shard_16 as _;
    use thesting_shard_17 as _;
    use thesting_shard_18 as _;
    use thesting_shard_19 as _;
    use thesting_shard_20 as _;
    use thesting_shard_21 as _;
    use thesting_shard_22 as _;
    use thesting_shard_23 as _;
    use thesting_shard_24 as _;
    use thesting_shard_25 as _;
    use thesting_shard_26 as _;
    use thesting_shard_27 as _;
    use thesting_shard_28 as _;
    use thesting_shard_29 as _;
    use thesting_shard_30 as _;
    use thesting_shard_31 as _;
    use thesting_shard_32 as _;
    use thesting_shard_33 as _;
    use thesting_shard_34 as _;
    use thesting_shard_35 as _;
    use thesting_shard_36 as _;
    use thesting_shard_37 as _;
    use thesting_shard_38 as _;
    use thesting_shard_39 as _;
    use thesting_shard_40 as _;
    use thesting_shard_41 as _;
    use thesting_shard_42 as _;
    use thesting_shard_43 as _;
    use thesting_shard_44 as _;
    use thesting_shard_45 as _;
    use thesting_shard_46 as _;
    use thesting_shard_47 as _;
    use thesting_shard_48 as _;
    use thesting_shard_49 as _;
    use thesting_shard_50 as _;
    use thesting_shard_51 as _;
    use thesting_shard_52 as _;
    use thesting_shard_53 as _;
    use thesting_shard_54 as _;
    use thesting_shard_55 as _;
    use thesting_shard_56 as _;
    use thesting_shard_57 as _;
    use thesting_shard_58 as _;
    use thesting_shard_59 as _;
    use thesting_shard_60 as _;
    use thesting_shard_61 as _;
    use thesting_shard_62 as _;
    use thesting_shard_63 as _;
}

#[allow(clippy::all)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/generated.rs"));
}

/// The game's executable: the German release names it `Clou2.exe`, the Hungarian `nagybalhe.exe`,
/// the Russian `VaBank.exe`, the others `Sting.exe`
/// (docs/TARGETS.md).
pub const EXE_NAMES: [&str; 4] = ["Clou2.exe", "Sting.exe", "nagybalhe.exe", "VaBank.exe"];

/// The DLLs shipped with the game that are lifted (game.toml), mapped before the executable:
/// MSVCIRT first, which MFC does not need, then MFC.
pub const LIFTED_DLLS: [&str; 2] = ["MSVCIRT.DLL", "MFC42.DLL"];

struct Args {
    game_dir: Option<PathBuf>,
    check: bool,
    headless: bool,
}

fn args() -> Args {
    let mut a = Args {
        game_dir: std::env::var_os("RC_GAME_DIR").map(PathBuf::from),
        check: false,
        headless: std::env::var_os("RC_HEADLESS").is_some(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.as_str() {
            "--game-dir" => a.game_dir = it.next().map(PathBuf::from),
            "--check" => a.check = true,
            "--headless" => a.headless = true,
            _ => {}
        }
    }
    a
}

/// The file in `dir` whose name matches `name` case-insensitively.
fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .find_map(|e| {
            e.file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(name)
                .then(|| e.path())
        })
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(rc_have_generated)]
fn lifted() -> &'static [&'static rc_runtime::lifted::GeneratedBinary] {
    generated::set::SET.binaries
}

#[cfg(not(rc_have_generated))]
fn lifted() -> &'static [&'static rc_runtime::lifted::GeneratedBinary] {
    &[]
}

/// A converter package's `data/`: beside this program, on Android unpacked from the app's
/// assets, on the Switch the program's RomFS.
fn data_dir() -> Option<PathBuf> {
    #[cfg(all(target_os = "android", feature = "window"))]
    return rc_platform::android::bundled_data();
    #[cfg(all(target_os = "horizon", feature = "window"))]
    return Some(PathBuf::from(rc_platform::horizon::PACKAGE_DIR));
    #[cfg(not(all(any(target_os = "android", target_os = "horizon"), feature = "window")))]
    std::env::current_exe()
        .ok()?
        .parent()
        .map(|d| d.join("data"))
}

/// The room for the game's code in a program that holds it itself (iOS, the Switch): that of all
/// the releases for ARM64 takes 71 MiB (`rc_emit_native::link_programs`). Together with the program's own code it has to stay
/// below 128 MiB, as far as a call reaches.
#[cfg(any(target_os = "ios", target_os = "horizon"))]
const CODE_SECTION_SIZE: usize = 80 << 20;

/// iOS runs only code the program was signed with: the converter writes the game's code into
/// this section of the program (`rc_runtime::native::section_blob` has its layout), and a
/// sideloading tool signs the program with it. Zeros in the shell, page aligned
/// (`CODE_SECTION_SIZE`).
#[cfg(target_os = "ios")]
#[repr(C, align(16384))]
struct CodeSection([u8; CODE_SECTION_SIZE]);

#[cfg(target_os = "ios")]
#[used]
#[link_section = "__TEXT,__rcode,regular,pure_instructions"]
static CODE_SECTION: CodeSection = CodeSection([0; CODE_SECTION_SIZE]);

/// Loads the game's code the converter put into the program (iOS, the Switch), if any.
fn code_in_program(exe: &str) -> Option<Result<rc_runtime::native::Loaded, String>> {
    #[cfg(target_os = "horizon")]
    return rc_runtime::native::load_section(switch::code_section(), exe);
    #[cfg(target_os = "ios")]
    {
        // Read through a volatile pointer: the compiler sees zeros in the static, the program
        // file holds what the converter wrote.
        let section: &'static [u8] = {
            let p = std::ptr::addr_of!(CODE_SECTION.0);
            // SAFETY: the static lives for the program; reading it is all that happens.
            unsafe { &*std::ptr::read_volatile(&p) }
        };
        rc_runtime::native::load_section(section, exe)
    }
    #[cfg(not(any(target_os = "ios", target_os = "horizon")))]
    {
        let _ = exe;
        None
    }
}

/// The native code `recomp lift --native host` left in the source tree for the executable with
/// this hash (`generated/thesting/native/<binary>/`): only in a build without the lifted Rust,
/// which runs where it was built.
#[cfg(not(feature = "lifted"))]
fn developed_code(target: &str, sha: &str) -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../generated/thesting/native");
    std::fs::read_dir(root)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|d| std::fs::read_to_string(d.join("program.sha256")).is_ok_and(|s| s.trim() == sha))
        .map(|d| d.join(format!("code-{target}.bin")))
        .filter(|p| p.is_file())
}

#[cfg(feature = "lifted")]
fn developed_code(_target: &str, _sha: &str) -> Option<PathBuf> {
    None
}

/// Where the lifted code comes from: compiled in (Rust) or a native blob (a converter package's,
/// or the one compiled for development).
enum Code {
    Rust(&'static rc_runtime::lifted::GeneratedBinary),
    Native,
}

fn run(a: &Args) -> Result<ExitCode, String> {
    // In a converter package the game's files are in data/game beside the program.
    let packaged = data_dir().map(|d| d.join("game")).filter(|d| d.is_dir());
    let Some(dir) = a.game_dir.clone().or(packaged) else {
        return Err(
            "usage: thesting --game-dir DIR [--check] [--headless] (see docs/DEVELOPMENT.md)"
                .into(),
        );
    };
    // Of a package of several languages the one to run.
    let place = languages::find(&dir);
    let dir = &place.dir;
    let (exe_name, exe_path) = EXE_NAMES
        .iter()
        .find_map(|n| find(dir, n).map(|p| (*n, p)))
        .ok_or_else(|| format!("{}: no {}", dir.display(), EXE_NAMES.join(" or ")))?;
    // What the executable's code is called in a package.
    let exe_lower = (place.code.clone()).unwrap_or_else(|| exe_name.to_ascii_lowercase());
    let exe = std::fs::read(&exe_path).map_err(|e| format!("{}: {e}", exe_path.display()))?;
    let sha = sha256_hex(&exe);
    let built_in = lifted().iter().find(|b| b.sha256 == sha);
    let in_program = built_in.map_or_else(|| code_in_program(&exe_lower), |_| None);
    let code = match (built_in, in_program) {
        (Some(b), _) => Code::Rust(b),
        (None, Some(loaded)) => {
            // An iOS or Switch package: the code in the program itself.
            let l = loaded.map_err(|e| format!("the program's code: {e}"))?;
            eprintln!(
                "thesting: native code in the program, {} functions (modules {})",
                l.functions,
                l.modules.join(", ")
            );
            Code::Native
        }
        // The Switch maps no code at run time: a program without code in it (the shell) has none.
        #[cfg(target_os = "horizon")]
        (None, None) => {
            return Err(format!(
                "{}: no game code in this program: convert the game with `recomp convert --system switch`",
                exe_path.display()
            ))
        }
        #[cfg(not(target_os = "horizon"))]
        (None, None) => {
            // A package: data/code-<target>-<exe>.bin beside the program. A build without the
            // lifted Rust: what `recomp lift --native host` compiled.
            let target =
                rc_runtime::native::target_name().ok_or("no native code for this machine")?;
            let packaged = data_dir()
                .map(|d| d.join(format!("code-{target}-{exe_lower}.bin")))
                .filter(|p| p.is_file());
            let load = if packaged.is_some() {
                rc_runtime::native::load
            } else {
                rc_runtime::native::load_described
            };
            let blob_path = packaged
                .or_else(|| developed_code(target, &sha))
                .ok_or_else(|| {
                    format!(
                        "{}: no lifted code for this build ({}): run `recomp lift{}`, or use a converter package",
                        exe_path.display(),
                        &sha[..16],
                        if cfg!(feature = "lifted") { "" } else { " --native host" }
                    )
                })?;
            let blob =
                std::fs::read(&blob_path).map_err(|e| format!("{}: {e}", blob_path.display()))?;
            let l = load(&blob).map_err(|e| format!("{}: {e}", blob_path.display()))?;
            eprintln!(
                "thesting: native code, {} functions (modules {})",
                l.functions,
                l.modules.join(", ")
            );
            Code::Native
        }
    };
    if let Code::Rust(build) = &code {
        eprintln!(
            "thesting: {} ({}), {} lifted functions",
            build.name,
            build.variant,
            build.table.len()
        );
    }

    rc_runtime::clock::init_from_env();
    let user = user_dir().map(|d| place.user.iter().fold(d, |d, l| d.join(l)));
    if let Some(d) = &user {
        let _ = std::fs::create_dir_all(d);
    }
    rc_runtime::vfs::init(dir, user);
    rc_runtime::vfs::set_exe_name(exe_name);
    rc_hle::register_all();
    patches::register(&exe);
    saves::register();
    if std::env::var("RC_TRACE").is_ok_and(|v| v.contains("imports")) {
        rc_runtime::imports::set_trace(true);
    }
    let mem = rc_runtime::mem::GuestMemory::get(u64::from(rc_runtime::mem::GUEST_TOP)).mem();
    // The lifted DLLs beside the executable first (MFC42.DLL, MSVCIRT.DLL): matched by hash (Rust), or the
    // ones a native blob holds, at the base they were lifted at (game.toml's `base`).
    let mut dlls = Vec::new();
    let dll_names: Vec<(
        String,
        Option<u32>,
        Option<&'static rc_runtime::lifted::GeneratedBinary>,
    )> = match &code {
        Code::Rust(_) => lifted()
            .iter()
            .filter(|b| !b.name.to_ascii_lowercase().ends_with(".exe"))
            .map(|b| (b.name.to_string(), Some(b.base), Some(*b)))
            .collect(),
        Code::Native => LIFTED_DLLS
            .iter()
            .map(|n| (n.to_string(), rc_runtime::native::module_base(n), None))
            .collect(),
    };
    for (name, base, b) in dll_names {
        let Some(path) = find(dir, &name) else {
            continue;
        };
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(b) = b {
            if sha256_hex(&data) != b.sha256 {
                continue;
            }
        }
        let m =
            rc_runtime::process::map(mem, &name, &data, base, &[]).map_err(|e| e.to_string())?;
        if let Some(b) = b {
            rc_runtime::dispatch::add_lifted(b.table);
        } else if !rc_runtime::dispatch::is_known(m.entry) {
            continue; // the blob does not hold this DLL's code
        }
        rc_runtime::process::add_module(m.clone());
        eprintln!("thesting: {name} at {:#010x}", m.base);
        dlls.push(m);
    }
    let image = rc_runtime::process::image_of(&exe).map_err(|e| e.to_string())?;
    let module =
        rc_runtime::process::map(mem, exe_name, &image, None, &dlls).map_err(|e| e.to_string())?;
    rc_runtime::vm::set_floor(module.base + module.size);
    if let Some(map) = find(dir, "resource-map.txt") {
        rc_hle::kernel32_mfc::set_resource_map(&std::fs::read_to_string(&map).unwrap_or_default());
    }
    // A resource donor beside the executable (the English CD's, for the French build).
    if let Some(res) = find(dir, &format!("{exe_name}.res")) {
        let data = std::fs::read(&res).map_err(|e| format!("{}: {e}", res.display()))?;
        if rc_hle::kernel32_mfc::set_resource_donor(mem, &data) {
            eprintln!("thesting: resources of {} first", res.display());
        }
    }
    rc_hle::kernel32::set_image_base(module.base);
    rc_runtime::process::add_module(module.clone());
    if let Code::Rust(build) = &code {
        rc_runtime::dispatch::add_lifted(build.table);
    }

    if a.check {
        let missing = rc_runtime::imports::missing();
        for m in &missing {
            println!("missing {m}");
        }
        println!("{} imports not implemented", missing.len());
        return Ok(if missing.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        });
    }

    rc_runtime::threads::init_main();
    let mut cpu = rc_runtime::Cpu::new(mem);
    rc_runtime::process::main_thread(&mut cpu, module.base);
    // DllMain(module, DLL_PROCESS_ATTACH, 0) of each lifted DLL, before the program starts.
    for d in &dlls {
        let ok = rc_runtime::dispatch::call_guest(&mut cpu, d.entry, &[d.base, 1, 0]);
        if ok == 0 {
            return Err(format!("{} did not initialise", d.name));
        }
    }
    rc_runtime::dispatch::dispatch(&mut cpu, module.entry);
    Ok(ExitCode::from(cpu.r[rc_runtime::cpu::EAX] as u8))
}

/// Where the game's settings and saves go: `$XDG_DATA_HOME/thestingrecomp` or the
/// platform's equivalent.
fn user_dir() -> Option<PathBuf> {
    // The Switch: on the SD card (`rc_platform::horizon::USER_DIR`).
    #[cfg(all(target_os = "horizon", feature = "window"))]
    {
        Some(rc_platform::horizon::user_dir())
    }
    #[cfg(not(all(target_os = "horizon", feature = "window")))]
    user_dir_elsewhere()
}

/// [`user_dir`] on the other systems.
#[cfg(not(all(target_os = "horizon", feature = "window")))]
fn user_dir_elsewhere() -> Option<PathBuf> {
    #[cfg(all(target_os = "android", feature = "window"))]
    let app = rc_platform::android::internal_dir();
    #[cfg(not(all(target_os = "android", feature = "window")))]
    let app: Option<PathBuf> = None;
    // iOS: the app's Documents (its container's only place to keep files that the Files app
    // shows).
    let app = app.or_else(|| {
        cfg!(target_os = "ios")
            .then(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Documents")))
            .flatten()
    });
    let base = std::env::var_os("RC_USER_DIR")
        .map(PathBuf::from)
        .or(app)
        .or_else(|| {
            if cfg!(windows) {
                std::env::var_os("APPDATA").map(PathBuf::from)
            } else {
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))
                    })
            }
        })?;
    let d = base.join("thestingrecomp");
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

/// A panic (on any thread: the game's, the window's, the renderer's) also goes to `crash.log`
/// in the user directory, with a backtrace: started from a desktop, stderr is lost.
fn crash_log() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let Some(dir) = user_dir() else {
            return;
        };
        let thread = std::thread::current();
        let text = format!(
            "TheStingRecomp {} ({} {}), thread {}:\n{info}\n\n{}\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            thread.name().unwrap_or("?"),
            std::backtrace::Backtrace::force_capture(),
        );
        if std::fs::write(dir.join("crash.log"), text).is_ok() {
            eprintln!("thesting: written to {}", dir.join("crash.log").display());
        }
    }));
}

/// The settings, and from them the window's graphics, its size and full screen, read before it
/// opens.
fn settings() {
    let Some(dir) = user_dir() else {
        return;
    };
    patches::open_settings(&dir);
    let renderer = rc_hle::config::get(patches::GRAPHICS, patches::RENDERER);
    rc_platform::render::set_opengl(renderer.is_some_and(|r| r == "opengl"));
    let size = |name: &str, default: u32| {
        let v = rc_hle::config::get(WINDOW, name).and_then(|v| v.as_u64());
        v.and_then(|v| u32::try_from(v).ok()).unwrap_or(default)
    };
    // As wide as screens are, for widescreen.
    rc_platform::window::start_as(State {
        width: size("width", 1280),
        height: size("height", 720),
        maximized: rc_hle::config::flag(WINDOW, "maximized", false),
        fullscreen: rc_hle::config::flag(WINDOW, "fullscreen", false),
    });
    rc_platform::window::on_change(|s| {
        rc_hle::config::set(WINDOW, "width", s.width);
        rc_hle::config::set(WINDOW, "height", s.height);
        rc_hle::config::set(WINDOW, "maximized", s.maximized);
        rc_hle::config::set(WINDOW, "fullscreen", s.fullscreen);
        rc_hle::config::save();
    });
}

/// The settings' section of the window: its size, and whether it is maximized or in full screen.
const WINDOW: &str = "window";

/// The application id (reverse DNS): the window's name for the desktop, as in
/// `linux/<APP_ID>.desktop` and `.metainfo.xml` (and Android's package).
pub const APP_ID: &str = "io.github.gamerecomp.thestingrecomp";

/// The program: the game in a window (or headless, see [`Args`]).
pub fn main() -> ExitCode {
    crash_log();
    settings();
    let a = args();
    #[cfg(feature = "window")]
    if !a.headless && !a.check {
        let a = Args {
            game_dir: a.game_dir.clone(),
            check: false,
            headless: false,
        };
        // As the app is called in the system's menu.
        let title = match languages::system().as_deref() {
            Some("de") => "Der Clou! 2",
            _ => "TheSting",
        };
        rc_platform::bevy_app::run(title, APP_ID, move || {
            if let Err(e) = run(&a) {
                eprintln!("thesting: {e}");
                std::process::exit(2);
            }
        });
    }
    match run(&a) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("thesting: {e}");
            ExitCode::from(2)
        }
    }
}

/// Android's entry (NativeActivity, `android.app.lib_name` = thesting): the app handle for
/// Bevy, then the program as on the desktop.
#[cfg(all(target_os = "android", feature = "window"))]
#[unsafe(no_mangle)]
pub fn android_main(app: rc_platform::android::android_activity::AndroidApp) {
    rc_platform::android::init(app);
    let _ = main();
}
