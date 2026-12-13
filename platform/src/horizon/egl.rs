// SPDX-License-Identifier: MIT
//! wgpu's OpenGL ES backend on the Switch, unchanged: it opens `libEGL.so` at run time
//! (khronos-egl through libloading's `dlopen` and `dlsym`), and the Switch has no dynamic
//! loader. Mesa's EGL is linked into the program (`tools/build-switch`), so the loader's functions
//! are here: `dlopen` of an EGL library gives a handle to this table of Mesa's functions, and
//! `dlsym` finds them by name. Nothing else can be opened.
//!
//! Two of them go through a function of ours first:
//! - `eglQueryString`: wgpu takes Mesa's surfaceless platform when its client extensions name it,
//!   and a surfaceless display has no windows. Without it wgpu takes the default display, which
//!   is the Switch's (`NWindow`). And the display's extensions name `EGL_KHR_gl_colorspace`, which
//!   Mesa's Switch EGL (1.4) lacks: without it wgpu offers no sRGB window format, and Bevy then
//!   wants an sRGB view of a linear one, which OpenGL ES cannot give. wgpu draws a frame into its
//!   own renderbuffer and copies it into the window with sRGB conversion switched off, so the
//!   window's colour space changes no byte: a linear window shows the same picture.
//! - `eglCreateWindowSurface`: wgpu asks for a single-buffered surface where it does not know the
//!   platform (it keeps its own swapchain and blits into the window), and on the Switch a single
//!   buffer is never queued to the screen. The window surface is double-buffered, as Mesa's own
//!   Switch examples make it; and it leaves out the colour space wgpu asks for (see above).
//!
//! The window is libnx's default `NWindow`, handed to wgpu as an OpenHarmony window handle: wgpu
//! passes that kind's pointer to `eglCreateWindowSurface` as it is, on every system
//! ([`bevy_app`](super::bevy_app)).

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicBool, Ordering};

macro_rules! egl_functions {
    ($($name:ident),* $(,)?) => {
        unsafe extern "C" {
            $(fn $name();)*
        }

        /// Mesa's EGL functions by name (their signatures are khronos-egl's business).
        fn mesa(name: &[u8]) -> Option<*mut c_void> {
            match name {
                $(n if n == stringify!($name).as_bytes() => Some($name as *mut c_void),)*
                _ => None,
            }
        }
    };
}

// What khronos-egl loads (EGL 1.0 to 1.5).
egl_functions!(
    eglBindAPI,
    eglBindTexImage,
    eglChooseConfig,
    eglClientWaitSync,
    eglCopyBuffers,
    eglCreateContext,
    eglCreateImage,
    eglCreatePbufferFromClientBuffer,
    eglCreatePbufferSurface,
    eglCreatePixmapSurface,
    eglCreatePlatformPixmapSurface,
    eglCreatePlatformWindowSurface,
    eglCreateSync,
    eglDestroyContext,
    eglDestroyImage,
    eglDestroySurface,
    eglDestroySync,
    eglGetConfigAttrib,
    eglGetConfigs,
    eglGetCurrentContext,
    eglGetCurrentDisplay,
    eglGetCurrentSurface,
    eglGetDisplay,
    eglGetError,
    eglGetPlatformDisplay,
    eglGetProcAddress,
    eglGetSyncAttrib,
    eglInitialize,
    eglMakeCurrent,
    eglQueryAPI,
    eglQueryContext,
    eglQuerySurface,
    eglReleaseTexImage,
    eglReleaseThread,
    eglSurfaceAttrib,
    eglSwapBuffers,
    eglSwapInterval,
    eglTerminate,
    eglWaitClient,
    eglWaitGL,
    eglWaitNative,
    eglWaitSync,
);

unsafe extern "C" {
    #[link_name = "eglQueryString"]
    fn mesa_query_string(display: *mut c_void, name: c_int) -> *const c_char;
    #[link_name = "eglCreateWindowSurface"]
    fn mesa_create_window_surface(
        display: *mut c_void,
        config: *mut c_void,
        window: *mut c_void,
        attributes: *const c_int,
    ) -> *mut c_void;
}

const EGL_NO_DISPLAY: *mut c_void = std::ptr::null_mut();
const EGL_EXTENSIONS: c_int = 0x3055;
const EGL_RENDER_BUFFER: c_int = 0x3086;
const EGL_SINGLE_BUFFER: c_int = 0x3085;
const EGL_BACK_BUFFER: c_int = 0x3084;
const EGL_NONE: c_int = 0x3038;
const EGL_GL_COLORSPACE: c_int = 0x309D;

/// The client extensions without `EGL_MESA_platform_surfaceless`, the display's with
/// `EGL_KHR_gl_colorspace` (see the module's text).
extern "C" fn query_string(display: *mut c_void, name: c_int) -> *const c_char {
    // SAFETY: Mesa's function with the caller's arguments.
    let s = unsafe { mesa_query_string(display, name) };
    if name != EGL_EXTENSIONS || s.is_null() {
        return s;
    }
    static CLIENT: std::sync::OnceLock<std::ffi::CString> = std::sync::OnceLock::new();
    static DISPLAY: std::sync::OnceLock<std::ffi::CString> = std::sync::OnceLock::new();
    // SAFETY: a NUL-terminated string Mesa keeps for the program's life.
    let all = || unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned();
    let list = |names: Vec<&str>| {
        std::ffi::CString::new(names.join(" ")).expect("no NUL in extension names")
    };
    if display == EGL_NO_DISPLAY {
        CLIENT.get_or_init(|| {
            let all = all();
            list(
                all.split_whitespace()
                    .filter(|e| *e != "EGL_MESA_platform_surfaceless")
                    .collect(),
            )
        })
    } else {
        DISPLAY.get_or_init(|| {
            let all = all();
            let mut names: Vec<&str> = all.split_whitespace().collect();
            if !names.contains(&"EGL_KHR_gl_colorspace") {
                names.push("EGL_KHR_gl_colorspace");
            }
            list(names)
        })
    }
    .as_ptr()
}

/// A window surface double-buffered (see the module's text).
extern "C" fn create_window_surface(
    display: *mut c_void,
    config: *mut c_void,
    window: *mut c_void,
    attributes: *const c_int,
) -> *mut c_void {
    let mut list = Vec::new();
    if !attributes.is_null() {
        let mut at = attributes;
        loop {
            // SAFETY: an EGL attribute list, pairs ended by EGL_NONE (the caller's).
            let (key, value) = unsafe { (*at, *at.add(1)) };
            if key == EGL_NONE {
                break;
            }
            // SAFETY: still inside the list (its end not reached).
            let next = unsafe { at.add(2) };
            if key == EGL_GL_COLORSPACE {
                at = next;
                continue;
            }
            let value = if key == EGL_RENDER_BUFFER && value == EGL_SINGLE_BUFFER {
                EGL_BACK_BUFFER
            } else {
                value
            };
            list.extend([key, value]);
            at = next;
        }
    }
    list.push(EGL_NONE);
    // SAFETY: Mesa's function with the caller's display, config and window.
    unsafe { mesa_create_window_surface(display, config, window, list.as_ptr()) }
}

/// The one library there is.
static HANDLE: u8 = 0;
/// Whether the last lookup failed (`dlerror` tells once).
static FAILED: AtomicBool = AtomicBool::new(false);

fn handle() -> *mut c_void {
    std::ptr::addr_of!(HANDLE).cast_mut().cast()
}

/// Opens an EGL library: this program's Mesa. Anything else: none.
///
/// # Safety
///
/// `filename` is NUL-terminated, or null (the program itself, which is the same table here).
#[no_mangle]
pub unsafe extern "C" fn dlopen(filename: *const c_char, _flags: c_int) -> *mut c_void {
    if filename.is_null() {
        return handle();
    }
    // SAFETY: the caller's NUL-terminated name.
    let name = unsafe { CStr::from_ptr(filename) }.to_bytes();
    if name.starts_with(b"libEGL") {
        return handle();
    }
    FAILED.store(true, Ordering::Relaxed);
    std::ptr::null_mut()
}

/// A function of Mesa's EGL by name.
///
/// # Safety
///
/// `symbol` is NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn dlsym(lib: *mut c_void, symbol: *const c_char) -> *mut c_void {
    // SAFETY: the caller's NUL-terminated name.
    let name = unsafe { CStr::from_ptr(symbol) }.to_bytes();
    let found = match name {
        _ if lib != handle() => None,
        b"eglQueryString" => Some(query_string as *mut c_void),
        b"eglCreateWindowSurface" => Some(create_window_surface as *mut c_void),
        n => mesa(n),
    };
    found.unwrap_or_else(|| {
        FAILED.store(true, Ordering::Relaxed);
        std::ptr::null_mut()
    })
}

#[no_mangle]
pub extern "C" fn dlclose(_lib: *mut c_void) -> c_int {
    0
}

/// After a failed `dlopen` or `dlsym` a message (once), else none: libloading tells a missing
/// function (an EGL version Mesa lacks) by it.
#[no_mangle]
pub extern "C" fn dlerror() -> *mut c_char {
    if FAILED.swap(false, Ordering::Relaxed) {
        c"not in this program's EGL".as_ptr().cast_mut()
    } else {
        std::ptr::null_mut()
    }
}

/// Nothing is described (libloading asks only for its own diagnostics).
#[no_mangle]
pub extern "C" fn dladdr(_addr: *mut c_void, _info: *mut c_void) -> c_int {
    0
}
