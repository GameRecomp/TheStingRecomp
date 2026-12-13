// SPDX-License-Identifier: MIT
//! user32: windows as MFC needs them. Window classes and window procedures, the creation and
//! destruction sequences (CBT hook, `WM_NCCREATE`, `WM_CREATE`, ..., `WM_NCDESTROY`), re-entrant
//! `SendMessage`, one message queue with timers and `WM_PAINT`, window longs (subclassing
//! through `GWL_WNDPROC`), properties, hooks, focus, capture and activation, geometry. Input
//! reaches the queue from the platform layer (`post_input`) and goes to the window that has the
//! capture or the focus.
//!
//! Windows have no non-client area: the window and client rectangles have the same size (the
//! game draws its own frame in full screen and asks for a borderless one). Menus, dialogs,
//! accelerators, scroll bars and the GDI-backed drawing helpers are in [`crate::user32_ui`].

#![allow(non_snake_case)]

use rc_runtime::cpu::Cpu;
use rc_runtime::dispatch::call_guest;
use rc_runtime::imports::{self, ret_stdcall};
use rc_runtime::mem::Mem;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, MutexGuard};

pub const WM_CREATE: u32 = 0x0001;
pub const WM_DESTROY: u32 = 0x0002;
pub const WM_MOVE: u32 = 0x0003;
pub const WM_SIZE: u32 = 0x0005;
pub const WM_ACTIVATE: u32 = 0x0006;
pub const WM_SETFOCUS: u32 = 0x0007;
pub const WM_KILLFOCUS: u32 = 0x0008;
pub const WM_ENABLE: u32 = 0x000a;
pub const WM_SETTEXT: u32 = 0x000c;
pub const WM_GETTEXT: u32 = 0x000d;
pub const WM_GETTEXTLENGTH: u32 = 0x000e;
pub const WM_PAINT: u32 = 0x000f;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_QUIT: u32 = 0x0012;
pub const WM_ERASEBKGND: u32 = 0x0014;
pub const WM_SHOWWINDOW: u32 = 0x0018;
pub const WM_ACTIVATEAPP: u32 = 0x001c;
pub const WM_SETCURSOR: u32 = 0x0020;
pub const WM_MOUSEACTIVATE: u32 = 0x0021;
pub const WM_GETMINMAXINFO: u32 = 0x0024;
pub const WM_WINDOWPOSCHANGING: u32 = 0x0046;
pub const WM_WINDOWPOSCHANGED: u32 = 0x0047;
pub const WM_NCCREATE: u32 = 0x0081;
pub const WM_NCDESTROY: u32 = 0x0082;
pub const WM_NCCALCSIZE: u32 = 0x0083;
pub const WM_NCHITTEST: u32 = 0x0084;
pub const WM_NCACTIVATE: u32 = 0x0086;
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_CHAR: u32 = 0x0102;
pub const WM_SYSKEYDOWN: u32 = 0x0104;
pub const WM_SYSKEYUP: u32 = 0x0105;
pub const WM_COMMAND: u32 = 0x0111;
pub const WM_SYSCOMMAND: u32 = 0x0112;
pub const WM_TIMER: u32 = 0x0113;
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_LBUTTONDBLCLK: u32 = 0x0203;
pub const WM_RBUTTONDOWN: u32 = 0x0204;
pub const WM_RBUTTONUP: u32 = 0x0205;
pub const WM_MBUTTONDOWN: u32 = 0x0207;
pub const WM_MBUTTONUP: u32 = 0x0208;
pub const WM_MOUSEWHEEL: u32 = 0x020a;
pub const WM_PARENTNOTIFY: u32 = 0x0210;

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
const WS_MAXIMIZE: u32 = 0x0100_0000;
const WS_EX_NOPARENTNOTIFY: u32 = 0x4;
const CS_DBLCLKS: u32 = 0x8;
const CW_USEDEFAULT: u32 = 0x8000_0000;

/// The desktop's handle (`GetDesktopWindow`), never a real window here.
pub const DESKTOP: u32 = 0x0001_0000;
const FIRST_HWND: u32 = 0x0001_0010;

#[derive(Debug, Clone, Copy)]
pub struct Msg {
    pub hwnd: u32,
    pub msg: u32,
    pub wparam: u32,
    pub lparam: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct Class {
    pub name: String,
    pub atom: u32,
    pub style: u32,
    pub proc_: u32,
    pub cls_extra: u32,
    pub wnd_extra: u32,
    pub instance: u32,
    pub icon: u32,
    pub cursor: u32,
    pub brush: u32,
    pub menu_name: u32,
    pub extra: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct Window {
    pub class: usize,
    pub proc_: u32,
    pub style: u32,
    pub ex_style: u32,
    pub parent: u32,
    pub owner: u32,
    pub id: u32,
    pub instance: u32,
    pub user: u32,
    /// Position relative to the parent's client area (the screen for a top-level window).
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub text: Vec<u8>,
    pub extra: Vec<u8>,
    pub props: Vec<(String, u32)>,
    pub menu: u32,
    /// Needs a `WM_PAINT`.
    pub invalid: bool,
    pub destroying: bool,
}

struct Timer {
    hwnd: u32,
    id: u32,
    elapse_ms: u64,
    proc_: u32,
    due_ms: u64,
}

struct Hook {
    handle: u32,
    kind: i32,
    proc_: u32,
}

pub(crate) struct State {
    pub classes: Vec<Class>,
    pub windows: BTreeMap<u32, Window>,
    next_hwnd: u32,
    queue: VecDeque<Msg>,
    timers: Vec<Timer>,
    hooks: Vec<Hook>,
    next_hook: u32,
    focus: u32,
    active: u32,
    capture: u32,
    quit: Option<u32>,
    pub cursor: (i32, i32),
    cursor_shown: i32,
    keys: [bool; 256],
    toggled: [bool; 256],
    last_msg_time: u32,
    last_msg_pos: (i32, i32),
    /// The last left click, for double clicks (time, position, window).
    last_click: (u64, i32, i32, u32),
    screen: (i32, i32),
}

static STATE: Mutex<State> = Mutex::new(State {
    classes: Vec::new(),
    windows: BTreeMap::new(),
    next_hwnd: FIRST_HWND,
    queue: VecDeque::new(),
    timers: Vec::new(),
    hooks: Vec::new(),
    next_hook: 0x0006_0010,
    focus: 0,
    active: 0,
    capture: 0,
    quit: None,
    cursor: (320, 240),
    cursor_shown: 0,
    keys: [false; 256],
    toggled: [false; 256],
    last_msg_time: 0,
    last_msg_pos: (0, 0),
    last_click: (0, 0, 0, 0),
    screen: (1024, 768),
});

pub(crate) fn st() -> MutexGuard<'static, State> {
    STATE.lock().expect("user32")
}

fn arg(c: &Cpu, n: u32) -> u32 {
    c.arg(n)
}

fn now_ms() -> u64 {
    rc_runtime::clock::ticks_ms()
}

// --- the platform's side -------------------------------------------------------------------------

/// The first top-level window that is visible, else the first one.
pub fn main_window() -> u32 {
    let s = st();
    let top = |w: &&Window| w.style & WS_CHILD == 0;
    s.windows
        .iter()
        .find(|(_, w)| top(w) && w.style & WS_VISIBLE != 0)
        .or_else(|| s.windows.iter().find(|(_, w)| top(w)))
        .map_or(0, |(h, _)| *h)
}

/// Input from the platform: keys to the focus (or the active window), the mouse to the capture
/// (or the main window), queued for the game's message loop.
pub fn post_input(m: Msg) {
    let main = main_window();
    let mut s = st();
    let mut m = m;
    match m.msg {
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
            let vk = (m.wparam & 0xff) as usize;
            let down = matches!(m.msg, WM_KEYDOWN | WM_SYSKEYDOWN);
            if down && !s.keys[vk] {
                s.toggled[vk] = !s.toggled[vk];
            }
            s.keys[vk] = down;
            m.hwnd = [s.focus, s.active, main]
                .into_iter()
                .find(|&h| h != 0)
                .unwrap_or(0);
        }
        // A letter from a keyboard on the screen goes where the keys go.
        WM_CHAR => {
            let to = [s.focus, s.active, main];
            m.hwnd = to.into_iter().find(|&h| h != 0).unwrap_or(0);
        }
        _ => {
            if m.msg == WM_MOUSEMOVE {
                s.cursor = (
                    (m.lparam & 0xffff) as i16 as i32,
                    (m.lparam >> 16) as i16 as i32,
                );
            }
            // Over a WebBrowser control of ours, its input (links, scrolling).
            let (cx, cy) = s.cursor;
            drop(s);
            if crate::webbrowser::input(m.msg, m.wparam, cx, cy) {
                return;
            }
            s = st();
            let button = match m.msg {
                WM_LBUTTONDOWN | WM_LBUTTONUP => Some(0x01),
                WM_RBUTTONDOWN | WM_RBUTTONUP => Some(0x02),
                WM_MBUTTONDOWN | WM_MBUTTONUP => Some(0x04),
                _ => None,
            };
            if let Some(vk) = button {
                s.keys[vk] = matches!(m.msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN);
            }
            m.hwnd = if s.capture != 0 { s.capture } else { main };
            // The wheel: how far in wparam's high word; to the window with the keys, its point
            // the screen's.
            let mut wheel = 0;
            if m.msg == WM_MOUSEWHEEL {
                wheel = m.wparam & 0xffff_0000;
                m.hwnd = [s.focus, s.active, main]
                    .into_iter()
                    .find(|&h| h != 0)
                    .unwrap_or(0);
                drop(s);
                let (ox, oy) = origin(main);
                m.lparam = (((cy + oy) as u32) << 16) | ((cx + ox) as u32 & 0xffff);
                s = st();
            }
            // MK_LBUTTON, MK_RBUTTON, MK_SHIFT, MK_CONTROL, MK_MBUTTON in wparam.
            m.wparam = wheel
                | u32::from(s.keys[1])
                | (u32::from(s.keys[4]) << 4)
                | (u32::from(s.keys[2]) << 1)
                | (u32::from(s.keys[0x10]) << 2)
                | (u32::from(s.keys[0x11]) << 3);
            if m.msg == WM_LBUTTONDOWN {
                let t = now_ms();
                let (lt, lx, ly, lw) = s.last_click;
                let class_dbl = s
                    .windows
                    .get(&m.hwnd)
                    .is_some_and(|w| s.classes[w.class].style & CS_DBLCLKS != 0);
                let (x, y) = s.cursor;
                if class_dbl
                    && lw == m.hwnd
                    && t.saturating_sub(lt) < 500
                    && (x - lx).abs() < 4
                    && (y - ly).abs() < 4
                {
                    m.msg = WM_LBUTTONDBLCLK;
                    s.last_click = (0, 0, 0, 0);
                } else {
                    s.last_click = (t, x, y, m.hwnd);
                }
            }
        }
    }
    if m.hwnd != 0 {
        s.queue.push_back(m);
    }
}

/// Queue a message for a window as `PostMessage` does (MCI's notifications).
pub fn post(m: Msg) {
    st().queue.push_back(m);
}

/// The host's window is closing: the main window goes at the game's next look for messages.
static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The program is to end: its main window is destroyed (a game may keep its settings then) and
/// `WM_QUIT` follows. Not asked with `WM_CLOSE`: a game may have a question for that, which
/// nobody sees any more.
pub fn close() {
    CLOSING.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn close_if_asked(c: &mut Cpu) {
    // On the thread the window belongs to.
    let here = rc_runtime::threads::current() == 1;
    if here && CLOSING.swap(false, std::sync::atomic::Ordering::Relaxed) {
        destroy(c, main_window());
        st().quit.get_or_insert(0);
    }
}

/// The pointer's position in the game's frame.
pub fn cursor() -> (i32, i32) {
    st().cursor
}

/// The main window's procedure, 0 before it exists.
pub fn wndproc() -> u32 {
    let h = main_window();
    st().windows.get(&h).map_or(0, |w| w.proc_)
}

/// The main window's size.
pub fn window_size() -> (u32, u32) {
    let h = main_window();
    st().windows
        .get(&h)
        .map_or((640, 480), |w| (w.w.max(0) as u32, w.h.max(0) as u32))
}

/// Whether a key is down (virtual key code).
pub fn key_down(vk: u32) -> bool {
    st().keys[(vk & 0xff) as usize]
}

// --- sending ------------------------------------------------------------------------------------

/// Call the window's procedure.
pub(crate) fn send(c: &mut Cpu, hwnd: u32, msg: u32, wparam: u32, lparam: u32) -> u32 {
    let proc_ = st().windows.get(&hwnd).map_or(0, |w| w.proc_);
    if proc_ == 0 {
        return 0;
    }
    call_guest(c, proc_, &[hwnd, msg, wparam, lparam])
}

fn exists(h: u32) -> bool {
    st().windows.contains_key(&h)
}

fn with<R>(h: u32, f: impl FnOnce(&mut Window) -> R) -> Option<R> {
    st().windows.get_mut(&h).map(f)
}

/// Scratch guest memory below the stack for structures passed with a message.
fn scratch(c: &Cpu, size: u32) -> u32 {
    (c.r[rc_runtime::cpu::ESP] - 0x100 - size) & !15
}

/// The screen position of a window's client area.
pub(crate) fn origin(h: u32) -> (i32, i32) {
    let s = st();
    let mut p = (0, 0);
    let mut k = h;
    while let Some(w) = s.windows.get(&k) {
        p.0 += w.x;
        p.1 += w.y;
        if w.style & WS_CHILD == 0 {
            break;
        }
        k = w.parent;
    }
    p
}

// --- classes ----------------------------------------------------------------------------------------

fn class_name(m: Mem, p: u32) -> String {
    if p < 0x1_0000 {
        format!("#{p}")
    } else {
        crate::codepage::decode(&m.cstr(p, 256)).to_ascii_uppercase()
    }
}

fn find_class(s: &State, name: &str) -> Option<usize> {
    s.classes.iter().position(|k| {
        k.name == name || name.strip_prefix('#').and_then(|a| a.parse::<u32>().ok()) == Some(k.atom)
    })
}

/// The predefined classes (MFC asks for them by name: `#32770` dialogs, buttons, statics, ...):
/// windows of them are created with `DefWindowProcA` as their procedure, dialogs with the
/// dialog manager's.
fn ensure_system_classes(s: &mut State) {
    if s.classes.iter().any(|k| k.name == "#32770") {
        return;
    }
    let def = imports::address("user32.dll", "DefWindowProcA");
    // Dialogs have the dialog manager's procedure as their class's (it calls the dialog
    // procedure), so a subclass made while the dialog is created (MFC's) passes messages on
    // to it.
    let dialog = imports::address("user32.dll", "rc_DialogProc");
    for name in [
        "#32770",
        "BUTTON",
        "STATIC",
        "EDIT",
        "LISTBOX",
        "COMBOBOX",
        "SCROLLBAR",
        "MDICLIENT",
    ] {
        let atom = 0xc100 + s.classes.len() as u32;
        s.classes.push(Class {
            name: name.into(),
            atom,
            style: 0,
            proc_: if name == "#32770" { dialog } else { def },
            cls_extra: 0,
            wnd_extra: if name == "#32770" { 30 } else { 0 },
            instance: 0,
            icon: 0,
            cursor: 0,
            brush: 0,
            menu_name: 0,
            extra: Vec::new(),
        });
    }
}

fn register_class(c: &mut Cpu, wc: u32, ex: bool) -> u32 {
    let m = c.mem();
    let b = if ex { wc + 4 } else { wc };
    let f = |o: u32| m.ld32(b + o);
    let name = class_name(m, f(36));
    let mut s = st();
    ensure_system_classes(&mut s);
    if find_class(&s, &name).is_some_and(|i| s.classes[i].instance == f(16)) {
        drop(s);
        crate::kernel32::set_error(1410); // ERROR_CLASS_ALREADY_EXISTS
        return 0;
    }
    let atom = 0xc100 + s.classes.len() as u32;
    let cls_extra = f(8);
    s.classes.push(Class {
        name,
        atom,
        style: f(0),
        proc_: f(4),
        cls_extra,
        wnd_extra: f(12),
        instance: f(16),
        icon: f(20),
        cursor: f(24),
        brush: f(28),
        menu_name: f(32),
        extra: vec![0; cls_extra as usize],
    });
    atom
}

fn RegisterClassA(c: &mut Cpu) {
    let a = register_class(c, arg(c, 0), false);
    ret_stdcall(c, a, 1);
}

fn UnregisterClassA(c: &mut Cpu) {
    let name = class_name(c.mem(), arg(c, 0));
    let mut s = st();
    if let Some(i) = find_class(&s, &name) {
        // Keep the index stable for existing windows: the class is renamed away.
        s.classes[i].name = format!("<unregistered {i}>");
    }
    drop(s);
    ret_stdcall(c, 1, 2);
}

fn GetClassInfoA(c: &mut Cpu) {
    let m = c.mem();
    let (name, out) = (class_name(m, arg(c, 1)), arg(c, 2));
    let mut s = st();
    ensure_system_classes(&mut s);
    let r = match find_class(&s, &name) {
        Some(i) => {
            let k = &s.classes[i];
            for (o, v) in [
                (0, k.style),
                (4, k.proc_),
                (8, k.cls_extra),
                (12, k.wnd_extra),
                (16, k.instance),
                (20, k.icon),
                (24, k.cursor),
                (28, k.brush),
                (32, k.menu_name),
                (36, m.ld32(out + 36)),
            ] {
                m.st32(out + o, v);
            }
            k.atom
        }
        None => 0,
    };
    drop(s);
    ret_stdcall(c, u32::from(r != 0), 3);
}

fn GetClassLongA(c: &mut Cpu) {
    let (h, i) = (arg(c, 0), arg(c, 1) as i32);
    let s = st();
    let r = s.windows.get(&h).map_or(0, |w| {
        let k = &s.classes[w.class];
        match i {
            -10 => k.brush,     // GCL_HBRBACKGROUND
            -12 => k.cursor,    // GCL_HCURSOR
            -14 => k.icon,      // GCL_HICON
            -24 => k.proc_,     // GCL_WNDPROC
            -26 => k.style,     // GCL_STYLE
            -32 => k.atom,      // GCW_ATOM
            -16 => k.instance,  // GCL_HMODULE
            -8 => k.menu_name,  // GCL_MENUNAME
            -18 => k.wnd_extra, // GCL_CBWNDEXTRA
            -20 => k.cls_extra, // GCL_CBCLSEXTRA
            n if n >= 0 => k
                .extra
                .get(n as usize..n as usize + 4)
                .map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap())),
            _ => 0,
        }
    });
    drop(s);
    ret_stdcall(c, r, 2);
}

fn GetClassNameA(c: &mut Cpu) {
    let m = c.mem();
    let (h, buf, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let name = {
        let s = st();
        s.windows.get(&h).map(|w| s.classes[w.class].name.clone())
    };
    let r = match name {
        Some(name) if n > 0 => {
            let b: Vec<u8> = name.bytes().take(n as usize - 1).collect();
            crate::msvcrt::put_bytes(m, buf, &b);
            b.len() as u32
        }
        _ => 0,
    };
    ret_stdcall(c, r, 3);
}

// --- hooks ---------------------------------------------------------------------------------------------

const WH_CBT: i32 = 5;
const HCBT_CREATEWND: u32 = 3;
const HCBT_DESTROYWND: u32 = 4;

fn SetWindowsHookExA(c: &mut Cpu) {
    let (kind, proc_) = (arg(c, 0) as i32, arg(c, 1));
    let h = {
        let mut s = st();
        let h = s.next_hook;
        s.next_hook += 4;
        s.hooks.push(Hook {
            handle: h,
            kind,
            proc_,
        });
        h
    };
    ret_stdcall(c, h, 4);
}

fn UnhookWindowsHookEx(c: &mut Cpu) {
    let h = arg(c, 0);
    st().hooks.retain(|k| k.handle != h);
    ret_stdcall(c, 1, 1);
}

/// The hooks of a kind, newest first.
fn hooks_of(kind: i32) -> Vec<(u32, u32)> {
    st().hooks
        .iter()
        .rev()
        .filter(|k| k.kind == kind)
        .map(|k| (k.handle, k.proc_))
        .collect()
}

fn CallNextHookEx(c: &mut Cpu) {
    let (h, code, w, l) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let next = {
        let s = st();
        let kind = s.hooks.iter().find(|k| k.handle == h).map(|k| k.kind);
        kind.and_then(|kind| {
            let chain: Vec<&Hook> = s.hooks.iter().rev().filter(|k| k.kind == kind).collect();
            let i = chain.iter().position(|k| k.handle == h)?;
            chain.get(i + 1).map(|k| k.proc_)
        })
    };
    let r = match next {
        Some(p) => call_guest(c, p, &[code, w, l]),
        None => 0,
    };
    ret_stdcall(c, r, 4);
}

/// Run the CBT hooks with `code`: true if one of them refused (returned non-zero).
fn cbt(c: &mut Cpu, code: u32, w: u32, l: u32) -> bool {
    for (_, p) in hooks_of(WH_CBT).into_iter().take(1) {
        if call_guest(c, p, &[code, w, l]) != 0 {
            return true;
        }
    }
    false
}

// --- creation and destruction -----------------------------------------------------------------------------

fn CreateWindowExA(c: &mut Cpu) {
    let m = c.mem();
    let a: Vec<u32> = (0..12).map(|i| arg(c, i)).collect();
    let (ex_style, class_p, name_p, style) = (a[0], a[1], a[2], a[3]);
    let (mut x, mut y, mut w, mut h) = (a[4] as i32, a[5] as i32, a[6] as i32, a[7] as i32);
    let (parent, menu, instance, param) = (a[8], a[9], a[10], a[11]);
    let class_s = class_name(m, class_p);
    let name = if name_p == 0 {
        Vec::new()
    } else {
        m.cstr(name_p, 1024)
    };
    let mut s = st();
    ensure_system_classes(&mut s);
    let Some(ci) = find_class(&s, &class_s) else {
        drop(s);
        crate::kernel32::log::warn(&format!("CreateWindowExA: no class {class_s}"));
        crate::kernel32::set_error(1407);
        return ret_stdcall(c, 0, 12);
    };
    let child = style & WS_CHILD != 0;
    if x as u32 == CW_USEDEFAULT {
        x = 0;
        y = 0;
    }
    if w as u32 == CW_USEDEFAULT {
        let (sw, sh) = if child {
            s.windows.get(&parent).map_or(s.screen, |p| (p.w, p.h))
        } else {
            s.screen
        };
        w = sw;
        h = sh;
    }
    let hwnd = s.next_hwnd;
    s.next_hwnd += 4;
    let class = s.classes[ci].clone();
    let (owner, parent) = if child { (0, parent) } else { (parent, 0) };
    s.windows.insert(
        hwnd,
        Window {
            class: ci,
            proc_: class.proc_,
            style,
            ex_style,
            parent,
            owner,
            id: if child { menu } else { 0 },
            instance,
            user: 0,
            x,
            y,
            w,
            h,
            text: name,
            extra: vec![0; class.wnd_extra as usize],
            props: Vec::new(),
            menu: if child { 0 } else { menu },
            invalid: true,
            destroying: false,
        },
    );
    drop(s);
    // CREATESTRUCT (lpCreateParams, hInstance, hMenu, hwndParent, cy, cx, y, x, style, lpszName,
    // lpszClass, dwExStyle) and CBT_CREATEWND (lpcs, hwndInsertAfter).
    let cs = scratch(c, 0x80);
    for (o, v) in [
        (0, param),
        (4, instance),
        (8, menu),
        (12, if child { parent } else { owner }),
        (16, h as u32),
        (20, w as u32),
        (24, y as u32),
        (28, x as u32),
        (32, style),
        (36, name_p),
        (40, class_p),
        (44, ex_style),
    ] {
        m.st32(cs + o, v);
    }
    let cbtw = cs + 0x40;
    m.st32(cbtw, cs);
    m.st32(cbtw + 4, 0);
    let saved_esp = c.r[rc_runtime::cpu::ESP];
    c.r[rc_runtime::cpu::ESP] = cs - 0x20;
    let fail = |c: &mut Cpu| {
        st().windows.remove(&hwnd);
        c.r[rc_runtime::cpu::ESP] = saved_esp;
        ret_stdcall(c, 0, 12)
    };
    if cbt(c, HCBT_CREATEWND, hwnd, cbtw) {
        return fail(c);
    }
    // MINMAXINFO: reserved, max size, max position, min track, max track.
    let mmi = cs + 0x50;
    for (o, v) in [
        (8, 0x4000u32),
        (12, 0x4000),
        (24, 0),
        (28, 0),
        (32, 0x4000),
        (36, 0x4000),
    ] {
        m.st32(mmi + o, v);
    }
    if !child {
        send(c, hwnd, WM_GETMINMAXINFO, 0, mmi);
    }
    if send(c, hwnd, WM_NCCREATE, 0, cs) == 0 {
        return fail(c);
    }
    let r = cs + 0x70;
    m.st32(r, x as u32);
    m.st32(r + 4, y as u32);
    m.st32(r + 8, (x + w) as u32);
    m.st32(r + 12, (y + h) as u32);
    send(c, hwnd, WM_NCCALCSIZE, 0, r);
    if send(c, hwnd, WM_CREATE, 0, cs) as i32 == -1 {
        destroy(c, hwnd);
        c.r[rc_runtime::cpu::ESP] = saved_esp;
        return ret_stdcall(c, 0, 12);
    }
    if !exists(hwnd) {
        c.r[rc_runtime::cpu::ESP] = saved_esp;
        return ret_stdcall(c, 0, 12);
    }
    let (cw, ch) = with(hwnd, |w| (w.w, w.h)).unwrap_or((0, 0));
    send(
        c,
        hwnd,
        WM_SIZE,
        0,
        ((ch as u32) << 16) | (cw as u32 & 0xffff),
    );
    send(
        c,
        hwnd,
        WM_MOVE,
        0,
        ((y as u32) << 16) | (x as u32 & 0xffff),
    );
    if child && ex_style & WS_EX_NOPARENTNOTIFY == 0 && parent != 0 {
        let id = with(hwnd, |w| w.id).unwrap_or(0);
        send(c, parent, WM_PARENTNOTIFY, (id << 16) | WM_CREATE, hwnd);
    }
    if style & WS_VISIBLE != 0 {
        show(c, hwnd, true);
    }
    c.r[rc_runtime::cpu::ESP] = saved_esp;
    ret_stdcall(c, hwnd, 12);
}

fn children(h: u32) -> Vec<u32> {
    st().windows
        .iter()
        .filter(|(_, w)| w.style & WS_CHILD != 0 && w.parent == h)
        .map(|(k, _)| *k)
        .collect()
}

fn owned(h: u32) -> Vec<u32> {
    st().windows
        .iter()
        .filter(|(_, w)| w.style & WS_CHILD == 0 && w.owner == h)
        .map(|(k, _)| *k)
        .collect()
}

fn destroy(c: &mut Cpu, hwnd: u32) {
    if with(hwnd, |w| std::mem::replace(&mut w.destroying, true)) != Some(false) {
        return;
    }
    cbt(c, HCBT_DESTROYWND, hwnd, 0);
    for o in owned(hwnd) {
        destroy(c, o);
    }
    send(c, hwnd, WM_DESTROY, 0, 0);
    for k in children(hwnd) {
        destroy(c, k);
    }
    send(c, hwnd, WM_NCDESTROY, 0, 0);
    let mut guard = st();
    let s = &mut *guard;
    s.windows.remove(&hwnd);
    s.timers.retain(|t| t.hwnd != hwnd);
    for f in [&mut s.focus, &mut s.active, &mut s.capture] {
        if *f == hwnd {
            *f = 0;
        }
    }
    s.queue.retain(|m| m.hwnd != hwnd);
}

fn DestroyWindow(c: &mut Cpu) {
    let h = arg(c, 0);
    let ok = exists(h);
    destroy(c, h);
    ret_stdcall(c, u32::from(ok), 1);
}

// --- DefWindowProc --------------------------------------------------------------------------------------

pub(crate) fn def_window_proc(c: &mut Cpu, hwnd: u32, msg: u32, wparam: u32, lparam: u32) -> u32 {
    let m = c.mem();
    match msg {
        WM_NCCREATE => 1,
        WM_CLOSE => {
            destroy(c, hwnd);
            0
        }
        WM_SETTEXT => {
            let t = if lparam == 0 {
                Vec::new()
            } else {
                m.cstr(lparam, 1024)
            };
            with(hwnd, |w| w.text = t);
            1
        }
        WM_GETTEXT => {
            let t = with(hwnd, |w| w.text.clone()).unwrap_or_default();
            if wparam == 0 {
                0
            } else {
                let b: Vec<u8> = t.into_iter().take(wparam as usize - 1).collect();
                crate::msvcrt::put_bytes(m, lparam, &b);
                b.len() as u32
            }
        }
        WM_GETTEXTLENGTH => with(hwnd, |w| w.text.len() as u32).unwrap_or(0),
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => 1,     // HTCLIENT
        WM_MOUSEACTIVATE => 1, // MA_ACTIVATE
        WM_NCACTIVATE => 1,
        WM_PAINT => {
            with(hwnd, |w| w.invalid = false);
            0
        }
        WM_SYSCOMMAND if wparam & 0xfff0 == 0xf060 => {
            send(c, hwnd, WM_CLOSE, 0, 0); // SC_CLOSE
            0
        }
        WM_WINDOWPOSCHANGED => {
            // WINDOWPOS: hwnd, insertAfter, x, y, cx, cy, flags.
            let flags = m.ld32(lparam + 24);
            let (x, y, cx, cy) = (
                m.ld32(lparam + 8),
                m.ld32(lparam + 12),
                m.ld32(lparam + 16),
                m.ld32(lparam + 20),
            );
            if flags & 0x1 == 0 {
                send(c, hwnd, WM_SIZE, 0, (cy << 16) | (cx & 0xffff));
            }
            if flags & 0x2 == 0 {
                send(c, hwnd, WM_MOVE, 0, (y << 16) | (x & 0xffff));
            }
            0
        }
        WM_SETCURSOR => 0,
        WM_ACTIVATE => {
            if wparam & 0xffff != 0 {
                set_focus(c, hwnd);
            }
            0
        }
        0x0011 => 1,                                            // WM_QUERYENDSESSION
        0x0019 | 0x0132..=0x0138 => crate::gdi::stock_brush(0), // WM_CTLCOLOR*: white
        _ => 0,
    }
}

fn DefWindowProcA(c: &mut Cpu) {
    let (h, msg, w, l) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let r = def_window_proc(c, h, msg, w, l);
    ret_stdcall(c, r, 4);
}

fn CallWindowProcA(c: &mut Cpu) {
    let (p, h, msg, w, l) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    let r = call_guest(c, p, &[h, msg, w, l]);
    ret_stdcall(c, r, 5);
}

// --- messages -------------------------------------------------------------------------------------------

fn SendMessageA(c: &mut Cpu) {
    let (h, msg, w, l) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let r = if h == 0xffff {
        let tops: Vec<u32> = st()
            .windows
            .iter()
            .filter(|(_, w)| w.style & WS_CHILD == 0)
            .map(|(k, _)| *k)
            .collect();
        for t in tops {
            send(c, t, msg, w, l);
        }
        1
    } else {
        send(c, h, msg, w, l)
    };
    ret_stdcall(c, r, 4);
}

fn PostMessageA(c: &mut Cpu) {
    let (hwnd, msg, wparam, lparam) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    st().queue.push_back(Msg {
        hwnd,
        msg,
        wparam,
        lparam,
    });
    ret_stdcall(c, 1, 4);
}

fn PostThreadMessageA(c: &mut Cpu) {
    let (msg, wparam, lparam) = (arg(c, 1), arg(c, 2), arg(c, 3));
    st().queue.push_back(Msg {
        hwnd: 0,
        msg,
        wparam,
        lparam,
    });
    ret_stdcall(c, 1, 4);
}

fn PostQuitMessage(c: &mut Cpu) {
    st().quit = Some(arg(c, 0));
    ret_stdcall(c, 0, 1);
}

fn InSendMessage(c: &mut Cpu) {
    ret_stdcall(c, 0, 0);
}

/// The next message for `filter` (0: any window), without taking it unless `remove`: the queue,
/// then `WM_QUIT`, a due timer, a window that needs painting.
fn next_message(filter: u32, lo: u32, hi: u32, remove: bool) -> Option<Msg> {
    let mut s = st();
    let fits = |m: &Msg| {
        (filter == 0 || m.hwnd == filter || filter == u32::MAX && m.hwnd == 0)
            && (lo == 0 && hi == 0 || (lo..=hi).contains(&m.msg))
    };
    if let Some(i) = s.queue.iter().position(fits) {
        return if remove {
            s.queue.remove(i)
        } else {
            s.queue.get(i).copied()
        };
    }
    if let Some(code) = s.quit {
        if remove {
            s.quit = None;
        }
        return Some(Msg {
            hwnd: 0,
            msg: WM_QUIT,
            wparam: code,
            lparam: 0,
        });
    }
    let t = now_ms();
    if let Some(i) = s.timers.iter().position(|k| {
        k.due_ms <= t
            && fits(&Msg {
                hwnd: k.hwnd,
                msg: WM_TIMER,
                wparam: 0,
                lparam: 0,
            })
    }) {
        let k = &mut s.timers[i];
        let m = Msg {
            hwnd: k.hwnd,
            msg: WM_TIMER,
            wparam: k.id,
            lparam: k.proc_,
        };
        if remove {
            k.due_ms = t + k.elapse_ms.max(1);
        }
        return Some(m);
    }
    let paint = s
        .windows
        .iter()
        .find(|(h, w)| {
            w.invalid
                && w.style & WS_VISIBLE != 0
                && fits(&Msg {
                    hwnd: **h,
                    msg: WM_PAINT,
                    wparam: 0,
                    lparam: 0,
                })
        })
        .map(|(h, _)| *h);
    paint.map(|h| Msg {
        hwnd: h,
        msg: WM_PAINT,
        wparam: 0,
        lparam: 0,
    })
}

fn put_msg(m: Mem, out: u32, x: &Msg, s: &mut State) {
    let t = now_ms() as u32;
    let (cx, cy) = s.cursor;
    s.last_msg_time = t;
    s.last_msg_pos = (cx, cy);
    for (i, v) in [x.hwnd, x.msg, x.wparam, x.lparam, t, cx as u32, cy as u32]
        .iter()
        .enumerate()
    {
        m.st32(out + 4 * i as u32, *v);
    }
}

fn PeekMessageA(c: &mut Cpu) {
    let m = c.mem();
    let (out, h, lo, hi, flags) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    crate::yield_point(c);
    close_if_asked(c);
    let r = match next_message(h, lo, hi, flags & 1 != 0) {
        Some(x) => {
            put_msg(m, out, &x, &mut st());
            1
        }
        None => 0,
    };
    ret_stdcall(c, r, 5);
}

fn GetMessageA(c: &mut Cpu) {
    let m = c.mem();
    let (out, h, lo, hi) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    loop {
        close_if_asked(c);
        if let Some(x) = next_message(h, lo, hi, true) {
            put_msg(m, out, &x, &mut st());
            return ret_stdcall(c, u32::from(x.msg != WM_QUIT), 4);
        }
        wait_a_little(c);
    }
}

/// Nothing to do: let the frame and the other threads go on.
fn wait_a_little(c: &mut Cpu) {
    crate::mci::pump(c.mem());
    rc_runtime::threads::sleep_ms(1);
}

fn WaitMessage(c: &mut Cpu) {
    while next_message(0, 0, 0, false).is_none() {
        wait_a_little(c);
    }
    ret_stdcall(c, 1, 0);
}

/// `MsgWaitForMultipleObjects(n, handles, all, timeout, mask)`: a message or an object.
fn MsgWaitForMultipleObjects(c: &mut Cpu) {
    let m = c.mem();
    let (n, hs, timeout) = (arg(c, 0), arg(c, 1), arg(c, 3));
    let start = now_ms();
    loop {
        for i in 0..n {
            if crate::kernel32::try_take(m.ld32(hs + 4 * i)) == Some(true) {
                return ret_stdcall(c, i, 5);
            }
        }
        if next_message(0, 0, 0, false).is_some() {
            return ret_stdcall(c, n, 5);
        }
        if timeout != u32::MAX && now_ms().saturating_sub(start) >= u64::from(timeout) {
            return ret_stdcall(c, 0x102, 5);
        }
        wait_a_little(c);
    }
}

fn TranslateMessage(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let (h, msg, vk, lp) = (m.ld32(p), m.ld32(p + 4), m.ld32(p + 8), m.ld32(p + 12));
    let r = if msg == WM_KEYDOWN {
        let shift = key_down(0x10);
        let ch = match vk {
            0x41..=0x5a => Some(if shift { vk } else { vk + 32 }),
            0x30..=0x39 | 0x20 | 0x0d | 0x08 | 0x1b | 0x09 => Some(vk),
            _ => None,
        };
        if let Some(ch) = ch {
            st().queue.push_front(Msg {
                hwnd: h,
                msg: WM_CHAR,
                wparam: ch,
                lparam: lp,
            });
        }
        1
    } else {
        0
    };
    ret_stdcall(c, r, 1);
}

fn DispatchMessageA(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let (h, msg, w, l) = (m.ld32(p), m.ld32(p + 4), m.ld32(p + 8), m.ld32(p + 12));
    let r = if msg == WM_TIMER && l != 0 {
        call_guest(c, l, &[h, WM_TIMER, w, now_ms() as u32])
    } else {
        send(c, h, msg, w, l)
    };
    ret_stdcall(c, r, 1);
}

fn GetMessagePos(c: &mut Cpu) {
    let (x, y) = st().last_msg_pos;
    ret_stdcall(c, ((y as u32) << 16) | (x as u32 & 0xffff), 0);
}

fn GetMessageTime(c: &mut Cpu) {
    let t = st().last_msg_time;
    ret_stdcall(c, t, 0);
}

fn RegisterWindowMessageA(c: &mut Cpu) {
    static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let name = crate::codepage::decode(&c.mem().cstr(arg(c, 0), 256));
    let mut v = NAMES.lock().expect("messages");
    let i = v
        .iter()
        .position(|n| n.eq_ignore_ascii_case(&name))
        .unwrap_or_else(|| {
            v.push(name);
            v.len() - 1
        });
    drop(v);
    ret_stdcall(c, 0xc000 + i as u32, 1);
}

// --- timers ---------------------------------------------------------------------------------------------

fn SetTimer(c: &mut Cpu) {
    let (h, id, ms, proc_) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let mut s = st();
    let id = if h == 0 {
        0x100 + s.timers.len() as u32
    } else {
        id
    };
    s.timers.retain(|t| !(t.hwnd == h && t.id == id));
    s.timers.push(Timer {
        hwnd: h,
        id,
        elapse_ms: u64::from(ms),
        proc_,
        due_ms: now_ms() + u64::from(ms),
    });
    drop(s);
    ret_stdcall(c, id.max(1), 4);
}

fn KillTimer(c: &mut Cpu) {
    let (h, id) = (arg(c, 0), arg(c, 1));
    st().timers.retain(|t| !(t.hwnd == h && t.id == id));
    ret_stdcall(c, 1, 2);
}

// --- window longs, properties, text ------------------------------------------------------------------------

fn GetWindowLongA(c: &mut Cpu) {
    let (h, i) = (arg(c, 0), arg(c, 1) as i32);
    let r = with(h, |w| match i {
        -4 => w.proc_,
        -6 => w.instance,
        -8 => {
            if w.style & WS_CHILD != 0 {
                w.parent
            } else {
                w.owner
            }
        }
        -12 => w.id,
        -16 => w.style,
        -20 => w.ex_style,
        -21 => w.user,
        n if n >= 0 => w
            .extra
            .get(n as usize..n as usize + 4)
            .map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap())),
        _ => 0,
    })
    .unwrap_or(0);
    ret_stdcall(c, r, 2);
}

fn SetWindowLongA(c: &mut Cpu) {
    let (h, i, v) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2));
    let r = with(h, |w| {
        let slot = match i {
            -4 => &mut w.proc_,
            -6 => &mut w.instance,
            -8 => {
                if w.style & WS_CHILD != 0 {
                    &mut w.parent
                } else {
                    &mut w.owner
                }
            }
            -12 => &mut w.id,
            -16 => &mut w.style,
            -20 => &mut w.ex_style,
            -21 => &mut w.user,
            n if n >= 0 && (n as usize + 4) <= w.extra.len() => {
                let n = n as usize;
                let old = u32::from_le_bytes(w.extra[n..n + 4].try_into().unwrap());
                w.extra[n..n + 4].copy_from_slice(&v.to_le_bytes());
                return old;
            }
            _ => return 0,
        };
        std::mem::replace(slot, v)
    })
    .unwrap_or(0);
    ret_stdcall(c, r, 3);
}

fn prop_key(m: Mem, p: u32) -> String {
    if p < 0x1_0000 {
        format!("#{p}")
    } else {
        crate::codepage::decode(&m.cstr(p, 256)).to_ascii_uppercase()
    }
}

fn SetPropA(c: &mut Cpu) {
    let (h, k, v) = (arg(c, 0), prop_key(c.mem(), arg(c, 1)), arg(c, 2));
    let ok = with(h, |w| {
        w.props.retain(|p| p.0 != k);
        w.props.push((k, v));
    })
    .is_some();
    ret_stdcall(c, u32::from(ok), 3);
}

fn GetPropA(c: &mut Cpu) {
    let (h, k) = (arg(c, 0), prop_key(c.mem(), arg(c, 1)));
    let v = with(h, |w| w.props.iter().find(|p| p.0 == k).map_or(0, |p| p.1)).unwrap_or(0);
    ret_stdcall(c, v, 2);
}

fn RemovePropA(c: &mut Cpu) {
    let (h, k) = (arg(c, 0), prop_key(c.mem(), arg(c, 1)));
    let v = with(h, |w| {
        let v = w.props.iter().find(|p| p.0 == k).map_or(0, |p| p.1);
        w.props.retain(|p| p.0 != k);
        v
    })
    .unwrap_or(0);
    ret_stdcall(c, v, 2);
}

fn SetWindowTextA(c: &mut Cpu) {
    let (h, t) = (arg(c, 0), arg(c, 1));
    send(c, h, WM_SETTEXT, 0, t);
    ret_stdcall(c, 1, 2);
}

fn GetWindowTextA(c: &mut Cpu) {
    let (h, buf, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let r = send(c, h, WM_GETTEXT, n, buf);
    ret_stdcall(c, r, 3);
}

fn GetWindowTextLengthA(c: &mut Cpu) {
    let h = arg(c, 0);
    let r = send(c, h, WM_GETTEXTLENGTH, 0, 0);
    ret_stdcall(c, r, 1);
}

fn GetDlgCtrlID(c: &mut Cpu) {
    let r = with(arg(c, 0), |w| w.id).unwrap_or(0);
    ret_stdcall(c, r, 1);
}

fn GetDlgItem(c: &mut Cpu) {
    let (h, id) = (arg(c, 0), arg(c, 1));
    let r = children(h)
        .into_iter()
        .find(|&k| with(k, |w| w.id) == Some(id))
        .unwrap_or(0);
    ret_stdcall(c, r, 2);
}

// --- hierarchy, state ---------------------------------------------------------------------------------------

fn IsWindow(c: &mut Cpu) {
    let r = u32::from(exists(arg(c, 0)));
    ret_stdcall(c, r, 1);
}

fn IsWindowVisible(c: &mut Cpu) {
    let mut h = arg(c, 0);
    let mut v = false;
    while let Some((style, parent)) = with(h, |w| (w.style, w.parent)) {
        v = style & WS_VISIBLE != 0;
        if !v || style & WS_CHILD == 0 {
            break;
        }
        h = parent;
    }
    ret_stdcall(c, u32::from(v), 1);
}

fn IsWindowEnabled(c: &mut Cpu) {
    let r = with(arg(c, 0), |w| w.style & WS_DISABLED == 0).unwrap_or(false);
    ret_stdcall(c, u32::from(r), 1);
}

fn EnableWindow(c: &mut Cpu) {
    let (h, on) = (arg(c, 0), arg(c, 1) != 0);
    let was_disabled = with(h, |w| {
        let d = w.style & WS_DISABLED != 0;
        if on {
            w.style &= !WS_DISABLED;
        } else {
            w.style |= WS_DISABLED;
        }
        d
    })
    .unwrap_or(false);
    if was_disabled == on {
        send(c, h, WM_ENABLE, u32::from(on), 0);
    }
    ret_stdcall(c, u32::from(was_disabled), 2);
}

fn IsIconic(c: &mut Cpu) {
    let r = with(arg(c, 0), |w| w.style & WS_MINIMIZE != 0).unwrap_or(false);
    ret_stdcall(c, u32::from(r), 1);
}

fn IsZoomed(c: &mut Cpu) {
    let r = with(arg(c, 0), |w| w.style & WS_MAXIMIZE != 0).unwrap_or(false);
    ret_stdcall(c, u32::from(r), 1);
}

fn GetParent(c: &mut Cpu) {
    let r = with(arg(c, 0), |w| {
        if w.style & WS_CHILD != 0 {
            w.parent
        } else {
            w.owner
        }
    })
    .unwrap_or(0);
    ret_stdcall(c, r, 1);
}

fn SetParent(c: &mut Cpu) {
    let (h, p) = (arg(c, 0), arg(c, 1));
    let old = with(h, |w| std::mem::replace(&mut w.parent, p)).unwrap_or(0);
    ret_stdcall(c, old, 2);
}

fn IsChild(c: &mut Cpu) {
    let (p, mut h) = (arg(c, 0), arg(c, 1));
    let mut r = false;
    while let Some((style, parent)) = with(h, |w| (w.style, w.parent)) {
        if style & WS_CHILD == 0 {
            break;
        }
        if parent == p {
            r = true;
            break;
        }
        h = parent;
    }
    ret_stdcall(c, u32::from(r), 2);
}

/// Siblings of `h` in creation order (top-level windows, or a parent's children).
fn siblings(h: u32) -> Vec<u32> {
    let s = st();
    let Some(w) = s.windows.get(&h) else {
        return Vec::new();
    };
    let child = w.style & WS_CHILD != 0;
    let parent = w.parent;
    s.windows
        .iter()
        .filter(|(_, x)| (x.style & WS_CHILD != 0) == child && (!child || x.parent == parent))
        .map(|(k, _)| *k)
        .collect()
}

fn GetWindow(c: &mut Cpu) {
    let (h, cmd) = (arg(c, 0), arg(c, 1));
    let r = match cmd {
        0 => siblings(h).first().copied().unwrap_or(0), // GW_HWNDFIRST
        1 => siblings(h).last().copied().unwrap_or(0),  // GW_HWNDLAST
        2 => {
            let v = siblings(h);
            v.iter()
                .position(|&k| k == h)
                .and_then(|i| v.get(i + 1).copied())
                .unwrap_or(0)
        }
        3 => {
            let v = siblings(h);
            v.iter()
                .position(|&k| k == h)
                .and_then(|i| i.checked_sub(1).map(|j| v[j]))
                .unwrap_or(0)
        }
        4 => with(h, |w| w.owner).unwrap_or(0),
        5 => children(h).first().copied().unwrap_or(0),
        _ => 0,
    };
    ret_stdcall(c, r, 2);
}

fn GetTopWindow(c: &mut Cpu) {
    let h = arg(c, 0);
    let r = if h == 0 || h == DESKTOP {
        main_window()
    } else {
        children(h).first().copied().unwrap_or(0)
    };
    ret_stdcall(c, r, 1);
}

fn GetDesktopWindow(c: &mut Cpu) {
    ret_stdcall(c, DESKTOP, 0);
}

fn GetLastActivePopup(c: &mut Cpu) {
    let h = arg(c, 0);
    ret_stdcall(c, h, 1);
}

fn EnumChildWindows(c: &mut Cpu) {
    let (h, f, l) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let mut stack = children(h);
    stack.reverse();
    while let Some(k) = stack.pop() {
        if call_guest(c, f, &[k, l]) == 0 {
            break;
        }
        let mut more = children(k);
        more.reverse();
        stack.extend(more);
    }
    ret_stdcall(c, 1, 3);
}

fn FindWindowA(c: &mut Cpu) {
    let m = c.mem();
    let (cls, title) = (arg(c, 0), arg(c, 1));
    let cls = (cls != 0).then(|| class_name(m, cls));
    let title = (title != 0).then(|| m.cstr(title, 1024));
    let s = st();
    let r = s
        .windows
        .iter()
        .find(|(_, w)| {
            w.style & WS_CHILD == 0
                && cls.as_ref().is_none_or(|k| s.classes[w.class].name == *k)
                && title.as_ref().is_none_or(|t| w.text == *t)
        })
        .map_or(0, |(h, _)| *h);
    drop(s);
    ret_stdcall(c, r, 2);
}

fn GetWindowThreadProcessId(c: &mut Cpu) {
    let p = arg(c, 1);
    if p != 0 {
        c.mem().st32(p, 1);
    }
    ret_stdcall(c, 1, 2);
}

// --- showing, focus, activation, capture ------------------------------------------------------------------------

fn show(c: &mut Cpu, h: u32, on: bool) {
    let changed = with(h, |w| {
        let was = w.style & WS_VISIBLE != 0;
        if on {
            w.style |= WS_VISIBLE;
            w.invalid = true;
        } else {
            w.style &= !WS_VISIBLE;
        }
        was != on
    })
    .unwrap_or(false);
    if !changed {
        return;
    }
    send(c, h, WM_SHOWWINDOW, u32::from(on), 0);
    let top = with(h, |w| w.style & WS_CHILD == 0).unwrap_or(false);
    if on && top {
        activate(c, h);
    }
}

fn activate(c: &mut Cpu, h: u32) {
    let old = std::mem::replace(&mut st().active, h);
    if old == h {
        return;
    }
    if old == 0 {
        send(c, h, WM_ACTIVATEAPP, 1, 1);
    } else {
        send(c, old, WM_NCACTIVATE, 0, 0);
        send(c, old, WM_ACTIVATE, 0, h);
    }
    send(c, h, WM_NCACTIVATE, 1, 0);
    send(c, h, WM_ACTIVATE, 1, old);
}

fn set_focus(c: &mut Cpu, h: u32) -> u32 {
    let old = std::mem::replace(&mut st().focus, h);
    if old != h {
        if old != 0 && exists(old) {
            send(c, old, WM_KILLFOCUS, h, 0);
        }
        if h != 0 {
            send(c, h, WM_SETFOCUS, old, 0);
        }
    }
    old
}

fn ShowWindow(c: &mut Cpu) {
    let (h, cmd) = (arg(c, 0), arg(c, 1));
    if rc_runtime::host::env("RC_TRACE").is_some_and(|t| t.contains("windows")) {
        let from = c.mem().ld32(c.r[rc_runtime::cpu::ESP]);
        rc_runtime::log!("[windows] ShowWindow({h:#x}, {cmd}) from {from:#x}");
    }
    let was = with(h, |w| w.style & WS_VISIBLE != 0).unwrap_or(false);
    match cmd {
        0 => show(c, h, false), // SW_HIDE
        6 | 2 | 7 => {
            with(h, |w| w.style |= WS_MINIMIZE);
            show(c, h, true);
        }
        3 => {
            with(h, |w| {
                w.style = (w.style | WS_MAXIMIZE) & !WS_MINIMIZE;
            });
            show(c, h, true);
        }
        _ => {
            with(h, |w| w.style &= !(WS_MINIMIZE | WS_MAXIMIZE));
            show(c, h, true);
        }
    }
    ret_stdcall(c, u32::from(was), 2);
}

fn ShowOwnedPopups(c: &mut Cpu) {
    ret_stdcall(c, 1, 2);
}

fn SetFocus(c: &mut Cpu) {
    let h = arg(c, 0);
    let old = set_focus(c, h);
    ret_stdcall(c, old, 1);
}

fn GetFocus(c: &mut Cpu) {
    let f = st().focus;
    ret_stdcall(c, f, 0);
}

fn GetActiveWindow(c: &mut Cpu) {
    let a = st().active;
    ret_stdcall(c, a, 0);
}

fn SetActiveWindow(c: &mut Cpu) {
    let h = arg(c, 0);
    let old = st().active;
    activate(c, h);
    ret_stdcall(c, old, 1);
}

fn GetForegroundWindow(c: &mut Cpu) {
    let a = st().active;
    ret_stdcall(c, a, 0);
}

fn SetForegroundWindow(c: &mut Cpu) {
    let h = arg(c, 0);
    activate(c, h);
    ret_stdcall(c, 1, 1);
}

fn BringWindowToTop(c: &mut Cpu) {
    let h = arg(c, 0);
    activate(c, h);
    ret_stdcall(c, 1, 1);
}

fn SetCapture(c: &mut Cpu) {
    let h = arg(c, 0);
    let old = std::mem::replace(&mut st().capture, h);
    ret_stdcall(c, old, 1);
}

fn ReleaseCapture(c: &mut Cpu) {
    st().capture = 0;
    ret_stdcall(c, 1, 0);
}

fn GetCapture(c: &mut Cpu) {
    let h = st().capture;
    ret_stdcall(c, h, 0);
}

// --- geometry -------------------------------------------------------------------------------------------

fn put_rect(m: Mem, p: u32, l: i32, t: i32, r: i32, b: i32) {
    m.st32(p, l as u32);
    m.st32(p + 4, t as u32);
    m.st32(p + 8, r as u32);
    m.st32(p + 12, b as u32);
}

fn GetClientRect(c: &mut Cpu) {
    let (h, p) = (arg(c, 0), arg(c, 1));
    let (w, hh) = if h == DESKTOP {
        st().screen
    } else {
        with(h, |w| (w.w, w.h)).unwrap_or((0, 0))
    };
    put_rect(c.mem(), p, 0, 0, w, hh);
    ret_stdcall(c, 1, 2);
}

fn GetWindowRect(c: &mut Cpu) {
    let (h, p) = (arg(c, 0), arg(c, 1));
    let (x, y) = origin(h);
    let (w, hh) = if h == DESKTOP {
        st().screen
    } else {
        with(h, |w| (w.w, w.h)).unwrap_or((0, 0))
    };
    put_rect(c.mem(), p, x, y, x + w, y + hh);
    ret_stdcall(c, 1, 2);
}

fn ClientToScreen(c: &mut Cpu) {
    let m = c.mem();
    let (h, p) = (arg(c, 0), arg(c, 1));
    let (x, y) = origin(h);
    m.st32(p, (m.ld32(p) as i32 + x) as u32);
    m.st32(p + 4, (m.ld32(p + 4) as i32 + y) as u32);
    ret_stdcall(c, 1, 2);
}

fn ScreenToClient(c: &mut Cpu) {
    let m = c.mem();
    let (h, p) = (arg(c, 0), arg(c, 1));
    let (x, y) = origin(h);
    m.st32(p, (m.ld32(p) as i32 - x) as u32);
    m.st32(p + 4, (m.ld32(p + 4) as i32 - y) as u32);
    ret_stdcall(c, 1, 2);
}

fn MapWindowPoints(c: &mut Cpu) {
    let m = c.mem();
    let (from, to, p, n) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let o = |h: u32| {
        if h == 0 || h == DESKTOP {
            (0, 0)
        } else {
            origin(h)
        }
    };
    let (fx, fy) = o(from);
    let (tx, ty) = o(to);
    let (dx, dy) = (fx - tx, fy - ty);
    for i in 0..n {
        let q = p + 8 * i;
        m.st32(q, (m.ld32(q) as i32 + dx) as u32);
        m.st32(q + 4, (m.ld32(q + 4) as i32 + dy) as u32);
    }
    ret_stdcall(c, ((dy as u32) << 16) | (dx as u32 & 0xffff), 4);
}

fn AdjustWindowRect(c: &mut Cpu) {
    ret_stdcall(c, 1, 3);
}

fn AdjustWindowRectEx(c: &mut Cpu) {
    ret_stdcall(c, 1, 4);
}

const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_SHOWWINDOW: u32 = 0x40;
const SWP_HIDEWINDOW: u32 = 0x80;

/// Move and size a window as `SetWindowPos` does, with `WM_WINDOWPOSCHANGING`/`CHANGED`.
fn set_pos(c: &mut Cpu, h: u32, x: i32, y: i32, w: i32, hh: i32, flags: u32) {
    if rc_runtime::host::env("RC_TRACE").is_some_and(|t| t.contains("windows")) {
        rc_runtime::log!("[windows] position {h:#x}: {x}, {y}, {w} x {hh}, flags {flags:#x}");
    }
    let Some((ox, oy, ow, oh)) = with(h, |k| (k.x, k.y, k.w, k.h)) else {
        return;
    };
    let (nx, ny) = if flags & SWP_NOMOVE != 0 {
        (ox, oy)
    } else {
        (x, y)
    };
    let (nw, nh) = if flags & SWP_NOSIZE != 0 {
        (ow, oh)
    } else {
        (w.max(0), hh.max(0))
    };
    let m = c.mem();
    let wp = scratch(c, 32);
    for (o, v) in [
        (0, h),
        (4, 0),
        (8, nx as u32),
        (12, ny as u32),
        (16, nw as u32),
        (20, nh as u32),
        (24, flags),
    ] {
        m.st32(wp + o, v);
    }
    let saved = c.r[rc_runtime::cpu::ESP];
    c.r[rc_runtime::cpu::ESP] = wp - 0x20;
    send(c, h, WM_WINDOWPOSCHANGING, 0, wp);
    let (fx, fy, fw, fh) = (
        m.ld32(wp + 8) as i32,
        m.ld32(wp + 12) as i32,
        m.ld32(wp + 16) as i32,
        m.ld32(wp + 20) as i32,
    );
    let mut f = flags;
    if (fx, fy) == (ox, oy) {
        f |= SWP_NOMOVE;
    }
    if (fw, fh) == (ow, oh) {
        f |= SWP_NOSIZE;
    }
    m.st32(wp + 24, f);
    with(h, |k| {
        k.x = fx;
        k.y = fy;
        k.w = fw;
        k.h = fh;
        k.invalid = true;
    });
    if flags & SWP_SHOWWINDOW != 0 {
        show(c, h, true);
    }
    if flags & SWP_HIDEWINDOW != 0 {
        show(c, h, false);
    }
    send(c, h, WM_WINDOWPOSCHANGED, 0, wp);
    c.r[rc_runtime::cpu::ESP] = saved;
}

fn SetWindowPos(c: &mut Cpu) {
    let a: Vec<u32> = (0..7).map(|i| arg(c, i)).collect();
    set_pos(
        c,
        a[0],
        a[2] as i32,
        a[3] as i32,
        a[4] as i32,
        a[5] as i32,
        a[6],
    );
    ret_stdcall(c, 1, 7);
}

fn MoveWindow(c: &mut Cpu) {
    let a: Vec<u32> = (0..6).map(|i| arg(c, i)).collect();
    set_pos(
        c,
        a[0],
        a[1] as i32,
        a[2] as i32,
        a[3] as i32,
        a[4] as i32,
        0,
    );
    ret_stdcall(c, 1, 6);
}

fn BeginDeferWindowPos(c: &mut Cpu) {
    ret_stdcall(c, 0x0007_0010, 1);
}

fn DeferWindowPos(c: &mut Cpu) {
    let a: Vec<u32> = (0..8).map(|i| arg(c, i)).collect();
    set_pos(
        c,
        a[1],
        a[3] as i32,
        a[4] as i32,
        a[5] as i32,
        a[6] as i32,
        a[7],
    );
    ret_stdcall(c, a[0], 8);
}

fn EndDeferWindowPos(c: &mut Cpu) {
    ret_stdcall(c, 1, 1);
}

/// WINDOWPLACEMENT: length, flags, showCmd, min pos, max pos, normal rect.
fn GetWindowPlacement(c: &mut Cpu) {
    let m = c.mem();
    let (h, p) = (arg(c, 0), arg(c, 1));
    let (x, y, w, hh, style) = with(h, |k| (k.x, k.y, k.w, k.h, k.style)).unwrap_or_default();
    m.st32(p + 4, 0);
    m.st32(
        p + 8,
        if style & WS_MINIMIZE != 0 {
            2
        } else if style & WS_MAXIMIZE != 0 {
            3
        } else {
            1
        },
    );
    for o in (12..28).step_by(4) {
        m.st32(p + o, u32::MAX);
    }
    put_rect(m, p + 28, x, y, x + w, y + hh);
    ret_stdcall(c, 1, 2);
}

fn SetWindowPlacement(c: &mut Cpu) {
    let m = c.mem();
    let (h, p) = (arg(c, 0), arg(c, 1));
    let (l, t, r, b) = (
        m.ld32(p + 28) as i32,
        m.ld32(p + 32) as i32,
        m.ld32(p + 36) as i32,
        m.ld32(p + 40) as i32,
    );
    set_pos(c, h, l, t, r - l, b - t, 0);
    ret_stdcall(c, 1, 2);
}

fn WindowFromPoint(c: &mut Cpu) {
    let main = main_window();
    ret_stdcall(c, main, 2);
}

fn GetSystemMetrics(c: &mut Cpu) {
    let (sw, sh) = st().screen;
    let r = match arg(c, 0) {
        0 | 16 | 78 => sw as u32, // SM_CXSCREEN, SM_CXFULLSCREEN, SM_CXVIRTUALSCREEN
        1 | 17 | 79 => sh as u32,
        2 | 3 => 16, // scroll bar sizes
        4 => 19,     // SM_CYCAPTION
        5 | 6 => 1,  // borders
        7 | 8 => 3,  // dialog frame
        11 | 12 => 32,
        13 | 14 => 32,
        15 => 19,      // SM_CYMENU
        19 => 1,       // SM_MOUSEPRESENT
        32 | 33 => 4,  // frame
        36 | 37 => 4,  // SM_CXDOUBLECLK
        43 => 3,       // SM_CMOUSEBUTTONS
        49 | 50 => 16, // small icon
        _ => 0,
    };
    ret_stdcall(c, r, 1);
}

fn SystemParametersInfoA(c: &mut Cpu) {
    let m = c.mem();
    let (action, p) = (arg(c, 0), arg(c, 2));
    if action == 0x30 && p != 0 {
        // SPI_GETWORKAREA
        let (w, h) = st().screen;
        put_rect(m, p, 0, 0, w, h);
    } else if p != 0 && action == 0x29 {
        // SPI_GETNONCLIENTMETRICS: zeros, the size kept
        let n = m.ld32(p);
        for o in (4..n).step_by(4) {
            m.st32(p + o, 0);
        }
    }
    ret_stdcall(c, 1, 4);
}

// --- painting -------------------------------------------------------------------------------------------

fn InvalidateRect(c: &mut Cpu) {
    let h = arg(c, 0);
    if h == 0 {
        for w in st().windows.values_mut() {
            w.invalid = true;
        }
    } else {
        with(h, |w| w.invalid = true);
    }
    ret_stdcall(c, 1, 3);
}

fn InvalidateRgn(c: &mut Cpu) {
    with(arg(c, 0), |w| w.invalid = true);
    ret_stdcall(c, 1, 3);
}

fn ValidateRect(c: &mut Cpu) {
    with(arg(c, 0), |w| w.invalid = false);
    ret_stdcall(c, 1, 2);
}

fn UpdateWindow(c: &mut Cpu) {
    let h = arg(c, 0);
    if with(h, |w| w.invalid && w.style & WS_VISIBLE != 0) == Some(true) {
        send(c, h, WM_PAINT, 0, 0);
    }
    ret_stdcall(c, 1, 1);
}

fn RedrawWindow(c: &mut Cpu) {
    let (h, flags) = (arg(c, 0), arg(c, 3));
    with(h, |w| w.invalid = true);
    if flags & 0x100 != 0 {
        // RDW_UPDATENOW
        send(c, h, WM_PAINT, 0, 0);
    }
    ret_stdcall(c, 1, 4);
}

fn LockWindowUpdate(c: &mut Cpu) {
    ret_stdcall(c, 1, 1);
}

fn GetDC(c: &mut Cpu) {
    let h = arg(c, 0);
    let dc = crate::gdi::window_dc(c.mem(), h);
    ret_stdcall(c, dc, 1);
}

fn GetWindowDC(c: &mut Cpu) {
    GetDC(c)
}

fn GetDCEx(c: &mut Cpu) {
    let h = arg(c, 0);
    let dc = crate::gdi::window_dc(c.mem(), h);
    ret_stdcall(c, dc, 3);
}

fn ReleaseDC(c: &mut Cpu) {
    let dc = arg(c, 1);
    crate::gdi::release_dc(dc);
    ret_stdcall(c, 1, 2);
}

fn WindowFromDC(c: &mut Cpu) {
    let h = crate::gdi::dc_window(arg(c, 0));
    ret_stdcall(c, h, 1);
}

/// PAINTSTRUCT: hdc, fErase, rcPaint, fRestore, fIncUpdate, reserved.
fn BeginPaint(c: &mut Cpu) {
    let m = c.mem();
    let (h, ps) = (arg(c, 0), arg(c, 1));
    let dc = crate::gdi::window_dc(m, h);
    let (w, hh) = with(h, |k| {
        k.invalid = false;
        (k.w, k.h)
    })
    .unwrap_or((0, 0));
    for i in (0..64).step_by(4) {
        m.st32(ps + i, 0);
    }
    m.st32(ps, dc);
    put_rect(m, ps + 8, 0, 0, w, hh);
    send(c, h, WM_ERASEBKGND, dc, 0);
    ret_stdcall(c, dc, 2);
}

fn EndPaint(c: &mut Cpu) {
    let m = c.mem();
    crate::gdi::release_dc(m.ld32(arg(c, 1)));
    ret_stdcall(c, 1, 2);
}

// --- cursor and keys -----------------------------------------------------------------------------------------

fn ShowCursor(c: &mut Cpu) {
    let show = arg(c, 0) != 0;
    let n = {
        let mut s = st();
        s.cursor_shown += if show { 1 } else { -1 };
        s.cursor_shown
    };
    ret_stdcall(c, n as u32, 1);
}

fn SetCursor(c: &mut Cpu) {
    ret_stdcall(c, 0x0003_0010, 1);
}

fn GetCursorPos(c: &mut Cpu) {
    let p = arg(c, 0);
    let main = main_window();
    let (x, y) = st().cursor;
    let (ox, oy) = origin(main);
    let m = c.mem();
    m.st32(p, (x + ox) as u32);
    m.st32(p + 4, (y + oy) as u32);
    ret_stdcall(c, 1, 1);
}

fn SetCursorPos(c: &mut Cpu) {
    let (x, y) = (arg(c, 0) as i32, arg(c, 1) as i32);
    let (ox, oy) = origin(main_window());
    let (x, y) = (x - ox, y - oy);
    st().cursor = (x, y);
    crate::place_cursor(x, y);
    ret_stdcall(c, 1, 2);
}

fn ClipCursor(c: &mut Cpu) {
    ret_stdcall(c, 1, 1);
}

fn GetKeyState(c: &mut Cpu) {
    let vk = (arg(c, 0) & 0xff) as usize;
    let s = st();
    let r = (if s.keys[vk] { 0xff80u32 } else { 0 }) | u32::from(s.toggled[vk]);
    drop(s);
    ret_stdcall(c, r, 1);
}

fn GetAsyncKeyState(c: &mut Cpu) {
    let vk = (arg(c, 0) & 0xff) as usize;
    let r = if st().keys[vk] { 0x8000 } else { 0 };
    ret_stdcall(c, r, 1);
}

fn MessageBeep(c: &mut Cpu) {
    ret_stdcall(c, 1, 1);
}

fn MessageBoxA(c: &mut Cpu) {
    let m = c.mem();
    let text = crate::codepage::decode(&m.cstr(arg(c, 1), 4096));
    let caption = crate::codepage::decode(&m.cstr(arg(c, 2), 256));
    let kind = arg(c, 3) & 0xf;
    rc_runtime::log!("[user32] MessageBox \"{caption}\": {text}");
    // OK, or the first button of the others (Yes, Retry, Abort).
    let r = match kind {
        2 => 3,     // MB_ABORTRETRYIGNORE: IDABORT
        3 | 4 => 6, // YESNO(CANCEL): IDYES
        5 => 4,     // RETRYCANCEL: IDRETRY
        _ => 1,
    };
    ret_stdcall(c, r, 4);
}

fn ChangeDisplaySettingsA(c: &mut Cpu) {
    ret_stdcall(c, 0, 2); // DISP_CHANGE_SUCCESSFUL
}

/// Virtual-key ↔ scan code for the keys a game asks about (US layout).
fn MapVirtualKeyA(c: &mut Cpu) {
    const SCAN: &[(u32, u32)] = &[
        (0x1b, 0x01),
        (0x08, 0x0e),
        (0x09, 0x0f),
        (0x0d, 0x1c),
        (0x11, 0x1d),
        (0x10, 0x2a),
        (0x12, 0x38),
        (0x20, 0x39),
        (0x25, 0x4b),
        (0x26, 0x48),
        (0x27, 0x4d),
        (0x28, 0x50),
        (0x70, 0x3b),
        (0x71, 0x3c),
        (0x72, 0x3d),
        (0x73, 0x3e),
        (0x74, 0x3f),
        (0x75, 0x40),
        (0x76, 0x41),
        (0x77, 0x42),
        (0x78, 0x43),
        (0x79, 0x44),
        (0x7a, 0x57),
        (0x7b, 0x58),
        (0x31, 0x02),
        (0x32, 0x03),
        (0x33, 0x04),
        (0x34, 0x05),
        (0x35, 0x06),
        (0x36, 0x07),
        (0x37, 0x08),
        (0x38, 0x09),
        (0x39, 0x0a),
        (0x30, 0x0b),
        (0x51, 0x10),
        (0x57, 0x11),
        (0x45, 0x12),
        (0x52, 0x13),
        (0x54, 0x14),
        (0x59, 0x15),
        (0x55, 0x16),
        (0x49, 0x17),
        (0x4f, 0x18),
        (0x50, 0x19),
        (0x41, 0x1e),
        (0x53, 0x1f),
        (0x44, 0x20),
        (0x46, 0x21),
        (0x47, 0x22),
        (0x48, 0x23),
        (0x4a, 0x24),
        (0x4b, 0x25),
        (0x4c, 0x26),
        (0x5a, 0x2c),
        (0x58, 0x2d),
        (0x43, 0x2e),
        (0x56, 0x2f),
        (0x42, 0x30),
        (0x4e, 0x31),
        (0x4d, 0x32),
    ];
    let (code, kind) = (c.arg(0), c.arg(1));
    let r = match kind {
        0 => SCAN.iter().find(|e| e.0 == code).map_or(0, |e| e.1),
        1 | 3 => SCAN.iter().find(|e| e.1 == code).map_or(0, |e| e.0),
        2 => match code {
            0x30..=0x39 | 0x41..=0x5a => code,
            0x20 => 0x20,
            _ => 0,
        },
        _ => 0,
    };
    ret_stdcall(c, r, 2);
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
            RegisterClassA,
            UnregisterClassA,
            GetClassInfoA,
            GetClassLongA,
            GetClassNameA,
            SetWindowsHookExA,
            UnhookWindowsHookEx,
            CallNextHookEx,
            CreateWindowExA,
            DestroyWindow,
            DefWindowProcA,
            CallWindowProcA,
            SendMessageA,
            PostMessageA,
            PostThreadMessageA,
            PostQuitMessage,
            InSendMessage,
            PeekMessageA,
            GetMessageA,
            WaitMessage,
            MsgWaitForMultipleObjects,
            TranslateMessage,
            DispatchMessageA,
            GetMessagePos,
            GetMessageTime,
            RegisterWindowMessageA,
            SetTimer,
            KillTimer,
            GetWindowLongA,
            SetWindowLongA,
            SetPropA,
            GetPropA,
            RemovePropA,
            SetWindowTextA,
            GetWindowTextA,
            GetWindowTextLengthA,
            GetDlgCtrlID,
            GetDlgItem,
            IsWindow,
            IsWindowVisible,
            IsWindowEnabled,
            EnableWindow,
            IsIconic,
            IsZoomed,
            GetParent,
            SetParent,
            IsChild,
            GetWindow,
            GetTopWindow,
            GetDesktopWindow,
            GetLastActivePopup,
            EnumChildWindows,
            FindWindowA,
            GetWindowThreadProcessId,
            ShowWindow,
            ShowOwnedPopups,
            SetFocus,
            GetFocus,
            GetActiveWindow,
            SetActiveWindow,
            GetForegroundWindow,
            SetForegroundWindow,
            BringWindowToTop,
            SetCapture,
            ReleaseCapture,
            GetCapture,
            GetClientRect,
            GetWindowRect,
            ClientToScreen,
            ScreenToClient,
            MapWindowPoints,
            AdjustWindowRect,
            AdjustWindowRectEx,
            SetWindowPos,
            MoveWindow,
            BeginDeferWindowPos,
            DeferWindowPos,
            EndDeferWindowPos,
            GetWindowPlacement,
            SetWindowPlacement,
            WindowFromPoint,
            GetSystemMetrics,
            SystemParametersInfoA,
            InvalidateRect,
            InvalidateRgn,
            ValidateRect,
            UpdateWindow,
            RedrawWindow,
            LockWindowUpdate,
            GetDC,
            GetWindowDC,
            GetDCEx,
            ReleaseDC,
            WindowFromDC,
            BeginPaint,
            EndPaint,
            ShowCursor,
            SetCursor,
            GetCursorPos,
            SetCursorPos,
            ClipCursor,
            GetKeyState,
            GetAsyncKeyState,
            MessageBeep,
            MessageBoxA,
            ChangeDisplaySettingsA,
            MapVirtualKeyA,
        ],
    );
    crate::user32_ui::register();
}
