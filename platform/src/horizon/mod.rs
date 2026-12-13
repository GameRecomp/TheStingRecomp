// SPDX-License-Identifier: MIT
//! The Nintendo Switch (Horizon; homebrew on libnx and devkitA64's newlib), all of it here: what
//! Rust's std and its crates ask of the C library that newlib and libnx lack, the program's start
//! (its user directory, its log, the package's RomFS), and the Bevy host that takes the place of
//! winit, gilrs and Bevy's audio there ([`bevy_app`]: the window on libnx's `NWindow`, drawn by
//! Bevy's renderer with wgpu on OpenGL ES ([`egl`]), the controllers, the touch screen and rumble
//! ([`hid`]), the sound through audout ([`audio`])), and the CPU's clock ([`clock`]).
//!
//! std is built for the Switch from source (`tools/build-switch`): threads, files and clocks go
//! through newlib, which libnx backs with the system's threads, the SD card (`sdmc:`) and its
//! clocks.

pub mod audio;
pub mod bevy_app;
pub mod clock;
pub mod egl;
pub mod hid;

use std::ffi::{c_char, c_int, c_long, c_void};
use std::path::PathBuf;

unsafe extern "C" {
    /// libnx: fills `buf` from the kernel's random source.
    fn randomGet(buf: *mut c_void, len: usize);
    /// libnx: mounts the RomFS of the running program as `name:` (an NRO's asset section).
    fn romfsMountSelf(name: *const c_char) -> u32;
    /// newlib.
    fn dup2(old: c_int, new: c_int) -> c_int;
    /// libnx: the settings service (`set`), and the system's language from it as a language
    /// code (a tag such as `en-US` in a u64's bytes, NUL-padded).
    fn setInitialize() -> u32;
    fn setExit();
    fn setGetSystemLanguage(code: *mut u64) -> u32;
}

/// The console's system language as a tag (`de`, `en-US`, `nl`).
pub fn system_language() -> Option<String> {
    let mut code = 0u64;
    // SAFETY: plain calls into libnx; the service is opened and closed again around the query.
    let r = unsafe {
        let r = setInitialize();
        if r != 0 {
            return None;
        }
        let r = setGetSystemLanguage(&mut code);
        setExit();
        r
    };
    if r != 0 {
        return None;
    }
    let bytes = code.to_le_bytes();
    let tag: Vec<u8> = bytes.iter().copied().take_while(|&b| b != 0).collect();
    String::from_utf8(tag).ok().filter(|t| !t.is_empty())
}

/// std's random numbers (the keys of `HashMap`): the kernel's.
///
/// # Safety
///
/// `buf` points to `len` writable bytes (std's caller guarantees it).
#[no_mangle]
pub unsafe extern "C" fn getrandom(buf: *mut c_void, len: usize, _flags: u32) -> isize {
    // SAFETY: the caller's buffer, as above.
    unsafe { randomGet(buf, len) };
    len as isize
}

/// The `getrandom` crate's random numbers (versions 0.3 and 0.4, both built with
/// `--cfg getrandom_backend="custom"` by `tools/build-switch`): the kernel's. Both declare this
/// function returning `Result<(), getrandom::Error>`, an error being a non-zero `i32`; never an
/// error here.
///
/// # Safety
///
/// `dest` points to `len` writable bytes (the crate's caller guarantees it).
#[no_mangle]
pub unsafe fn __getrandom_v03_custom(
    dest: *mut u8,
    len: usize,
) -> Result<(), std::num::NonZeroI32> {
    // SAFETY: the caller's buffer, as above.
    unsafe { randomGet(dest.cast(), len) };
    Ok(())
}

/// What std asks `sysconf` for: the page size and the cores (homebrew runs on cores 0 to 2; the
/// fourth is the system's). newlib's numbers.
#[no_mangle]
pub extern "C" fn sysconf(name: c_int) -> c_long {
    const SC_PAGESIZE: c_int = 8;
    const SC_NPROCESSORS_CONF: c_int = 9;
    const SC_NPROCESSORS_ONLN: c_int = 10;
    match name {
        SC_PAGESIZE => 0x1000,
        SC_NPROCESSORS_CONF | SC_NPROCESSORS_ONLN => 3,
        _ => -1,
    }
}

/// The user directory: settings, saved games and the log, on the SD card.
pub const USER_DIR: &str = "sdmc:/switch/thestingrecomp";

/// The user directory as a path.
pub fn user_dir() -> PathBuf {
    PathBuf::from(USER_DIR)
}

/// The package's files: the converter put the game's files (`game/`) and the licences into the
/// program's RomFS, mounted by [`start`].
pub const PACKAGE_DIR: &str = "romfs:/";

/// Before anything else: the user directory made, the output (stdout and stderr) written to
/// `log.txt` there (homebrew has no console), the package's RomFS mounted as `romfs:`, the
/// environment from `env.txt`.
pub fn start() {
    use std::os::fd::IntoRawFd;
    let _ = std::fs::create_dir_all(USER_DIR);
    if let Ok(log) = std::fs::File::create(format!("{USER_DIR}/log.txt")) {
        let fd = log.into_raw_fd();
        // SAFETY: newlib's dup2 on a descriptor this program owns, kept open for good.
        unsafe {
            dup2(fd, 1);
            dup2(fd, 2);
        }
    }
    // SAFETY: a NUL-terminated name; libnx keeps the mount until the program ends.
    let r = unsafe { romfsMountSelf(c"romfs".as_ptr()) };
    if r != 0 {
        eprintln!("switch: no RomFS in this program (result {r:#x})");
    }
    environment();
    clock::boost();
    // Bevy's asset reader looks for the program's folder, which Horizon cannot tell
    // (`current_exe`): the package's RomFS (no Bevy asset is loaded from it).
    if std::env::var_os("BEVY_ASSET_ROOT").is_none() {
        // SAFETY: before any other thread starts, nothing reads the environment meanwhile.
        unsafe { std::env::set_var("BEVY_ASSET_ROOT", PACKAGE_DIR) };
    }
}

/// The homebrew menu starts a program without an environment: `env.txt` in the user directory
/// gives it one, a `NAME=value` a line (the run-time options of docs/DEVELOPMENT.md: `RC_TRACE`,
/// `RC_INPUT`, …; `#` begins a comment).
fn environment() {
    let Ok(text) = std::fs::read_to_string(format!("{USER_DIR}/env.txt")) else {
        return;
    };
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') {
            continue;
        }
        if let Some((name, value)) = line.split_once('=') {
            eprintln!("switch: {name}={value} (env.txt)");
            // SAFETY: before any other thread starts, nothing reads the environment meanwhile.
            unsafe { std::env::set_var(name.trim(), value.trim()) };
        }
    }
}
