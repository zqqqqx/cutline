//! Blend modes in the export: a flat image (half the frame size, in the centre) over a flat backdrop
//! gives per RGB channel what `Blend::mix` says on the colours a Normal export renders – the formula the preview's GPU blend states compute
//! too – at full and at half opacity; outside the image the backdrop stays. Full export and a
//! range starting inside the blended clip.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Once};

use cl_core::*;
use cl_export::{build, run, ExportSettings};

const W: u32 = 128;
const H: u32 = 72;
const BACK: [u8; 3] = [150, 110, 80];
const TOP: [u8; 3] = [70, 120, 160];
/// The blended window passes YUV 4:2:0 once more than the reference colours, then H.264
const TOL: f32 = 6.0;

fn no_fonts(_: Option<&str>) -> Option<(PathBuf, u32)> {
    None
}

/// Two flat PNG images (made once per test binary run)
fn media() -> (MediaRef, MediaRef) {
    static MAKE: Once = Once::new();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let (b, t) = (dir.join("blend-back.png"), dir.join("blend-top.png"));
    MAKE.call_once(|| {
        std::fs::create_dir_all(dir).unwrap();
        for (rgb, size, out) in [(BACK, "128x72", &b), (TOP, "64x36", &t)] {
            let o = cl_media::ffmpeg_command()
                .unwrap()
                .args(["-v", "error", "-y", "-nostdin", "-f", "lavfi", "-i"])
                .arg(format!("color=c=0x{:02x}{:02x}{:02x}:s={size}:d=1", rgb[0], rgb[1], rgb[2]))
                .args(["-frames:v", "1"])
                .arg(out)
                .output()
                .unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
    });
    (cl_media::probe(&b).unwrap(), cl_media::probe(&t).unwrap())
}

/// Backdrop 0–2 s; the image at half size with mode `m`: 0.5–1 s opaque, 1–1.5 s at 50 %.
fn project(m: Blend) -> Project {
    let (back, top) = media();
    let mut p = Project::new("Blend");
    (p.settings.width, p.settings.height, p.settings.fps) = (W, H, Rational::new(30, 1));
    let s = Time::from_secs_f64;
    let mut bt = Track::new(TrackKind::Video);
    bt.clips.push(Clip::new(ClipContent::Media { media: back.id, kind: MediaKind::Image }, Time::ZERO, s(2.0)));
    let mut tt = Track::new(TrackKind::Video);
    for (at, opacity) in [(0.5, 1.0), (1.0, 0.5)] {
        let mut c = Clip::new(ClipContent::Media { media: top.id, kind: MediaKind::Image }, s(at), s(0.5));
        c.transform.scale = 0.5;
        c.opacity = opacity;
        c.fx.blend = m;
        tt.clips.push(c);
    }
    p.media = vec![back, top];
    p.timeline.tracks = vec![bt, tt];
    p
}

/// RGB of every frame at (x, y)
fn pixels(f: &Path, x: u32, y: u32) -> Vec<[u8; 3]> {
    let o = cl_media::ffmpeg_command()
        .unwrap()
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(f)
        // decoded as tagged (BT.709 limited), like the colour tests
        .args(["-fps_mode", "passthrough", "-vf", "scale=in_color_matrix=bt709:in_range=tv,format=rgb24", "-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    o.stdout
        .chunks((W * H * 3) as usize)
        .map(|img| {
            let i = ((y * W + x) * 3) as usize;
            [img[i], img[i + 1], img[i + 2]]
        })
        .collect()
}

/// The formula on the colours as the export renders them (`back`, `top`: Normal export, opaque)
fn expect(m: Blend, back: [u8; 3], top: [u8; 3], a: f32) -> [f32; 3] {
    std::array::from_fn(|k| m.mix(back[k] as f32 / 255.0, top[k] as f32 / 255.0, a) * 255.0)
}

fn close(got: [u8; 3], want: [f32; 3]) -> bool {
    (0..3).all(|k| (got[k] as f32 - want[k]).abs() <= TOL)
}

/// Export (all, or the range in seconds); RGB per frame at the centre and at a corner
fn export(p: &Project, out: &Path, range: Option<(f64, f64)>) -> (Vec<[u8; 3]>, Vec<[u8; 3]>) {
    let mut s = ExportSettings::from_project(p);
    s.range = range.map(|(a, b)| (Time::from_secs_f64(a), Time::from_secs_f64(b)));
    let job = build(p, &s, &no_fonts, out).unwrap();
    run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
    (pixels(out, W / 2, H / 2), pixels(out, 4, 4))
}

#[test]
fn blend_modes_export_as_the_formula() {
    if !cl_media::test_tools() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    // reference colours: backdrop and opaque image as the Normal export renders them
    let (normal, _) = export(&project(Blend::Normal), &dir.path().join("normal.mp4"), None);
    let (back, top) = (normal[5], normal[22]);
    let backf = back.map(|v| v as f32);
    let mut bad = Vec::new();
    for m in [Blend::Multiply, Blend::Screen, Blend::Add, Blend::Darken, Blend::Lighten] {
        let p = project(m);
        // full export and a range from 0.6 s (starts inside the first blended clip)
        for (name, range) in [("full", None), ("range", Some((0.6, 1.4)))] {
            let (centre, corner) = export(&p, &dir.path().join(format!("{m:?}-{name}.mp4")), range);
            let first = range.map_or(0, |r| (r.0 * 30.0_f64).round() as usize);
            // (absolute frame, expected centre)
            let mut checks = vec![(22, expect(m, back, top, 1.0)), (37, expect(m, back, top, 0.5))];
            if range.is_none() {
                checks.push((5, backf));
                checks.push((50, backf));
            }
            for (n, want) in checks {
                let i = n - first;
                if !close(centre[i], want) {
                    bad.push(format!("{m:?} {name} frame {n}: centre {:?}, want {want:?}", centre[i]));
                }
                // outside the half-size image the backdrop stays
                if !close(corner[i], backf) {
                    bad.push(format!("{m:?} {name} frame {n}: corner {:?}", corner[i]));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Review finding: in a transparent export a blended clip over empty area kept the alpha below (0) and
/// vanished. Without a backdrop it now shows as with Normal: opaque, in its own colours; around it the
/// frame stays transparent.
#[test]
fn blended_clip_over_empty_area_stays_in_a_transparent_export() {
    if !cl_media::test_tools() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let mut bad = Vec::new();
    for m in [Blend::Multiply, Blend::Screen, Blend::Add, Blend::Darken, Blend::Lighten] {
        let mut p = project(m);
        p.timeline.tracks.remove(0);
        let mut s = ExportSettings::from_project(&p);
        (s.format, s.codec, s.transparent) = (cl_export::Format::Mov, cl_export::Codec::ProRes, true);
        assert!(s.alpha());
        let out = dir.path().join(format!("{m:?}.mov"));
        let job = build(&p, &s, &no_fonts, &out).unwrap();
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let o = cl_media::ffmpeg_command().unwrap().args(["-v", "error", "-nostdin", "-i"]).arg(&out).args(["-fps_mode", "passthrough", "-vf", "scale=in_color_matrix=bt709:in_range=tv,format=rgba", "-f", "rawvideo", "-"]).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let px = |n: usize, x: u32, y: u32| {
            let i = n * (W * H * 4) as usize + ((y * W + x) * 4) as usize;
            [o.stdout[i], o.stdout[i + 1], o.stdout[i + 2], o.stdout[i + 3]]
        };
        // frame 22: the opaque clip; its centre in its own colour, the corner empty
        let (centre, corner) = (px(22, W / 2, H / 2), px(22, 4, 4));
        if centre[3] < 250 || (0..3).any(|k| (centre[k] as f32 - TOP[k] as f32).abs() > TOL) {
            bad.push(format!("{m:?}: centre {centre:?}, want {TOP:?} opaque"));
        }
        if corner[3] > 5 {
            bad.push(format!("{m:?}: corner {corner:?} not transparent"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
