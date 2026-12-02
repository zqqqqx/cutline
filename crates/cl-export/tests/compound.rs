//! Compound clips in the export: the render (ProRes 4444 with alpha, PCM sound in the same MOV,
//! no sound stream without audible clips) and a project with a compound exports like the same
//! clips laid flat – picture with a half-transparent and an empty area, the compound at 50 %
//! opacity over a lower track, and the sound level. Tiny sizes: ProRes 4444 is large.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Once};

use cl_core::*;
use cl_export::{build, render_missing_compounds, run, Codec, ExportSettings, Format};

const W: u32 = 320;
const H: u32 = 180;
const A: [u8; 3] = [200, 60, 40];
const B: [u8; 3] = [40, 180, 90];

fn font(_: Option<&str>) -> Option<(PathBuf, u32)> {
    Some((Path::new(env!("CARGO_MANIFEST_DIR")).join("../cl-app/assets/fonts/Anton-Regular.ttf"), 0))
}

fn ffmpeg(args: &[&str], out: &Path) {
    let o = cl_media::ffmpeg_command().unwrap().args(["-v", "error", "-y", "-nostdin"]).args(args).arg(out).output().unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

/// Backdrop video (moving test picture), image A (left half), image B (third quarter), a tone
struct Media {
    bg: MediaRef,
    a: MediaRef,
    b: MediaRef,
    tone: MediaRef,
}

fn media() -> Media {
    static MAKE: Once = Once::new();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("compound-media");
    let f = |n: &str| dir.join(n);
    MAKE.call_once(|| {
        std::fs::create_dir_all(&dir).unwrap();
        ffmpeg(&["-f", "lavfi", "-i", &format!("testsrc2=s={W}x{H}:r=30:d=2"), "-c:v", "libx264", "-crf", "4", "-pix_fmt", "yuv420p"], &f("bg.mp4"));
        for (rgb, w, n) in [(A, 160, "a.png"), (B, 80, "b.png")] {
            ffmpeg(&["-f", "lavfi", "-i", &format!("color=c=0x{:02x}{:02x}{:02x}:s={w}x{H}:d=1", rgb[0], rgb[1], rgb[2]), "-frames:v", "1"], &f(n));
        }
        ffmpeg(&["-f", "lavfi", "-i", "sine=f=440:d=2"], &f("tone.wav"));
    });
    let p = |n: &str| cl_media::probe(&f(n)).unwrap();
    Media { bg: p("bg.mp4"), a: p("a.png"), b: p("b.png"), tone: p("tone.wav") }
}

fn s(x: f64) -> Time {
    Time::from_secs_f64(x)
}

/// Main track: backdrop. Above: A at 50 % over x 0–160, B over x 160–240 (240–320 stays empty),
/// a text over both; the tone at −6 dB. Returns the project and the ids of A, B, text, tone.
fn flat(m: &Media, text: bool) -> (Project, [ClipId; 4]) {
    let mut p = Project::new("Compound");
    (p.settings.width, p.settings.height, p.settings.fps) = (W, H, Rational::new(30, 1));
    p.media.extend([m.bg.clone(), m.a.clone(), m.b.clone(), m.tone.clone()]);
    let mut main = Track::new(TrackKind::Video);
    main.main = true;
    main.clips.push(Clip::new(ClipContent::Media { media: m.bg.id, kind: MediaKind::Video }, Time::ZERO, s(2.0)));
    let image = |m: &MediaRef, x: f32, opacity: f32| {
        let mut c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Image }, Time::ZERO, s(2.0));
        c.transform.x = x;
        c.opacity = opacity;
        c
    };
    let (ca, cb) = (image(&m.a, -80.0, 0.5), image(&m.b, 40.0, 1.0));
    let mut ta = Track::new(TrackKind::Video);
    ta.clips.push(ca.clone());
    let mut tb = Track::new(TrackKind::Video);
    tb.clips.push(cb.clone());
    let mut tt = Track::new(TrackKind::Text);
    let ct = Clip::new(ClipContent::Text(TextStyle { text: "AB".into(), size: 60.0, ..Default::default() }), Time::ZERO, s(2.0));
    tt.clips.push(ct.clone());
    let mut au = Track::new(TrackKind::Audio);
    let mut tone = Clip::new(ClipContent::Media { media: m.tone.id, kind: MediaKind::Audio }, Time::ZERO, s(2.0));
    tone.volume_db = -6.0;
    au.clips.push(tone.clone());
    p.timeline.tracks.extend([main, ta, tb]);
    if text {
        p.timeline.tracks.push(tt);
    }
    p.timeline.tracks.push(au);
    (p, [ca.id, cb.id, ct.id, tone.id])
}

fn compound(p: &Project, clips: Vec<ClipId>) -> (Project, ClipId) {
    let mut d = Document::new(p.clone());
    let id = match d.apply(EditOp::CreateCompound { clips, name: "C".into() }, OpSource::Ui).unwrap() {
        OpOutput::Clip(c) => c,
        o => panic!("{o:?}"),
    };
    let p = d.project().clone();
    // a fresh render, not one left by an earlier run
    for s in &p.sequences {
        let _ = std::fs::remove_file(&p.media(s.media).unwrap().path);
    }
    render_missing_compounds(&p, &font, &AtomicBool::new(false), None).unwrap();
    (p, id)
}

fn export(p: &Project, s: &ExportSettings, out: &Path) {
    let job = build(p, s, &font, out).unwrap();
    run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
}

/// Frame `n` as RGB, read the exact way (BT.709 limited, as tagged).
fn frame(f: &Path, n: usize) -> Vec<u8> {
    let o = cl_media::ffmpeg_command()
        .unwrap()
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(f)
        .args(["-vf", &format!("select=eq(n\\,{n}),scale=in_color_matrix=bt709:in_range=tv:flags=accurate_rnd+full_chroma_int,format=rgb24"), "-frames:v", "1", "-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.stdout.len(), (W * H * 3) as usize);
    o.stdout
}

/// (largest difference, mean difference) per channel value
fn diff(a: &[u8], b: &[u8]) -> (i32, f64) {
    let d: Vec<i32> = a.iter().zip(b).map(|(x, y)| (*x as i32 - *y as i32).abs()).collect();
    (*d.iter().max().unwrap(), d.iter().map(|v| *v as f64).sum::<f64>() / d.len() as f64)
}

fn picture_settings(p: &Project) -> ExportSettings {
    // ProRes 4444 outside too: 4:4:4 without chroma subsampling, so the comparison sees the compound's
    // own generation (through ProRes 422 a 1-level difference at the test picture's sharp colour
    // edges grows to up to 7 levels in single pixels, measured; flat areas stay exact)
    ExportSettings { format: Format::Mov, codec: Codec::ProRes, include_audio: false, chapters: false, transparent: true, ..ExportSettings::from_project(p) }
}

fn probe(f: &Path, entries: &str, stream: &str) -> String {
    let o = cl_media::ffprobe_command().unwrap().args(["-v", "error", "-select_streams", stream, "-show_entries", entries, "-of", "csv=p=0"]).arg(f).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[test]
fn render_has_the_inner_length_alpha_and_sound_only_when_audible() {
    if !cl_media::test_tools() {
        return;
    }
    let m = media();
    let (p, [a, b, t, tone]) = flat(&m, true);
    let (cp, id) = compound(&p, vec![a, b, t, tone]);
    let ClipContent::Media { media, .. } = cp.find_clip(id).unwrap().1.content else { panic!() };
    let r = cp.media(media).unwrap();
    assert!(r.path.is_file() && r.path.extension().unwrap() == "mov");
    // FFmpeg's ProRes decoder reports 4444 as 12-bit, whatever the encoder's 10-bit input was
    assert!(probe(&r.path, "stream=codec_name,pix_fmt", "v:0").starts_with("prores,yuva444p"));
    assert_eq!(probe(&r.path, "stream=codec_name", "a"), "pcm_s16le");
    let dur: f64 = probe(&r.path, "format=duration", "v:0").parse().unwrap();
    assert!((dur - 2.0).abs() < 0.05, "{dur}");
    assert!(cl_media::probe(&r.path).unwrap().has_alpha);
    // without the tone: no sound stream at all
    let (cp, id) = compound(&p, vec![a, b]);
    let ClipContent::Media { media, .. } = cp.find_clip(id).unwrap().1.content else { panic!() };
    let r = cp.media(media).unwrap();
    assert!(!r.has_audio);
    assert_eq!(probe(&r.path, "stream=codec_name", "a"), "");
}

/// The measured loss of the compound's ProRes 4444 generation is printed (run with --nocapture).
#[test]
fn compound_exports_like_the_flat_clips() {
    if !cl_media::test_tools() {
        return;
    }
    let m = media();
    let dir = tempfile::tempdir().unwrap();
    let (p, [a, b, t, _]) = flat(&m, true);
    let (cp, _) = compound(&p, vec![a, b, t]);
    export(&p, &picture_settings(&p), &dir.path().join("flat.mov"));
    export(&cp, &picture_settings(&cp), &dir.path().join("compound.mov"));
    let mut worst = Vec::new();
    for n in [0, 30, 59] {
        let (f, c) = (frame(&dir.path().join("flat.mov"), n), frame(&dir.path().join("compound.mov"), n));
        let (max, mean) = diff(&f, &c);
        eprintln!("compound vs flat, frame {n}: max {max}, mean {mean:.3}");
        worst.push((n, max, mean));
        // the empty quarter shows the backdrop untouched, A half-transparent over it
        let px = |img: &[u8], x: u32| img[((H / 2 * W + x) * 3) as usize..][..3].to_vec();
        assert_eq!(px(&c, 300), px(&f, 300), "frame {n}: the empty area");
    }
    // one ProRes 4444 generation (10-bit 4:4:4, straight alpha) on top of the same pipeline:
    // the colour tests allow 4 levels for a whole export
    assert!(worst.iter().all(|w| w.1 <= 4 && w.2 < 0.3), "{worst:?}");
}

#[test]
fn compound_at_half_opacity_blends_its_whole_picture() {
    if !cl_media::test_tools() {
        return;
    }
    let m = media();
    let dir = tempfile::tempdir().unwrap();
    // no text: A and B do not overlap, so the group at 50 % equals each at half its opacity
    let (p, [a, b, ..]) = flat(&m, false);
    let (mut cp, id) = compound(&p, vec![a, b]);
    cp.timeline.tracks.iter_mut().flat_map(|t| &mut t.clips).find(|c| c.id == id).unwrap().opacity = 0.5;
    let mut half = p.clone();
    for c in half.timeline.tracks.iter_mut().flat_map(|t| &mut t.clips).filter(|c| c.id == a || c.id == b) {
        c.opacity *= 0.5;
    }
    export(&half, &picture_settings(&half), &dir.path().join("half.mov"));
    export(&cp, &picture_settings(&cp), &dir.path().join("compound.mov"));
    let (f, c) = (frame(&dir.path().join("half.mov"), 30), frame(&dir.path().join("compound.mov"), 30));
    let (max, mean) = diff(&f, &c);
    eprintln!("compound at 50 % vs clips at half opacity: max {max}, mean {mean:.3}");
    assert!(max <= 4 && mean < 0.5, "max {max}, mean {mean}");
    // B's area is half B, half backdrop: clearly not B itself
    let at = ((H / 2 * W + 200) * 3) as usize;
    assert!((c[at + 1] as i32 - B[1] as i32).abs() > 20, "{:?}", &c[at..at + 3]);
}

fn amp(x: &[f32], hz: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * hz / 48000.0;
    let (mut s1, mut s2) = (0.0, 0.0);
    for &v in x {
        let s = v as f64 + 2.0 * w.cos() * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    (s1 * s1 + s2 * s2 - 2.0 * w.cos() * s1 * s2).max(0.0).sqrt() * 2.0 / x.len().max(1) as f64
}

/// 440 Hz level of a WAV export between 0.5 and 1.5 s (left channel)
fn level(p: &Project, out: &Path) -> f64 {
    let s = ExportSettings { format: Format::Wav, ..ExportSettings::from_project(p) };
    export(p, &s, out);
    let o = cl_media::ffmpeg_command().unwrap().args(["-v", "error", "-ss", "0.5", "-t", "1", "-i"]).arg(out).args(["-af", "pan=mono|c0=c0", "-ar", "48000", "-f", "f32le", "-"]).output().unwrap();
    assert!(o.status.success());
    let x: Vec<f32> = o.stdout.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    amp(&x, 440.0)
}

#[test]
fn compound_sound_equals_the_flat_mix() {
    if !cl_media::test_tools() {
        return;
    }
    let m = media();
    let dir = tempfile::tempdir().unwrap();
    let (p, [a, _, _, tone]) = flat(&m, false);
    let want = level(&p, &dir.path().join("flat.wav"));
    // picture and sound in one MOV, and sound only (WAV)
    for (name, clips) in [("with picture", vec![a, tone]), ("sound only", vec![tone])] {
        let (cp, id) = compound(&p, clips);
        let ClipContent::Media { media, kind } = cp.find_clip(id).unwrap().1.content else { panic!() };
        assert_eq!(kind == MediaKind::Audio, name == "sound only");
        assert!(cp.media(media).unwrap().path.is_file());
        let got = level(&cp, &dir.path().join(format!("{name}.wav")));
        let db = 20.0 * (got / want).log10();
        eprintln!("compound sound {name}: {db:+.3} dB against the flat mix");
        assert!(want > 0.02 && db.abs() < 0.1, "{name}: {db} dB ({want} → {got})");
    }
}

#[test]
fn nested_compounds_render_inner_first() {
    if !cl_media::test_tools() {
        return;
    }
    let m = media();
    let (p, [a, b, ..]) = flat(&m, false);
    let mut d = Document::new(p);
    let OpOutput::Clip(inner) = d.apply(EditOp::CreateCompound { clips: vec![a], name: "in".into() }, OpSource::Ui).unwrap() else { panic!() };
    d.apply(EditOp::CreateCompound { clips: vec![inner, b], name: "out".into() }, OpSource::Ui).unwrap();
    let p = d.project().clone();
    for s in &p.sequences {
        let _ = std::fs::remove_file(&p.media(s.media).unwrap().path);
    }
    let order = cl_export::missing_compounds(&p, &|f| f.is_file(), None);
    let name = |m: &MediaId| p.compound_of(*m).unwrap().name.clone();
    assert_eq!(order.iter().map(name).collect::<Vec<_>>(), ["in", "out"]);
    // the export cannot read a missing render; once rendered it can
    assert!(matches!(build(&p, &ExportSettings::from_project(&p), &font, &Path::new(env!("CARGO_TARGET_TMPDIR")).join("never.mp4")), Err(cl_export::ExportError::MissingMedia(_))));
    render_missing_compounds(&p, &font, &AtomicBool::new(false), None).unwrap();
    assert!(cl_export::missing_compounds(&p, &|f| f.is_file(), None).is_empty());
}

/// Bug (review of 0.27.0): a deleted compound clip's content was still rendered, and a file missing
/// inside it stopped every export of the project.
#[test]
fn an_unused_compound_neither_renders_nor_blocks_the_export() {
    if !cl_media::test_tools() {
        return;
    }
    let m = media();
    let (p, [a, ..]) = flat(&m, false);
    let mut d = Document::new(p);
    let OpOutput::Clip(id) = d.apply(EditOp::CreateCompound { clips: vec![a], name: "gone".into() }, OpSource::Ui).unwrap() else { panic!() };
    d.apply(EditOp::RelinkMedia { media: m.a.id, path: PathBuf::from("C:/nowhere/a.png") }, OpSource::Ui).unwrap();
    d.apply(EditOp::RemoveClip { clip: id }, OpSource::Ui).unwrap();
    let p = d.project().clone();
    assert!(cl_export::missing_compounds(&p, &|f| f.is_file(), None).is_empty());
    render_missing_compounds(&p, &font, &AtomicBool::new(false), None).unwrap();
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unused-compound.mov");
    export(&p, &picture_settings(&p), &out);
    assert!(out.is_file());
}

/// Bug (review of 0.27.0): every process rendered into the same `<name>.part.mov`, so two windows
/// rendering one compound wrote into one file. A shared part path in use (here: a folder that
/// cannot be written) no longer matters.
#[test]
fn a_render_writes_its_own_file_per_process() {
    if !cl_media::test_tools() {
        return;
    }
    let m = media();
    let (p, [a, ..]) = flat(&m, false);
    let mut d = Document::new(p);
    d.apply(EditOp::CreateCompound { clips: vec![a], name: "own".into() }, OpSource::Ui).unwrap();
    let p = d.project().clone();
    let path = p.media(p.sequences[0].media).unwrap().path.clone();
    let _ = std::fs::remove_file(&path);
    let shared = path.with_file_name(format!("{}.part.mov", path.file_stem().unwrap().to_string_lossy()));
    std::fs::create_dir_all(&shared).unwrap();
    let r = render_missing_compounds(&p, &font, &AtomicBool::new(false), None);
    let _ = std::fs::remove_dir(&shared);
    r.unwrap();
    assert!(path.is_file());
    let others: Vec<_> = std::fs::read_dir(path.parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(&format!(".{}.", std::process::id()))).collect();
    assert!(others.is_empty(), "no file of this process left behind: {others:?}");
}
