// SPDX-License-Identifier: MIT
// The Windows program's resources (its icon in Explorer and on the taskbar, and the file
// information Explorer's properties show), written by the build script as a COFF object with a
// `.rsrc` section, in Rust (no resource compiler). Both linkers, Microsoft's and GNU's, merge an
// object's `.rsrc` into the program's resource directory.

/// What the version resource says.
struct FileInfo<'a> {
    /// `major.minor.patch`.
    version: &'a str,
    description: &'a str,
    product: &'a str,
    file_name: &'a str,
    comments: &'a str,
    copyright: &'a str,
}

/// Write the resource object for the target (`CARGO_CFG_TARGET_ARCH`: x86_64, aarch64 or x86)
/// to `out` and link it into the program: the icon from `svg`, the file information `info`.
fn windows_resources(svg: &[u8], info: &FileInfo, out: &std::path::Path) {
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    // The machine, and its relocation to an address relative to the image base.
    let (machine, rva_reloc) = match arch.as_str() {
        "x86_64" => (0x8664u16, 3u16),
        "aarch64" => (0xaa64, 2),
        "x86" => (0x14c, 7),
        _ => return,
    };
    let mut res: Vec<(u16, u16, Vec<u8>)> = Vec::new(); // (type, id, data)
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    for (i, &px) in sizes.iter().enumerate() {
        let image = icon_image(svg, px);
        let id = i as u16 + 1;
        group.push(if px >= 256 { 0 } else { px as u8 });
        group.push(if px >= 256 { 0 } else { px as u8 });
        group.extend_from_slice(&[0, 0]);
        group.extend_from_slice(&1u16.to_le_bytes());
        group.extend_from_slice(&32u16.to_le_bytes());
        group.extend_from_slice(&(image.len() as u32).to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
        res.push((3, id, image)); // RT_ICON
    }
    res.push((14, 1, group)); // RT_GROUP_ICON
    res.push((16, 1, version_info(info))); // RT_VERSION
    std::fs::write(out, coff(machine, rva_reloc, &res)).expect("resources");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

/// One icon image: PNG at 256 pixels, below a 32-bit bitmap with its (unused) mask, as Windows
/// draws small icons from.
fn icon_image(svg: &[u8], px: u32) -> Vec<u8> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default()).expect("the icon");
    let size = tree.size();
    let mut pixmap = tiny_skia::Pixmap::new(px, px).expect("pixmap");
    let scale = px as f32 / size.width().max(size.height());
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    if px >= 256 {
        return pixmap.encode_png().expect("png");
    }
    let mask_row = px.div_ceil(32) * 4;
    let mut b = Vec::new();
    for v in [40u32, px, px * 2] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    for v in [0u32, px * px * 4 + mask_row * px, 0, 0, 0, 0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    // Bottom row first, blue green red alpha, not premultiplied.
    for y in (0..px).rev() {
        for x in 0..px {
            let c = pixmap.pixel(x, y).expect("pixel").demultiply();
            b.extend_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
        }
    }
    b.resize(b.len() + (mask_row * px) as usize, 0);
    b
}

/// The version resource (`VS_VERSIONINFO`): the fixed numbers and the strings in US English.
fn version_info(info: &FileInfo) -> Vec<u8> {
    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain(Some(0))
            .flat_map(|c| c.to_le_bytes())
            .collect()
    }
    fn pad(b: &mut Vec<u8>) {
        while !b.len().is_multiple_of(4) {
            b.push(0);
        }
    }
    // A node: length, value length (in words for text), type (1 text), key, value, children.
    fn node(key: &str, value: &[u8], value_len: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
        let mut b = vec![0; 6];
        b[2..4].copy_from_slice(&value_len.to_le_bytes());
        b[4..6].copy_from_slice(&u16::from(text).to_le_bytes());
        b.extend(utf16(key));
        pad(&mut b);
        b.extend_from_slice(value);
        for c in children {
            pad(&mut b);
            b.extend_from_slice(c);
        }
        let len = b.len() as u16;
        b[0..2].copy_from_slice(&len.to_le_bytes());
        b
    }
    let mut v = info.version.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    let (a, b, c) = (
        v.next().unwrap_or(0),
        v.next().unwrap_or(0),
        v.next().unwrap_or(0),
    );
    let ms = (u32::from(a) << 16) | u32::from(b);
    let ls = u32::from(c) << 16;
    let mut fixed = Vec::new();
    // Signature, structure version, file and product version, flags mask and flags, Windows NT,
    // an application, no subtype or date.
    for x in [0xfeef_04bd, 0x1_0000, ms, ls, ms, ls, 0x3f, 0, 0x4_0004, 1, 0, 0, 0] {
        fixed.extend_from_slice(&x.to_le_bytes());
    }
    let strings: Vec<Vec<u8>> = [
        ("Comments", info.comments),
        ("CompanyName", info.product),
        ("FileDescription", info.description),
        ("FileVersion", info.version),
        ("InternalName", info.file_name.trim_end_matches(".exe")),
        ("LegalCopyright", info.copyright),
        ("OriginalFilename", info.file_name),
        ("ProductName", info.product),
        ("ProductVersion", info.version),
    ]
    .iter()
    .map(|(k, s)| {
        let value = utf16(s);
        node(k, &value, (value.len() / 2) as u16, true, &[])
    })
    .collect();
    let table = node("040904B0", &[], 0, true, &strings);
    let string_info = node("StringFileInfo", &[], 0, true, &[table]);
    let translation = node("Translation", &[0x09, 0x04, 0xb0, 0x04], 4, false, &[]);
    let var_info = node("VarFileInfo", &[], 0, true, &[translation]);
    node(
        "VS_VERSION_INFO",
        &fixed,
        fixed.len() as u16,
        false,
        &[string_info, var_info],
    )
}

/// The COFF object: one `.rsrc` section with the resource directory (type, then name, then the
/// neutral language), the data entries, whose addresses the linker relocates, and the data.
fn coff(machine: u16, rva_reloc: u16, res: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut types: Vec<u16> = res.iter().map(|r| r.0).collect();
    types.sort_unstable();
    types.dedup();
    let dir_len = |n: usize| 16 + 8 * n;
    // Layout: the root, the type directories, the language directories, the data entries, the
    // data.
    let root_len = dir_len(types.len());
    let type_dirs: usize = types
        .iter()
        .map(|t| dir_len(res.iter().filter(|r| r.0 == *t).count()))
        .sum();
    let lang_dirs = res.len() * dir_len(1);
    let entries_at = root_len + type_dirs + lang_dirs;
    let data_at = entries_at + 16 * res.len();

    let mut s = Vec::new();
    let mut relocs = Vec::new();
    let dir_head = |s: &mut Vec<u8>, ids: usize| {
        s.extend_from_slice(&[0; 12]);
        s.extend_from_slice(&0u16.to_le_bytes());
        s.extend_from_slice(&(ids as u16).to_le_bytes());
    };
    let entry = |s: &mut Vec<u8>, id: u32, off: u32| {
        s.extend_from_slice(&id.to_le_bytes());
        s.extend_from_slice(&off.to_le_bytes());
    };
    // The resources in directory order (by type, then id).
    let mut order: Vec<usize> = (0..res.len()).collect();
    order.sort_by_key(|&i| (res[i].0, res[i].1));
    dir_head(&mut s, types.len());
    let mut at = root_len;
    for t in &types {
        entry(&mut s, u32::from(*t), 0x8000_0000 | at as u32);
        at += dir_len(res.iter().filter(|r| r.0 == *t).count());
    }
    let mut lang_at = root_len + type_dirs;
    for t in &types {
        let of_type: Vec<usize> = order.iter().copied().filter(|&i| res[i].0 == *t).collect();
        dir_head(&mut s, of_type.len());
        for &i in &of_type {
            entry(&mut s, u32::from(res[i].1), 0x8000_0000 | lang_at as u32);
            lang_at += dir_len(1);
        }
    }
    for (n, _) in order.iter().enumerate() {
        dir_head(&mut s, 1);
        entry(&mut s, 0, (entries_at + 16 * n) as u32);
    }
    let mut data = Vec::new();
    for &i in &order {
        let off = data_at + data.len();
        relocs.push(s.len() as u32);
        for v in [off as u32, res[i].2.len() as u32, 0, 0] {
            s.extend_from_slice(&v.to_le_bytes());
        }
        data.extend_from_slice(&res[i].2);
        while !data.len().is_multiple_of(8) {
            data.push(0);
        }
    }
    s.extend_from_slice(&data);

    // File header, one section header, the section, its relocations, one symbol (the section).
    let raw_at = 20 + 40;
    let relocs_at = raw_at + s.len();
    let symbols_at = relocs_at + 10 * relocs.len();
    let mut o = Vec::new();
    o.extend_from_slice(&machine.to_le_bytes());
    o.extend_from_slice(&1u16.to_le_bytes());
    o.extend_from_slice(&0u32.to_le_bytes());
    o.extend_from_slice(&(symbols_at as u32).to_le_bytes());
    o.extend_from_slice(&2u32.to_le_bytes());
    o.extend_from_slice(&0u16.to_le_bytes());
    o.extend_from_slice(&0u16.to_le_bytes());
    o.extend_from_slice(b".rsrc\0\0\0");
    for v in [0u32, 0, s.len() as u32, raw_at as u32, relocs_at as u32, 0] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    o.extend_from_slice(&(relocs.len() as u16).to_le_bytes());
    o.extend_from_slice(&0u16.to_le_bytes());
    // Initialized data, readable, 4-byte aligned.
    o.extend_from_slice(&0x4030_0040u32.to_le_bytes());
    o.extend_from_slice(&s);
    for r in &relocs {
        o.extend_from_slice(&r.to_le_bytes());
        o.extend_from_slice(&0u32.to_le_bytes());
        o.extend_from_slice(&rva_reloc.to_le_bytes());
    }
    // The section's symbol (static, one auxiliary record: its length and relocations).
    o.extend_from_slice(b".rsrc\0\0\0");
    o.extend_from_slice(&0u32.to_le_bytes());
    o.extend_from_slice(&1u16.to_le_bytes());
    o.extend_from_slice(&0u16.to_le_bytes());
    o.extend_from_slice(&[3, 1]);
    o.extend_from_slice(&(s.len() as u32).to_le_bytes());
    o.extend_from_slice(&(relocs.len() as u16).to_le_bytes());
    o.extend_from_slice(&[0; 12]);
    // The string table: empty.
    o.extend_from_slice(&4u32.to_le_bytes());
    o
}
