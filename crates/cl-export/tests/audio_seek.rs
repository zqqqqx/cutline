//! Preview audio deep in a long clip jumps close to the window (`audio_skip`): the samples must be
//! the ones at that time, from an exact source (WAV), from one with decoder delay (AAC) and from a
//! file whose audio starts after its picture.

use std::io::Read;

use cl_core::*;

#[test]
fn window_deep_in_a_clip_plays_the_samples_of_that_time() {
    if !cl_media::test_tools() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // rising tone: every moment sounds different, a jump to the wrong place shows at once
    let expr = "0.25*sin(2*PI*20*t*t)";
    for (name, codec, limit) in [("chirp.wav", "pcm_f32le", 0.002), ("chirp.m4a", "aac", 0.02)] {
        let src = dir.path().join(name);
        let ok = cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("aevalsrc={expr}|{expr}:s=48000:d=40"), "-c:a", codec, "-b:a", "256k"])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok, "{name}");
        let m = cl_media::probe(&src).unwrap();
        let mut p = Project::new("t");
        let mut t = Track::new(TrackKind::Audio);
        t.clips.push(Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Audio }, Time::ZERO, Time(40_000_000)));
        p.timeline.tracks.push(t);
        p.media.push(m);
        let (mut child, _wd) = cl_export::spawn_audio_window(&p, Time(30_250_000), Time(31_250_000), 48000).unwrap();
        let mut raw = Vec::new();
        child.stdout.take().unwrap().read_to_end(&mut raw).unwrap();
        assert!(child.wait().unwrap().success());
        let x: Vec<f32> = raw.chunks_exact(8).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        assert_eq!(x.len(), 48000, "{name}: one second");
        let err: f64 = x
            .iter()
            .enumerate()
            .map(|(n, &v)| {
                let t = 30.25 + n as f64 / 48000.0;
                (v as f64 - 0.25 * (2.0 * std::f64::consts::PI * 20.0 * t * t).sin()).powi(2)
            })
            .sum::<f64>()
            / x.len() as f64;
        assert!(err.sqrt() < limit, "{name}: rms error {} (a tone of 0.25 at the wrong place gives ~0.25)", err.sqrt());
    }
}

/// The rising tone of the late-start file at timeline time `t` (its audio begins at 0.5 s)
fn late_tone(t: f64) -> f64 {
    let a = t - 0.5;
    if a < 0.0 { 0.0 } else { 0.25 * (2.0 * std::f64::consts::PI * 20.0 * a * a).sin() }
}

/// Video file whose audio stream starts 0.5 s after the picture (as in some camera and screen
/// recordings): the tone's first sample belongs at 0.5 s of the file.
fn late_start_file(dir: &std::path::Path) -> MediaRef {
    let src = dir.join("late.mkv");
    let expr = "0.25*sin(2*PI*20*t*t)";
    let ok = cl_media::ffmpeg_command()
        .unwrap()
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=160x90:r=30:d=20", "-itsoffset", "0.5", "-f", "lavfi", "-i"])
        .arg(format!("aevalsrc={expr}|{expr}:s=48000:d=19.5"))
        .args(["-c:v", "mpeg4", "-c:a", "pcm_s16le"])
        .arg(&src)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    cl_media::probe(&src).unwrap()
}

/// Left channel of a preview window
fn window(p: &Project, from: f64, to: f64) -> Vec<f32> {
    let (mut child, _wd) = cl_export::spawn_audio_window(p, Time::from_secs_f64(from), Time::from_secs_f64(to), 48000).unwrap();
    let mut raw = Vec::new();
    child.stdout.take().unwrap().read_to_end(&mut raw).unwrap();
    assert!(child.wait().unwrap().success());
    raw.chunks_exact(8).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// RMS distance of `x` (starting at timeline time `from`) to the late-start tone
fn late_error(x: &[f32], from: f64) -> f64 {
    let err: f64 = x.iter().enumerate().map(|(n, &v)| (v as f64 - late_tone(from + n as f64 / 48000.0)).powi(2)).sum();
    (err / x.len().max(1) as f64).sqrt()
}

/// Audio that starts after the picture: a window at the clip start (read from the clip start), one
/// deep in the clip (read from close before it) and the export put the tone at the same, real time.
/// The window at the clip start used to pull the tone 0.5 s forward, so a playback from there
/// repeated half a second at the next window seam.
#[test]
fn late_starting_audio_sits_at_its_time_in_every_window_and_the_export() {
    if !cl_media::test_tools() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let m = late_start_file(dir.path());
    let mut p = Project::new("t");
    p.settings.width = 160;
    p.settings.height = 90;
    let mut t = Track::new(TrackKind::Video);
    t.clips.push(Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, Time(20_000_000)));
    p.timeline.tracks.push(t);
    p.media.push(m);
    for (from, what) in [(0.0, "clip start, silence before the tone"), (0.75, "clip start"), (10.25, "deep in the clip")] {
        let x = window(&p, from, from + 1.0);
        assert_eq!(x.len(), 48000, "{what}");
        let e = late_error(&x, from);
        assert!(e < 0.002, "{what}: rms error {e}");
    }
    // the export: same place
    let out = dir.path().join("out.wav");
    let s = cl_export::ExportSettings { format: cl_export::Format::Wav, loudness: None, ..cl_export::ExportSettings::from_project(&p) };
    let job = cl_export::build(&p, &s, &|_: Option<&str>| None, &out).unwrap();
    cl_export::run(&job, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)), |_| {}).unwrap();
    let o = cl_media::ffmpeg_command().unwrap().args(["-v", "error", "-i"]).arg(&out).args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-"]).output().unwrap();
    let x: Vec<f32> = o.stdout.chunks_exact(8).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    for from in [0.0, 0.75, 10.25] {
        let a = (from * 48000.0) as usize;
        let e = late_error(&x[a..a + 48000], from);
        assert!(e < 0.002, "export at {from} s: rms error {e}");
    }
}

/// Processed audio deep in a clip jumps close to the window too (`audio_skip`), with a lead-in in which
/// the filters settle: a tone whose level swells (so the compressor works all the time) through a
/// compressor and through a long reverb. A window at 30 s and two windows joined at a seam (each with
/// its own jump) match the same stretch read from the clip start. Loudness normalization after a loud
/// part cannot jump: it is still read from the clip start. Limit as for plain clips (0.002 on a
/// 0.25 tone, −42 dB): a filter that had not settled or a window shifted by even one sample of
/// 440 Hz (about 0.01 rms) fails; a clean jump differs only by float rounding in the filters.
#[test]
fn processed_clip_window_matches_the_render_from_the_clip_start() {
    if !cl_media::test_tools() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = |name: &str, expr: &str| {
        let src = dir.path().join(name);
        let ok = cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("aevalsrc={expr}|{expr}:s=48000:d=40"), "-c:a", "pcm_f32le"])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok, "{name}");
        cl_media::probe(&src).unwrap()
    };
    let swell = source("swell.wav", "0.25*(0.55+0.45*sin(2*PI*0.7*t))*sin(2*PI*440*t)");
    // loud for 15 s, then quiet: the loudness normalization's gain at 30 s depends on the loud part
    // (a window with a lead-in of a few seconds came out 15 dB louder than the export)
    let step = source("step.wav", "if(lt(t\\,15)\\,0.5\\,0.05)*(0.55+0.45*sin(2*PI*0.7*t))*sin(2*PI*440*t)");
    let rms = |a: &[f32], b: &[f32]| (a.iter().zip(b).map(|(x, y)| (x - y) as f64 * (x - y) as f64).sum::<f64>() / a.len().max(1) as f64).sqrt();
    let compressor = AudioFx { compress: 0.6, ..Default::default() };
    let reverb = AudioFx { reverb: 0.5, reverb_size: 1.0, reverb_predelay: 40.0, ..Default::default() };
    let normalize = AudioFx { normalize: true, ..Default::default() };
    for (what, m, fx) in [("compressor", &swell, compressor), ("reverb", &swell, reverb), ("normalize", &step, normalize)] {
        let mut p = Project::new("t");
        let mut t = Track::new(TrackKind::Audio);
        let mut c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Audio }, Time::ZERO, Time(40_000_000));
        c.audio = fx;
        t.clips.push(c);
        p.timeline.tracks.push(t);
        p.media.push(m.clone());
        // from the clip start: the window begins with the clip, nothing is skipped
        let full = window(&p, 0.0, 40.0);
        assert_eq!(full.len(), 40 * 48000, "{what}");
        let at = |t: f64| (t * 48000.0).round() as usize;
        let one = window(&p, 30.25, 31.25);
        assert_eq!(one.len(), 48000, "{what}");
        let e = rms(&one, &full[at(30.25)..at(31.25)]);
        assert!(e < 0.002, "{what}: window at 30.25 s, rms error {e}");
        // seam: 31.25 jumps one second further than 30.25 (other lead-in); joined they must be the
        // same stretch, without a doubled or missing piece
        let mut two = window(&p, 30.25, 31.25);
        two.extend(window(&p, 31.25, 32.25));
        let e = rms(&two, &full[at(30.25)..at(32.25)]);
        assert!(e < 0.002, "{what}: two windows, rms error {e}");
        let seam = rms(&two[47900..48100], &full[at(30.25) + 47900..at(30.25) + 48100]);
        assert!(seam < 0.002, "{what}: at the seam, rms error {seam}");
    }
}

/// Very many clips of one file share one input (`shared`): a clip whose range begins before the
/// file's audio does keeps the tone at its real time too.
#[test]
fn late_starting_audio_in_shared_inputs() {
    if !cl_media::test_tools() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let m = late_start_file(dir.path());
    let mut p = Project::new("t");
    let mut t = Track::new(TrackKind::Video);
    // 45 clips of 0.15 s one after the other, each showing its own part of the file: more inputs
    // than one FFmpeg call takes, so they share one; the fourth spans the audio start (0.45–0.6 s)
    let len = Time(150_000);
    for k in 0..45 {
        let mut c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time(len.0 * k), len);
        c.source_in = Time(len.0 * k);
        t.clips.push(c);
    }
    p.timeline.tracks.push(t);
    p.media.push(m);
    let x = window(&p, 0.0, 6.75);
    assert_eq!(x.len(), 6 * 48000 + 36000);
    let e = late_error(&x, 0.0);
    assert!(e < 0.002, "rms error {e}");
}
