// SPDX-License-Identifier: MIT
//! The Nintendo Switch program (`tools/build-switch`): libnx's start calls `main` of the program
//! linked from this library, and the converter writes the game's native code into a section of
//! the program's text segment (homebrew gets no memory it may make executable, so no code is
//! mapped at run time; `rc_convert::nro`).

use std::process::ExitCode;

/// The code section: 32 MiB, page aligned (TechnoMage's code for ARM64 is about 10 MB); the
/// first bytes mark it for the converter (`RCSPACE\0` and the size, `rc_convert::nro`), zeros
/// else. The homebrew loader maps it executable with the rest of the text segment.
const CODE_SIZE: usize = 32 << 20;

#[repr(C, align(4096))]
struct CodeSection {
    mark: [u8; 16],
    rest: [u8; CODE_SIZE - 16],
}

#[used]
#[link_section = ".text.rcode"]
static CODE_SECTION: CodeSection = CodeSection {
    mark: mark(CODE_SIZE),
    rest: [0; CODE_SIZE - 16],
};

/// `RCSPACE\0`, the section's size (u32, little-endian), zeros.
const fn mark(size: usize) -> [u8; 16] {
    let mut m = [0u8; 16];
    let magic = *b"RCSPACE\0";
    let size = (size as u32).to_le_bytes();
    let mut i = 0;
    while i < 8 {
        m[i] = magic[i];
        i += 1;
    }
    while i < 12 {
        m[i] = size[i - 8];
        i += 1;
    }
    m
}

/// The section as the converter wrote it (`rc_runtime::native::section_blob` reads it), past its
/// mark. Read through a volatile pointer: the compiler sees zeros, the program holds the code.
pub(crate) fn code_section() -> &'static [u8] {
    let p = std::ptr::addr_of!(CODE_SECTION);
    // SAFETY: the static lives for the program; reading it is all that happens.
    let s: &'static CodeSection = unsafe { &*std::ptr::read_volatile(&p) };
    // SAFETY: the section is one block of CODE_SIZE bytes (repr(C), no padding).
    unsafe { std::slice::from_raw_parts(std::ptr::from_ref(s).cast::<u8>(), CODE_SIZE) }
}

/// The program's start.
#[export_name = "main"]
pub extern "C" fn switch_main(
    _argc: std::ffi::c_int,
    _argv: *mut *mut std::ffi::c_char,
) -> std::ffi::c_int {
    rc_platform::horizon::start();
    i32::from(crate::main() != ExitCode::SUCCESS)
}
