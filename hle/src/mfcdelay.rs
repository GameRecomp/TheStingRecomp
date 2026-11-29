// SPDX-License-Identifier: MIT
//! What MFC 4.2 loads late (`LoadLibraryA` and `GetProcAddress`, raising `0xC06D007F` when a
//! function is missing): shell32's drag and drop, the common dialogs, the common controls,
//! printing and OLE. The game uses none of it beyond MFC's start-up, so each answers as on a
//! system where the user cancelled or the feature is absent: file dialogs return "cancelled",
//! printing finds no printer, OLE is initialised but creates nothing.

#![allow(non_snake_case)]

use rc_runtime::cpu::Cpu;
use rc_runtime::imports::{self, ret_stdcall};

const S_OK: u32 = 0;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_FAIL: u32 = 0x8000_4005;

macro_rules! answer {
    ($($name:ident($args:expr) = $value:expr),* $(,)?) => {$(
        fn $name(c: &mut Cpu) {
            ret_stdcall(c, $value, $args);
        }
    )*};
}

answer! {
    DragAcceptFiles(2) = 0,
    SHGetFileInfoA(5) = 0,
    GetOpenFileNameA(1) = 0,
    GetSaveFileNameA(1) = 0,
    CommDlgExtendedError(0) = 0,
    ChooseColorA(1) = 0,
    ChooseFontA(1) = 0,
    PrintDlgA(1) = 0,
    PageSetupDlgA(1) = 0,
    FindTextA(1) = 0,
    ReplaceTextA(1) = 0,
    InitCommonControlsEx(1) = 1,
    InitCommonControls(0) = 0,
    ImageList_Create(5) = 0,
    ImageList_Destroy(1) = 1,
    ImageList_DrawIndirect(1) = 0,
    ImageList_Duplicate(1) = 0,
    ImageList_LoadImageA(7) = 0,
    ImageList_Merge(6) = 0,
    ImageList_Read(1) = 0,
    ImageList_Write(2) = 0,
    PropertySheetA(1) = u32::MAX,
    CreatePropertySheetPageA(1) = 0,
    DestroyPropertySheetPage(1) = 1,
    OpenPrinterA(3) = 0,
    ClosePrinter(1) = 1,
    DocumentPropertiesA(6) = u32::MAX,
    OleInitialize(1) = S_OK,
    OleUninitialize(0) = 0,
    CoFreeUnusedLibraries(0) = 0,
    CoRegisterMessageFilter(2) = S_OK,
    CoLockObjectExternal(3) = S_OK,
    CoDisconnectObject(2) = S_OK,
    CoRegisterClassObject(5) = E_NOTIMPL,
    CoRevokeClassObject(1) = S_OK,
    CoGetClassObject(5) = 0x8004_0154, // REGDB_E_CLASSNOTREG
    CoTreatAsClass(2) = E_NOTIMPL,
    OleFlushClipboard(0) = S_OK,
    OleIsCurrentClipboard(1) = 1, // S_FALSE
    OleSetClipboard(1) = E_FAIL,
    OleGetClipboard(1) = E_FAIL,
}

/// `CoTaskMemAlloc(n)` and `CoTaskMemFree(p)`: the heap.
fn CoTaskMemAlloc(c: &mut Cpu) {
    let a = rc_runtime::vm::heap_alloc(c.mem(), c.arg(0), false);
    ret_stdcall(c, a, 1);
}

fn CoTaskMemFree(c: &mut Cpu) {
    let p = c.arg(0);
    if p != 0 {
        rc_runtime::vm::heap_free(p);
    }
    ret_stdcall(c, 0, 1);
}

/// `CoGetMalloc`: no IMalloc (MFC falls back to CoTaskMem*).
fn CoGetMalloc(c: &mut Cpu) {
    let out = c.arg(1);
    if out != 0 {
        c.mem().st32(out, 0);
    }
    ret_stdcall(c, E_FAIL, 2);
}

macro_rules! table {
    ($($f:ident),* $(,)?) => {
        &[$((stringify!($f), $f as rc_runtime::dispatch::GuestFn)),*]
    };
}

pub fn register() {
    imports::register("shell32.dll", table![DragAcceptFiles, SHGetFileInfoA]);
    imports::register(
        "comdlg32.dll",
        table![
            GetOpenFileNameA,
            GetSaveFileNameA,
            CommDlgExtendedError,
            ChooseColorA,
            ChooseFontA,
            PrintDlgA,
            PageSetupDlgA,
            FindTextA,
            ReplaceTextA
        ],
    );
    imports::register(
        "comctl32.dll",
        table![
            InitCommonControlsEx,
            InitCommonControls,
            ImageList_Create,
            ImageList_Destroy,
            ImageList_DrawIndirect,
            ImageList_Duplicate,
            ImageList_LoadImageA,
            ImageList_Merge,
            ImageList_Read,
            ImageList_Write,
            PropertySheetA,
            CreatePropertySheetPageA,
            DestroyPropertySheetPage,
        ],
    );
    imports::register(
        "winspool.drv",
        table![OpenPrinterA, ClosePrinter, DocumentPropertiesA],
    );
    imports::register(
        "ole32.dll",
        table![
            OleInitialize,
            OleUninitialize,
            CoFreeUnusedLibraries,
            CoRegisterMessageFilter,
            CoLockObjectExternal,
            CoDisconnectObject,
            CoRegisterClassObject,
            CoRevokeClassObject,
            CoGetClassObject,
            CoTreatAsClass,
            OleFlushClipboard,
            OleIsCurrentClipboard,
            OleSetClipboard,
            OleGetClipboard,
            CoTaskMemAlloc,
            CoTaskMemFree,
            CoGetMalloc,
        ],
    );
}
