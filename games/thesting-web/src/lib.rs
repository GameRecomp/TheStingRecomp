// SPDX-License-Identifier: MIT
//! The TheSting player in a browser: the runtime and the HLE layer for
//! `wasm32-unknown-unknown`, driven by web/player.js.
//!
//! The page instantiates this module, then the game's code (the converter's WebAssembly
//! module, `code.wasm`), which shares this module's memory and function table and calls the
//! runtime through the helper table ([`rc_helpers`]). It hands the code's tables over
//! ([`rc_load_code`]) and runs [`rc_main`] as a JSPI `promising` export. The game's files are
//! the page's (`/game`, the user's writes in `/user`), see `rc_runtime::host`.
//!
//! Exports, all `extern "C"`:
//!
//! | export | what |
//! |---|---|
//! | `rc_alloc(n) -> ptr` | `n` bytes for the page to copy into |
//! | `rc_helpers() -> ptr` | the 11 helper table slots (u32 each) |
//! | `rc_load_code(ptr, len, table_base) -> i32` | the code module's `rc.code` section; 0 or an error |
//! | `rc_main() -> i32` | run the game (suspends); its exit code, or 2 on an error |
//! | `rc_thread_main(id)` | guest thread `id`'s body (suspends) |
//! | `rc_key(scan, vk, down)`, `rc_mouse(dx, dy)`, `rc_button(b, down)`, `rc_wheel(dz)`, `rc_scroll(dx, dy, zoom)`, `rc_cursor(x, y)`, `rc_finger(id, phase, x, y)`, `rc_touch_used(on)`, `rc_pad(buttons, x, y, rx, ry, l, r)` | input |
//! | `rc_rumble()` | the gamepads' vibration (thousandths) |
//! | `rc_mix(ptr, n)` | `n` interleaved stereo f32 samples at 44.1 kHz into `ptr` |

/// The game project's changes, as in the native shell.
#[cfg(target_family = "wasm")]
#[path = "../../thesting/src/patches.rs"]
mod patches;

/// Several languages in one store, as in a package.
#[cfg(target_family = "wasm")]
#[path = "../../thesting/src/languages.rs"]
mod languages;

/// The saved games as JSON.
#[cfg(target_family = "wasm")]
#[path = "../../thesting/src/saves.rs"]
mod saves;

#[cfg(target_family = "wasm")]
mod web {
    use rc_platform::Input;
    use rc_runtime::host;
    use std::path::Path;

    #[link(wasm_import_module = "rc_js")]
    unsafe extern "C" {
        /// A frame: RGBA8, `width * height * 4` bytes at `ptr`.
        fn present_js(ptr: *const u8, width: u32, height: u32);
        /// A frame drawn on the player's WebGL canvas (`width × height`).
        fn present_gl_js(width: u32, height: u32);
        /// The mouse cursor: RGBA8 (straight alpha) at `ptr` with its hotspot and how many of
        /// its pixels make one of the frame's (thousandths: the image may be enlarged, the frame
        /// drawn larger than the game's screen), or none (`ptr` 0).
        fn cursor_js(
            ptr: *const u8,
            width: u32,
            height: u32,
            hot_x: u32,
            hot_y: u32,
            scale_milli: u32,
        );
    }

    /// What the page was last told of the cursor: its generation and whether one is shown.
    static CURSOR: std::sync::Mutex<(u64, bool)> = std::sync::Mutex::new((0, false));

    /// The last frame's size and the game's screen it shows: the page gives positions in the
    /// frame's pixels (larger with native resolution), the game takes them in its own.
    static SHOWN: std::sync::Mutex<((u32, u32), (u32, u32))> =
        std::sync::Mutex::new(((0, 0), (0, 0)));

    fn to_game(x: i32, y: i32) -> (i32, i32) {
        let ((w, h), (gw, gh)) = *SHOWN.lock().expect("shown");
        if w == 0 || h == 0 || (w, h) == (gw, gh) {
            return (x, y);
        }
        (
            (i64::from(x) * i64::from(gw) / i64::from(w)) as i32,
            (i64::from(y) * i64::from(gh) / i64::from(h)) as i32,
        )
    }

    fn present(f: &rc_platform::Frame) {
        *SHOWN.lock().expect("shown") = ((f.width, f.height), f.game);
        if f.gpu.is_some() {
            // SAFETY: a plain call.
            unsafe { present_gl_js(f.width, f.height) }
        } else {
            // SAFETY: the frame's pixels are valid for the call.
            unsafe { present_js(f.rgba.as_ptr(), f.width, f.height) }
        }
        let (generation, pointer) = rc_platform::cursor::current_at(f.number);
        let mut told = CURSOR.lock().expect("cursor");
        if *told == (generation, pointer.is_some()) {
            return;
        }
        *told = (generation, pointer.is_some());
        match pointer {
            Some(c) => {
                // SAFETY: the image is valid for the call.
                unsafe {
                    cursor_js(
                        c.rgba.as_ptr(),
                        c.width,
                        c.height,
                        c.hotspot.0,
                        c.hotspot.1,
                        ((u64::from(c.scale.max(1)) * 1000 * u64::from(f.game.0.max(1))
                            / u64::from(f.width.max(1))) as f32
                            / rc_platform::cursor::enlarged(f.game.1))
                            as u32,
                    )
                }
            }
            // SAFETY: a null image asks for none.
            None => unsafe { cursor_js(std::ptr::null(), 0, 0, 0, 0, 1000) },
        }
    }

    /// The page shows the game's pointer as the mouse cursor (`on` not 0): the game stops
    /// drawing it into the frame (the project's patches). Without it (Node) the game draws it.
    #[no_mangle]
    pub extern "C" fn rc_hardware_cursor(on: u32) {
        rc_platform::cursor::set_enabled(on != 0);
    }

    #[no_mangle]
    pub extern "C" fn rc_alloc(n: usize) -> *mut u8 {
        Box::leak(vec![0u8; n].into_boxed_slice()).as_mut_ptr()
    }

    #[no_mangle]
    pub extern "C" fn rc_helpers() -> *const *const () {
        rc_runtime::native::helper_table().as_ptr()
    }

    /// # Safety
    ///
    /// `ptr` must hold `len` bytes (from [`rc_alloc`]).
    #[no_mangle]
    pub unsafe extern "C" fn rc_load_code(ptr: *const u8, len: usize, table_base: u32) -> i32 {
        // SAFETY: the caller's promise.
        let b = unsafe { std::slice::from_raw_parts(ptr, len) };
        match rc_runtime::native::load_wasm(b, table_base) {
            Ok(l) => {
                rc_runtime::log!(
                    "thesting: {} functions as WebAssembly (modules {})",
                    l.functions,
                    l.modules.join(", ")
                );
                0
            }
            Err(e) => {
                rc_runtime::log!("thesting: the game's code: {e}");
                1
            }
        }
    }

    /// The file in `dir` whose name matches `name` case-insensitively.
    fn find(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
        host::read_dir(dir)?
            .into_iter()
            .find(|n| n.eq_ignore_ascii_case(name))
            .map(|n| dir.join(n))
    }

    fn run() -> Result<i32, String> {
        rc_runtime::clock::init_from_env();
        let user = Path::new("/user");
        crate::patches::open_settings(user);
        let place = crate::languages::find(Path::new("/game"));
        let dir = place.dir.as_path();
        // The executables of the releases (games/thesting/src/lib.rs, EXE_NAMES).
        let names = ["Clou2.exe", "Sting.exe", "nagybalhe.exe", "VaBank.exe"];
        let (exe_name, exe_path) = names
            .iter()
            .find_map(|n| find(dir, n).map(|p| (*n, p)))
            .ok_or_else(|| format!("no {} in the game", names.join(" or ")))?;
        let exe = host::read(&exe_path).map_err(|e| format!("{exe_name}: {e}"))?;
        rc_runtime::vfs::set_exe_name(exe_name);
        let user = place.user.iter().fold(user.to_path_buf(), |d, l| d.join(l));
        host::create_dir_all(&user);
        rc_runtime::vfs::init(dir, Some(user));
        rc_hle::register_all();
        crate::patches::register(&exe);
        crate::saves::register();
        rc_platform::set_present_hook(present);
        if host::env("RC_TRACE").is_some_and(|v| v.contains("imports")) {
            rc_runtime::imports::set_trace(true);
        }
        let mem = rc_runtime::mem::GuestMemory::get(u64::from(rc_runtime::mem::GUEST_TOP)).mem();
        let mut dlls = Vec::new();
        // The lifted DLLs shipped with the game (games/thesting/src/lib.rs, LIFTED_DLLS).
        for name in ["MSVCIRT.DLL", "MFC42.DLL"] {
            let Some(path) = find(dir, name) else {
                continue;
            };
            let data = host::read(&path).map_err(|e| format!("{name}: {e}"))?;
            // At the base the code was lifted at (game.toml's `base`).
            let base = rc_runtime::native::module_base(name);
            let m =
                rc_runtime::process::map(mem, name, &data, base, &[]).map_err(|e| e.to_string())?;
            if rc_runtime::dispatch::is_known(m.entry) {
                rc_runtime::process::add_module(m.clone());
                rc_runtime::log!("thesting: {name} at {:#010x}", m.base);
                dlls.push(m);
            }
        }
        let image = rc_runtime::process::image_of(&exe).map_err(|e| e.to_string())?;
        let module = rc_runtime::process::map(mem, exe_name, &image, None, &dlls)
            .map_err(|e| e.to_string())?;
        rc_runtime::vm::set_floor(module.base + module.size);
        // The variant's resource map and a resource donor beside the executable (the English
        // CD's executable, for the French build English runs on), as the native program.
        if let Some(map) = find(dir, "resource-map.txt") {
            let text = host::read(&map).unwrap_or_default();
            rc_hle::kernel32_mfc::set_resource_map(&String::from_utf8_lossy(&text));
        }
        if let Some(res) = find(dir, &format!("{exe_name}.res")) {
            let data = host::read(&res).map_err(|e| format!("{exe_name}.res: {e}"))?;
            if rc_hle::kernel32_mfc::set_resource_donor(mem, &data) {
                rc_runtime::log!("thesting: resources of {exe_name}.res first");
            }
        }
        rc_hle::kernel32::set_image_base(module.base);
        rc_runtime::process::add_module(module.clone());
        rc_runtime::threads::init_main();
        let mut cpu = rc_runtime::Cpu::new(mem);
        rc_runtime::process::main_thread(&mut cpu, module.base);
        for d in &dlls {
            let ok = rc_runtime::dispatch::call_guest(&mut cpu, d.entry, &[d.base, 1, 0]);
            if ok == 0 {
                return Err(format!("{} did not initialise", d.name));
            }
        }
        rc_runtime::dispatch::dispatch(&mut cpu, module.entry);
        Ok(cpu.r[rc_runtime::cpu::EAX] as i32)
    }

    #[no_mangle]
    pub extern "C" fn rc_main() -> i32 {
        std::panic::set_hook(Box::new(|p| host::log(&format!("thesting: {p}"))));
        match run() {
            Ok(c) => c,
            Err(e) => {
                rc_runtime::log!("thesting: {e}");
                2
            }
        }
    }

    #[no_mangle]
    pub extern "C" fn rc_thread_main(id: u32) {
        rc_runtime::threads::thread_main(id);
    }

    #[no_mangle]
    pub extern "C" fn rc_key(scan: u32, vk: u32, down: u32) {
        rc_platform::input(Input::Key {
            scan: scan as u8,
            vk,
            down: down != 0,
        });
    }

    #[no_mangle]
    pub extern "C" fn rc_mouse(dx: i32, dy: i32) {
        rc_platform::input(Input::MouseMotion { dx, dy });
    }

    #[no_mangle]
    pub extern "C" fn rc_button(button: u32, down: u32) {
        rc_platform::input(Input::MouseButton {
            button: button as u8,
            down: down != 0,
        });
    }

    #[no_mangle]
    pub extern "C" fn rc_wheel(dz: i32) {
        rc_platform::input(Input::Wheel { dz });
    }

    /// The wheel or touchpad as finely as the page has it (a wheel's notch is 1, right and down
    /// positive), `zoom` not 0 for the gesture that zooms: for the manual over the game.
    #[no_mangle]
    pub extern "C" fn rc_scroll(dx: f32, dy: f32, zoom: u32) {
        rc_platform::input(Input::Scroll {
            dx,
            dy,
            zoom: zoom != 0,
        });
    }

    /// The size the page shows the picture in (device pixels): widescreen takes its proportions,
    /// native resolution its size.
    #[no_mangle]
    pub extern "C" fn rc_output(width: u32, height: u32) {
        rc_platform::render::set_output(width, height);
    }

    /// A touch screen's finger (`id` the page's pointer id; `phase` 0 down, 1 moved, 2 lifted, 3
    /// taken away; at the picture's pixel `x`, `y`): `rc_platform::touch::finger`. Returns 1 when
    /// it was taken, 0 when the page is to pass it on as the mouse.
    #[no_mangle]
    pub extern "C" fn rc_finger(id: u32, phase: u32, x: i32, y: i32) -> u32 {
        use rc_platform::touch::{finger, set_in_use, Phase};
        set_in_use(true);
        let (x, y) = to_game(x, y);
        let width = SHOWN.lock().expect("shown").1 .0 as f32;
        let phase = match phase {
            0 => Phase::Start,
            1 => Phase::Move,
            2 => Phase::End,
            _ => Phase::Cancel,
        };
        u32::from(finger(u64::from(id), phase, x as f32, y as f32, width))
    }

    /// The mouse used (not a finger).
    #[no_mangle]
    pub extern "C" fn rc_touch_used(on: u32) {
        rc_platform::touch::set_in_use(on != 0);
    }

    #[no_mangle]
    pub extern "C" fn rc_cursor(x: i32, y: i32) {
        let (x, y) = to_game(x, y);
        rc_platform::input(Input::Cursor { x, y });
    }

    /// Whose buttons the gamepad used has: 0 PlayStation, 1 Xbox, 2 Nintendo.
    #[no_mangle]
    pub extern "C" fn rc_pad_style(style: u32) {
        use rc_platform::pad::{set_style, Style};
        set_style(match style {
            0 => Style::PlayStation,
            2 => Style::Nintendo,
            _ => Style::Xbox,
        });
    }

    /// The gamepads' vibration the game asks for now, in thousandths (its force feedback).
    #[no_mangle]
    pub extern "C" fn rc_rumble() -> u32 {
        (rc_platform::rumble::strength() * 1000.0) as u32
    }

    /// The gamepads as the PlayStation pad: `rc_platform::pad`'s buttons, the sticks (-1 to 1, y
    /// down), the triggers (0 to 1).
    #[no_mangle]
    pub extern "C" fn rc_pad(buttons: u32, x: f32, y: f32, rx: f32, ry: f32, l: f32, r: f32) {
        let now = rc_platform::pad::PadState::new(buttons as u16, (x, y), (rx, ry), (l, r));
        if now != rc_platform::pad::PadState::NONE {
            rc_platform::touch::set_in_use(false);
        }
        rc_platform::input(Input::Pad(now));
    }

    /// # Safety
    ///
    /// `ptr` must hold `n` f32 (from [`rc_alloc`]).
    #[no_mangle]
    pub unsafe extern "C" fn rc_mix(ptr: *mut f32, n: usize) {
        // SAFETY: the caller's promise.
        let out = unsafe { std::slice::from_raw_parts_mut(ptr, n) };
        rc_platform::audio::mix(out);
    }
}
