// SPDX-License-Identifier: MIT
//! user32's user interface parts: menus (from menu resources, kept as a model: nothing draws
//! them), accelerator tables, dialogs created from templates, scroll bar state, rectangles,
//! strings (`LoadStringA`, `wsprintfA`, the character functions), icons, cursors and bitmaps
//! from resources, system colours and the drawing helpers on [`crate::gdi`].

#![allow(non_snake_case)]

use crate::msvcrt::{bytes, put_bytes};
use crate::user32::{send, st, WM_COMMAND};
use rc_runtime::cpu::{Cpu, ESP};
use rc_runtime::dispatch::call_guest;
use rc_runtime::imports::{self, ret_stdcall};
use rc_runtime::mem::Mem;
use std::collections::BTreeMap;
use std::sync::Mutex;

fn arg(c: &Cpu, n: u32) -> u32 {
    c.arg(n)
}

// --- resources --------------------------------------------------------------------------------

const RT_BITMAP: u32 = 2;
const RT_MENU: u32 = 4;
const RT_STRING: u32 = 6;
const RT_ACCELERATOR: u32 = 9;

/// The data of a resource of a module (`h` 0: the executable), its address and size.
fn resource(m: Mem, h: u32, ty: u32, name: u32) -> Option<(u32, u32)> {
    let base = if h == 0 {
        rc_runtime::process::module_base(&rc_runtime::vfs::exe_name()).unwrap_or(0x40_0000)
    } else {
        h
    };
    crate::kernel32_mfc::find(m, base, ty, name).map(|e| {
        (
            crate::kernel32_mfc::owner_of(e, base) + m.ld32(e),
            m.ld32(e + 4),
        )
    })
}

// --- menus -------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct Item {
    id: u32,
    flags: u32,
    text: Vec<u8>,
    sub: u32,
}

static MENUS: Mutex<BTreeMap<u32, Vec<Item>>> = Mutex::new(BTreeMap::new());
static NEXT_MENU: Mutex<u32> = Mutex::new(0x000a_0010);

fn new_menu(items: Vec<Item>) -> u32 {
    let mut n = NEXT_MENU.lock().expect("menus");
    let h = *n;
    *n += 4;
    MENUS.lock().expect("menus").insert(h, items);
    h
}

/// A menu template (MENUITEMTEMPLATEHEADER, then items: flags, id unless a popup, the text in
/// UTF-16; MF_POPUP 0x10 opens a level, MF_END 0x80 closes it).
fn parse_menu(m: Mem, p: &mut u32, end: u32) -> Vec<Item> {
    let mut items = Vec::new();
    while *p + 2 <= end {
        let flags = u32::from(m.ld16(*p));
        *p += 2;
        let popup = flags & 0x10 != 0;
        let id = if popup {
            0
        } else {
            let v = u32::from(m.ld16(*p));
            *p += 2;
            v
        };
        let mut text = Vec::new();
        loop {
            let ch = m.ld16(*p);
            *p += 2;
            if ch == 0 {
                break;
            }
            text.push(crate::codepage::from_unicode(ch).unwrap_or(b'?'));
        }
        let sub = if popup {
            new_menu(parse_menu(m, p, end))
        } else {
            0
        };
        items.push(Item {
            id,
            flags: flags & !0x90,
            text,
            sub,
        });
        if flags & 0x80 != 0 {
            break;
        }
    }
    items
}

fn LoadMenuA(c: &mut Cpu) {
    let m = c.mem();
    let (h, name) = (arg(c, 0), arg(c, 1));
    let r = match resource(m, h, RT_MENU, name) {
        Some((a, n)) => {
            let off = u32::from(m.ld16(a + 2));
            let mut p = a + 4 + off;
            new_menu(parse_menu(m, &mut p, a + n))
        }
        None => 0,
    };
    ret_stdcall(c, r, 2);
}

fn CreateMenu(c: &mut Cpu) {
    let h = new_menu(Vec::new());
    ret_stdcall(c, h, 0);
}

fn DestroyMenu(c: &mut Cpu) {
    MENUS.lock().expect("menus").remove(&arg(c, 0));
    ret_stdcall(c, 1, 1);
}

fn GetMenu(c: &mut Cpu) {
    let r = st().windows.get(&arg(c, 0)).map_or(0, |w| w.menu);
    ret_stdcall(c, r, 1);
}

fn SetMenu(c: &mut Cpu) {
    let (h, menu) = (arg(c, 0), arg(c, 1));
    if let Some(w) = st().windows.get_mut(&h) {
        w.menu = menu;
    }
    ret_stdcall(c, 1, 2);
}

fn GetSystemMenu(c: &mut Cpu) {
    static SYS: Mutex<u32> = Mutex::new(0);
    let mut s = SYS.lock().expect("menus");
    if *s == 0 {
        *s = new_menu(Vec::new());
    }
    let v = *s;
    drop(s);
    ret_stdcall(c, v, 2);
}

fn DrawMenuBar(c: &mut Cpu) {
    ret_stdcall(c, 1, 1);
}

const MF_BYPOSITION: u32 = 0x400;

/// The item `which` (an id, or a position with MF_BYPOSITION) of `menu` or its submenus.
fn find_item(
    menus: &BTreeMap<u32, Vec<Item>>,
    menu: u32,
    which: u32,
    flags: u32,
) -> Option<(u32, usize)> {
    let items = menus.get(&menu)?;
    if flags & MF_BYPOSITION != 0 {
        return ((which as usize) < items.len()).then_some((menu, which as usize));
    }
    for (i, it) in items.iter().enumerate() {
        if it.sub == 0 && it.id == which {
            return Some((menu, i));
        }
        if it.sub != 0 {
            if let Some(r) = find_item(menus, it.sub, which, flags) {
                return Some(r);
            }
        }
    }
    None
}

fn GetSubMenu(c: &mut Cpu) {
    let (h, i) = (arg(c, 0), arg(c, 1) as usize);
    let r = MENUS
        .lock()
        .expect("menus")
        .get(&h)
        .and_then(|v| v.get(i))
        .map_or(0, |it| it.sub);
    ret_stdcall(c, r, 2);
}

fn GetMenuItemCount(c: &mut Cpu) {
    let r = MENUS
        .lock()
        .expect("menus")
        .get(&arg(c, 0))
        .map_or(u32::MAX, |v| v.len() as u32);
    ret_stdcall(c, r, 1);
}

fn GetMenuItemID(c: &mut Cpu) {
    let (h, i) = (arg(c, 0), arg(c, 1) as usize);
    let r = MENUS
        .lock()
        .expect("menus")
        .get(&h)
        .and_then(|v| v.get(i))
        .map_or(u32::MAX, |it| if it.sub != 0 { u32::MAX } else { it.id });
    ret_stdcall(c, r, 2);
}

fn GetMenuState(c: &mut Cpu) {
    let (h, which, flags) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let menus = MENUS.lock().expect("menus");
    let r = find_item(&menus, h, which, flags).map_or(u32::MAX, |(mm, i)| {
        let it = &menus[&mm][i];
        let n = if it.sub != 0 {
            menus.get(&it.sub).map_or(0, |v| v.len() as u32) << 8 | 0x10
        } else {
            0
        };
        it.flags | n
    });
    drop(menus);
    ret_stdcall(c, r, 3);
}

fn GetMenuStringA(c: &mut Cpu) {
    let m = c.mem();
    let (h, which, buf, n, flags) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    let menus = MENUS.lock().expect("menus");
    let text = find_item(&menus, h, which, flags).map(|(mm, i)| menus[&mm][i].text.clone());
    drop(menus);
    let r = match text {
        Some(t) => {
            let b: Vec<u8> = t.into_iter().take(n.saturating_sub(1) as usize).collect();
            if buf != 0 && n > 0 {
                put_bytes(m, buf, &b);
            }
            b.len() as u32
        }
        None => 0,
    };
    ret_stdcall(c, r, 5);
}

fn change_flags(c: &mut Cpu, set: u32, mask: u32) {
    let (h, which, flags) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let mut menus = MENUS.lock().expect("menus");
    let r = match find_item(&menus, h, which, flags) {
        Some((mm, i)) => {
            let it = &mut menus.get_mut(&mm).expect("menu")[i];
            let old = it.flags & mask;
            it.flags = (it.flags & !mask) | (flags & set & mask);
            old
        }
        None => u32::MAX,
    };
    drop(menus);
    ret_stdcall(c, r, 3);
}

fn EnableMenuItem(c: &mut Cpu) {
    change_flags(c, 0x3, 0x3) // MF_GRAYED | MF_DISABLED
}

fn CheckMenuItem(c: &mut Cpu) {
    change_flags(c, 0x8, 0x8) // MF_CHECKED
}

fn CheckMenuRadioItem(c: &mut Cpu) {
    let (h, first, last, check, flags) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    let mut menus = MENUS.lock().expect("menus");
    for k in first..=last {
        if let Some((mm, i)) = find_item(&menus, h, k, flags) {
            let it = &mut menus.get_mut(&mm).expect("menu")[i];
            if k == check {
                it.flags |= 0x8;
            } else {
                it.flags &= !0x8;
            }
        }
    }
    drop(menus);
    ret_stdcall(c, 1, 5);
}

fn item_from_args(m: Mem, flags: u32, id: u32, text: u32) -> Item {
    let popup = flags & 0x10 != 0;
    let is_string = flags & (0x4 | 0x100 | 0x800) == 0; // not MF_BITMAP, MF_OWNERDRAW, MF_SEPARATOR
    Item {
        id: if popup { 0 } else { id },
        flags: flags & !(0x10 | MF_BYPOSITION),
        text: if is_string && text != 0 {
            bytes(m, text)
        } else {
            Vec::new()
        },
        sub: if popup { id } else { 0 },
    }
}

fn AppendMenuA(c: &mut Cpu) {
    let (h, flags, id, text) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let it = item_from_args(c.mem(), flags, id, text);
    let ok = MENUS
        .lock()
        .expect("menus")
        .get_mut(&h)
        .map(|v| v.push(it))
        .is_some();
    ret_stdcall(c, u32::from(ok), 4);
}

fn InsertMenuA(c: &mut Cpu) {
    let (h, pos, flags, id, text) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    let it = item_from_args(c.mem(), flags, id, text);
    let mut menus = MENUS.lock().expect("menus");
    let ok = match find_item(&menus, h, pos, flags) {
        Some((mm, i)) => {
            menus.get_mut(&mm).expect("menu").insert(i, it);
            true
        }
        None => menus.get_mut(&h).map(|v| v.push(it)).is_some(),
    };
    drop(menus);
    ret_stdcall(c, u32::from(ok), 5);
}

fn ModifyMenuA(c: &mut Cpu) {
    let (h, pos, flags, id, text) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    let it = item_from_args(c.mem(), flags, id, text);
    let mut menus = MENUS.lock().expect("menus");
    let ok = match find_item(&menus, h, pos, flags) {
        Some((mm, i)) => {
            menus.get_mut(&mm).expect("menu")[i] = it;
            true
        }
        None => false,
    };
    drop(menus);
    ret_stdcall(c, u32::from(ok), 5);
}

fn remove_item(c: &mut Cpu) {
    let (h, pos, flags) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let mut menus = MENUS.lock().expect("menus");
    let ok = match find_item(&menus, h, pos, flags) {
        Some((mm, i)) => {
            menus.get_mut(&mm).expect("menu").remove(i);
            true
        }
        None => false,
    };
    drop(menus);
    ret_stdcall(c, u32::from(ok), 3);
}

fn DeleteMenu(c: &mut Cpu) {
    remove_item(c)
}

fn RemoveMenu(c: &mut Cpu) {
    remove_item(c)
}

fn SetMenuItemBitmaps(c: &mut Cpu) {
    ret_stdcall(c, 1, 5);
}

fn GetMenuCheckMarkDimensions(c: &mut Cpu) {
    ret_stdcall(c, (13 << 16) | 13, 0);
}

/// A popup menu is never shown: as if the user dismissed it.
fn TrackPopupMenu(c: &mut Cpu) {
    ret_stdcall(c, 0, 7);
}

// --- accelerators ------------------------------------------------------------------------------------

/// An accelerator: flags, key, command.
type Accel = (u8, u16, u16);

static ACCEL: Mutex<BTreeMap<u32, Vec<Accel>>> = Mutex::new(BTreeMap::new());

fn LoadAcceleratorsA(c: &mut Cpu) {
    let m = c.mem();
    let (h, name) = (arg(c, 0), arg(c, 1));
    let r = match resource(m, h, RT_ACCELERATOR, name) {
        Some((a, n)) => {
            // ACCELTABLEENTRY: fFlags, wAnsi, wId, padding; 0x80 ends the table.
            let mut v = Vec::new();
            for i in 0..n / 8 {
                let e = a + 8 * i;
                let flags = m.ld16(e) as u8;
                v.push((flags & 0x7f, m.ld16(e + 2), m.ld16(e + 4)));
                if flags & 0x80 != 0 {
                    break;
                }
            }
            let mut t = ACCEL.lock().expect("accel");
            let k = 0x000b_0010 + 4 * t.len() as u32;
            t.insert(k, v);
            k
        }
        None => 0,
    };
    ret_stdcall(c, r, 2);
}

fn CopyAcceleratorTableA(c: &mut Cpu) {
    let m = c.mem();
    let (h, out, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let v = ACCEL
        .lock()
        .expect("accel")
        .get(&h)
        .cloned()
        .unwrap_or_default();
    if out != 0 {
        for (i, (f, key, cmd)) in v.iter().take(n as usize).enumerate() {
            let e = out + 6 * i as u32;
            m.st8(e, *f);
            m.st16(e + 2, *key);
            m.st16(e + 4, *cmd);
        }
    }
    ret_stdcall(c, v.len() as u32, 3);
}

/// FVIRTKEY 1, FSHIFT 4, FCONTROL 8, FALT 0x10.
fn TranslateAcceleratorA(c: &mut Cpu) {
    let m = c.mem();
    let (h, table, p) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let (msg, key) = (m.ld32(p + 4), m.ld32(p + 8));
    if msg != crate::user32::WM_KEYDOWN
        && msg != crate::user32::WM_SYSKEYDOWN
        && msg != crate::user32::WM_CHAR
    {
        return ret_stdcall(c, 0, 3);
    }
    let v = ACCEL
        .lock()
        .expect("accel")
        .get(&table)
        .cloned()
        .unwrap_or_default();
    let mods = (u8::from(crate::user32::key_down(0x10)) << 2)
        | (u8::from(crate::user32::key_down(0x11)) << 3)
        | (u8::from(crate::user32::key_down(0x12)) << 4);
    let hit = v.iter().find(|(f, k, _)| {
        let virt = f & 1 != 0;
        (virt == (msg != crate::user32::WM_CHAR))
            && u32::from(*k) == key
            && (!virt || (f & 0x1c) == mods)
    });
    match hit {
        Some((_, _, cmd)) => {
            send(c, h, WM_COMMAND, 0x1_0000 | u32::from(*cmd), 0);
            ret_stdcall(c, 1, 3)
        }
        None => ret_stdcall(c, 0, 3),
    }
}

// --- dialogs ---------------------------------------------------------------------------------------------

/// `CreateDialogIndirectParamA(instance, template, parent, dialog proc, param)`: a window of
/// the dialog class with its controls, `WM_INITDIALOG` sent to the dialog procedure. Its
/// controls are windows of the predefined classes (they keep their text and state, nothing
/// draws them).
fn CreateDialogIndirectParamA(c: &mut Cpu) {
    let m = c.mem();
    let (inst, t, parent, proc_, param) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    let ext = m.ld32(t) == 0xffff_0001;
    let (style, count, x, y, w, h, mut p) = if ext {
        (
            m.ld32(t + 12),
            u32::from(m.ld16(t + 16)),
            m.ld16(t + 18) as i16,
            m.ld16(t + 20) as i16,
            m.ld16(t + 22) as i16,
            m.ld16(t + 24) as i16,
            t + 26,
        )
    } else {
        (
            m.ld32(t),
            u32::from(m.ld16(t + 8)),
            m.ld16(t + 10) as i16,
            m.ld16(t + 12) as i16,
            m.ld16(t + 14) as i16,
            m.ld16(t + 16) as i16,
            t + 18,
        )
    };
    let skip_sz_or_ord = |p: &mut u32| -> Vec<u8> {
        let first = m.ld16(*p);
        if first == 0xffff {
            *p += 4;
            return Vec::new();
        }
        let mut s = Vec::new();
        loop {
            let ch = m.ld16(*p);
            *p += 2;
            if ch == 0 {
                break;
            }
            s.push(crate::codepage::from_unicode(ch).unwrap_or(b'?'));
        }
        s
    };
    let _menu = skip_sz_or_ord(&mut p);
    let _class = skip_sz_or_ord(&mut p);
    let title = skip_sz_or_ord(&mut p);
    if style & 0x40 != 0 {
        // DS_SETFONT: point size (and weight, italic, charset when extended), face.
        p += if ext { 6 } else { 2 };
        let _ = skip_sz_or_ord(&mut p);
    }
    let units = |v: i16, base: i32| i32::from(v) * base / 4;
    let (bx, by) = (6, 13);
    let scratch = (c.r[ESP] - 0x400) & !15;
    let mk = |c: &mut Cpu,
              class: &[u8],
              text: &[u8],
              style: u32,
              ex: u32,
              x: i32,
              y: i32,
              w: i32,
              h: i32,
              parent: u32,
              id: u32|
     -> u32 {
        let cls = scratch;
        put_bytes(m, cls, class);
        let txt = scratch + 0x40;
        put_bytes(m, txt, text);
        let f = imports::address("user32.dll", "CreateWindowExA");
        let saved = c.r[ESP];
        c.r[ESP] = scratch - 0x40;
        let r = call_guest(
            c,
            f,
            &[
                ex, cls, txt, style, x as u32, y as u32, w as u32, h as u32, parent, id, inst, 0,
            ],
        );
        c.r[ESP] = saved;
        r
    };
    let dlg = mk(
        c,
        b"#32770",
        &title,
        style & !0x1000_0000,
        0,
        units(x, bx),
        units(y, by) * 4 / 8,
        units(w, bx),
        units(h, by) * 4 / 8,
        parent,
        0,
    );
    if dlg == 0 {
        return ret_stdcall(c, 0, 5);
    }
    // DWL_DLGPROC at 4 of the dialog's extra bytes.
    if let Some(wd) = st().windows.get_mut(&dlg) {
        if wd.extra.len() >= 8 {
            wd.extra[4..8].copy_from_slice(&proc_.to_le_bytes());
        }
    }
    for _ in 0..count {
        p = (p + 3) & !3;
        let (cstyle, cex, cx, cy, cw, ch, id) = if ext {
            let r = (
                m.ld32(p + 8),
                m.ld32(p + 4),
                m.ld16(p + 12) as i16,
                m.ld16(p + 14) as i16,
                m.ld16(p + 16) as i16,
                m.ld16(p + 18) as i16,
                m.ld32(p + 20),
            );
            p += 24;
            r
        } else {
            let r = (
                m.ld32(p),
                m.ld32(p + 4),
                m.ld16(p + 8) as i16,
                m.ld16(p + 10) as i16,
                m.ld16(p + 12) as i16,
                m.ld16(p + 14) as i16,
                u32::from(m.ld16(p + 16)),
            );
            p += 18;
            r
        };
        let class = if m.ld16(p) == 0xffff {
            let atom = m.ld16(p + 2);
            p += 4;
            match atom {
                0x80 => b"BUTTON".to_vec(),
                0x81 => b"EDIT".to_vec(),
                0x82 => b"STATIC".to_vec(),
                0x83 => b"LISTBOX".to_vec(),
                0x84 => b"SCROLLBAR".to_vec(),
                _ => b"COMBOBOX".to_vec(),
            }
        } else {
            skip_sz_or_ord(&mut p)
        };
        let text = skip_sz_or_ord(&mut p);
        let extra = u32::from(m.ld16(p));
        p += 2 + extra;
        mk(
            c,
            &class,
            &text,
            cstyle | 0x4000_0000,
            cex,
            units(cx, bx),
            units(cy, by) * 4 / 8,
            units(cw, bx),
            units(ch, by) * 4 / 8,
            dlg,
            id,
        );
    }
    // WM_INITDIALOG to the window's procedure, as Windows sends it: MFC has subclassed the
    // dialog by now and creates its OLE controls there (CWnd::HandleInitDialog) before its
    // own dialog procedure sees the message.
    let send = imports::address("user32.dll", "SendMessageA");
    call_guest(c, send, &[dlg, 0x0110, 0, param]);
    if style & 0x1000_0000 != 0 {
        let f = imports::address("user32.dll", "ShowWindow");
        call_guest(c, f, &[dlg, 5]);
    }
    ret_stdcall(c, dlg, 5);
}

/// A dialog's window procedure: its dialog procedure first (DWL_MSGRESULT at 0), then
/// `DefWindowProc`'s.
fn rc_DialogProc(c: &mut Cpu) {
    let (h, msg, w, l) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let proc_ = st()
        .windows
        .get(&h)
        .and_then(|x| {
            x.extra
                .get(4..8)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        })
        .unwrap_or(0);
    let result = if proc_ != 0 {
        call_guest(c, proc_, &[h, msg, w, l])
    } else {
        0
    };
    // These messages take the dialog procedure's own result (WM_INITDIALOG, the WM_CTLCOLOR
    // family, WM_COMPAREITEM, WM_VKEYTOITEM, WM_CHARTOITEM, WM_QUERYDRAGICON).
    if matches!(
        msg,
        0x0110 | 0x0132..=0x0138 | 0x0039 | 0x002e | 0x002f | 0x0037
    ) {
        return ret_stdcall(c, result, 4);
    }
    let handled = result != 0;
    let r = if handled {
        st().windows
            .get(&h)
            .and_then(|x| {
                x.extra
                    .get(0..4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            })
            .unwrap_or(1)
    } else {
        crate::user32::def_window_proc(c, h, msg, w, l)
    };
    ret_stdcall(c, r, 4);
}

/// `EndDialog(hwnd, result)`: hides the dialog, as Windows does; whoever ran it (MFC's modal
/// loop) destroys it. Destroying it here broke MFC's `CreateDlgIndirect` when a dialog ended
/// in its WM_INITDIALOG (the 2.x builds' tutorial window without its browser control).
fn EndDialog(c: &mut Cpu) {
    let h = arg(c, 0);
    let f = imports::address("user32.dll", "ShowWindow");
    call_guest(c, f, &[h, 0]); // SW_HIDE
    ret_stdcall(c, 1, 2);
}

fn IsDialogMessageA(c: &mut Cpu) {
    ret_stdcall(c, 0, 2);
}

fn GetNextDlgTabItem(c: &mut Cpu) {
    let h = arg(c, 1);
    ret_stdcall(c, h, 3);
}

fn GetNextDlgGroupItem(c: &mut Cpu) {
    let h = arg(c, 1);
    ret_stdcall(c, h, 3);
}

fn MapDialogRect(c: &mut Cpu) {
    let m = c.mem();
    let r = arg(c, 1);
    for (i, base) in [(0u32, 6i32), (4, 13), (8, 6), (12, 13)] {
        let v = m.ld32(r + i) as i32;
        m.st32(r + i, (v * base / if i % 8 == 0 { 4 } else { 8 }) as u32);
    }
    ret_stdcall(c, 1, 2);
}

fn GetDialogBaseUnits(c: &mut Cpu) {
    ret_stdcall(c, (13 << 16) | 6, 0);
}

fn dlg_item(h: u32, id: u32) -> u32 {
    st().windows
        .iter()
        .find(|(_, w)| w.parent == h && w.id == id)
        .map_or(0, |(k, _)| *k)
}

fn SendDlgItemMessageA(c: &mut Cpu) {
    let (h, id, msg, w, l) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    let item = dlg_item(h, id);
    let r = send(c, item, msg, w, l);
    ret_stdcall(c, r, 5);
}

/// Button check states (BM_GETCHECK 0xf0, BM_SETCHECK 0xf1) kept in the control's user data.
fn CheckDlgButton(c: &mut Cpu) {
    let (h, id, v) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let item = dlg_item(h, id);
    if let Some(w) = st().windows.get_mut(&item) {
        w.user = v;
    }
    ret_stdcall(c, 1, 3);
}

fn CheckRadioButton(c: &mut Cpu) {
    let (h, first, last, check) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    for id in first..=last {
        let item = dlg_item(h, id);
        if let Some(w) = st().windows.get_mut(&item) {
            w.user = u32::from(id == check);
        }
    }
    ret_stdcall(c, 1, 4);
}

fn IsDlgButtonChecked(c: &mut Cpu) {
    let (h, id) = (arg(c, 0), arg(c, 1));
    let item = dlg_item(h, id);
    let r = st().windows.get(&item).map_or(0, |w| w.user);
    ret_stdcall(c, r, 2);
}

fn SetDlgItemTextA(c: &mut Cpu) {
    let (h, id, t) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let item = dlg_item(h, id);
    send(c, item, crate::user32::WM_SETTEXT, 0, t);
    ret_stdcall(c, 1, 3);
}

fn GetDlgItemTextA(c: &mut Cpu) {
    let (h, id, buf, n) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let item = dlg_item(h, id);
    let r = send(c, item, crate::user32::WM_GETTEXT, n, buf);
    ret_stdcall(c, r, 4);
}

fn SetDlgItemInt(c: &mut Cpu) {
    let m = c.mem();
    let (h, id, v, signed) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3) != 0);
    let s = if signed {
        (v as i32).to_string()
    } else {
        v.to_string()
    };
    let t = (c.r[ESP] - 0x100) & !15;
    put_bytes(m, t, s.as_bytes());
    let item = dlg_item(h, id);
    send(c, item, crate::user32::WM_SETTEXT, 0, t);
    ret_stdcall(c, 1, 4);
}

fn GetDlgItemInt(c: &mut Cpu) {
    let m = c.mem();
    let (h, id, ok, _signed) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let item = dlg_item(h, id);
    let text = st()
        .windows
        .get(&item)
        .map(|w| w.text.clone())
        .unwrap_or_default();
    let (v, _, n) = crate::msvcrt::parse_int(&text, 10);
    if ok != 0 {
        m.st32(ok, u32::from(n > 0));
    }
    ret_stdcall(c, v as u32, 4);
}

// --- scroll bars -----------------------------------------------------------------------------------------------

static SCROLL: Mutex<BTreeMap<(u32, u32), [i32; 4]>> = Mutex::new(BTreeMap::new());

/// (min, max, page, pos) of a window's bar.
fn scroll(h: u32, bar: u32) -> [i32; 4] {
    SCROLL
        .lock()
        .expect("scroll")
        .get(&(h, bar))
        .copied()
        .unwrap_or([0, 100, 0, 0])
}

fn set_scroll(h: u32, bar: u32, v: [i32; 4]) {
    SCROLL.lock().expect("scroll").insert((h, bar), v);
}

fn SetScrollPos(c: &mut Cpu) {
    let (h, bar, pos) = (arg(c, 0), arg(c, 1), arg(c, 2) as i32);
    let mut v = scroll(h, bar);
    let old = v[3];
    v[3] = pos.clamp(v[0], v[1]);
    set_scroll(h, bar, v);
    ret_stdcall(c, old as u32, 4);
}

fn GetScrollPos(c: &mut Cpu) {
    let v = scroll(arg(c, 0), arg(c, 1));
    ret_stdcall(c, v[3] as u32, 2);
}

fn SetScrollRange(c: &mut Cpu) {
    let (h, bar, lo, hi) = (arg(c, 0), arg(c, 1), arg(c, 2) as i32, arg(c, 3) as i32);
    let mut v = scroll(h, bar);
    v[0] = lo;
    v[1] = hi;
    set_scroll(h, bar, v);
    ret_stdcall(c, 1, 5);
}

fn GetScrollRange(c: &mut Cpu) {
    let m = c.mem();
    let (h, bar, lo, hi) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let v = scroll(h, bar);
    m.st32(lo, v[0] as u32);
    m.st32(hi, v[1] as u32);
    ret_stdcall(c, 1, 4);
}

/// SCROLLINFO: size, mask (SIF_RANGE 1, SIF_PAGE 2, SIF_POS 4, SIF_TRACKPOS 0x10), min, max, page,
/// pos, track pos.
fn SetScrollInfo(c: &mut Cpu) {
    let m = c.mem();
    let (h, bar, p) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let mask = m.ld32(p + 4);
    let mut v = scroll(h, bar);
    if mask & 1 != 0 {
        v[0] = m.ld32(p + 8) as i32;
        v[1] = m.ld32(p + 12) as i32;
    }
    if mask & 2 != 0 {
        v[2] = m.ld32(p + 16) as i32;
    }
    if mask & 4 != 0 {
        v[3] = m.ld32(p + 20) as i32;
    }
    set_scroll(h, bar, v);
    ret_stdcall(c, v[3] as u32, 4);
}

fn GetScrollInfo(c: &mut Cpu) {
    let m = c.mem();
    let (h, bar, p) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let v = scroll(h, bar);
    for (o, x) in [(8, v[0]), (12, v[1]), (16, v[2]), (20, v[3]), (24, v[3])] {
        m.st32(p + o, x as u32);
    }
    ret_stdcall(c, 1, 3);
}

fn ShowScrollBar(c: &mut Cpu) {
    ret_stdcall(c, 1, 3);
}

fn ScrollWindow(c: &mut Cpu) {
    ret_stdcall(c, 1, 5);
}

fn ScrollWindowEx(c: &mut Cpu) {
    ret_stdcall(c, 1, 8);
}

// --- rectangles ----------------------------------------------------------------------------------------------

fn rect(m: Mem, p: u32) -> [i32; 4] {
    [
        m.ld32(p) as i32,
        m.ld32(p + 4) as i32,
        m.ld32(p + 8) as i32,
        m.ld32(p + 12) as i32,
    ]
}

fn put(m: Mem, p: u32, r: [i32; 4]) {
    for (i, v) in r.iter().enumerate() {
        m.st32(p + 4 * i as u32, *v as u32);
    }
}

fn empty(r: [i32; 4]) -> bool {
    r[2] <= r[0] || r[3] <= r[1]
}

fn SetRect(c: &mut Cpu) {
    let r = [
        arg(c, 1) as i32,
        arg(c, 2) as i32,
        arg(c, 3) as i32,
        arg(c, 4) as i32,
    ];
    put(c.mem(), arg(c, 0), r);
    ret_stdcall(c, 1, 5);
}

fn SetRectEmpty(c: &mut Cpu) {
    put(c.mem(), arg(c, 0), [0; 4]);
    ret_stdcall(c, 1, 1);
}

fn CopyRect(c: &mut Cpu) {
    let m = c.mem();
    let r = rect(m, arg(c, 1));
    put(m, arg(c, 0), r);
    ret_stdcall(c, 1, 2);
}

fn IsRectEmpty(c: &mut Cpu) {
    let r = empty(rect(c.mem(), arg(c, 0)));
    ret_stdcall(c, u32::from(r), 1);
}

fn EqualRect(c: &mut Cpu) {
    let m = c.mem();
    let r = rect(m, arg(c, 0)) == rect(m, arg(c, 1));
    ret_stdcall(c, u32::from(r), 2);
}

fn OffsetRect(c: &mut Cpu) {
    let m = c.mem();
    let (p, dx, dy) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32);
    let r = rect(m, p);
    put(m, p, [r[0] + dx, r[1] + dy, r[2] + dx, r[3] + dy]);
    ret_stdcall(c, 1, 3);
}

fn InflateRect(c: &mut Cpu) {
    let m = c.mem();
    let (p, dx, dy) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2) as i32);
    let r = rect(m, p);
    put(m, p, [r[0] - dx, r[1] - dy, r[2] + dx, r[3] + dy]);
    ret_stdcall(c, 1, 3);
}

fn IntersectRect(c: &mut Cpu) {
    let m = c.mem();
    let (d, a, b) = (arg(c, 0), rect(m, arg(c, 1)), rect(m, arg(c, 2)));
    let r = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    let ok = !empty(r);
    put(m, d, if ok { r } else { [0; 4] });
    ret_stdcall(c, u32::from(ok), 3);
}

fn UnionRect(c: &mut Cpu) {
    let m = c.mem();
    let (d, a, b) = (arg(c, 0), rect(m, arg(c, 1)), rect(m, arg(c, 2)));
    let r = if empty(a) {
        b
    } else if empty(b) {
        a
    } else {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    };
    put(m, d, r);
    ret_stdcall(c, u32::from(!empty(r)), 3);
}

fn PtInRect(c: &mut Cpu) {
    let m = c.mem();
    let r = rect(m, arg(c, 0));
    let (x, y) = (arg(c, 1) as i32, arg(c, 2) as i32);
    let inside = x >= r[0] && x < r[2] && y >= r[1] && y < r[3];
    ret_stdcall(c, u32::from(inside), 3);
}

// --- strings ---------------------------------------------------------------------------------------------------

/// `LoadStringA(instance, id, buffer, size)`: string tables hold 16 strings a resource (id / 16 +
/// 1), each a length and UTF-16 text.
fn LoadStringA(c: &mut Cpu) {
    let m = c.mem();
    let (h, id, buf, n) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let text = resource(m, h, RT_STRING, (id >> 4) + 1).and_then(|(a, _)| {
        let mut p = a;
        for _ in 0..(id & 15) {
            p += 2 + 2 * u32::from(m.ld16(p));
        }
        let len = u32::from(m.ld16(p));
        (len > 0).then(|| {
            (0..len)
                .map(|i| crate::codepage::from_unicode(m.ld16(p + 2 + 2 * i)).unwrap_or(b'?'))
                .collect::<Vec<u8>>()
        })
    });
    let r = match text {
        Some(t) if n > 0 => {
            let b: Vec<u8> = t.into_iter().take(n as usize - 1).collect();
            put_bytes(m, buf, &b);
            b.len() as u32
        }
        _ => {
            if n > 0 && buf != 0 {
                m.st8(buf, 0);
            }
            0
        }
    };
    ret_stdcall(c, r, 4);
}

/// `wsprintfA(buffer, format, ...)`: cdecl.
fn wsprintfA(c: &mut Cpu) {
    let m = c.mem();
    let (buf, fmt) = (arg(c, 0), arg(c, 1));
    let out = crate::crtfmt::printf(
        &bytes(m, fmt),
        &mut crate::msvcrt::GuestArgs {
            m,
            p: c.r[ESP] + 12,
        },
    );
    let out: Vec<u8> = out.into_iter().take(1023).collect();
    put_bytes(m, buf, &out);
    imports::ret_cdecl(c, out.len() as u32);
}

fn wvsprintfA(c: &mut Cpu) {
    let m = c.mem();
    let (buf, fmt, va) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let out = crate::crtfmt::printf(&bytes(m, fmt), &mut crate::msvcrt::GuestArgs { m, p: va });
    let out: Vec<u8> = out.into_iter().take(1023).collect();
    put_bytes(m, buf, &out);
    ret_stdcall(c, out.len() as u32, 3);
}

fn upper(b: u8) -> u8 {
    match b {
        b'a'..=b'z' => b - 32,
        0xe0..=0xfe if b != 0xf7 => b - 32,
        _ => b,
    }
}

/// `CharUpperA`: a string, or one character in the low word.
fn CharUpperA(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    if p < 0x1_0000 {
        return ret_stdcall(c, u32::from(upper(p as u8)), 1);
    }
    let b: Vec<u8> = bytes(m, p).into_iter().map(upper).collect();
    m.write(p, &b);
    ret_stdcall(c, p, 1);
}

fn CharNextA(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let r = if m.ld8(p) == 0 { p } else { p + 1 };
    ret_stdcall(c, r, 1);
}

fn copy_chars(c: &mut Cpu) {
    let m = c.mem();
    let (s, d) = (arg(c, 0), arg(c, 1));
    let b = bytes(m, s);
    put_bytes(m, d, &b);
    ret_stdcall(c, 1, 2);
}

fn CharToOemA(c: &mut Cpu) {
    copy_chars(c)
}

fn OemToCharA(c: &mut Cpu) {
    copy_chars(c)
}

// --- icons, cursors, bitmaps --------------------------------------------------------------------------------------

fn LoadIconA(c: &mut Cpu) {
    ret_stdcall(c, 0x0003_0020, 2);
}

fn LoadCursorA(c: &mut Cpu) {
    ret_stdcall(c, 0x0003_0010, 2);
}

fn DestroyIcon(c: &mut Cpu) {
    ret_stdcall(c, 1, 1);
}

fn DestroyCursor(c: &mut Cpu) {
    ret_stdcall(c, 1, 1);
}

/// A bitmap resource (a BITMAPINFO and its bits) as a GDI bitmap.
fn load_bitmap(c: &mut Cpu, h: u32, name: u32) -> u32 {
    let m = c.mem();
    let Some((a, _)) = resource(m, h, RT_BITMAP, name) else {
        return 0;
    };
    let hsize = m.ld32(a);
    let bpp = u32::from(m.ld16(a + 14));
    let used = m.ld32(a + 32);
    let colors = if bpp <= 8 {
        if used == 0 {
            1 << bpp
        } else {
            used
        }
    } else if m.ld32(a + 16) == 3 {
        3
    } else {
        0
    };
    let bits = a + hsize + 4 * colors;
    let f = imports::address("gdi32.dll", "CreateDIBSection");
    let out = (c.r[ESP] - 0x80) & !15;
    let saved = c.r[ESP];
    c.r[ESP] = out - 0x40;
    let hb = call_guest(c, f, &[0, a, 0, out, 0, 0]);
    c.r[ESP] = saved;
    if hb != 0 {
        let dst = m.ld32(out);
        let w = m.ld32(a + 4);
        let hh = (m.ld32(a + 8) as i32).unsigned_abs();
        let pitch = ((w * bpp).div_ceil(32)) * 4;
        let mut buf = vec![0u8; (pitch * hh) as usize];
        m.read(bits, &mut buf);
        m.write(dst, &buf);
        if rc_runtime::host::env("RC_TRACE").is_some_and(|t| t.contains("gdi")) {
            rc_runtime::log!("[gdi] bitmap {name:#x}: {w}x{hh}x{bpp} at {a:#x}, {} bytes from {bits:#x} to {dst:#x}: {:02x?}", buf.len(), &buf[..buf.len().min(24)]);
        }
    }
    hb
}

fn LoadBitmapA(c: &mut Cpu) {
    let (h, name) = (arg(c, 0), arg(c, 1));
    let r = load_bitmap(c, h, name);
    ret_stdcall(c, r, 2);
}

/// `LoadImageA(instance, name, type, cx, cy, flags)`: bitmaps from resources (or a file with
/// LR_LOADFROMFILE 0x10, which is not supported), icons and cursors as handles.
fn LoadImageA(c: &mut Cpu) {
    let (h, name, ty, flags) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 5));
    let r = match ty {
        0 if flags & 0x10 == 0 => load_bitmap(c, h, name),
        1 => 0x0003_0020,
        2 => 0x0003_0010,
        _ => 0,
    };
    ret_stdcall(c, r, 6);
}

// --- system colours and drawing helpers ------------------------------------------------------------------------------

/// The classic Windows 98 colours (COLORREF), by COLOR_* index.
pub fn sys_color(i: u32) -> u32 {
    const C: [u32; 31] = [
        0xc8d0d4, 0xa56e3a, 0x6a240a, 0x808080, 0xc8d0d4, 0xffffff, 0x000000, 0x000000, 0x000000,
        0xffffff, 0xc8d0d4, 0xc8d0d4, 0x808080, 0x6a240a, 0xffffff, 0xc8d0d4, 0x808080, 0x808080,
        0x000000, 0xc8d0d4, 0xffffff, 0x404040, 0xc8d0d4, 0x000000, 0xe1ffff, 0xb5b5b5, 0x800000,
        0xf0caa6, 0xc0c0c0, 0x6a240a, 0xc8d0d4,
    ];
    C.get(i as usize).copied().unwrap_or(0)
}

fn GetSysColor(c: &mut Cpu) {
    let v = sys_color(arg(c, 0));
    ret_stdcall(c, v, 1);
}

fn GetSysColorBrush(c: &mut Cpu) {
    let v = crate::gdi::solid_brush(sys_color(arg(c, 0)));
    ret_stdcall(c, v, 1);
}

fn FillRect(c: &mut Cpu) {
    let m = c.mem();
    let (dc, r, br) = (arg(c, 0), arg(c, 1), arg(c, 2));
    crate::gdi::fill_rect(m, dc, rect(m, r), br);
    ret_stdcall(c, 1, 3);
}

fn FrameRect(c: &mut Cpu) {
    let m = c.mem();
    let (dc, p, br) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let [l, t, r, b] = rect(m, p);
    for e in [
        [l, t, r, t + 1],
        [l, b - 1, r, b],
        [l, t, l + 1, b],
        [r - 1, t, r, b],
    ] {
        crate::gdi::fill_rect(m, dc, e, br);
    }
    ret_stdcall(c, 1, 3);
}

fn InvertRect(c: &mut Cpu) {
    ret_stdcall(c, 1, 2);
}

fn DrawFocusRect(c: &mut Cpu) {
    ret_stdcall(c, 1, 2);
}

fn DrawEdge(c: &mut Cpu) {
    ret_stdcall(c, 1, 4);
}

/// `DrawTextA(dc, text, n, rect, format)`: one line (DT_SINGLELINE or not), DT_CENTER 1,
/// DT_RIGHT 2, DT_VCENTER 4, DT_BOTTOM 8, DT_CALCRECT 0x400; returns the height.
fn DrawTextA(c: &mut Cpu) {
    let m = c.mem();
    let (dc, s, n, r, fmt) = (arg(c, 0), arg(c, 1), arg(c, 2) as i32, arg(c, 3), arg(c, 4));
    let text = if n < 0 {
        bytes(m, s)
    } else {
        m.cstr(s, n as usize)
    };
    let lines: Vec<&[u8]> = text
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .collect();
    let [l, t, rr, b] = rect(m, r);
    let (mut wmax, mut total) = (0, 0);
    let sizes: Vec<(i32, i32)> = lines
        .iter()
        .map(|ln| crate::gdi::text_extent(dc, ln))
        .collect();
    for (w, h) in &sizes {
        wmax = wmax.max(*w);
        total += h;
    }
    if fmt & 0x400 != 0 {
        put(m, r, [l, t, l + wmax, t + total]);
        return ret_stdcall(c, total as u32, 5);
    }
    let mut y = match fmt & 0xc {
        4 => t + (b - t - total) / 2,
        8 => b - total,
        _ => t,
    };
    for (ln, (w, h)) in lines.iter().zip(sizes) {
        let x = match fmt & 3 {
            1 => l + (rr - l - w) / 2,
            2 => rr - w,
            _ => l,
        };
        crate::gdi::draw_text(m, dc, x, y, ln, None);
        y += h;
    }
    ret_stdcall(c, total as u32, 5);
}

fn GrayStringA(c: &mut Cpu) {
    let m = c.mem();
    let (dc, s, n, x, y) = (
        arg(c, 0),
        arg(c, 3),
        arg(c, 4) as i32,
        arg(c, 5) as i32,
        arg(c, 6) as i32,
    );
    let text = if n <= 0 {
        bytes(m, s)
    } else {
        m.cstr(s, n as usize)
    };
    crate::gdi::draw_text(m, dc, x, y, &text, None);
    ret_stdcall(c, 1, 9);
}

fn TabbedTextOutA(c: &mut Cpu) {
    let m = c.mem();
    let (dc, x, y, s, n) = (
        arg(c, 0),
        arg(c, 1) as i32,
        arg(c, 2) as i32,
        arg(c, 3),
        arg(c, 4) as i32,
    );
    let text = m.cstr(s, n.max(0) as usize);
    let w = crate::gdi::draw_text(m, dc, x, y, &text, None);
    let (_, h) = crate::gdi::text_extent(dc, &text);
    ret_stdcall(c, ((h as u32) << 16) | (w as u32 & 0xffff), 8);
}

fn GetTabbedTextExtentA(c: &mut Cpu) {
    let m = c.mem();
    let (dc, s, n) = (arg(c, 0), arg(c, 1), arg(c, 2) as i32);
    let (w, h) = crate::gdi::text_extent(dc, &m.cstr(s, n.max(0) as usize));
    ret_stdcall(c, ((h as u32) << 16) | (w as u32 & 0xffff), 5);
}

// --- the rest: clipboard, help, MDI, DDE -------------------------------------------------------------------------

fn IsClipboardFormatAvailable(c: &mut Cpu) {
    ret_stdcall(c, 0, 1);
}

fn CountClipboardFormats(c: &mut Cpu) {
    ret_stdcall(c, 0, 0);
}

fn RegisterClipboardFormatA(c: &mut Cpu) {
    static N: Mutex<u32> = Mutex::new(0xc100);
    let mut n = N.lock().expect("clipboard");
    *n += 1;
    let v = *n;
    drop(n);
    ret_stdcall(c, v, 1);
}

fn WinHelpA(c: &mut Cpu) {
    ret_stdcall(c, 0, 4);
}

fn SetWindowContextHelpId(c: &mut Cpu) {
    ret_stdcall(c, 1, 2);
}

fn DefFrameProcA(c: &mut Cpu) {
    let (h, msg, w, l) = (arg(c, 0), arg(c, 2), arg(c, 3), arg(c, 4));
    let r = crate::user32::def_window_proc(c, h, msg, w, l);
    ret_stdcall(c, r, 5);
}

fn DefMDIChildProcA(c: &mut Cpu) {
    let (h, msg, w, l) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let r = crate::user32::def_window_proc(c, h, msg, w, l);
    ret_stdcall(c, r, 4);
}

fn TranslateMDISysAccel(c: &mut Cpu) {
    ret_stdcall(c, 0, 2);
}

fn ReuseDDElParam(c: &mut Cpu) {
    let (lo, hi) = (arg(c, 3), arg(c, 4));
    ret_stdcall(c, (hi << 16) | (lo & 0xffff), 5);
}

fn UnpackDDElParam(c: &mut Cpu) {
    let m = c.mem();
    let (l, lo, hi) = (arg(c, 1), arg(c, 2), arg(c, 3));
    if lo != 0 {
        m.st32(lo, l & 0xffff);
    }
    if hi != 0 {
        m.st32(hi, l >> 16);
    }
    ret_stdcall(c, 1, 4);
}

macro_rules! table {
    ($($f:ident),* $(,)?) => {
        &[$((stringify!($f), $f as rc_runtime::dispatch::GuestFn)),*]
    };
}

pub fn register() {
    imports::register(
        "user32.dll",
        table![
            LoadMenuA,
            CreateMenu,
            DestroyMenu,
            GetMenu,
            SetMenu,
            GetSystemMenu,
            DrawMenuBar,
            GetSubMenu,
            GetMenuItemCount,
            GetMenuItemID,
            GetMenuState,
            GetMenuStringA,
            EnableMenuItem,
            CheckMenuItem,
            CheckMenuRadioItem,
            AppendMenuA,
            InsertMenuA,
            ModifyMenuA,
            DeleteMenu,
            RemoveMenu,
            SetMenuItemBitmaps,
            GetMenuCheckMarkDimensions,
            TrackPopupMenu,
            LoadAcceleratorsA,
            CopyAcceleratorTableA,
            TranslateAcceleratorA,
            CreateDialogIndirectParamA,
            rc_DialogProc,
            EndDialog,
            IsDialogMessageA,
            GetNextDlgTabItem,
            GetNextDlgGroupItem,
            MapDialogRect,
            GetDialogBaseUnits,
            SendDlgItemMessageA,
            CheckDlgButton,
            CheckRadioButton,
            IsDlgButtonChecked,
            SetDlgItemTextA,
            GetDlgItemTextA,
            SetDlgItemInt,
            GetDlgItemInt,
            SetScrollPos,
            GetScrollPos,
            SetScrollRange,
            GetScrollRange,
            SetScrollInfo,
            GetScrollInfo,
            ShowScrollBar,
            ScrollWindow,
            ScrollWindowEx,
            SetRect,
            SetRectEmpty,
            CopyRect,
            IsRectEmpty,
            EqualRect,
            OffsetRect,
            InflateRect,
            IntersectRect,
            UnionRect,
            PtInRect,
            LoadStringA,
            wsprintfA,
            wvsprintfA,
            CharUpperA,
            CharNextA,
            CharToOemA,
            OemToCharA,
            LoadIconA,
            LoadCursorA,
            DestroyIcon,
            DestroyCursor,
            LoadBitmapA,
            LoadImageA,
            GetSysColor,
            GetSysColorBrush,
            FillRect,
            FrameRect,
            InvertRect,
            DrawFocusRect,
            DrawEdge,
            DrawTextA,
            GrayStringA,
            TabbedTextOutA,
            GetTabbedTextExtentA,
            IsClipboardFormatAvailable,
            CountClipboardFormats,
            RegisterClipboardFormatA,
            WinHelpA,
            SetWindowContextHelpId,
            DefFrameProcA,
            DefMDIChildProcA,
            TranslateMDISysAccel,
            ReuseDDElParam,
            UnpackDDElParam,
        ],
    );
}
