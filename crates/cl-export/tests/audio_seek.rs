//! Preview audio deep in a long clip jumps close to the window (`lead_skip`): the samples must be
//! the ones at that time, from an exact source (WAV) and from one with decoder delay (AAC).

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
