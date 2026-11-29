// SPDX-License-Identifier: MIT
//! DirectMusic, as far as the game's DirectX version check goes: the check (the DirectX SDK's
//! `GetDXVersion`) creates `CLSID_DirectMusic` to tell DirectX 6.1 from older versions and
//! releases it again. The game plays no DirectMusic.

#![allow(non_snake_case)]

use crate::com::{self, Interface};
use rc_runtime::cpu::Cpu;

/// {636B9F10-0C7D-11D1-95B2-0020AFDC7421}
const CLSID_DIRECTMUSIC: [u8; 16] = [
    0x10, 0x9f, 0x6b, 0x63, 0x7d, 0x0c, 0xd1, 0x11, 0x95, 0xb2, 0x00, 0x20, 0xaf, 0xdc, 0x74, 0x21,
];

static DMUSIC: Interface = Interface {
    dll: "dmusic.dll",
    name: "IDirectMusic",
    methods: &[
        ("QueryInterface", None),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("EnumPort", None),
        ("CreateMusicBuffer", None),
        ("CreatePort", None),
        ("EnumMasterClock", None),
        ("GetMasterClock", None),
        ("SetMasterClock", None),
        ("Activate", None),
        ("GetDefaultPort", None),
        ("SetDirectSound", None),
    ],
};

fn create(c: &mut Cpu, _iid: [u8; 16]) -> u32 {
    com::new_object(c.mem(), &DMUSIC, 0)
}

pub fn register() {
    crate::small::register_class(CLSID_DIRECTMUSIC, create);
}
