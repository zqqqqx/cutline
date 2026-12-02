//! Auto color: white balance and exposure/contrast of a clip from its own picture, expressed
//! only through the existing Adjust sliders (brightness, contrast, temperature, tint).
//!
//! The sliders become FFmpeg filters in `cl_fx::adjust_chain`; this module models them and
//! inverts that model:
//! - `eq` works on Y (limited range codes): `y' = g·(y − P) + P + K·0.3·brightness` with gain
//!   `g = 1 + 0.6·contrast`, pivot `P = 111.5/219` and `K = 255/219` (y as full-range 0…1).
//! - `colortemperature` multiplies R, G, B by FFmpeg's `kelvin2rgb(6500 − 3500·temperature)`.
//! - `colorbalance` (tint) adds `0.1·tint`, `−0.15·tint`, `0.1·tint` to R, G, B, weighted by its
//!   midtone curve of `max + min` – it only reaches pixels of lightness ~0.1…0.4.

use std::sync::atomic::Ordering;

use cl_core::*;
use eframe::egui;

use crate::app::App;
use crate::tasks::TaskDone;

/// Limits (share of the slider range −1…1): a night scene must stay dark, a sunset warm.
/// Brightness ±0.3 = eq offset of at most ±0.1 of the range.
pub const BRIGHT_MAX: f32 = 0.3;
/// Contrast 0…0.5 = gain 1…1.3; Auto never flattens a picture.
pub const CONTRAST_MAX: f32 = 0.5;
/// Temperature ±0.4 = 6500 K ± 1400 K.
pub const TEMP_MAX: f32 = 0.4;
pub const TINT_MAX: f32 = 0.4;
/// Target luma range for the 1st/99th percentile (a little headroom against clipping)
const LO: f32 = 0.03;
const HI: f32 = 0.97;
const PIVOT: f32 = 111.5 / 219.0;
const K_Y: f32 = 255.0 / 219.0;
const BINS: usize = 32;
/// Frames measured over the clip's used range
const SAMPLES: usize = 6;

fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.299 * r + 0.587 * g + 0.114 * b
}

/// Measurements of one or more RGBA frames (before the clip's own adjustments).
#[derive(Clone)]
pub struct Stats {
    /// Luma histogram (256 bins)
    hist: [u32; 256],
    /// Per luma bin: sum of R, G, B and count – all usable pixels / near-neutral ones
    all: [[f64; 4]; BINS],
    neutral: [[f64; 4]; BINS],
}

impl Default for Stats {
    fn default() -> Self {
        Self { hist: [0; 256], all: [[0.0; 4]; BINS], neutral: [[0.0; 4]; BINS] }
    }
}

impl Stats {
    pub fn add(&mut self, rgba: &[u8]) {
        for p in rgba.chunks_exact(4) {
            let (r, g, b) = (p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0);
            let y = luma(r, g, b);
            self.hist[(y * 255.0).round().clamp(0.0, 255.0) as usize] += 1;
            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
            // too dark or clipped pixels say nothing about the light's colour
            if !(0.06..=0.94).contains(&y) || mx > 0.985 {
                continue;
            }
            let k = ((y * BINS as f32) as usize).min(BINS - 1);
            let add = |s: &mut [f64; 4]| {
                s[0] += r as f64;
                s[1] += g as f64;
                s[2] += b as f64;
                s[3] += 1.0;
            };
            add(&mut self.all[k]);
            if mx - mn <= 0.4 * mx {
                add(&mut self.neutral[k]);
            }
        }
    }

    fn total(&self) -> u64 {
        self.hist.iter().map(|&n| n as u64).sum()
    }
}

/// Luma at quantile `q` (0…1) of the histogram.
pub fn percentile(h: &[u32; 256], q: f32) -> f32 {
    let total: u64 = h.iter().map(|&n| n as u64).sum();
    // tolerance: 0.99f32 is a hair above 0.99
    let want = (total as f64 * q as f64 - 1e-6).ceil().max(1.0) as u64;
    let mut acc = 0;
    for (i, &n) in h.iter().enumerate() {
        acc += n as u64;
        if acc >= want {
            return i as f32 / 255.0;
        }
    }
    1.0
}

/// FFmpeg `colortemperature`'s `kelvin2rgb` (vf_colortemperature.c).
pub fn kelvin_rgb(k: f32) -> [f32; 3] {
    let kv = k / 100.0;
    let (r, g) = if kv <= 66.0 {
        (1.0, 0.390_081_6 * kv.ln() - 0.631_841_4)
    } else {
        let t = (kv - 60.0).max(0.0);
        (1.292_936_2 * t.powf(-0.133_204_76), 1.129_890_9 * t.powf(-0.075_514_85))
    };
    let b = if kv >= 66.0 {
        1.0
    } else if kv <= 19.0 {
        0.0
    } else {
        0.543_206_8 * (kv - 10.0).ln() - 1.196_254_1
    };
    [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]
}

/// Model of the four sliders on one colour (the order of `adjust_chain`: eq, temperature, tint).
pub fn model(rgb: [f32; 3], a: &Adjust) -> [f32; 3] {
    let [mut r, mut g, mut b] = rgb;
    if a.brightness != 0.0 || a.contrast != 0.0 {
        let y = luma(r, g, b);
        let d = (1.0 + 0.6 * a.contrast) * (y - PIVOT) + PIVOT + K_Y * 0.3 * a.brightness - y;
        (r, g, b) = ((r + d).clamp(0.0, 1.0), (g + d).clamp(0.0, 1.0), (b + d).clamp(0.0, 1.0));
    }
    if a.temperature != 0.0 {
        let k = kelvin_rgb(6500.0 - a.temperature * 3500.0);
        (r, g, b) = (r * k[0], g * k[1], b * k[2]);
    }
    if a.tint != 0.0 {
        let l = r.max(g).max(b) + r.min(g).min(b);
        let w = ((l - 0.333) * 4.0 + 0.5).clamp(0.0, 1.0) * ((1.0 - l - 0.333) * 4.0 + 0.5).clamp(0.0, 1.0) * 0.7;
        let t = a.tint;
        (r, g, b) = ((r + 0.1 * t * w).clamp(0.0, 1.0), (g - 0.15 * t * w).clamp(0.0, 1.0), (b + 0.1 * t * w).clamp(0.0, 1.0));
    }
    [r, g, b]
}

/// Slider value on the slider's 1 % steps; tiny corrections become none.
fn tidy(v: f32) -> f32 {
    let v = (v * 100.0).round() / 100.0;
    if v.abs() < 0.02 {
        0.0
    } else {
        v
    }
}

/// Brightness and contrast that bring the 1st/99th luma percentile towards [`LO`]…[`HI`] without
/// clipping either end, within the limits; the offset is the smallest one that keeps both ends in range.
pub fn exposure(s: &Stats) -> (f32, f32) {
    if s.total() == 0 {
        return (0.0, 0.0);
    }
    let (p1, p99) = (percentile(&s.hist, 0.01), percentile(&s.hist, 0.99));
    // flat picture (black frame, title card): nothing to stretch
    if p99 - p1 < 0.02 {
        return (0.0, 0.0);
    }
    let off_max = K_Y * 0.3 * BRIGHT_MAX;
    let mut gain = ((HI - LO) / (p99 - p1)).min(1.0 + 0.6 * CONTRAST_MAX);
    // with the largest allowed offset neither end may leave the range
    if p1 < PIVOT {
        gain = gain.min((PIVOT + off_max - LO) / (PIVOT - p1));
    }
    if p99 > PIVOT {
        gain = gain.min((HI + off_max - PIVOT) / (p99 - PIVOT));
    }
    let contrast = tidy(((gain.max(1.0) - 1.0) / 0.6).clamp(0.0, CONTRAST_MAX));
    let gain = 1.0 + 0.6 * contrast;
    let at = |y: f32| gain * (y - PIVOT) + PIVOT;
    let (ob, ow) = (LO - at(p1), HI - at(p99));
    let off = 0.0f32.clamp(ob.min(ow), ob.max(ow));
    (tidy((off / (K_Y * 0.3)).clamp(-BRIGHT_MAX, BRIGHT_MAX)), contrast)
}

/// Remaining colour cast of the bins after the sliders `a`: (R−G, B−G) relative to the luma.
fn cast(bins: &[[f64; 4]; BINS], a: &Adjust) -> f32 {
    let (mut cr, mut cb, mut y) = (0.0f32, 0.0f32, 0.0f32);
    for s in bins.iter().filter(|s| s[3] > 0.0) {
        let n = s[3] as f32;
        let m = |i: usize| (s[i] / s[3]) as f32;
        let [r, g, b] = model([m(0), m(1), m(2)], a);
        cr += n * (r - g);
        cb += n * (b - g);
        y += n * luma(r, g, b);
    }
    if y <= 0.0 {
        return 0.0;
    }
    (cr / y).powi(2) + (cb / y).powi(2)
}

/// Temperature and tint (with brightness/contrast already in `a`) that make the near-neutral
/// pixels neutral. Few neutral pixels: gray world over all usable ones, at half strength (a strong
/// overall colour is more likely the look than a cast).
pub fn white_balance(s: &Stats, a: &Adjust) -> (f32, f32) {
    let count = |b: &[[f64; 4]; BINS]| b.iter().map(|s| s[3]).sum::<f64>();
    let (all, neutral) = (count(&s.all), count(&s.neutral));
    if all < 64.0 || all < s.total() as f64 * 0.01 {
        return (0.0, 0.0);
    }
    let (bins, strength) = if neutral >= all * 0.05 { (&s.neutral, 1.0) } else { (&s.all, 0.5) };
    let (mut best, mut cost) = ((0.0, 0.0), f32::MAX);
    let steps = 20;
    for i in -steps..=steps {
        for j in -steps..=steps {
            let (t, m) = (TEMP_MAX * i as f32 / steps as f32, TINT_MAX * j as f32 / steps as f32);
            // slight pull towards no correction: of equal results the smaller one wins
            let c = cast(bins, &Adjust { temperature: t, tint: m, ..*a }) + 1e-3 * (t * t + m * m);
            if c < cost {
                (best, cost) = ((t, m), c);
            }
        }
    }
    (tidy(best.0 * strength), tidy(best.1 * strength))
}

/// The four Auto sliders for the measured picture.
pub fn solve(s: &Stats) -> (f32, f32, f32, f32) {
    let (brightness, contrast) = exposure(s);
    let (temperature, tint) = white_balance(s, &Adjust { brightness, contrast, ..Default::default() });
    (brightness, contrast, temperature, tint)
}

/// [`solve`] if anything was measured; `None` when not one frame could be read (offline media):
/// the clip then keeps its own slider values instead of being reset to 0.
pub fn solved(s: &Stats) -> Option<(f32, f32, f32, f32)> {
    (s.total() > 0).then(|| solve(s))
}

pub fn set(a: &mut Adjust, v: (f32, f32, f32, f32)) {
    (a.brightness, a.contrast, a.temperature, a.tint) = v;
}

/// Source times spread over the clip's used range (`source_in` on: also reversed and curved clips use
/// exactly `source_in … source_in + source_span`).
fn sample_times(c: &Clip, image: bool) -> Vec<Time> {
    if image {
        return vec![Time::ZERO];
    }
    let (from, span) = (c.source_in.as_secs_f64(), c.source_span().as_secs_f64());
    (0..SAMPLES).map(|k| Time::from_secs_f64(from + span * (k as f64 + 0.5) / SAMPLES as f64)).collect()
}

impl App {
    /// Auto in the Adjust tab: each selected picture clip from its own frames, as one undo step.
    pub fn auto_color(&mut self, ctx: &egui::Context) {
        let jobs: Vec<_> = self
            .selection()
            .into_iter()
            .filter_map(|id| {
                let c = self.clip_view(id)?;
                let ClipContent::Media { media, kind: kind @ (MediaKind::Video | MediaKind::Image) } = c.content else {
                    return None;
                };
                let m = self.project.media(media)?;
                let (w, h) = cl_media::fit_size(m.width, m.height, 160, 160);
                Some((id, m.path.clone(), sample_times(&c, kind == MediaKind::Image), w, h))
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        self.tasks.spawn(ctx, "autocolor", "Auto color is analyzing …", move |p, cancel| {
            let n = jobs.iter().map(|j| j.2.len()).sum::<usize>().max(1);
            let mut done = 0;
            let mut out = Vec::new();
            for (id, path, times, w, h) in jobs {
                let mut s = Stats::default();
                for t in times {
                    if cancel.load(Ordering::Relaxed) {
                        return TaskDone::Failed("Canceled".into());
                    }
                    // the plain decode: before the clip's adjustments, HDR already mapped to SDR
                    if let Ok(f) = cl_media::decode_frame(&path, t, w, h) {
                        s.add(&f.data);
                    }
                    done += 1;
                    p(done as f32 / n as f32);
                }
                if let Some(v) = solved(&s) {
                    out.push((id, v));
                }
            }
            if out.is_empty() {
                return TaskDone::Failed("Media missing".into());
            }
            TaskDone::Run(Box::new(move |app: &mut App| app.apply_auto_color(&out)))
        });
    }

    pub fn apply_auto_color(&mut self, list: &[(ClipId, (f32, f32, f32, f32))]) {
        let ops: Vec<EditOp> = list
            .iter()
            .filter_map(|(id, v)| {
                let mut c = self.clip_view(*id)?;
                let before = c.fx.adjust;
                set(&mut c.fx.adjust, *v);
                (c.fx.adjust != before).then_some(EditOp::ReplaceClip { clip: c })
            })
            .collect();
        if ops.is_empty() {
            self.toast("Color already balanced");
            return;
        }
        self.live = None;
        self.apply(EditOp::Batch { label: "Auto color".into(), ops });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: usize, h: usize, px: impl Fn(usize, usize) -> [f32; 3]) -> Vec<u8> {
        let mut v = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let c = px(x, y);
                v.extend(c.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8));
                v.push(255);
            }
        }
        v
    }

    fn stats(rgba: &[u8]) -> Stats {
        let mut s = Stats::default();
        s.add(rgba);
        s
    }

    /// A scene of gray steps and some coloured patches.
    fn scene(x: usize, y: usize) -> [f32; 3] {
        let v = x as f32 / 159.0;
        match (y / 30, x / 40) {
            (2, 1) => [0.6, 0.2, 0.2],
            (2, 3) => [0.2, 0.3, 0.6],
            _ => [v, v, v],
        }
    }

    /// A reversed clip is measured inside the part of the source it shows, not after it
    #[test]
    fn samples_lie_in_the_used_source_range() {
        let mut c = Clip::new(ClipContent::Media { media: MediaId::new(), kind: MediaKind::Video }, Time::from_secs_f64(3.0), Time::from_secs_f64(2.0));
        c.source_in = Time::from_secs_f64(10.0);
        c.speed = 2.0;
        for reverse in [false, true] {
            c.fx.reverse = reverse;
            let (a, b) = (c.source_in, c.source_in + c.source_span());
            for t in sample_times(&c, false) {
                assert!(t > a && t < b, "reverse {reverse}: {t:?} outside {a:?}…{b:?}");
            }
        }
    }

    /// Nothing measured (offline media, no frame decoded): no values, the clip keeps its own sliders
    #[test]
    fn nothing_measured_gives_no_values() {
        let mut s = Stats::default();
        if let Ok(f) = cl_media::decode_frame(std::path::Path::new("missing-auto-color.mp4"), Time::ZERO, 16, 16) {
            s.add(&f.data);
        }
        assert_eq!(solved(&s), None);
        s.add(&frame(16, 16, |x, _| [x as f32 / 15.0; 3]));
        assert!(solved(&s).is_some());
    }

    #[test]
    fn percentiles_of_a_histogram() {
        let mut h = [0u32; 256];
        h[10] = 1;
        h[100] = 98;
        h[200] = 1;
        assert_eq!(percentile(&h, 0.01), 10.0 / 255.0);
        assert_eq!(percentile(&h, 0.5), 100.0 / 255.0);
        assert_eq!(percentile(&h, 0.99), 100.0 / 255.0);
        assert_eq!(percentile(&h, 1.0), 200.0 / 255.0);
    }

    #[test]
    fn kelvin_matches_ffmpeg_at_known_points() {
        // measured with FFmpeg 8.1 on gray 0.4 (102): 3000 K → 102 70 43, 10000 K → 80 87 102
        let k = kelvin_rgb(3000.0);
        assert!((k[1] * 102.0 - 70.0).abs() < 1.5 && (k[2] * 102.0 - 43.0).abs() < 1.5, "{k:?}");
        let k = kelvin_rgb(10000.0);
        assert!((k[0] * 102.0 - 80.0).abs() < 1.5 && (k[1] * 102.0 - 87.0).abs() < 1.5 && k[2] == 1.0, "{k:?}");
    }

    #[test]
    fn low_contrast_gets_stretched_within_limits() {
        let f = frame(160, 90, |x, _| {
            let v = 0.3 + 0.35 * x as f32 / 159.0;
            [v, v, v]
        });
        let (b, c) = exposure(&stats(&f));
        assert!(c > 0.3 && c <= CONTRAST_MAX, "{c}");
        assert!(b.abs() <= BRIGHT_MAX);
        // the ends stay inside the range
        let a = Adjust { brightness: b, contrast: c, ..Default::default() };
        let lo = model([0.3; 3], &a)[0];
        let hi = model([0.65; 3], &a)[0];
        assert!(lo >= LO - 0.01 && hi <= HI + 0.01 && hi - lo > 0.4, "{lo} {hi}");
    }

    #[test]
    fn a_night_scene_stays_dark() {
        let f = frame(160, 90, |x, _| {
            let v = 0.02 + 0.25 * x as f32 / 159.0;
            [v, v * 1.02, v * 1.05]
        });
        let s = stats(&f);
        let v = solve(&s);
        let a = Adjust { brightness: v.0, contrast: v.1, temperature: v.2, tint: v.3, ..Default::default() };
        let mid = luma(0.15, 0.15, 0.15);
        let after = model([0.15; 3], &a);
        assert!(luma(after[0], after[1], after[2]) < mid + 0.12, "{v:?}");
        assert!(v.0 <= BRIGHT_MAX && v.1 <= CONTRAST_MAX && v.2.abs() <= TEMP_MAX && v.3.abs() <= TINT_MAX);
    }

    #[test]
    fn a_good_frame_and_a_black_frame_stay_as_they_are() {
        let good = frame(160, 90, scene);
        let v = solve(&stats(&good));
        assert!(v.0.abs() <= 0.03 && v.1.abs() <= 0.03 && v.2.abs() <= 0.03 && v.3.abs() <= 0.03, "{v:?}");
        assert_eq!(solve(&stats(&frame(64, 36, |_, _| [0.0; 3]))), (0.0, 0.0, 0.0, 0.0));
        assert_eq!(solve(&Stats::default()), (0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn a_blue_cast_is_warmed() {
        let k = kelvin_rgb(8500.0);
        let f = frame(160, 90, |x, y| {
            let c = scene(x, y);
            [c[0] * k[0], c[1] * k[1], c[2] * k[2]]
        });
        let (_, _, t, _) = solve(&stats(&f));
        assert!(t > 0.2, "{t}");
    }

    /// Through the real filter graph of the preview: a frame with a warm cast and low contrast
    /// comes out closer to neutral and uses more of the range; a good one barely changes.
    #[test]
    fn auto_color_improves_the_rendered_frame() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (w, h) = (160usize, 90usize);
        let render = |name: &str, px: &dyn Fn(usize, usize) -> [f32; 3]| -> (Vec<u8>, Vec<u8>) {
            let src = frame(w, h, px);
            // PPM: FFmpeg reads it without any encoder in between
            let path = dir.path().join(format!("{name}.ppm"));
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            ppm.extend(src.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
            std::fs::write(&path, ppm).unwrap();
            let plain = cl_media::decode_frame(&path, Time::ZERO, w as u32, h as u32).unwrap();
            let v = solve(&stats(&plain.data));
            let mut c = Clip::new(ClipContent::Media { media: MediaId::new(), kind: MediaKind::Image }, Time::ZERO, Time::from_secs_f64(1.0));
            set(&mut c.fx.adjust, v);
            let out = match cl_fx::preview_graph(&c, w as u32, h as u32, 0.0, None, None) {
                Some(g) => cl_media::decode_frame_fx(&path, Time::ZERO, w as u32, h as u32, Some(&g)).unwrap().data,
                None => plain.data.clone(),
            };
            (plain.data, out)
        };
        // gray-world cast and luma range over the gray part (rows 0…59)
        let measure = |f: &[u8]| {
            let (mut cr, mut cb, mut n) = (0.0f64, 0.0f64, 0.0f64);
            let mut lum = Vec::new();
            for y in 0..60 {
                for x in 0..w {
                    let p = &f[(y * w + x) * 4..][..3];
                    cr += p[0] as f64 - p[1] as f64;
                    cb += p[2] as f64 - p[1] as f64;
                    n += 1.0;
                    lum.push(luma(p[0] as f32, p[1] as f32, p[2] as f32) / 255.0);
                }
            }
            lum.sort_by(f32::total_cmp);
            let range = lum[lum.len() * 99 / 100] - lum[lum.len() / 100];
            (((cr / n).powi(2) + (cb / n).powi(2)).sqrt(), range)
        };
        // a cast the limits can reach (TEMP_MAX ≈ ±1400 K)
        let k = kelvin_rgb(5800.0);
        let (before, after) = render("cast", &|x, y| {
            let c = scene(x, y);
            let c = c.map(|v| 0.3 + 0.4 * v);
            [c[0] * k[0], c[1] * k[1], c[2] * k[2]]
        });
        let (cast0, range0) = measure(&before);
        let (cast1, range1) = measure(&after);
        assert!(cast1 < cast0 * 0.6, "cast {cast0:.1} → {cast1:.1}");
        // the cooler temperature darkens R a little, so less than the full contrast gain
        assert!(range1 > range0 * 1.1, "range {range0:.3} → {range1:.3}");
        // already good: practically unchanged
        let (before, after) = render("good", &scene);
        let diff = before.iter().zip(&after).map(|(a, b)| (*a as f64 - *b as f64).abs()).sum::<f64>() / before.len() as f64;
        assert!(diff < 2.0, "{diff}");
        // black: nothing at all
        let (before, after) = render("black", &|_, _| [0.0; 3]);
        assert_eq!(before, after);
    }
}
