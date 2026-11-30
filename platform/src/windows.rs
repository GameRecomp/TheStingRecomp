// SPDX-License-Identifier: MIT
//! Windows: the program is a window program (the `windows` subsystem, no console of its own), and
//! the few system calls the platform needs there, declared here against kernel32.

use std::ffi::c_void;

type Handle = *mut c_void;

const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const STD_ERROR_HANDLE: u32 = -12i32 as u32;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const OPEN_EXISTING: u32 = 3;
const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn AttachConsole(process: u32) -> i32;
    fn GetStdHandle(which: u32) -> Handle;
    fn SetStdHandle(which: u32, handle: Handle) -> i32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *const c_void,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn LoadLibraryW(name: *const u16) -> Handle;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Started from a command prompt, the program writes its messages there: a window program has
/// no console, so it takes its parent's, if that has one (started from Explorer, it has none and
/// nothing changes). Output redirected to a file or pipe keeps going there.
pub fn attach_console() {
    // SAFETY: AttachConsole takes no pointers; it fails harmlessly without a parent console.
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } == 0 {
        return;
    }
    for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle takes no pointers.
        let h = unsafe { GetStdHandle(which) };
        if !h.is_null() && h != INVALID_HANDLE_VALUE {
            continue;
        }
        let name = wide("CONOUT$");
        // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call; no security
        // attributes or template.
        let con = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if con != INVALID_HANDLE_VALUE {
            // SAFETY: `con` is an open console handle, kept for the life of the program (Rust's
            // standard output asks for the handle on every write).
            unsafe { SetStdHandle(which, con) };
        }
    }
    // The prompt is already back (it does not wait for a window program): the messages start on
    // a line of their own.
    eprintln!();
}

/// Whether a DLL can be loaded (it then stays loaded).
pub fn has_dll(name: &str) -> bool {
    let name = wide(name);
    // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call.
    !unsafe { LoadLibraryW(name.as_ptr()) }.is_null()
}
