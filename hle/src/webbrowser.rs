// SPDX-License-Identifier: MIT
//! Internet Explorer's WebBrowser control (`Shell.Explorer`), as far as a game hosts it in an
//! MFC dialog to show HTML pages of its own: The Sting!'s 2.x builds show their tutorial
//! (`Tutorial\Tutorial*.htm`) in one.
//!
//! The control is a COM object MFC's control containment creates, loads, activates in place and
//! drives through `IDispatch` (`Navigate`, `GoBack`, ...). Its window is a plain child window;
//! the page is laid out by a small HTML layout of ours (text with bold and sizes, paragraphs,
//! lists, table rows, rules, JPEG pictures, links) and drawn over the frame where the window
//! is, while the window and its parents are visible. Clicks on links and the mouse wheel over it
//! are taken here.

#![allow(non_snake_case)]

use crate::com::{self, Interface, E_NOINTERFACE, E_NOTIMPL, S_OK};
use crate::ole;
use rc_runtime::cpu::Cpu;
use rc_runtime::imports::{self, ret_stdcall};
use rc_runtime::mem::Mem;
use rc_runtime::{host, vfs};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// CLSID_WebBrowser {8856F961-340A-11D0-A96B-00C04FD705A2}
const CLSID_WEBBROWSER: [u8; 16] = com::guid(
    0x8856_f961,
    0x340a,
    0x11d0,
    [0xa9, 0x6b, 0x00, 0xc0, 0x4f, 0xd7, 0x05, 0xa2],
);

const fn ole_iid(d1: u32) -> [u8; 16] {
    com::guid(d1, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46])
}
const IID_IOLEOBJECT: [u8; 16] = ole_iid(0x112);
const IID_IOLEWINDOW: [u8; 16] = ole_iid(0x114);
const IID_IOLEINPLACEOBJECT: [u8; 16] = ole_iid(0x113);
const IID_IOLEINPLACEACTIVEOBJECT: [u8; 16] = ole_iid(0x117);
const IID_IOLEINPLACESITE: [u8; 16] = ole_iid(0x119);
const IID_IVIEWOBJECT: [u8; 16] = ole_iid(0x10d);
const IID_IVIEWOBJECT2: [u8; 16] = ole_iid(0x127);
const IID_IDISPATCH: [u8; 16] = com::guid(0x2_0400, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_IPERSISTSTREAMINIT: [u8; 16] = com::guid(
    0x7fd5_2380,
    0x4e07,
    0x101b,
    [0xae, 0x2d, 0x08, 0x00, 0x2b, 0x2e, 0xc7, 0x13],
);
const IID_IOLECONTROL: [u8; 16] = com::guid(
    0xb196_b288,
    0xbab4,
    0x101a,
    [0xb6, 0x9c, 0x00, 0xaa, 0x00, 0x34, 0x1d, 0x07],
);
const IID_IWEBBROWSER2: [u8; 16] = com::guid(
    0xd30c_1661,
    0xcdaf,
    0x11d0,
    [0x8a, 0x3e, 0x00, 0xc0, 0x4f, 0xc9, 0xe2, 0x6e],
);
const IID_IWEBBROWSER: [u8; 16] = com::guid(
    0xeab2_2ac1,
    0x30c1,
    0x11cf,
    [0xa7, 0xeb, 0x00, 0x00, 0xc0, 0x5b, 0xae, 0x0b],
);
const IID_IWEBBROWSERAPP: [u8; 16] = com::guid(0x2_df05, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);

const S_FALSE: u32 = 1;
const DISP_E_MEMBERNOTFOUND: u32 = 0x8002_0003;
const DISP_E_UNKNOWNNAME: u32 = 0x8002_0006;

/// One browser control.
#[derive(Default)]
struct Browser {
    /// Its interfaces' guest objects by interface name.
    objects: BTreeMap<&'static str, u32>,
    /// The container's client site (IOleClientSite).
    site: u32,
    /// Its window, once activated.
    hwnd: u32,
    /// The page shown: its host path, layout and scroll offset; the pages before it.
    page: Option<std::path::PathBuf>,
    layout: Option<Arc<Layout>>,
    scroll: i32,
    history: Vec<std::path::PathBuf>,
    forward: Vec<std::path::PathBuf>,
    /// The width the layout was made for.
    laid_out_for: u32,
    /// The extent the container set (HIMETRIC), or the window's size last given.
    extent: Option<(u32, u32)>,
}

static BROWSERS: Mutex<(u32, BTreeMap<u32, Browser>)> = Mutex::new((1, BTreeMap::new()));

fn with<R>(id: u32, f: impl FnOnce(&mut Browser) -> R) -> Option<R> {
    BROWSERS.lock().expect("webbrowser").1.get_mut(&id).map(f)
}

/// The interfaces the control answers to, by IID.
fn interface_for(iid: &[u8; 16]) -> Option<&'static Interface> {
    Some(match *iid {
        x if x == ole::IID_IUNKNOWN || x == IID_IOLEOBJECT => &OLE_OBJECT,
        x if x == IID_IPERSISTSTREAMINIT => &PERSIST_STREAM_INIT,
        x if x == IID_IOLEINPLACEOBJECT || x == IID_IOLEWINDOW => &IN_PLACE_OBJECT,
        x if x == IID_IOLEINPLACEACTIVEOBJECT => &IN_PLACE_ACTIVE_OBJECT,
        x if x == IID_IOLECONTROL => &OLE_CONTROL,
        x if x == IID_IVIEWOBJECT || x == IID_IVIEWOBJECT2 => &VIEW_OBJECT,
        x if x == IID_IDISPATCH
            || x == IID_IWEBBROWSER2
            || x == IID_IWEBBROWSER
            || x == IID_IWEBBROWSERAPP =>
        {
            &DISPATCH
        }
        _ => return None,
    })
}

/// The control's object for `iface` (made on first use), with a reference more.
fn object(m: Mem, id: u32, iface: &'static Interface) -> u32 {
    let made = with(id, |b| b.objects.get(iface.name).copied()).flatten();
    match made {
        Some(o) => {
            com::add_ref_raw(m, o);
            o
        }
        None => {
            let o = com::new_object(m, iface, id);
            with(id, |b| b.objects.insert(iface.name, o));
            o
        }
    }
}

fn create(c: &mut Cpu, iid: [u8; 16]) -> u32 {
    let id = {
        let mut t = BROWSERS.lock().expect("webbrowser");
        let id = t.0;
        t.0 += 1;
        t.1.insert(id, Browser::default());
        id
    };
    match interface_for(&iid) {
        Some(i) => object(c.mem(), id, i),
        None => 0,
    }
}

fn id(c: &Cpu) -> u32 {
    com::id_of(c.mem(), c.arg(0))
}

fn QueryInterface(c: &mut Cpu) {
    let m = c.mem();
    let (iid, out) = (com::read_guid(m, c.arg(1)), c.arg(2));
    match interface_for(&iid) {
        Some(i) => {
            let o = object(m, id(c), i);
            m.st32(out, o);
            ret_stdcall(c, S_OK, 3)
        }
        None => {
            m.st32(out, 0);
            ret_stdcall(c, E_NOINTERFACE, 3)
        }
    }
}

fn ok(c: &mut Cpu, args: u32) {
    ret_stdcall(c, S_OK, args);
}

fn notimpl(c: &mut Cpu, args: u32) {
    ret_stdcall(c, E_NOTIMPL, args);
}

/// Call method `slot` of the guest interface `obj` with `args` (after `this`).
fn call_method(c: &mut Cpu, obj: u32, slot: u32, args: &[u32]) -> u32 {
    let m = c.mem();
    let f = m.ld32(m.ld32(obj) + 4 * slot);
    let mut all = vec![obj];
    all.extend_from_slice(args);
    rc_runtime::dispatch::call_guest(c, f, &all)
}

// --- IOleObject --------------------------------------------------------------------------------

fn oo_SetClientSite(c: &mut Cpu) {
    let site = c.arg(1);
    if site != 0 {
        call_method(c, site, 1, &[]); // AddRef
    }
    let old = with(id(c), |b| std::mem::replace(&mut b.site, site)).unwrap_or(0);
    if old != 0 {
        call_method(c, old, 2, &[]); // Release
    }
    ok(c, 2)
}

fn oo_GetClientSite(c: &mut Cpu) {
    let site = with(id(c), |b| b.site).unwrap_or(0);
    if site != 0 {
        call_method(c, site, 1, &[]);
    }
    c.mem().st32(c.arg(1), site);
    ok(c, 2)
}

fn oo_SetHostNames(c: &mut Cpu) {
    ok(c, 3)
}

fn oo_Close(c: &mut Cpu) {
    ok(c, 2)
}

/// `DoVerb(this, verb, msg, site, index, parent, &position)`: activated in place (any verb but
/// hide): its window made in the parent and the site told.
fn oo_DoVerb(c: &mut Cpu) {
    let m = c.mem();
    let (verb, parent, pos) = (c.arg(1) as i32, c.arg(5), c.arg(6));
    let bid = id(c);
    if verb == -3 {
        // OLEIVERB_HIDE
        let h = with(bid, |b| b.hwnd).unwrap_or(0);
        if h != 0 {
            let f = imports::address("user32.dll", "ShowWindow");
            rc_runtime::dispatch::call_guest(c, f, &[h, 0]);
        }
        return ok(c, 7);
    }
    let have = with(bid, |b| b.hwnd).unwrap_or(0);
    if have == 0 && parent != 0 {
        let (x, y, w, h) = if pos != 0 {
            let (l, t, r, b) = (
                m.ld32(pos),
                m.ld32(pos + 4),
                m.ld32(pos + 8),
                m.ld32(pos + 12),
            );
            (l, t, r.wrapping_sub(l), b.wrapping_sub(t))
        } else {
            (0, 0, 100, 100)
        };
        let scratch = (c.r[rc_runtime::cpu::ESP] - 0x200) & !15;
        let class = b"STATIC\0";
        let text = b"\0";
        m.write(scratch, class);
        m.write(scratch + 16, text);
        let saved = c.r[rc_runtime::cpu::ESP];
        c.r[rc_runtime::cpu::ESP] = scratch - 0x40;
        let f = imports::address("user32.dll", "CreateWindowExA");
        let hwnd = rc_runtime::dispatch::call_guest(
            c,
            f,
            &[
                0,
                scratch,
                scratch + 16,
                0x5000_0000, // WS_CHILD | WS_VISIBLE
                x,
                y,
                w,
                h,
                parent,
                0,
                0,
                0,
            ],
        );
        c.r[rc_runtime::cpu::ESP] = saved;
        with(bid, |b| b.hwnd = hwnd);
        // The site: in-place active now (it asks for IOleInPlaceObject then).
        let site = with(bid, |b| b.site).unwrap_or(0);
        if site != 0 {
            let out = scratch;
            m.write(scratch + 0x20, &IID_IOLEINPLACESITE);
            m.st32(out, 0);
            if call_method(c, site, 0, &[scratch + 0x20, out]) == S_OK {
                let ips = m.ld32(out);
                if ips != 0 {
                    call_method(c, ips, 5, &[]); // CanInPlaceActivate
                    call_method(c, ips, 6, &[]); // OnInPlaceActivate
                    call_method(c, ips, 2, &[]); // Release
                }
            }
        }
    }
    ok(c, 7)
}

fn oo_EnumVerbs(c: &mut Cpu) {
    notimpl(c, 2)
}

fn oo_Update(c: &mut Cpu) {
    ok(c, 1)
}

fn oo_IsUpToDate(c: &mut Cpu) {
    ok(c, 1)
}

fn oo_GetUserClassID(c: &mut Cpu) {
    c.mem().write(c.arg(1), &CLSID_WEBBROWSER);
    ok(c, 2)
}

/// `GetUserType`: OLE_S_USEREG (the registry's name; there is none).
fn oo_GetUserType(c: &mut Cpu) {
    let out = c.arg(2);
    if out != 0 {
        c.mem().st32(out, 0);
    }
    ret_stdcall(c, 0x0004_0000, 3);
}

/// `SetExtent(this, aspect, &size)`: kept (HIMETRIC) for `GetExtent` until the window exists.
fn oo_SetExtent(c: &mut Cpu) {
    let m = c.mem();
    let p = c.arg(2);
    if p != 0 {
        let e = (m.ld32(p), m.ld32(p + 4));
        with(id(c), |b| b.extent = Some(e));
    }
    ok(c, 3)
}

/// The size in HIMETRIC: the extent last set (by the container or by a new position), or the
/// window's.
fn extent(id: u32) -> (u32, u32) {
    if let Some(e) = with(id, |b| b.extent).flatten() {
        return e;
    }
    window_size(id).map_or((2646, 2646), |(w, h)| (w * 2540 / 96, h * 2540 / 96))
}

/// `GetExtent(this, aspect, &size)`: the window's size in HIMETRIC (0.01 mm, 96 dpi).
fn oo_GetExtent(c: &mut Cpu) {
    let m = c.mem();
    let out = c.arg(2);
    let (w, h) = extent(id(c));
    m.st32(out, w);
    m.st32(out + 4, h);
    ok(c, 3)
}

fn oo_Advise(c: &mut Cpu) {
    let out = c.arg(2);
    if out != 0 {
        c.mem().st32(out, 1);
    }
    ok(c, 3)
}

fn oo_Unadvise(c: &mut Cpu) {
    ok(c, 2)
}

fn oo_EnumAdvise(c: &mut Cpu) {
    notimpl(c, 2)
}

/// `GetMiscStatus(this, aspect, &status)`: as the WebBrowser's (recompose on resize, can't link
/// inside, inside-out, activate when visible, set the client site first).
fn oo_GetMiscStatus(c: &mut Cpu) {
    c.mem().st32(c.arg(2), 0x0002_0191);
    ok(c, 3)
}

fn oo_SetColorScheme(c: &mut Cpu) {
    notimpl(c, 2)
}

fn oo_notimpl3(c: &mut Cpu) {
    notimpl(c, 3)
}

fn oo_notimpl4(c: &mut Cpu) {
    notimpl(c, 4)
}

static OLE_OBJECT: Interface = Interface {
    dll: "shdocvw.dll",
    name: "IOleObject",
    methods: &[
        ("QueryInterface", Some(QueryInterface)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("SetClientSite", Some(oo_SetClientSite)),
        ("GetClientSite", Some(oo_GetClientSite)),
        ("SetHostNames", Some(oo_SetHostNames)),
        ("Close", Some(oo_Close)),
        ("SetMoniker", Some(oo_notimpl3)),
        ("GetMoniker", Some(oo_notimpl4)),
        ("InitFromData", Some(oo_notimpl4)),
        ("GetClipboardData", Some(oo_notimpl3)),
        ("DoVerb", Some(oo_DoVerb)),
        ("EnumVerbs", Some(oo_EnumVerbs)),
        ("Update", Some(oo_Update)),
        ("IsUpToDate", Some(oo_IsUpToDate)),
        ("GetUserClassID", Some(oo_GetUserClassID)),
        ("GetUserType", Some(oo_GetUserType)),
        ("SetExtent", Some(oo_SetExtent)),
        ("GetExtent", Some(oo_GetExtent)),
        ("Advise", Some(oo_Advise)),
        ("Unadvise", Some(oo_Unadvise)),
        ("EnumAdvise", Some(oo_EnumAdvise)),
        ("GetMiscStatus", Some(oo_GetMiscStatus)),
        ("SetColorScheme", Some(oo_SetColorScheme)),
    ],
};

// --- IPersistStreamInit ------------------------------------------------------------------------

fn ps_GetClassID(c: &mut Cpu) {
    c.mem().write(c.arg(1), &CLSID_WEBBROWSER);
    ok(c, 2)
}

fn ps_IsDirty(c: &mut Cpu) {
    ret_stdcall(c, S_FALSE, 1);
}

/// `Load(this, stream)`: the saved properties are not needed (the page comes by `Navigate`).
fn ps_Load(c: &mut Cpu) {
    ok(c, 2)
}

fn ps_Save(c: &mut Cpu) {
    ok(c, 3)
}

fn ps_GetSizeMax(c: &mut Cpu) {
    let out = c.arg(1);
    if out != 0 {
        c.mem().st64(out, 0);
    }
    ok(c, 2)
}

fn ps_InitNew(c: &mut Cpu) {
    ok(c, 1)
}

static PERSIST_STREAM_INIT: Interface = Interface {
    dll: "shdocvw.dll",
    name: "IPersistStreamInit",
    methods: &[
        ("QueryInterface", Some(QueryInterface)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("GetClassID", Some(ps_GetClassID)),
        ("IsDirty", Some(ps_IsDirty)),
        ("Load", Some(ps_Load)),
        ("Save", Some(ps_Save)),
        ("GetSizeMax", Some(ps_GetSizeMax)),
        ("InitNew", Some(ps_InitNew)),
    ],
};

// --- IOleInPlaceObject, IOleInPlaceActiveObject ------------------------------------------------

fn ip_GetWindow(c: &mut Cpu) {
    let h = with(id(c), |b| b.hwnd).unwrap_or(0);
    c.mem().st32(c.arg(1), h);
    ret_stdcall(c, if h != 0 { S_OK } else { 0x8000_4005 }, 2);
}

fn ip_ContextSensitiveHelp(c: &mut Cpu) {
    notimpl(c, 2)
}

fn ip_ok1(c: &mut Cpu) {
    ok(c, 1)
}

fn ip_ok2(c: &mut Cpu) {
    ok(c, 2)
}

fn ip_ok4(c: &mut Cpu) {
    ok(c, 4)
}

/// `SetObjectRects(this, &position, &clip)`: the window moved (parent client coordinates).
fn ip_SetObjectRects(c: &mut Cpu) {
    let m = c.mem();
    let pos = c.arg(1);
    let h = with(id(c), |b| b.hwnd).unwrap_or(0);
    if h != 0 && pos != 0 {
        let (l, t, r, b) = (
            m.ld32(pos),
            m.ld32(pos + 4),
            m.ld32(pos + 8),
            m.ld32(pos + 12),
        );
        if host::env("RC_TRACE").is_some_and(|t| t.contains("windows")) {
            rc_runtime::log!("[windows] browser SetObjectRects({l}, {t}, {r}, {b})");
        }
        let (w, hh) = (r.wrapping_sub(l), b.wrapping_sub(t));
        with(id(c), |x| x.extent = Some((w * 2540 / 96, hh * 2540 / 96)));
        let f = imports::address("user32.dll", "MoveWindow");
        rc_runtime::dispatch::call_guest(c, f, &[h, l, t, r.wrapping_sub(l), b.wrapping_sub(t), 1]);
    }
    ok(c, 3)
}

fn ip_ReactivateAndUndo(c: &mut Cpu) {
    notimpl(c, 1)
}

/// `TranslateAccelerator`: no accelerators (S_FALSE: not translated).
fn ia_TranslateAccelerator(c: &mut Cpu) {
    ret_stdcall(c, S_FALSE, 2);
}

static IN_PLACE_OBJECT: Interface = Interface {
    dll: "shdocvw.dll",
    name: "IOleInPlaceObject",
    methods: &[
        ("QueryInterface", Some(QueryInterface)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("GetWindow", Some(ip_GetWindow)),
        ("ContextSensitiveHelp", Some(ip_ContextSensitiveHelp)),
        ("InPlaceDeactivate", Some(ip_ok1)),
        ("UIDeactivate", Some(ip_ok1)),
        ("SetObjectRects", Some(ip_SetObjectRects)),
        ("ReactivateAndUndo", Some(ip_ReactivateAndUndo)),
    ],
};

static IN_PLACE_ACTIVE_OBJECT: Interface = Interface {
    dll: "shdocvw.dll",
    name: "IOleInPlaceActiveObject",
    methods: &[
        ("QueryInterface", Some(QueryInterface)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("GetWindow", Some(ip_GetWindow)),
        ("ContextSensitiveHelp", Some(ip_ContextSensitiveHelp)),
        ("TranslateAccelerator", Some(ia_TranslateAccelerator)),
        ("OnFrameWindowActivate", Some(ip_ok2)),
        ("OnDocWindowActivate", Some(ip_ok2)),
        ("ResizeBorder", Some(ip_ok4)),
        ("EnableModeless", Some(ip_ok2)),
    ],
};

// --- IOleControl, IViewObject2 -----------------------------------------------------------------

/// `GetControlInfo(this, &info)`: no mnemonics.
fn oc_GetControlInfo(c: &mut Cpu) {
    let m = c.mem();
    let p = c.arg(1);
    if p != 0 {
        m.st32(p, 16);
        m.st32(p + 4, 0);
        m.st16(p + 8, 0);
        m.st32(p + 12, 0);
    }
    ok(c, 2)
}

static OLE_CONTROL: Interface = Interface {
    dll: "shdocvw.dll",
    name: "IOleControl",
    methods: &[
        ("QueryInterface", Some(QueryInterface)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("GetControlInfo", Some(oc_GetControlInfo)),
        ("OnMnemonic", Some(ip_ok2)),
        ("OnAmbientPropertyChange", Some(ip_ok2)),
        ("FreezeEvents", Some(ip_ok2)),
    ],
};

/// `Draw` (ten arguments): the page is drawn over the frame instead.
fn vo_Draw(c: &mut Cpu) {
    ok(c, 10)
}

fn vo_GetColorSet(c: &mut Cpu) {
    let out = c.arg(6);
    if out != 0 {
        c.mem().st32(out, 0);
    }
    ret_stdcall(c, S_FALSE, 6);
}

fn vo_Freeze(c: &mut Cpu) {
    notimpl(c, 5)
}

fn vo_SetAdvise(c: &mut Cpu) {
    ok(c, 4)
}

fn vo_GetAdvise(c: &mut Cpu) {
    notimpl(c, 4)
}

fn vo_GetExtent(c: &mut Cpu) {
    let m = c.mem();
    let out = c.arg(4);
    let (w, h) = extent(id(c));
    m.st32(out, w);
    m.st32(out + 4, h);
    ok(c, 5)
}

static VIEW_OBJECT: Interface = Interface {
    dll: "shdocvw.dll",
    name: "IViewObject2",
    methods: &[
        ("QueryInterface", Some(QueryInterface)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("Draw", Some(vo_Draw)),
        ("GetColorSet", Some(vo_GetColorSet)),
        ("Freeze", Some(vo_Freeze)),
        ("Unfreeze", Some(ip_ok2)),
        ("SetAdvise", Some(vo_SetAdvise)),
        ("GetAdvise", Some(vo_GetAdvise)),
        ("GetExtent", Some(vo_GetExtent)),
    ],
};

// --- IDispatch (IWebBrowser2's dispatch ids) ---------------------------------------------------

fn di_GetTypeInfoCount(c: &mut Cpu) {
    c.mem().st32(c.arg(1), 0);
    ok(c, 2)
}

fn di_GetTypeInfo(c: &mut Cpu) {
    notimpl(c, 3)
}

fn di_GetIDsOfNames(c: &mut Cpu) {
    ret_stdcall(c, DISP_E_UNKNOWNNAME, 5);
}

const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_BOOL: u16 = 11;
const VT_VARIANT: u16 = 12;
const VT_BYREF: u16 = 0x4000;

/// The string an argument VARIANT holds (by value or by reference).
fn variant_text(m: Mem, v: u32) -> Option<String> {
    let vt = m.ld16(v);
    match vt {
        VT_BSTR => Some(ole::bstr_text(m, m.ld32(v + 8))),
        x if x == VT_BSTR | VT_BYREF => Some(ole::bstr_text(m, m.ld32(m.ld32(v + 8)))),
        x if x == VT_VARIANT | VT_BYREF => variant_text(m, m.ld32(v + 8)),
        _ => None,
    }
}

fn set_result(m: Mem, out: u32, vt: u16, value: u32) {
    if out == 0 {
        return;
    }
    for i in (0..16).step_by(4) {
        m.st32(out + i, 0);
    }
    m.st16(out, vt);
    m.st32(out + 8, value);
}

/// `Invoke(this, dispid, iid, lcid, flags, &params, &result, &exception, &bad argument)`.
fn di_Invoke(c: &mut Cpu) {
    let m = c.mem();
    let (dispid, flags, params, result) = (c.arg(1) as i32, c.arg(4), c.arg(5), c.arg(6));
    let bid = id(c);
    let (args, n) = if params != 0 {
        (m.ld32(params), m.ld32(params + 8))
    } else {
        (0, 0)
    };
    // Arguments come last first.
    let arg = |i: u32| -> Option<u32> { (i < n).then(|| args + 16 * (n - 1 - i)) };
    let getting = flags & 2 != 0; // DISPATCH_PROPERTYGET
    match dispid {
        // Navigate(URL, flags, frame, post data, headers), Navigate2 alike.
        104 | 500 => {
            if let Some(url) = arg(0).and_then(|a| variant_text(m, a)) {
                navigate(bid, &url, true);
            }
        }
        100 => go(bid, -1),                                       // GoBack
        101 => go(bid, 1),                                        // GoForward
        102 | 103 | 105 | 106 | -550 => {} // GoHome, GoSearch, Refresh2, Stop, Refresh
        212 if getting => set_result(m, result, VT_BOOL, 0), // Busy
        -525 if getting => set_result(m, result, VT_I4, 4), // ReadyState: complete
        402 if getting => set_result(m, result, VT_BOOL, 0xffff), // Visible
        211 | 210 if getting => {
            // LocationURL, LocationName
            let page = with(bid, |b| b.page.clone()).flatten();
            let text = page.map(|p| p.display().to_string()).unwrap_or_default();
            let w: Vec<u16> = text.encode_utf16().collect();
            let tmp = rc_runtime::vm::heap_alloc(m, 2 * w.len() as u32 + 2, true);
            for (i, u) in w.iter().enumerate() {
                m.st16(tmp + 2 * i as u32, *u);
            }
            let bstr = ole::alloc_bstr(m, tmp, w.len() as u32);
            rc_runtime::vm::heap_free(tmp);
            set_result(m, result, VT_BSTR, bstr);
        }
        _ if getting => {
            rc_runtime::log!("[webbrowser] property {dispid} not provided");
            set_result(m, result, 0, 0);
        }
        _ => {
            rc_runtime::log!("[webbrowser] method or property {dispid} ignored");
        }
    }
    let _ = DISP_E_MEMBERNOTFOUND;
    ok(c, 9)
}

static DISPATCH: Interface = Interface {
    dll: "shdocvw.dll",
    name: "IWebBrowser2",
    methods: &[
        ("QueryInterface", Some(QueryInterface)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("GetTypeInfoCount", Some(di_GetTypeInfoCount)),
        ("GetTypeInfo", Some(di_GetTypeInfo)),
        ("GetIDsOfNames", Some(di_GetIDsOfNames)),
        ("Invoke", Some(di_Invoke)),
    ],
};

// --- Pages -------------------------------------------------------------------------------------

/// Show the page `url` names (a path of the guest's, absolute or relative to the page shown,
/// `file://` or not).
fn navigate(id: u32, url: &str, remember: bool) {
    let mut u = url.trim().to_string();
    for p in ["file:///", "file://"] {
        if let Some(rest) = u.strip_prefix(p) {
            u = rest.to_string();
        }
    }
    let u = u.split('#').next().unwrap_or("").replace('/', "\\");
    let current = with(id, |b| b.page.clone()).flatten();
    let path = if u.len() > 1 && u.as_bytes()[1] == b':' || u.starts_with('\\') {
        vfs::host_path(&u)
    } else if let Some(dir) = current.as_ref().and_then(|p| p.parent()) {
        Some(
            u.split('\\')
                .filter(|s| !s.is_empty())
                .fold(dir.to_path_buf(), |acc, part| {
                    if part == ".." {
                        acc.parent().map(|p| p.to_path_buf()).unwrap_or(acc)
                    } else {
                        host_child(&acc, part)
                    }
                }),
        )
    } else {
        vfs::host_path(&u)
    };
    let Some(path) = path.filter(|p| host::is_file(p)) else {
        rc_runtime::log!("[webbrowser] {url}: not found");
        return;
    };
    rc_runtime::log!("[webbrowser] {url}");
    with(id, |b| {
        if remember {
            if let Some(old) = b.page.take() {
                b.history.push(old);
            }
            b.forward.clear();
        }
        b.page = Some(path);
        b.layout = None;
        b.scroll = 0;
    });
}

/// A child of a host directory by a name of any case.
fn host_child(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
                return e.path();
            }
        }
    }
    dir.join(name)
}

fn go(id: u32, dir: i32) {
    with(id, |b| {
        let (from, to) = if dir < 0 {
            (&mut b.history, &mut b.forward)
        } else {
            (&mut b.forward, &mut b.history)
        };
        if let Some(p) = from.pop() {
            if let Some(cur) = b.page.take() {
                to.push(cur);
            }
            b.page = Some(p);
            b.layout = None;
            b.scroll = 0;
        }
    });
}

/// The control's window size.
fn window_size(id: u32) -> Option<(u32, u32)> {
    let h = with(id, |b| b.hwnd)?;
    let s = crate::user32::st();
    let w = s.windows.get(&h)?;
    Some((w.w.max(1) as u32, w.h.max(1) as u32))
}

/// The controls on the screen with a page in them (x, y, width, height in the screen's pixels).
pub fn shown() -> Vec<(i32, i32, u32, u32)> {
    let windows: Vec<u32> = {
        let b = BROWSERS.lock().expect("webbrowser");
        let with_page = b.1.values().filter(|b| b.hwnd != 0 && b.page.is_some());
        with_page.map(|b| b.hwnd).collect()
    };
    windows.into_iter().filter_map(visible_rect).collect()
}

/// The screen rectangle of a window if it and its parents are visible.
fn visible_rect(h: u32) -> Option<(i32, i32, u32, u32)> {
    let (w, hh) = {
        let s = crate::user32::st();
        let mut k = h;
        loop {
            let w = s.windows.get(&k)?;
            if w.style & 0x1000_0000 == 0 {
                return None; // WS_VISIBLE
            }
            if w.style & 0x4000_0000 == 0 {
                break; // not WS_CHILD: the top
            }
            k = w.parent;
        }
        let w = s.windows.get(&h)?;
        (w.w, w.h)
    };
    if w <= 0 || hh <= 0 {
        return None;
    }
    let (x, y) = crate::user32::origin(h);
    Some((x, y, w as u32, hh as u32))
}

/// The page of a browser laid out for `width` (made when needed).
fn layout_of(id: u32, width: u32) -> Option<Arc<Layout>> {
    let (page, have) = with(id, |b| {
        let have = b.layout.clone().filter(|_| b.laid_out_for == width);
        (b.page.clone(), have)
    })?;
    if let Some(l) = have {
        return Some(l);
    }
    let page = page?;
    let text = host::read(&page).ok()?;
    let dir = page.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let l = Arc::new(layout(&parse(&text), width, &dir));
    with(id, |b| {
        b.layout = Some(l.clone());
        b.laid_out_for = width;
    });
    Some(l)
}

/// The pictures of the visible browsers over a frame: the screen surface's `margin` left of the
/// game's picture, `scale` frame pixels to one of the surface's.
pub(crate) fn overlays(out: &mut Vec<rc_platform::overlay::OverlayImage>, margin: u32, scale: f32) {
    let ids: Vec<(u32, u32)> = BROWSERS
        .lock()
        .expect("webbrowser")
        .1
        .iter()
        .filter(|(_, b)| b.hwnd != 0 && b.page.is_some())
        .map(|(&i, b)| (i, b.hwnd))
        .collect();
    for (id, h) in ids {
        let Some((x, y, w, hh)) = visible_rect(h) else {
            continue;
        };
        let Some(l) = layout_of(id, w) else {
            continue;
        };
        let scroll = with(id, |b| b.scroll).unwrap_or(0);
        let key = {
            use std::hash::{Hash, Hasher};
            let mut s = std::collections::hash_map::DefaultHasher::new();
            (Arc::as_ptr(&l) as usize, scroll, w, hh, 0x7765_6262u32).hash(&mut s);
            s.finish()
        };
        let at = (
            ((x + margin as i32) as f32 * scale) as i32,
            (y as f32 * scale) as i32,
        );
        let size = (
            ((w as f32 * scale) as u32).max(1),
            ((hh as f32 * scale) as u32).max(1),
        );
        out.push(rc_platform::overlay::OverlayImage::make(
            key ^ u64::from(scale.to_bits()),
            at,
            size,
            None,
            |frame, fw, fh| {
                // Drawn at the game's size, then scaled to the frame's.
                let mut page = vec![0u8; (w * hh * 4) as usize];
                draw(&l, scroll, &mut page, w, hh);
                for py in 0..fh {
                    let sy = (py * hh / fh).min(hh - 1);
                    for px in 0..fw {
                        let sx = (px * w / fw).min(w - 1);
                        let s = ((sy * w + sx) * 4) as usize;
                        let d = ((py * fw + px) * 4) as usize;
                        frame[d..d + 3].copy_from_slice(&page[s..s + 3]);
                    }
                }
            },
        ));
    }
}

/// Input over a visible browser: the wheel scrolls, a click on a link follows it, the
/// scrollbar's track pages. True when it was the browser's (the game does not get it).
pub fn input(msg: u32, wparam: u32, x: i32, y: i32) -> bool {
    let list: Vec<(u32, u32)> = BROWSERS
        .lock()
        .expect("webbrowser")
        .1
        .iter()
        .filter(|(_, b)| b.hwnd != 0 && b.page.is_some())
        .map(|(&i, b)| (i, b.hwnd))
        .collect();
    for (id, h) in list {
        let Some((bx, by, w, hh)) = visible_rect(h) else {
            continue;
        };
        if x < bx || y < by || x >= bx + w as i32 || y >= by + hh as i32 {
            continue;
        }
        let Some(l) = layout_of(id, w) else {
            continue;
        };
        let max = (l.height as i32 - hh as i32).max(0);
        let (lx, ly) = (x - bx, y - by);
        match msg {
            0x020a => {
                // WM_MOUSEWHEEL: 120 a notch, three lines
                let d = (wparam >> 16) as i16 as i32;
                with(id, |b| b.scroll = (b.scroll - d * 48 / 120).clamp(0, max));
            }
            0x0201 => {
                // WM_LBUTTONDOWN
                if max > 0 && lx >= w as i32 - SCROLLBAR {
                    let (top, len) = thumb(hh, l.height, with(id, |b| b.scroll).unwrap_or(0));
                    let page = hh as i32 - 20;
                    with(id, |b| {
                        b.scroll = if ly < top {
                            (b.scroll - page).max(0)
                        } else if ly >= top + len {
                            (b.scroll + page).min(max)
                        } else {
                            b.scroll
                        }
                    });
                } else {
                    let s = with(id, |b| b.scroll).unwrap_or(0);
                    let hit = l
                        .links
                        .iter()
                        .find(|k| {
                            lx >= k.x && lx < k.x + k.w && ly + s >= k.y && ly + s < k.y + k.h
                        })
                        .map(|k| k.href.clone());
                    if let Some(href) = hit {
                        navigate(id, &href, true);
                    }
                }
            }
            0x0202 | 0x0200 | 0x0203 | 0x0204 | 0x0205 => {}
            _ => return false,
        }
        return true;
    }
    false
}

pub fn register() {
    crate::small::register_class(CLSID_WEBBROWSER, create);
}

// --- HTML: parsed into a list of items, laid out into lines ---------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Text(String),
    /// A tag: its lower-case name (`/name` for an end tag) and attributes.
    Tag(String, Vec<(String, String)>),
}

/// The text of an ISO-8859-1 page with its entities read.
fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '©',
        "reg" => '®',
        "auml" => 'ä',
        "ouml" => 'ö',
        "uuml" => 'ü',
        "Auml" => 'Ä',
        "Ouml" => 'Ö',
        "Uuml" => 'Ü',
        "szlig" => 'ß',
        "eacute" => 'é',
        "egrave" => 'è',
        "ecirc" => 'ê',
        "agrave" => 'à',
        "aacute" => 'á',
        "acirc" => 'â',
        "ccedil" => 'ç',
        "iacute" => 'í',
        "oacute" => 'ó',
        "uacute" => 'ú',
        "ntilde" => 'ñ',
        "ocirc" => 'ô',
        "ucirc" => 'û',
        "icirc" => 'î',
        "euml" => 'ë',
        "iuml" => 'ï',
        "laquo" => '«',
        "raquo" => '»',
        "iexcl" => '¡',
        "iquest" => '¿',
        "middot" => '·',
        "bull" => '•',
        "hellip" => '…',
        "ndash" => '–',
        "mdash" => '—',
        _ => {
            let n = name.strip_prefix('#')?;
            let v = match n.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(v)?
        }
    })
}

fn decode_entities(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find(';').filter(|&j| j <= 8) {
            Some(j) => match entity(&after[..j]) {
                Some(ch) => {
                    out.push(ch);
                    rest = &after[j + 1..];
                }
                None => {
                    out.push('&');
                    rest = after;
                }
            },
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn parse(bytes: &[u8]) -> Vec<Item> {
    // ISO-8859-1: every byte a character.
    let s: String = bytes.iter().map(|&b| char::from(b)).collect();
    let mut items = Vec::new();
    let mut rest = s.as_str();
    while !rest.is_empty() {
        if let Some(body) = rest.strip_prefix("<!--") {
            rest = body.find("-->").map_or("", |i| &body[i + 3..]);
            continue;
        }
        if rest.starts_with('<') {
            let end = rest.find('>').unwrap_or(rest.len() - 1);
            let inner = &rest[1..end];
            rest = &rest[(end + 1).min(rest.len())..];
            if inner.starts_with('!') || inner.starts_with('?') {
                continue;
            }
            let mut parts = inner.trim().splitn(2, |c: char| c.is_whitespace());
            let name = parts.next().unwrap_or("").to_ascii_lowercase();
            let attrs = parse_attrs(parts.next().unwrap_or(""));
            // The text of a <title>, <script> or <style> is not shown.
            if matches!(name.as_str(), "title" | "script" | "style") {
                let close = format!("</{name}");
                let lower = rest.to_ascii_lowercase();
                rest = lower.find(&close).map_or("", |i| {
                    let after = &rest[i..];
                    after.find('>').map_or("", |j| &after[j + 1..])
                });
                continue;
            }
            items.push(Item::Tag(name, attrs));
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            items.push(Item::Text(decode_entities(&rest[..end])));
            rest = &rest[end..];
        }
    }
    items
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s.trim_start();
    while !rest.is_empty() {
        let end = rest
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(rest.len());
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let value = if let Some(r) = rest.strip_prefix('=') {
            let r = r.trim_start();
            let (v, after) = if let Some(q) = r.strip_prefix('"') {
                let e = q.find('"').unwrap_or(q.len());
                (&q[..e], &q[(e + 1).min(q.len())..])
            } else if let Some(q) = r.strip_prefix('\'') {
                let e = q.find('\'').unwrap_or(q.len());
                (&q[..e], &q[(e + 1).min(q.len())..])
            } else {
                let e = r.find(char::is_whitespace).unwrap_or(r.len());
                (&r[..e], &r[e..])
            };
            rest = after.trim_start();
            decode_entities(v)
        } else {
            String::new()
        };
        if !name.is_empty() && name != "/" {
            out.push((name, value));
        }
    }
    out
}

fn attr<'a>(a: &'a [(String, String)], name: &str) -> Option<&'a str> {
    a.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

/// A run of text on a line, a picture, a rule.
#[derive(Debug, Clone)]
enum Draw {
    Text {
        x: f32,
        y: i32,
        text: String,
        px: f32,
        bold: bool,
        color: [u8; 3],
        underline: bool,
    },
    Picture {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        rgb: Arc<Vec<u8>>,
    },
    Rule {
        x: i32,
        y: i32,
        w: i32,
    },
}

#[derive(Debug, Clone)]
struct Link {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    href: String,
}

#[derive(Debug, Default)]
struct Layout {
    draws: Vec<Draw>,
    links: Vec<Link>,
    height: u32,
    background: [u8; 3],
}

const SCROLLBAR: i32 = 14;
const MARGIN: i32 = 8;
const BASE_PX: f32 = 13.0;
const FACE: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");
const FACE_BOLD: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans-Bold.ttf");

pub(crate) fn font(bold: bool) -> ab_glyph::FontRef<'static> {
    ab_glyph::FontRef::try_from_slice(if bold { FACE_BOLD } else { FACE }).expect("font")
}

fn text_width(s: &str, px: f32, bold: bool) -> f32 {
    use ab_glyph::{Font as _, ScaleFont as _};
    let f = font(bold);
    let sf = f.as_scaled(px);
    s.chars().map(|ch| sf.h_advance(f.glyph_id(ch))).sum()
}

/// `<font size>` 1 to 7 in pixels, scaled to the small window (3 is the default).
fn size_px(n: i32) -> f32 {
    let base = [10.0, 11.0, 13.0, 15.0, 19.0, 24.0, 32.0];
    base[(n.clamp(1, 7) - 1) as usize] * BASE_PX / 13.0
}

fn color(v: &str) -> Option<[u8; 3]> {
    let v = v.trim().trim_start_matches('#');
    let named = match v.to_ascii_lowercase().as_str() {
        "black" => Some([0, 0, 0]),
        "white" => Some([255, 255, 255]),
        "red" => Some([255, 0, 0]),
        "green" => Some([0, 128, 0]),
        "blue" => Some([0, 0, 255]),
        "yellow" => Some([255, 255, 0]),
        "gray" | "grey" => Some([128, 128, 128]),
        "navy" => Some([0, 0, 128]),
        "maroon" => Some([128, 0, 0]),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    if v.len() != 6 {
        return None;
    }
    let n = u32::from_str_radix(v, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// A JPEG picture of the page as RGB.
fn picture(path: &std::path::Path) -> Option<(u32, u32, Vec<u8>)> {
    let data = host::read(path).ok()?;
    let mut d = zune_jpeg::JpegDecoder::new(&data);
    let px = d.decode().ok()?;
    let info = d.info()?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    let n = (w * h) as usize;
    let rgb = match px.len() / n.max(1) {
        3 => px,
        1 => px.iter().flat_map(|&g| [g, g, g]).collect(),
        k if k >= 4 => px.chunks(k).flat_map(|p| [p[0], p[1], p[2]]).collect(),
        _ => return None,
    };
    Some((w, h, rgb))
}

/// The line being filled: its runs (x, width, text, style) before they get their baseline.
/// A run of a line: x, text, size, bold, colour, link.
type Run = (f32, String, f32, bool, [u8; 3], Option<String>);

#[derive(Default)]
struct Line {
    runs: Vec<Run>,
    /// A list item's mark, left of the text (nothing joins it).
    mark: Option<(f32, String, f32, [u8; 3])>,
    x: f32,
    height: f32,
}

struct Flow<'a> {
    width: i32,
    dir: &'a std::path::Path,
    y: i32,
    indent: i32,
    line: Line,
    out: Layout,
}

impl Flow<'_> {
    fn right(&self) -> i32 {
        self.width - SCROLLBAR - MARGIN
    }

    /// End the line: its runs placed on a common baseline.
    fn newline(&mut self, min_px: f32) {
        let line = std::mem::take(&mut self.line);
        let h = if line.runs.is_empty() && line.mark.is_none() {
            if min_px > 0.0 {
                min_px * 1.25
            } else {
                0.0
            }
        } else {
            line.height * 1.25
        };
        let ascent_y = self.y + (h * 0.8) as i32;
        if let Some((x, text, px, color)) = line.mark {
            self.out.draws.push(Draw::Text {
                x,
                y: ascent_y,
                text,
                px,
                bold: false,
                color,
                underline: false,
            });
        }
        for (x, text, px, bold, color, href) in line.runs {
            let w = text_width(&text, px, bold).ceil() as i32;
            if let Some(href) = &href {
                self.out.links.push(Link {
                    x: x as i32,
                    y: self.y,
                    w,
                    h: h as i32,
                    href: href.clone(),
                });
            }
            self.out.draws.push(Draw::Text {
                x,
                y: ascent_y,
                text,
                px,
                bold,
                color,
                underline: href.is_some(),
            });
        }
        self.y += h.ceil() as i32;
        self.line.x = (MARGIN + self.indent) as f32;
    }

    /// A break between blocks: the line ended, and a gap when `gap`.
    fn block(&mut self, gap: f32) {
        if !self.line.runs.is_empty() {
            self.newline(0.0);
        }
        self.y += gap as i32;
        self.line.x = (MARGIN + self.indent) as f32;
    }

    fn word(
        &mut self,
        w: &str,
        space: bool,
        px: f32,
        bold: bool,
        color: [u8; 3],
        href: Option<&str>,
    ) {
        let sp = if space && !self.line.runs.is_empty() {
            text_width(" ", px, bold)
        } else {
            0.0
        };
        let ww = text_width(w, px, bold);
        if self.line.x + sp + ww > self.right() as f32 && !self.line.runs.is_empty() {
            self.newline(0.0);
        }
        let start_x = if self.line.runs.is_empty() {
            (MARGIN + self.indent) as f32
        } else {
            self.line.x + sp
        };
        // Runs of the same style join.
        let joined = self
            .line
            .runs
            .last_mut()
            .filter(|r| r.2 == px && r.3 == bold && r.4 == color && r.5.as_deref() == href);
        if let Some(r) = joined {
            if sp > 0.0 {
                r.1.push(' ');
            }
            r.1.push_str(w);
        } else {
            self.line.runs.push((
                start_x,
                w.to_string(),
                px,
                bold,
                color,
                href.map(str::to_string),
            ));
        }
        self.line.x = start_x + ww;
        self.line.height = self.line.height.max(px);
    }
}

fn layout(items: &[Item], width: u32, dir: &std::path::Path) -> Layout {
    let mut f = Flow {
        width: width as i32,
        dir,
        y: MARGIN,
        indent: 0,
        line: Line {
            x: MARGIN as f32,
            ..Default::default()
        },
        out: Layout {
            background: [255, 255, 255],
            ..Default::default()
        },
    };
    let mut bold = 0;
    let mut sizes: Vec<f32> = vec![BASE_PX];
    let mut colors: Vec<[u8; 3]> = vec![[0, 0, 0]];
    let mut href: Option<String> = None;
    let mut lists: Vec<(bool, u32)> = Vec::new();
    let mut space_pending = false;
    for it in items {
        match it {
            Item::Text(t) => {
                let px = *sizes.last().expect("size");
                let col = *colors.last().expect("color");
                let col = if href.is_some() { [0, 0, 238] } else { col };
                if t.starts_with(char::is_whitespace) {
                    space_pending = true;
                }
                let mut first = true;
                for w in t.split_whitespace() {
                    let w = w.replace('\u{a0}', " ");
                    f.word(
                        &w,
                        space_pending || !first,
                        px,
                        bold > 0,
                        col,
                        href.as_deref(),
                    );
                    space_pending = false;
                    first = false;
                }
                if t.ends_with(char::is_whitespace) && !t.trim().is_empty() {
                    space_pending = true;
                }
            }
            Item::Tag(name, a) => match name.as_str() {
                "body" => {
                    if let Some(c) = attr(a, "bgcolor").and_then(color) {
                        f.out.background = c;
                    }
                    if let Some(c) = attr(a, "text").and_then(color) {
                        colors[0] = c;
                    }
                }
                "b" | "strong" | "th" => bold += 1,
                "/b" | "/strong" | "/th" => bold = (bold - 1).max(0),
                "font" => {
                    let cur = *sizes.last().expect("size");
                    let px = match attr(a, "size") {
                        Some(s) if s.starts_with(['+', '-']) => {
                            let d: i32 = s.trim_start_matches('+').parse().unwrap_or(0);
                            size_px(3 + d)
                        }
                        Some(s) => s.parse().map(size_px).unwrap_or(cur),
                        None => cur,
                    };
                    sizes.push(px);
                    let c = attr(a, "color")
                        .and_then(color)
                        .unwrap_or(*colors.last().expect("color"));
                    colors.push(c);
                }
                "/font" => {
                    if sizes.len() > 1 {
                        sizes.pop();
                        colors.pop();
                    }
                }
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let n = i32::from(name.as_bytes()[1] - b'0');
                    f.block(BASE_PX * 0.5);
                    sizes.push(size_px(7 - n));
                    colors.push(*colors.last().expect("color"));
                    bold += 1;
                }
                "/h1" | "/h2" | "/h3" | "/h4" | "/h5" | "/h6" => {
                    f.block(BASE_PX * 0.5);
                    if sizes.len() > 1 {
                        sizes.pop();
                        colors.pop();
                    }
                    bold = (bold - 1).max(0);
                }
                "a" => href = attr(a, "href").map(str::to_string),
                "/a" => href = None,
                "br" => f.newline(*sizes.last().expect("size")),
                "p" | "/p" => f.block(BASE_PX * 0.6),
                "div" | "/div" | "tr" | "/tr" | "table" | "/table" | "center" | "/center" => {
                    f.block(0.0)
                }
                "td" => space_pending = true,
                "hr" => {
                    f.block(4.0);
                    f.out.draws.push(Draw::Rule {
                        x: MARGIN,
                        y: f.y,
                        w: f.right() - MARGIN,
                    });
                    f.y += 6;
                }
                "ul" | "ol" => {
                    f.block(if lists.is_empty() { BASE_PX * 0.4 } else { 0.0 });
                    lists.push((name == "ol", 0));
                    f.indent += 22;
                    f.line.x = (MARGIN + f.indent) as f32;
                }
                "/ul" | "/ol" => {
                    f.block(0.0);
                    lists.pop();
                    f.indent = (f.indent - 22).max(0);
                    f.line.x = (MARGIN + f.indent) as f32;
                    if lists.is_empty() {
                        f.y += (BASE_PX * 0.4) as i32;
                    }
                }
                "li" => {
                    f.block(0.0);
                    let px = *sizes.last().expect("size");
                    let mark = match lists.last_mut() {
                        Some((true, n)) => {
                            *n += 1;
                            format!("{n}.")
                        }
                        _ => "•".to_string(),
                    };
                    let mw = text_width(&mark, px, false) as i32;
                    let col = *colors.last().expect("color");
                    f.line.mark = Some(((MARGIN + f.indent - mw - 6) as f32, mark, px, col));
                    f.line.height = f.line.height.max(px);
                    f.line.x = (MARGIN + f.indent) as f32;
                }
                "img" => {
                    let Some(src) = attr(a, "src") else { continue };
                    let path = src
                        .replace('/', "\\")
                        .split('\\')
                        .filter(|s| !s.is_empty())
                        .fold(f.dir.to_path_buf(), |acc, part| host_child(&acc, part));
                    let Some((pw, ph, rgb)) = picture(&path) else {
                        continue;
                    };
                    // As wide as asked or as the picture, at most the page's width.
                    let want_w = attr(a, "width").and_then(|v| v.parse::<u32>().ok());
                    let want_h = attr(a, "height").and_then(|v| v.parse::<u32>().ok());
                    let (mut w, mut h) = match (want_w, want_h) {
                        (Some(w), Some(h)) => (w, h),
                        (Some(w), None) => (w, ph * w / pw.max(1)),
                        (None, Some(h)) => (pw * h / ph.max(1), h),
                        _ => (pw, ph),
                    };
                    let avail = (f.right() - MARGIN - f.indent).max(16) as u32;
                    if w > avail {
                        h = h * avail / w.max(1);
                        w = avail;
                    }
                    let (sw, sh) = (w.max(1), h.max(1));
                    let mut scaled = vec![0u8; (sw * sh * 3) as usize];
                    for yy in 0..sh {
                        let sy = (yy * ph / sh).min(ph - 1);
                        for xx in 0..sw {
                            let sx = (xx * pw / sw).min(pw - 1);
                            let s = ((sy * pw + sx) * 3) as usize;
                            let d = ((yy * sw + xx) * 3) as usize;
                            scaled[d..d + 3].copy_from_slice(&rgb[s..s + 3]);
                        }
                    }
                    f.block(2.0);
                    let x = MARGIN + f.indent;
                    f.out.draws.push(Draw::Picture {
                        x,
                        y: f.y,
                        w: sw,
                        h: sh,
                        rgb: Arc::new(scaled),
                    });
                    if let Some(h) = &href {
                        f.out.links.push(Link {
                            x,
                            y: f.y,
                            w: sw as i32,
                            h: sh as i32,
                            href: h.clone(),
                        });
                    }
                    f.y += sh as i32 + 4;
                }
                _ => {}
            },
        }
    }
    f.block(0.0);
    let mut out = f.out;
    out.height = (f.y + MARGIN).max(0) as u32;
    out
}

/// The scrollbar's thumb: its top and length in a view `view` high.
fn thumb(view: u32, height: u32, scroll: i32) -> (i32, i32) {
    let track = view as i32;
    let len = (track * view as i32 / height.max(1) as i32).clamp(16, track);
    let max = (height as i32 - view as i32).max(1);
    let top = (track - len) * scroll / max;
    (top, len)
}

fn put(frame: &mut [u8], fw: u32, fh: u32, x: i32, y: i32, c: [u8; 3], a: f32) {
    if x < 0 || y < 0 || x >= fw as i32 || y >= fh as i32 {
        return;
    }
    let i = 4 * (y as usize * fw as usize + x as usize);
    for k in 0..3 {
        let v = f32::from(frame[i + k]) * (1.0 - a) + f32::from(c[k]) * a;
        frame[i + k] = v.round() as u8;
    }
}

fn draw(l: &Layout, scroll: i32, frame: &mut [u8], fw: u32, fh: u32) {
    use ab_glyph::{point, Font as _, ScaleFont as _};
    for p in frame.as_chunks_mut::<4>().0 {
        p[..3].copy_from_slice(&l.background);
    }
    for d in &l.draws {
        match d {
            Draw::Text {
                x,
                y,
                text,
                px,
                bold,
                color,
                underline,
            } => {
                let y = y - scroll;
                if y + 8 < 0 || y - (*px as i32) * 2 > fh as i32 {
                    continue;
                }
                let f = font(*bold);
                let sf = f.as_scaled(*px);
                let mut pen = *x;
                for ch in text.chars() {
                    let g = f
                        .glyph_id(ch)
                        .with_scale_and_position(*px, point(pen, y as f32));
                    pen += sf.h_advance(f.glyph_id(ch));
                    if let Some(o) = f.outline_glyph(g) {
                        let b = o.px_bounds();
                        o.draw(|gx, gy, cov| {
                            put(
                                frame,
                                fw,
                                fh,
                                b.min.x as i32 + gx as i32,
                                b.min.y as i32 + gy as i32,
                                *color,
                                cov.min(1.0),
                            );
                        });
                    }
                }
                if *underline {
                    for xx in *x as i32..pen as i32 {
                        put(frame, fw, fh, xx, y + 2, *color, 1.0);
                    }
                }
            }
            Draw::Picture { x, y, w, h, rgb } => {
                for yy in 0..*h as i32 {
                    for xx in 0..*w as i32 {
                        let s = ((yy * *w as i32 + xx) * 3) as usize;
                        put(
                            frame,
                            fw,
                            fh,
                            x + xx,
                            y + yy - scroll,
                            [rgb[s], rgb[s + 1], rgb[s + 2]],
                            1.0,
                        );
                    }
                }
            }
            Draw::Rule { x, y, w } => {
                for xx in *x..x + w {
                    put(frame, fw, fh, xx, y - scroll, [128, 128, 128], 1.0);
                }
            }
        }
    }
    // The scrollbar, when the page is longer than the window.
    if l.height > fh {
        let x0 = fw as i32 - SCROLLBAR;
        let (top, len) = thumb(fh, l.height, scroll);
        for yy in 0..fh as i32 {
            for xx in x0..fw as i32 {
                let c = if yy >= top && yy < top + len && xx > x0 + 1 && xx < fw as i32 - 2 {
                    [160, 160, 160]
                } else {
                    [228, 228, 228]
                };
                put(frame, fw, fh, xx, yy, c, 1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_is_read_into_text_and_tags() {
        let items = parse(b"<html><title>x</title><b>Hello &quot;you&quot;</b><br><a href=\"a.htm\">&gt;</a></html>");
        assert_eq!(
            items,
            vec![
                Item::Tag("html".into(), vec![]),
                Item::Tag("b".into(), vec![]),
                Item::Text("Hello \"you\"".into()),
                Item::Tag("/b".into(), vec![]),
                Item::Tag("br".into(), vec![]),
                Item::Tag("a".into(), vec![("href".into(), "a.htm".into())]),
                Item::Text(">".into()),
                Item::Tag("/a".into(), vec![]),
                Item::Tag("/html".into(), vec![]),
            ]
        );
    }

    #[test]
    fn text_wraps_and_links_are_found() {
        let words = "word ".repeat(80);
        let html = format!("<p>{words}</p><p><a href=\"next.htm\">next</a></p>");
        let l = layout(&parse(html.as_bytes()), 300, std::path::Path::new("."));
        let lines: std::collections::BTreeSet<i32> = l
            .draws
            .iter()
            .filter_map(|d| match d {
                Draw::Text { y, .. } => Some(*y),
                _ => None,
            })
            .collect();
        assert!(lines.len() > 3, "the words wrap onto several lines");
        assert_eq!(l.links.len(), 1);
        assert_eq!(l.links[0].href, "next.htm");
        assert!(l.height as i32 > l.links[0].y);
    }

    /// `RC_HTML_TEST=page.htm`: the page drawn into `target/html-test.ppm` (393 × 600).
    #[test]
    #[ignore = "needs a page in RC_HTML_TEST"]
    fn a_real_page_is_drawn() {
        let path = std::path::PathBuf::from(std::env::var("RC_HTML_TEST").expect("RC_HTML_TEST"));
        let text = std::fs::read(&path).expect("page");
        let (w, h) = (393u32, 600u32);
        let l = layout(&parse(&text), w, path.parent().expect("dir"));
        let mut frame = vec![0u8; (w * h * 4) as usize];
        draw(&l, 0, &mut frame, w, h);
        let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
        for p in frame.as_chunks::<4>().0 {
            ppm.extend_from_slice(&p[..3]);
        }
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/html-test.ppm");
        std::fs::write(&out, ppm).expect("write");
        println!(
            "{} draws, {} links, {} high",
            l.draws.len(),
            l.links.len(),
            l.height
        );
    }
}
