// SPDX-License-Identifier: MIT
// Port of pl_mpeg by Dominic Szablewski (MIT): tests of the whole decoder.

use super::*;

#[test]
fn rejects_non_mpeg() {
    assert!(Mpeg::new(Vec::new()).is_none());
    assert!(Mpeg::new(vec![0u8; 4096]).is_none());
    assert!(Mpeg::new(b"RIFF....AVI LIST".repeat(100)).is_none());
}

#[test]
fn rgba_conversion() {
    // Mid grey (Y=128, no chroma) and black (Y=16).
    let f = Frame {
        time: 0.0,
        width: 2,
        height: 2,
        y_width: 16,
        c_width: 8,
        y: [vec![128, 16], vec![0; 14], vec![16, 128], vec![0; 14]].concat(),
        cb: vec![128; 64],
        cr: vec![128; 64],
    };
    let rgba = f.to_rgba();
    assert_eq!(rgba.len(), 16);
    assert_eq!(&rgba[0..4], &[130, 130, 130, 255]);
    assert_eq!(&rgba[4..8], &[0, 0, 0, 255]);
    assert_eq!(&rgba[8..12], &[0, 0, 0, 255]);
    assert_eq!(&rgba[12..16], &[130, 130, 130, 255]);
}

fn write_ppm(f: &Frame, name: &str) {
    let rgba = f.to_rgba();
    let mut ppm = format!("P6\n{} {}\n255\n", f.width, f.height).into_bytes();
    for px in rgba.as_chunks::<4>().0 {
        ppm.extend_from_slice(&px[..3]);
    }
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target")
        .join(name);
    std::fs::write(&out, ppm).expect("write the PPM");
    println!("{} written", out.display());
}

/// Decodes the file named by `RC_MPEG_TEST` (a game movie) and writes frame 50 as a PPM to
/// `target/mpeg-frame50.ppm`; `RC_MPEG_DUMP=300,600` writes those frames too.
#[test]
#[ignore = "needs a real MPEG file in RC_MPEG_TEST"]
fn decode_real_file() {
    let path = std::env::var("RC_MPEG_TEST").expect("set RC_MPEG_TEST to an .mpg file");
    let data = std::fs::read(&path).expect("read RC_MPEG_TEST");
    let mut m = Mpeg::new(data).expect("an MPEG-PS with video");
    println!(
        "{path}: {}x{} @ {} fps, {} Hz audio, duration {:.2} s",
        m.width(),
        m.height(),
        m.framerate(),
        m.samplerate(),
        m.duration()
    );
    assert_eq!((m.width(), m.height()), (352, 264));
    assert!(m.framerate() > 0.0);

    let dump: Vec<usize> = std::env::var("RC_MPEG_DUMP")
        .unwrap_or_default()
        .split(',')
        .filter_map(|n| n.trim().parse().ok())
        .collect();
    let mut frames = 0usize;
    let mut last_time = -1.0;
    while let Some(f) = m.decode_video() {
        assert_eq!((f.width, f.height), (352, 264));
        assert!(f.time > last_time, "frame times increase");
        last_time = f.time;
        if frames == 50 || dump.contains(&frames) {
            write_ppm(&f, &format!("mpeg-frame{frames}.ppm"));
        }
        frames += 1;
    }
    let expected = m.duration() * m.framerate();
    println!("{frames} frames, last at {last_time:.2} s (duration x framerate = {expected:.1})");
    assert!(frames > 50);
    assert!(
        (frames as f64 - expected).abs() <= 3.0,
        "frame count fits the duration"
    );

    let mut blocks = 0usize;
    let mut peak = 0.0f32;
    while let Some(s) = m.decode_audio() {
        assert_eq!(s.interleaved.len(), SAMPLES_PER_FRAME * 2);
        peak = s.interleaved.iter().fold(peak, |p, v| p.max(v.abs()));
        blocks += 1;
    }
    let seconds = (blocks * SAMPLES_PER_FRAME) as f64 / f64::from(m.samplerate().max(1));
    println!("{blocks} audio frames ({seconds:.2} s), peak amplitude {peak:.3}");
    if m.samplerate() > 0 {
        assert!(blocks > 0);
        assert!(
            peak > 0.01 && peak <= 1.5,
            "audio is not silent and not garbage"
        );
    }

    // Rewind gives the same first frame again.
    m.rewind();
    let f = m.decode_video().expect("a frame after rewind");
    assert_eq!(f.time, 0.0);
}
