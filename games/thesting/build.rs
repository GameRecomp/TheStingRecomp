// SPDX-License-Identifier: MIT
//! Includes the lifted code when `generated/thesting/set.rs` exists (`recomp lift`), so the
//! shell also builds without it (CI, a fresh clone).

use std::path::PathBuf;

include!("build_info.rs");
include!("build_res.rs");

fn main() {
    build_info(&["src"]);
    // Android: the library's calls to functions it defines itself bind to them, not to a
    // system library's of the same name (rc_platform::android takes the gamepads' events in
    // its own AInputQueue_getEvent, which android-activity calls).
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "android") {
        println!("cargo:rustc-link-arg=-Wl,-Bsymbolic-functions");
    }
    // The Switch (feature nro-info): the icon tools/build-switch puts into the .nro.
    #[cfg(feature = "nro-info")]
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "horizon") {
        let svg = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/icons/thesting.svg");
        println!("cargo:rerun-if-changed={}", svg.display());
        let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("icon.jpg");
        let svg = std::fs::read(&svg).expect("tools/icons/thesting.svg");
        std::fs::write(out, nro_icon(&svg)).expect("icon.jpg");
    }
    // Windows: the program's icon and file information.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        let svg = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/icons/thesting.svg");
        println!("cargo:rerun-if-changed={}", svg.display());
        let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("resources.o");
        windows_resources(
            &std::fs::read(&svg).expect("tools/icons/thesting.svg"),
            &FileInfo {
                version: env!("CARGO_PKG_VERSION"),
                description: "The Sting! (Der Clou! 2)",
                product: "TheStingRecomp",
                file_name: "thesting.exe",
                comments: "The Sting! (Der Clou! 2), recompiled from your own copy",
                copyright: "TheStingRecomp contributors, MIT License",
            },
            &out,
        );
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../generated/thesting");
    let set = root.join("set.rs");
    println!("cargo:rerun-if-changed={}", set.display());
    // A converter shell template (RC_NO_GENERATED): no lifted code, the packaged native code
    // instead.
    println!("cargo:rerun-if-env-changed=RC_NO_GENERATED");
    // Without the `lifted` feature the shards are not linked: native code from `recomp lift --native`.
    let skip = std::env::var_os("RC_NO_GENERATED").is_some()
        || std::env::var_os("CARGO_FEATURE_LIFTED").is_none();
    println!("cargo:rustc-check-cfg=cfg(rc_have_generated)");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("generated.rs");
    let text = if set.is_file() && !skip {
        check_lift(&root);
        println!("cargo:rustc-cfg=rc_have_generated");
        let set = set.canonicalize().expect("set.rs");
        format!("#[path = {:?}]\npub mod set;\n", set.display().to_string())
    } else {
        String::new()
    };
    if std::fs::read(&out).is_ok_and(|old| old == text.as_bytes()) {
        return;
    }
    std::fs::write(out, text).expect("generated.rs");
}

/// Stops the build when the lifted code is older than the manifest's discovery hints or
/// patches (`[binary.patch]`): hooks added since would be left out without a word. The CMake
/// build lifts again by itself first.
fn check_lift(root: &std::path::Path) {
    let toml = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("game.toml");
    println!("cargo:rerun-if-changed={}", toml.display());
    let text = std::fs::read_to_string(&toml).expect("game.toml");
    let m = rc_manifest::parse_str(&text, &toml).expect("game.toml");
    // Only the lifted binaries' (a missing file would run this script on every build).
    for b in &m.binaries {
        let dir = root.join(b.output_dir_name());
        if dir.is_dir() {
            println!(
                "cargo:rerun-if-changed={}",
                dir.join(rc_manifest::LIFT_RECORD).display()
            );
        }
    }
    let stale = rc_manifest::stale_lifts(&m, root);
    if !stale.is_empty() {
        eprintln!(
            "error: generated/thesting/ ({}) was lifted with other patches or discovery hints \
             than games/thesting/game.toml has now; lift again \
             (cargo run -p rc-cli --release -- lift orig/thesting/<variant>, or build with CMake, \
             which does it by itself)",
            stale.join(", ")
        );
        std::process::exit(1);
    }
}

/// The Switch program's icon (feature `nro-info`): the SVG at 256 × 256 on white as a JPEG, as
/// the homebrew menu shows it; `tools/build-switch` takes it from the build script's output
/// folder for elf2nro.
#[cfg(feature = "nro-info")]
fn nro_icon(svg: &[u8]) -> Vec<u8> {
    use resvg::{tiny_skia, usvg};
    const SIZE: u32 = 256;
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default()).expect("the icon");
    let size = tree.size();
    let mut pixmap = tiny_skia::Pixmap::new(SIZE, SIZE).expect("pixmap");
    let scale = SIZE as f32 / size.width().max(size.height());
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // Premultiplied RGBA on white.
    let rgb: Vec<u8> = pixmap
        .data()
        .chunks_exact(4)
        .flat_map(|p| {
            let a = u32::from(p[3]);
            [0, 1, 2].map(|i| (u32::from(p[i]) + (255 - a)).min(255) as u8)
        })
        .collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 92)
        .encode(&rgb, SIZE as u16, SIZE as u16, jpeg_encoder::ColorType::Rgb)
        .expect("the icon as JPEG");
    out
}
