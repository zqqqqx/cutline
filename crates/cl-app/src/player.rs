//! Player: composes all visible layers at the playhead (video/image/sticker with
//! effect chain as a texture per clip, text with outline/box/shadow), evaluates keyframes
//! and animations and cross-fades transitions. Editing directly in the picture via
//! `player_edit`.

use std::hash::{Hash, Hasher};

use cl_core::*;
use eframe::egui::{self, pos2, vec2, Color32, Rect, RichText};

use crate::app::{App, DragAsset};
use crate::player_edit::Region;
use crate::playcore::{Mode, Want};
use crate::preview::{to_color_image, Done, Job, OpenJob};
use crate::theme::{self, icon};

/// Measurement point (`CUTLINE_PERF`): time of the player area per UI frame (sum and maximum, µs)
pub static PERF_PLAYER_SUM_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static PERF_PLAYER_MAX_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Player-core layer for a clip (or a derived version)
fn lid(id: ClipId) -> crate::playcore::Lid {
    id.0.as_u128()
}

/// A visible layer at time t.
#[derive(Clone)]
pub(crate) struct Layer {
    clip: Clip,
    /// Time within the clip (can lie outside during transitions)
    t_rel: Time,
    /// Additional opacity (transitions)
    alpha: f32,
    /// Transition from the previous clip: (its ID, progress 0…1)
    from: Option<(ClipId, f32)>,
}

/// Preview of blended transitions: last frames of the clips involved (CPU), the blended frame
/// and which transitions were too slow for playback.
#[derive(Default)]
pub struct ShaderPreview {
    cpu: std::collections::HashMap<ClipId, (u64, std::sync::Arc<cl_media::RgbaFrame>)>,
    /// blends in the background (blending costs 10–150 ms per frame on the CPU)
    mixer: Option<Mixer>,
    /// requested blend (at most one) and the finished one not yet taken over
    pending: Option<u64>,
    ready: Option<MixDone>,
    /// besides the clips with a transition: keep these frames too (versions with effect elements)
    wanted: Vec<ClipId>,
    tex: Option<egui::TextureHandle>,
    /// blended versions with the effect elements on top: (texture, mask, strength)
    fx: Vec<(egui::TextureHandle, Option<Mask>, f32)>,
    /// last blended: all inputs (frames, position, area, progress)
    last: Option<u64>,
    /// currently shown instead of A and B: (A, B)
    current: Option<(ClipId, ClipId)>,
    /// too slow during playback: cross-fade these transitions until paused
    slow: Vec<(ClipId, ClipId)>,
    /// Number of too slow frames in the transition `slow_pair`
    slow_hits: u8,
    slow_pair: Option<(ClipId, ClipId)>,
    /// Transition that `tex` belongs to (held while a frame is missing)
    shown: Option<(ClipId, ClipId)>,
    /// Playback ran in the last frame (detect start: prepare shaders)
    was_playing: bool,
    /// Shaders already prepared once (on the first frame after the start)
    warmed: bool,
}

/// What the preview shows in a transition it blends.
#[derive(Debug, PartialEq)]
enum Step {
    /// all frames there: blend
    Mix,
    /// a frame is still missing: keep the last blended frame of this transition
    Hold,
    /// cross-fade (no blended frame yet or too slow during playback)
    Skip,
}

impl ShaderPreview {
    fn step(&self, pair: (ClipId, ClipId), have_frames: bool) -> Step {
        if self.slow.contains(&pair) {
            Step::Skip
        } else if have_frames {
            Step::Mix
        } else if self.shown == Some(pair) && self.tex.is_some() {
            Step::Hold
        } else {
            Step::Skip
        }
    }

    /// Duration of a blended frame during playback: two frames longer than a frame interval → this
    /// transition is cross-faded until paused (no back and forth).
    fn note_time(&mut self, pair: (ClipId, ClipId), secs: f64, interval: f64) {
        if self.slow_pair != Some(pair) {
            (self.slow_pair, self.slow_hits) = (Some(pair), 0);
        }
        if secs > interval {
            self.slow_hits += 1;
            if self.slow_hits >= 2 && !self.slow.contains(&pair) {
                self.slow.push(pair);
            }
        }
    }
}

/// Blend job for the background thread: frame pairs (clips, then versions with effect elements)
/// with position, area and progress.
struct MixJob {
    id: u64,
    pair: (ClipId, ClipId),
    plan: cl_fx::catalog::TransitionPlan,
    frames: Vec<(std::sync::Arc<cl_media::RgbaFrame>, std::sync::Arc<cl_media::RgbaFrame>)>,
    /// per frame pair from the second on: mask and strength of the effect element
    sets: Vec<(Option<Mask>, f32)>,
    ev: (Evaluated, Evaluated),
    size: (u32, u32),
    proj: (f32, f32),
    p: f32,
}

/// Finished blend: blended frame (unmasked elements included), then per masked element
/// its blended version. Empty if blending failed.
struct MixDone {
    id: u64,
    pair: (ClipId, ClipId),
    images: Vec<egui::ColorImage>,
    masked: Vec<(Option<Mask>, f32)>,
    secs: f64,
}

fn run_mix(j: MixJob) -> MixDone {
    let t0 = std::time::Instant::now();
    let (cw, ch) = j.size;
    let mixed: Option<Vec<Vec<u8>>> = j
        .frames
        .iter()
        .map(|(fa, fb)| mix_layers(&j.plan, (fa, &j.ev.0), (fb, &j.ev.1), (cw, ch), j.proj, j.p))
        .collect();
    let (mut images, mut masked) = (Vec::new(), Vec::new());
    if let Some(mixed) = mixed {
        // include unmasked elements in the blended frame, masked ones are drawn in the shape by `draw_layers`
        let mut it = mixed.into_iter();
        let mut base = it.next().unwrap_or_default();
        let mut rest = Vec::new();
        for (img, x) in it.zip(&j.sets) {
            if x.0.is_none() {
                fold_fx(&mut base, &img, x.1);
            } else {
                rest.push(img);
                masked.push(*x);
            }
        }
        images = std::iter::once(base)
            .chain(rest)
            .map(|img| egui::ColorImage::from_rgba_unmultiplied([cw as usize, ch as usize], &img))
            .collect();
    }
    MixDone { id: j.id, pair: j.pair, images, masked, secs: t0.elapsed().as_secs_f64() }
}

/// Background thread for transition blends (the result appears one frame later).
struct Mixer {
    tx: std::sync::mpsc::Sender<MixJob>,
    rx: std::sync::mpsc::Receiver<MixDone>,
}

impl Mixer {
    fn spawn(ctx: egui::Context) -> Self {
        let (tx, jobs) = std::sync::mpsc::channel::<MixJob>();
        let (done, rx) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("cl-mix".into()).spawn(move || {
            while let Ok(j) = jobs.recv() {
                if done.send(run_mix(j)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Self { tx, rx }
    }
}

/// Longest side of the blend area during playback: this keeps a blended frame well below a frame
/// interval even on the CPU, also with an effect element on top (measurement: test `mix_time`).
const MIX_PLAY: f32 = 960.0;

/// Blend area in the project aspect ratio `pw`×`ph`, as large as the display `px` (at most
/// 1920, during playback at most [`MIX_PLAY`] on the long side).
fn mix_size(pw: f32, ph: f32, px: egui::Vec2, playing: bool) -> (u32, u32) {
    let max = if playing { MIX_PLAY } else { 1920.0 };
    let k = (px.x / pw).min(px.y / ph).min(max / pw.max(ph));
    (((pw * k).round() as u32).max(16), ((ph * k).round() as u32).max(16))
}

/// Prepare the project's shader transitions in the background (open GPU, compile pipelines)
/// so the first blended frame during playback does not hang.
fn warm_shaders(project: &Project) {
    let mut files: Vec<std::path::PathBuf> = project
        .timeline
        .tracks
        .iter()
        .flat_map(|t| &t.clips)
        .filter_map(|c| cl_fx::catalog::transition_plan(&c.transition_out.as_ref()?.id).shader.map(|s| s.0))
        .collect();
    files.sort();
    files.dedup();
    if files.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let Some(g) = cl_gpu::gpu() else { return };
        for f in files {
            if let Ok(src) = std::fs::read_to_string(&f) {
                let _ = g.prepare(&src);
            }
        }
    });
}

/// Blend the unmasked version `fx` of an effect/filter element with strength `k` into the blended frame `base`:
/// like the export, which applies the element to the finished transition (laid on top,
/// semi-transparent parts of the transition, e.g. reflections, showed through unfiltered).
fn fold_fx(base: &mut [u8], fx: &[u8], k: f32) {
    for (b, f) in base.chunks_exact_mut(4).zip(fx.chunks_exact(4)) {
        for c in 0..4 {
            b[c] = (b[c] as f32 + (f[c] as f32 - b[c] as f32) * k).round() as u8;
        }
    }
}

/// Draw version `fx` (effect/filter element) over the frame `base` at the corners `corners`,
/// with mask only in the shape (inverted: everywhere except the shape), only in the visible part `shown`
/// (crop; otherwise equal to `corners`).
#[allow(clippy::too_many_arguments)]
fn draw_fx(content: &egui::Painter, base: egui::TextureId, fx: egui::TextureId, corners: [egui::Pos2; 4], shown: [egui::Pos2; 4], mask: &Option<Mask>, alpha: f32, canvas: Rect) {
    let Some(mk) = mask else {
        crate::fx_mask::draw_textured(content, fx, corners, &shown, alpha);
        return;
    };
    let (polys, inverted) = crate::fx_mask::polygons(mk, canvas);
    let polys = polys.iter().map(|p| crate::fx_mask::clip_convex(p, &shown));
    if inverted {
        // everything except the shape: effect fully, original in the shape on top
        crate::fx_mask::draw_textured(content, fx, corners, &shown, alpha);
        for poly in polys {
            crate::fx_mask::draw_textured(content, base, corners, &poly, alpha);
        }
    } else {
        for poly in polys {
            crate::fx_mask::draw_textured(content, fx, corners, &poly, alpha);
        }
    }
}

/// Progress of a transition of length `d` around the cut `cut` (as in the export:
/// window `cut − d/2 … cut + d/2`), `None` outside.
pub(crate) fn transition_progress(ts: f64, cut: f64, d: f64) -> Option<f32> {
    if d <= 0.0 || ts < cut - d / 2.0 || ts >= cut + d / 2.0 {
        return None;
    }
    Some(((ts - (cut - d / 2.0)) / d).clamp(0.0, 1.0) as f32)
}

/// Finished layer for the transition preview: the clip frame (effects, filters and mask already
/// included) with position, size, rotation and opacity from `ev` placed on an empty area
/// `cw`×`ch` (project `pw`×`ph`) – like the export, which also blends transitions between finished
/// full-frame layers. Same geometry as `draw_layers`.
// shortcut: nearest pixel instead of filtering; enough because the clip frame already comes at display size
pub(crate) fn place_on_canvas(src: &cl_media::RgbaFrame, ev: &Evaluated, cw: u32, ch: u32, pw: f32, ph: f32) -> Vec<u8> {
    let mut out = vec![0u8; (cw * ch * 4) as usize];
    let (sw, sh) = (src.width as f32, src.height as f32);
    let fit = (cw as f32 / sw).min(ch as f32 / sh) * ev.scale;
    if src.width == 0 || src.height == 0 || fit <= 0.0 || src.data.len() < (src.width * src.height * 4) as usize {
        return out;
    }
    let (kx, ky) = (cw as f32 / pw, ch as f32 / ph);
    let (cx, cy) = (cw as f32 / 2.0 + ev.x * kx, ch as f32 / 2.0 + ev.y * ky);
    let (s, c) = (-ev.rotation_deg.to_radians()).sin_cos();
    let alpha = ev.opacity.clamp(0.0, 1.0);
    // crop: only this part of the clip frame, at its place
    let k = ev.crop;
    let (u0, u1, v0, v1) = (k.left * sw, (1.0 - k.right) * sw, k.top * sh, (1.0 - k.bottom) * sh);
    // rows spread over several cores: during playback every millisecond counts
    cl_fx::xfade::rows(&mut out, cw as i32, &|y, line| {
        let (dx, dy) = (0.5 - cx, y as f32 + 0.5 - cy);
        let (mut u, mut v) = ((dx * c - dy * s) / fit + sw / 2.0, (dx * s + dy * c) / fit + sh / 2.0);
        for o in line.chunks_exact_mut(4) {
            if u >= u0 && v >= v0 && u < u1 && v < v1 {
                let i = ((v as u32 * src.width + u as u32) * 4) as usize;
                // like the overlay on the transparent area in the export: colour outside the mask
                // (and at opacity < 1) turns to black instead of showing through when blending
                let a = (src.data[i + 3] as f32 * alpha).round() as u32;
                for k in 0..3 {
                    o[k] = ((src.data[i + k] as u32 * a + 127) / 255) as u8;
                }
                o[3] = a as u8;
            }
            u += c / fit;
            v += s / fit;
        }
    });
    out
}

/// Does the preview blend the transition itself? Otherwise it cross-fades (`fade` is exactly that; other
/// `xfade` kinds without a replica in `cl_fx::xfade` too).
pub(crate) fn mixes(plan: &cl_fx::catalog::TransitionPlan) -> bool {
    plan.shader.is_some() || (plan.xfade != "fade" && cl_fx::xfade::supported(plan.xfade))
}

/// Blend a transition as in the export between finished layers: place clip frames `fa`/`fb` (effects and
/// mask included) with position `ea`/`eb` on an area `cw`×`ch` (project `pw`×`ph`),
/// then shader (cl-gpu) or `cl_fx::xfade` at progress `p`. RGBA, alpha stays alpha.
/// Without GPU (or on a shader error) like the export with the package's `xfade` fallback.
pub(crate) fn mix_layers(
    plan: &cl_fx::catalog::TransitionPlan,
    (fa, ea): (&cl_media::RgbaFrame, &Evaluated),
    (fb, eb): (&cl_media::RgbaFrame, &Evaluated),
    (cw, ch): (u32, u32),
    (pw, ph): (f32, f32),
    p: f32,
) -> Option<Vec<u8>> {
    let a = place_on_canvas(fa, ea, cw, ch, pw, ph);
    let b = place_on_canvas(fb, eb, cw, ch, pw, ph);
    let shader = plan.shader.as_ref().and_then(|(file, params)| {
        cl_gpu::render(
            &std::fs::read_to_string(file).ok()?,
            &crate::preview::shader_params(params),
            cl_gpu::Frame { rgba: &a, width: cw, height: ch },
            cl_gpu::Frame { rgba: &b, width: cw, height: ch },
            (cw, ch),
            p,
        )
        .ok()
    });
    shader.or_else(|| cl_fx::xfade::mix(plan.xfade, &a, &b, cw, ch, p))
}

/// Lengths of the transitions at the start and end of `c` (clip `i` of the track, possibly changed
/// while editing): only to directly adjoining, active neighbours, length as in the export.
pub(crate) fn transition_spans(clips: &[Clip], i: usize, c: &Clip) -> (Option<f64>, Option<f64>) {
    let next = clips.get(i + 1).filter(|n| (n.start.0 - c.end().0).abs() < 2000 && !n.disabled);
    let tr_out = next.filter(|_| c.transition_out.is_some()).map(|n| cl_fx::transition_secs(c, n));
    let prev = i.checked_sub(1).and_then(|k| clips.get(k));
    let tr_in = prev
        .filter(|p| (c.start.0 - p.end().0).abs() < 2000 && !p.disabled && p.transition_out.is_some())
        .map(|p| cl_fx::transition_secs(p, c));
    (tr_in, tr_out)
}

/// Decode size of a clip for the preview (`canvas_px` = display area in pixels).
fn decode_size(c: &Clip, m: &MediaRef, canvas_px: egui::Vec2, div: f32) -> (u32, u32) {
    // Enlarged clips (e.g. landscape gameplay in portrait at 200 %) need
    // correspondingly more pixels, otherwise a small frame is scaled up and blurry.
    let zoom = c
        .keyframes
        .get(Prop::Scale)
        .iter()
        .map(|k| k.v)
        .fold(c.transform.scale, f32::max)
        .clamp(0.25, 6.0);
    let cap = |v: f32, src: u32| (v as u32).clamp(64, 3840).min(src.max(64));
    let max_w = cap(canvas_px.x / div * zoom, m.width);
    let max_h = cap(canvas_px.y / div * zoom, m.height);
    cl_media::fit_size(m.width, m.height, max_w, max_h)
}

/// May the clip's single-frame graph run over the scrub window: each frame depends on its own input
/// frame only (`preview::window_graph_ok`); censor areas follow the position, so they need single frames.
fn scrub_graph_ok(c: &Clip, graph: Option<&str>) -> bool {
    graph.is_none_or(|g| crate::preview::window_graph_ok(g) && c.fx.censor.is_empty())
}

/// Source time of a clip's single frame at clip time `t_rel`.
fn still_src(c: &Clip, m: &MediaRef, t_rel: Time, fps: Rational) -> Time {
    let ClipContent::Media { kind: MediaKind::Video, .. } = &c.content else {
        // Animated image: the same single frame as in the export (loop or hold last frame)
        // shortcut: during playback one single-frame job per frame instead of a stream, extend if it stutters
        return cl_media::animation(&m.path).map_or(Time::ZERO, |a| a.seek_time(t_rel));
    };
    let mut end = c.source_in + c.source_span();
    if m.duration > Time::ZERO {
        end = Time(end.0.min(m.duration.0));
    }
    still_seek(c.source_time(c.start + t_rel), c.source_in, end, m.fps.unwrap_or(fps))
}

/// Source time for a single preview frame: rounded to the frame grid, at most one and a half
/// frames before the end of the clip or file. FFmpeg delivers the first frame from `-ss`; a time in the
/// last frame (or rounded to the end) gave none at all – "file cannot be read".
fn still_seek(t: Time, source_in: Time, end: Time, fps: Rational) -> Time {
    let last = end - Time::from_secs_f64(1.5 / fps.as_f64().max(1.0));
    Time(t.snap_to_frame(fps).0.min(last.0).max(source_in.0))
}

/// All visible layers from bottom to top (incl. transitions); `live` replaces the clip
/// with the same ID (edit in progress).
fn layers_in(project: &Project, live: Option<&Clip>, t: Time) -> Vec<Layer> {
    let mut out = Vec::new();
    for tr in project
        .timeline
        .tracks
        .iter()
        .filter(|tr| !tr.hidden && tr.kind != TrackKind::Audio)
    {
        for (i, c0) in tr.clips.iter().enumerate() {
            // check the time window first, then clone
            let c = live.filter(|l| l.id == c0.id).unwrap_or(c0);
            if c.disabled {
                continue;
            }
            let (tr_in, tr_out) = transition_spans(&tr.clips, i, &c);
            let prev = if i > 0 { tr.clips.get(i - 1) } else { None };
            let ts = t.as_secs_f64();
            let (s, e) = (c.start.as_secs_f64(), c.end().as_secs_f64());
            let lo = s - tr_in.map(|d| d / 2.0).unwrap_or(0.0);
            let hi = e + tr_out.map(|d| d / 2.0).unwrap_or(0.0);
            if ts < lo || ts >= hi {
                continue;
            }
            let mut alpha = 1.0;
            let mut from = None;
            if let Some(d) = tr_in {
                // fade in over the predecessor
                let p = transition_progress(ts, s, d).unwrap_or(1.0);
                alpha = p;
                from = prev.map(|pc| (pc.id, p));
            }
            let t_rel = Time::from_secs_f64((ts - s).clamp(0.0, (e - s - 1e-3).max(0.0)));
            out.push(Layer {
                clip: c.clone(),
                t_rel,
                alpha,
                from,
            });
        }
    }
    out
}

/// A layer for which the preview needs a frame: clip (or its version with an
/// effect element), medium, position in time, possibly start place (open ahead) and – for versions
/// with element – (base clip, mask, strength).
pub(crate) struct Need {
    pub id: ClipId,
    pub clip: Clip,
    pub media: MediaRef,
    pub layer: Layer,
    pub prefetch: Option<Time>,
    pub overlay: Option<(ClipId, Option<Mask>, f32)>,
}

/// What the preview needs at `now` (shared by app and measurement test): all visible media
/// layers, active or about-to-start effect elements as their own versions and during playback
/// clips that begin within 1.5 s (open streams ahead so nothing hitches at cuts).
/// `adjust` changes the clip before the request (eyedropper: without chroma key).
pub(crate) fn needs(project: &Project, layers: &[Layer], now: Time, playing: bool, adjust: impl Fn(&mut Clip)) -> Vec<Need> {
    const AHEAD: f64 = 1.5;
    let mut out = Vec::new();
    for l in layers {
        let mut c = l.clip.clone();
        adjust(&mut c);
        let ClipContent::Media { media, .. } = &c.content else {
            continue;
        };
        let Some(m) = project.media(*media) else {
            continue;
        };
        out.push(Need { id: c.id, clip: c.clone(), media: m.clone(), layer: l.clone(), prefetch: None, overlay: None });
        for e in fx_elements_over(project, c.id) {
            let active = e.contains(now);
            let soon = playing && e.start > now && (e.start - now).as_secs_f64() <= AHEAD && e.start < c.end();
            if !active && !soon {
                continue;
            }
            let Some((x, k)) = fx_version(&c, e, now) else { continue };
            let id = c.id.derived(e.id.0.as_u128());
            let (layer, prefetch, overlay) = if active {
                (l.clone(), None, Some((c.id, e.fx.mask, k)))
            } else {
                (Layer { clip: x.clone(), t_rel: e.start - c.start, alpha: l.alpha, from: None }, Some(e.start), None)
            };
            out.push(Need { id, clip: x, media: m.clone(), layer, prefetch, overlay });
        }
    }
    if playing {
        let upcoming = project
            .timeline
            .tracks
            .iter()
            .filter(|tr| !tr.hidden && matches!(tr.kind, TrackKind::Video | TrackKind::Sticker))
            .flat_map(|tr| tr.clips.iter())
            .filter(|c| !c.disabled && c.start > now && (c.start - now).as_secs_f64() <= AHEAD);
        for c in upcoming {
            let ClipContent::Media { media, .. } = &c.content else {
                continue;
            };
            let Some(m) = project.media(*media) else {
                continue;
            };
            let layer = Layer { clip: c.clone(), t_rel: Time::ZERO, alpha: 1.0, from: None };
            out.push(Need { id: c.id, clip: c.clone(), media: m.clone(), layer, prefetch: Some(c.start), overlay: None });
        }
    }
    out
}

/// Preview speeds offered in the player
pub(crate) const SPEEDS: [f64; 7] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

/// "1×", "0.5×"; with a decimal comma in German
pub(crate) fn speed_label(s: f64) -> String {
    theme::local_num(format!("{s}×"))
}

/// Can the clip run as a stream? (Reverse and speed curves: only single frames)
pub(crate) fn streamable(c: &Clip) -> bool {
    matches!(&c.content, ClipContent::Media { kind: MediaKind::Video, .. }) && !c.fx.reverse && c.fx.speed_curve.is_none()
}

/// Preroll when stopped: the playhead must rest on a heavy layer this long before its stream
/// is already opened (Play then shows frames at once; clicking and scrubbing open nothing)
const PREROLL_REST: f64 = 0.3;
/// Scrub windows only for this many media layers from the top (memory: 120 MB each at most);
/// layers further down get single frames (newest wins)
const SCRUB_LAYERS: usize = 2;
/// Generation of a preroll job at the starter (the core's counts from 0)
const PREROLL_GEN: u64 = u64::MAX;

/// What Play will request for a layer: layer, stream key (size, quality, effects,
/// source), source fingerprint, place and edit state
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PrerollSpec {
    pub id: u128,
    pub key: u64,
    pub alias: u64,
    pub at: Time,
    pub revision: u64,
}

/// Stream opened ahead while stopped (see [`App::update_preroll`])
pub(crate) struct Preroll {
    spec: PrerollSpec,
    /// since when the playhead rests here (core time)
    since: f64,
    sent: bool,
    /// opened: frame rate and stream
    stream: Option<(f64, cl_media::FrameStream)>,
}

/// May the stream `p` opened ahead answer the core's request `o` after Play? Only for
/// exactly the same layer with the same key and fingerprint, at the same place and in the
/// same edit state – otherwise Play opens as before.
pub(crate) fn preroll_fits(p: &PrerollSpec, o: &crate::playcore::Open, alias: u64, revision: u64) -> bool {
    p.id == o.id && p.key == o.key && p.alias == alias && p.at == o.at && p.revision == revision
}

/// Source frame rate for the decoder's reverse window (`preview::Job::Frame::window`): only when
/// playing forwards a video running in reverse from the original without effect graph (the
/// graph depends on the clip time), at most 1080p. Stopped, paused, stepping and scrubbing:
/// `None` as before. Above 1080p FFmpeg decodes hardly faster than real time (measured 4K:
/// ~35 frames/s wall time): the window would never get ahead of the clock and be slower than single frames.
pub(crate) fn reverse_window(c: &Clip, m: &MediaRef, original: bool, no_graph: bool, playing_forward: bool, fps: Rational) -> Option<Rational> {
    let video = matches!(&c.content, ClipContent::Media { kind: MediaKind::Video, .. });
    let hd = m.width.max(m.height) <= 1920 && m.width.min(m.height) <= 1080;
    (video && hd && c.fx.reverse && original && no_graph && playing_forward).then(|| m.fps.unwrap_or(fps))
}

/// Does the playhead rest (the exact frame may be decoded)? Only when it stood still since the tick
/// before and no key is held. The same frame asked again is no sign of it: two steps can land on one
/// source frame (24 fps clip in a 30 fps project), and a held arrow key repeats slower than the UI ticks.
/// Bug (0.19.1): an exact decode started in the middle of a held arrow key; its frame came late,
/// sharp and from an older place, between the frames of the scrub window.
pub(crate) fn playhead_rests(before: Option<Time>, now: Time, key_held: bool) -> bool {
    before == Some(now) && !key_held
}

/// Fingerprint of a clip's effects (part of the frame and stream keys); includes whether the
/// mask file exists yet (it appears after the edit that names it, see `App::masks_changed`)
pub(crate) fn fx_hash_of(c: &Clip) -> u64 {
    let mut hs = std::collections::hash_map::DefaultHasher::new();
    // the blend mode is applied when drawing: changing it keeps frames and streams
    serde_json::to_string(&ClipFx { blend: Blend::Normal, ..c.fx.clone() }).unwrap_or_default().hash(&mut hs);
    cl_fx::matte_file(&c.fx).is_some().hash(&mut hs);
    hs.finish()
}

/// Stream of a layer: key and decode size
pub(crate) fn stream_spec(id: ClipId, c: &Clip, m: &MediaRef, canvas_px: egui::Vec2, div: f32, fps: Rational, fxh: u64) -> (u64, u32, u32) {
    let (w, h) = decode_size(c, m, canvas_px, div);
    (App::frame_key(id, c, m, Time::ZERO, w, h, Time::ZERO, false, fxh, fps), w, h)
}

/// Job to open the stream from timeline place `o.at` (source time and effect graph with it)
/// Source fingerprint of a stream: file, source time per timeline place (stays the same when
/// splitting), speed, effects, size, frame rate – without clip ID (see `playcore::Want::alias`)
pub(crate) fn stream_alias(c: &Clip, m: &MediaRef, (w, h): (u32, u32), fps: Rational, fxh: u64) -> u64 {
    let offset = ((c.source_in.0 as f64 - c.start.0 as f64 * c.speed.max(0.01) as f64) / 1000.0).round() as i64;
    let mut hs = std::collections::hash_map::DefaultHasher::new();
    (m.id, &m.path, offset, c.speed.to_bits(), fxh, w, h, fps.num, fps.den).hash(&mut hs);
    hs.finish() | 1
}

/// Place a layer's stream is needed from (`Want::start`): opened ahead from the clip/element start.
/// After a switch from proxy parts to the original (`Pick::Original`) from where the parts end:
/// the parts stream runs on until there (`SWITCH_MARGIN`), and the original (4K, long GOP) starts far
/// slower than the parts stream's lead – opened at clock + that lead it fell 1.1–1.7 s behind the sound.
pub(crate) fn want_start(c: &Clip, pick: crate::proxy::Pick, playhead: Time, prefetch: Option<Time>) -> Time {
    match (prefetch, pick) {
        (Some(t), _) => t,
        (None, crate::proxy::Pick::Original { since_ms }) => {
            // streams run forwards at constant speed (`streamable`); the margin is SWITCH_MARGIN·speed source seconds
            let rel = (since_ms as f64 / 1000.0 - c.source_in.as_secs_f64()) / c.speed.max(0.01) as f64;
            c.start + Time::from_secs_f64(rel.max(0.0) + crate::proxy::parts::SWITCH_MARGIN)
        }
        _ => playhead,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn open_job(o: crate::playcore::Open, c: &Clip, m: &MediaRef, path: std::path::PathBuf, (w, h): (u32, u32), fps: Rational, alias: u64) -> OpenJob {
    let lut = c.fx.lut.as_deref().filter(|p| std::path::Path::new(p).is_file()).map(cl_media::escape_path);
    let t_rel = Time((o.at - c.start).0.clamp(0, (c.duration.0 - 1000).max(0)));
    OpenJob {
        open: o,
        alias,
        source_at: c.source_time(c.start + t_rel),
        graph: cl_fx::preview_graph(c, w, h, t_rel.as_secs_f64(), Some(fps), lut),
        hw: crate::preview::stream_decode(m, &path),
        path,
        w,
        h,
        fps,
    }
}

/// Effect/filter elements on tracks above the clip `clip` (enabled, visible). Without clones:
/// the callers filter by time (otherwise each UI frame copied all elements of the project).
fn fx_elements_over(project: &Project, clip: ClipId) -> Vec<&Clip> {
    let tracks = &project.timeline.tracks;
    let Some(idx) = tracks
        .iter()
        .position(|tr| tr.clips.iter().any(|c| c.id == clip))
    else {
        return Vec::new();
    };
    tracks[idx + 1..]
        .iter()
        .filter(|tr| !tr.hidden && matches!(tr.kind, TrackKind::Effect | TrackKind::Filter))
        .flat_map(|tr| tr.clips.iter())
        .filter(|c| !c.disabled)
        .collect()
}

/// Version of `c` with the effect/filter element `e` (at time `now`) and its strength.
/// The preview lays it over the clip frame (the export applies the element to everything below).
fn fx_version(c: &Clip, e: &Clip, now: Time) -> Option<(Clip, f32)> {
    let (mut r, filter) = match &e.content {
        ClipContent::Effect(r) => (r.clone(), false),
        ClipContent::Filter(r) => (r.clone(), true),
        _ => return None,
    };
    let animated = !e.keyframes.get(Prop::Strength).is_empty();
    if animated {
        r.intensity = 1.0;
    }
    let mut x = c.clone();
    if filter {
        x.fx.filter = Some(r);
    } else if !x.fx.effects.iter().any(|f| f.id == r.id) {
        x.fx.effects.push(r);
    }
    Some((x, if animated { e.strength_at(now - e.start) } else { 1.0 }))
}

/// Transitions the preview blends at time `t`: (layer A, layer B, plan, progress), bottom
/// first. All others it cross-fades (B with growing opacity over A). If an effect
/// or filter element lies on top, cross-fades are blended too: the export applies the element to
/// the finished transition, the preview lays its version of A and B blended on top.
fn mix_pairs(project: &Project, layers: &[Layer], t: Time) -> Vec<(usize, usize, cl_fx::catalog::TransitionPlan, f32)> {
    layers
        .iter()
        .enumerate()
        .filter_map(|(bi, b)| {
            let (a_id, p) = b.from?;
            let ai = layers.iter().position(|l| l.clip.id == a_id && l.alpha >= 0.999)?;
            let plan = cl_fx::catalog::transition_plan(&layers[ai].clip.transition_out.as_ref()?.id);
            let fx_over = || fx_elements_over(project, a_id).iter().any(|e| e.contains(t));
            (mixes(&plan) || fx_over()).then_some((ai, bi, plan, p))
        })
        .collect()
}

#[cfg(test)]
mod play_measure;

#[cfg(test)]
mod presence_tests {
    use super::*;

    /// Follow-up test K7: a 4K clip at speed 2 over a second 4K clip stayed a still image
    /// during playback while its proxy was built in parts. Here with the real app (source choice,
    /// starter, core) without a window: the upper layer must fetch frames continuously.
    /// `CUTLINE_QA_TEMPO` (2, 0.5, rev, curve, scale), `CUTLINE_QA_PARTS`: build this many proxy parts of the
    /// upper source beforehand (the rest is missing, as during the build).
    /// `cargo test --release -p cl-app --bin cutline tempo_in_app -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn tempo_in_app() {
        let (a, b) = (std::path::Path::new("F:/cutline-testmedien/4k60_h264_80mbit.mp4"), std::path::Path::new("F:/cutline-testmedien/4k60_hevc10_50mbit.mp4"));
        if !cl_media::test_tools() || !a.is_file() || !b.is_file() {
            return;
        }
        let ctx = egui::Context::default();
        let mut app = crate::saving::tests::test_app_with(ctx.clone());
        let mode =std::env::var("CUTLINE_QA_TEMPO").unwrap_or_else(|_| "2".into());
        let (ma, mb) = (cl_media::probe(a).unwrap(), cl_media::probe(b).unwrap());
        let mut p = Project::new("tempo");
        p.settings.fps = Rational::new(60, 1);
        let mut v1 = cl_core::Track::new(TrackKind::Video);
        v1.main = true;
        v1.clips.push(Clip::new(ClipContent::Media { media: ma.id, kind: MediaKind::Video }, Time::ZERO, ma.duration));
        let mut v2 = cl_core::Track::new(TrackKind::Video);
        let mut c = Clip::new(ClipContent::Media { media: mb.id, kind: MediaKind::Video }, Time::ZERO, mb.duration);
        match mode.as_str() {
            "rev" => c.fx.reverse = true,
            "curve" => c.fx.speed_curve = Some("montage".into()),
            "scale" => {
                for (i, v) in [0.5f32, 1.5, 0.5, 1.5].iter().enumerate() {
                    c.keyframes.set(Prop::Scale, Time::from_secs_f64(20.0 + i as f64 * 3.0), *v);
                }
            }
            t => {
                c.speed = t.parse().unwrap_or(2.0);
                c.duration = Time::from_secs_f64(mb.duration.as_secs_f64() / c.speed as f64);
            }
        }
        let top = c.id;
        v2.clips.push(c);
        p.timeline.tracks = vec![v1, v2];
        p.media = vec![ma, mb.clone()];
        app.project = p;
        // proxy in parts (as in a running build): `CUTLINE_QA_PARTS` parts of 10 s finished
        if let Some(n) = std::env::var("CUTLINE_QA_PARTS").ok().and_then(|s| s.parse().ok()) {
            let want = (app.settings.proxy_h, app.project.settings.fps);
            let t = std::time::Instant::now();
            crate::proxy::test_build_parts(&mb, app.dir().join("p").join("b-540.mp4"), want, n);
            eprintln!("{n} pieces in {:.0} s", t.elapsed().as_secs_f64());
        }
        for at in [20.0, 33.0, 72.0] {
            app.playhead = Time::from_secs_f64(at);
            app.core.stop();
            let (at, rev, now) = (app.playhead, app.revision, app.core_now());
            app.core.play(at, rev, now);
            let t0 = std::time::Instant::now();
            // stream frames of the upper layer (across stream changes) and from when
            let (mut total, mut last_taken, mut first) = (0u64, 0u64, None);
            // single frames (reverse, speed curve): each new frame has a new key
            let (mut stills, mut last_key) = (0u32, None);
            while t0.elapsed().as_secs_f64() < 8.0 {
                app.receive_decoded(&ctx);
                let t = crate::playcore::Tick { now: app.core_now(), playhead: app.playhead, revision: app.revision, audio: crate::playcore::AudioIn::None, end: app.project.duration(), fps: 60.0, loop_range: None, recording: false, max_quality_level: 3 };
                app.playhead = app.core.tick(&t);
                let _ = app.core.cmds();
                app.playing = app.core.playing();
                let layers = app.layers_at(app.playhead);
                app.update_layers(&ctx, &layers, egui::vec2(1280.0, 720.0));
                let k = app.frames.get(&top).map(|f| f.0);
                if k.is_some() && k != last_key {
                    stills += 1;
                    last_key = k;
                }
                let taken = app.core.taken(lid(top));
                total += if taken >= last_taken { taken - last_taken } else { taken };
                last_taken = taken;
                if first.is_none() && total > 0 {
                    first = Some((t0.elapsed().as_secs_f64(), total));
                }
                if std::env::var_os("CUTLINE_QA_DEBUG").is_some() {
                    let el = t0.elapsed().as_secs_f64();
                    if (el * 4.0).fract() < 0.03 {
                        eprintln!("{el:.2} s pos {:.2}: top {} frames, pick {:?}, streams {:?} {}", app.playhead.as_secs_f64(), app.core.taken(lid(top)), app.proxy_picks.get(&lid(top)), app.core.streams().iter().map(|x| (x.0 & 0xffff, x.1 & 0xffff, x.2)).collect::<Vec<_>>(), app.core.sizes());
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let n = total;
            eprintln!("Speed {mode} from {at}: upper layer {n} stream frames (first {first:?}), {stills} single frames, streams {:?}", app.core.streams());
            if streamable(app.project.find_clip(top).unwrap().1) {
                let (t1, n1) = first.expect("upper layer without frame");
                assert!((n - n1) as f64 >= (8.0 - t1 - 1.0) * 20.0, "upper layer stands still: {n1} → {n}");
            } else {
                assert!(stills >= 4, "upper layer stands still: {stills} single frames in 8 s");
            }
        }
    }

    /// Scrub measurement (manual, stage 0 of the scrubbing plan): with the real app (source choice,
    /// core, dispatcher) and a UI tick every 16 ms, the playhead is dragged over 2 s of a clip at three
    /// speeds, then 60 frame steps forward and 60 back at 30 steps/s. Per run: distinct frames shown
    /// per second while moving, longest time without a new frame, time from the last move to the exact
    /// frame, single-frame decodes started and killed. Each run uses a fresh app (empty frame cache).
    /// Files: those of `preview::tests::test_media` on F: plus a 1080p60 file with 1 s GOP (generated).
    /// `cargo test --release -p cl-app --bin cutline scrub_in_app -- --ignored --nocapture --test-threads=1`
    #[test]
    #[ignore]
    fn scrub_in_app() {
        use std::sync::atomic::Ordering::Relaxed;
        use std::time::{Duration, Instant};
        if !cl_media::test_tools() {
            return;
        }
        let work = std::path::PathBuf::from(std::env::var("CARGO_TARGET_DIR").unwrap_or_else(|_| "F:/cl-target/a2".into())).join("scrub-measure");
        std::fs::create_dir_all(&work).unwrap();
        let gen = work.join("1080p60_gop1s.mp4");
        if !gen.is_file() {
            let ok = cl_media::ffmpeg_command()
                .unwrap()
                .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=60:d=12", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-g", "60", "-b:v", "12M"])
                .arg(&gen)
                .status()
                .unwrap()
                .success();
            assert!(ok);
        }
        let files: Vec<std::path::PathBuf> = [gen.to_str().unwrap(), "F:/cutline-testmedien/1080p60_gop10s.mp4", "F:/cutline-testmedien/4k60_h264_80mbit.mp4", "F:/cutline-testmedien/4k60_hevc10_50mbit.mp4"]
            .iter()
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        let only = std::env::var("CUTLINE_QA_RUN").ok();
        // clip kinds (comma list): plain, adjust (colour adjust), effect (blur), reverse, stacked (two layers)
        let kinds = std::env::var("CUTLINE_QA_CLIP").unwrap_or_else(|_| "plain".into());
        let only_file = std::env::var("CUTLINE_QA_FILE").ok();
        let only_proxy = std::env::var("CUTLINE_QA_PROXY").ok();
        println!("| file | clip | proxy | run | frames/s moving | longest gap ms | final exact ms | single decodes | killed | window decodes |");
        println!("|---|---|---|---|---|---|---|---|---|---|");
        let files: Vec<_> = files.iter().filter(|p| only_file.as_deref().is_none_or(|f| p.to_string_lossy().contains(f))).collect();
        for (kind, path) in kinds.split(',').flat_map(|k| files.iter().map(move |p| (k, p))) {
            let m = cl_media::probe(path).unwrap();
            let fps = m.fps.map_or(60.0, |f| f.as_f64());
            for proxy in [false, true] {
                if only_proxy.as_deref().is_some_and(|o| (o == "yes") != proxy) {
                    continue;
                }
                if proxy {
                    // proxy parts of the first 10 s (the measured range lies in part 0)
                    let out = work.join(format!("{}-540.mp4", path.file_stem().unwrap().to_string_lossy()));
                    crate::proxy::test_build_parts(&m, out, (540, Rational::new(60, 1)), 1);
                }
                for run in ["slow", "medium", "fast", "steps", "hold"] {
                    if only.as_deref().is_some_and(|o| o != run) {
                        continue;
                    }
                    let ctx = egui::Context::default();
                    let mut app = crate::saving::tests::test_app_with(ctx.clone());
                    app.settings.use_proxies = proxy;
                    app.settings.proxy_h = 540;
                    let mut p = Project::new("scrub");
                    p.settings.fps = Rational::new(60, 1);
                    let mut v1 = cl_core::Track::new(TrackKind::Video);
                    v1.main = true;
                    let mut c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, m.duration);
                    match kind {
                        "adjust" => (c.fx.adjust.brightness, c.fx.adjust.saturation) = (0.2, 0.3),
                        "effect" => c.fx.effects.push(cl_core::FxRef { id: "blur".into(), intensity: 0.5, params: Default::default() }),
                        "reverse" => c.fx.reverse = true,
                        _ => {}
                    }
                    let mut id = c.id;
                    v1.clips.push(c.clone());
                    p.timeline.tracks = vec![v1];
                    if kind == "stacked" {
                        // second layer above, smaller, so both are visible; measured is the top one
                        let mut top = Clip { id: ClipId::new(), ..c };
                        top.transform.scale = 0.5;
                        id = top.id;
                        let mut v2 = cl_core::Track::new(TrackKind::Video);
                        v2.clips.push(top);
                        p.timeline.tracks.push(v2);
                    }
                    p.media = vec![m.clone()];
                    app.project = p;
                    // positions per UI tick (16 ms): drag over 2 s from 3 s, or steps at 30/s
                    let start = 3.0;
                    let frame = 1.0 / fps;
                    let plan: Vec<f64> = match run {
                        "slow" => (0..=120).map(|i| start + i as f64 * frame).collect(),
                        "medium" => (0..=30).map(|i| start + i as f64 * 4.0 * frame).collect(),
                        "fast" => (0..=19).map(|i| start + 2.0 * i as f64 / 19.0).collect(),
                        // 60 single steps forward at 30/s, ending on a position not seen before
                        "steps" => (0..=60).flat_map(|i| [start + i as f64 * frame; 2]).collect(),
                        // arrow key held: 2 s forward, 2 s back, ending one frame before the start
                        _ => (0..=60).chain((-1..60).rev()).flat_map(|i| [start + i as f64 * frame; 2]).collect(),
                    };
                    let tick = |app: &mut crate::saving::tests::TestApp, at: f64| {
                        app.playhead = Time::from_secs_f64(at);
                        app.receive_decoded(&ctx);
                        let t = crate::playcore::Tick { now: app.core_now(), playhead: app.playhead, revision: app.revision, audio: crate::playcore::AudioIn::None, end: app.project.duration(), fps: 60.0, loop_range: None, recording: false, max_quality_level: 3 };
                        app.playhead = app.core.tick(&t);
                        app.playing = false;
                        let layers = app.layers_at(app.playhead);
                        app.update_layers(&ctx, &layers, egui::vec2(1280.0, 720.0));
                        app.frames.get(&id).map(|f| f.0)
                    };
                    // rest at the start position until its exact frame is there
                    let t = Instant::now();
                    while t.elapsed() < Duration::from_secs(20) {
                        if tick(&mut app, start).is_some() && !app.core.waiting() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(16));
                    }
                    let count = || crate::preview::STILL_JOBS.iter().map(|a| a.load(Relaxed)).chain([0; 3]).take(3).collect::<Vec<_>>();
                    let jobs0 = count();
                    let t0 = Instant::now();
                    let (mut last_key, mut changes, mut last_change, mut gap) = (tick(&mut app, start), 0u32, 0.0f64, 0.0f64);
                    for (i, at) in plan.iter().enumerate().skip(1) {
                        let due = Duration::from_millis(16 * i as u64);
                        if let Some(d) = due.checked_sub(t0.elapsed()) {
                            std::thread::sleep(d);
                        }
                        let k = tick(&mut app, *at);
                        let el = t0.elapsed().as_secs_f64();
                        if k != last_key {
                            changes += 1;
                            gap = gap.max(el - last_change);
                            last_change = el;
                            last_key = k;
                        }
                    }
                    let moved = t0.elapsed().as_secs_f64();
                    gap = gap.max(moved - last_change);
                    let rest = *plan.last().unwrap();
                    let t1 = Instant::now();
                    let mut final_ms = None;
                    while t1.elapsed() < Duration::from_secs(15) {
                        std::thread::sleep(Duration::from_millis(16));
                        tick(&mut app, rest);
                        if !app.core.waiting() {
                            final_ms = Some(t1.elapsed().as_millis());
                            break;
                        }
                    }
                    let jobs: Vec<usize> = count().iter().zip(&jobs0).map(|(a, b)| a - b).collect();
                    println!(
                        "| {} | {kind} | {} | {run} | {:.1} | {:.0} | {} | {} | {} | {} |",
                        path.file_name().unwrap().to_string_lossy(),
                        if proxy { "yes" } else { "no" },
                        changes as f64 / moved,
                        gap * 1e3,
                        final_ms.map_or("timeout".into(), |v| v.to_string()),
                        jobs[0],
                        jobs[1],
                        jobs[2]
                    );
                }
            }
        }
    }

    /// Review finding: during playback each UI frame checked the file per layer
    /// (`is_local`, blocking on the NAS). Now the background state `presence`
    /// decides – here "present" for a file that does not exist: stream and single frame
    /// are requested anyway, so nobody asks the file system. If it is missing per
    /// background check, nothing is requested (no open jobs).
    #[test]
    fn requests_follow_the_background_presence_check() {
        let ctx = egui::Context::default();
        let mut app = crate::saving::tests::test_app_with(ctx.clone());
        // stream jobs arrive here at once (no starter thread): the checks below need no waiting
        let (starter, jobs) = crate::preview::Starter::capture();
        app.starter = starter;
        let path = app.dir().join("does-not-exist.mp4");
        let m = MediaRef {
            id: cl_core::MediaId::new(),
            path: path.clone(),
            kind: MediaKind::Video,
            duration: Time::from_secs_f64(10.0),
            width: 64,
            height: 36,
            fps: Some(Rational::new(30, 1)),
            has_audio: false,
            audio_streams: 0,
            video_codec: Some("h264".into()),
            audio_codec: None,
            has_alpha: false,
        };
        let c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(10.0));
        let l = Layer { clip: c.clone(), t_rel: Time::ZERO, alpha: 1.0, from: None };
        let canvas = egui::vec2(64.0, 36.0);
        let ask = |app: &mut App| app.request_frame(&ctx, c.id, &c, &m, &l, canvas, None, true, true);
        // stopped: single frame only if present
        app.presence.set_all([(path.clone(), false)].into(), 1);
        ask(&mut app);
        assert!(!app.core.has_requests(), "missing file: no job");
        app.presence.set_all([(path.clone(), true)].into(), 1);
        ask(&mut app);
        assert!(app.core.has_requests(), "present per check: requested");
        // playback: stream is requested
        app.core.play(Time::ZERO, 0, 0.0);
        ask(&mut app);
        assert!(jobs.try_recv().is_ok(), "stream requested");
        app.core.invalidate();
        app.presence.set_all([(path.clone(), false)].into(), 1);
        ask(&mut app);
        assert!(jobs.try_recv().is_err(), "missing: no stream");
        // the same request once present again: the missing file alone held it back
        app.presence.set_all([(path, true)].into(), 1);
        ask(&mut app);
        assert!(jobs.try_recv().is_ok(), "present again: requested");
    }

    /// Stream from proxy parts: the job points to the part list, and the time in it is shifted by
    /// the start of the first part. The source choice is in the stream key and in the
    /// source fingerprint (a change reopens, a donor stream of another choice is not taken over).
    #[test]
    fn stream_from_parts_opens_the_list_at_the_shifted_time() {
        let mut app = crate::saving::tests::test_app();
        let ctx = egui::Context::default();
        let (starter, jobs) = crate::preview::Starter::capture();
        app.starter = starter;
        app.settings.use_proxies = true;
        let m = MediaRef {
            id: cl_core::MediaId::new(),
            path: app.dir().join("q.mp4"),
            kind: MediaKind::Video,
            duration: Time::from_secs_f64(100.0),
            width: 3840,
            height: 2160,
            fps: Some(Rational::new(30, 1)),
            has_audio: false,
            audio_streams: 0,
            video_codec: Some("h264".into()),
            audio_codec: None,
            has_alpha: false,
        };
        app.project.media.push(m.clone());
        let c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(100.0));
        let l = Layer { clip: c.clone(), t_rel: Time::from_secs_f64(12.0), alpha: 1.0, from: None };
        let want = (app.settings.proxy_h, app.project.settings.fps);
        let out = app.dir().join("q-540.mp4");
        // parts 1–3 (10–40 s) finished
        let ready: Vec<bool> = (0..10).map(|k| (1..4).contains(&k)).collect();
        crate::proxy::set_test_entry(&m.path, out.clone(), want, ready.clone(), false);
        app.playhead = Time::from_secs_f64(12.0);
        app.core.play(Time::from_secs_f64(12.0), 0, 0.0);
        let ask = |app: &mut App| app.request_frame(&ctx, c.id, &c, &m, &l, egui::vec2(64.0, 36.0), None, true, true);
        ask(&mut app);
        let parts = jobs.try_recv().expect("stream from parts requested");
        assert_eq!(parts.path, app.dir().join("q-540.parts").join("0001-0004.ffconcat"));
        assert!((parts.source_at.as_secs_f64() - 2.0).abs() < 1e-3, "source time 12 s − start of part 1 (10 s): {:?}", parts.source_at);
        ask(&mut app);
        assert!(jobs.try_recv().is_err(), "same choice: no new stream");
        // fully joined: other choice → other key, new stream from the whole file
        crate::proxy::set_test_entry(&m.path, out.clone(), want, ready, true);
        ask(&mut app);
        let full = jobs.try_recv().expect("change opens a replacement stream");
        // file from the inventory, without looking on disk (in the test it is not there at all)
        assert_eq!(full.path, out);
        assert!((full.source_at.as_secs_f64() - 12.0).abs() < 1e-3, "{:?}", full.source_at);
        assert_ne!(full.open.key, parts.open.key);
        assert_ne!(full.alias, parts.alias, "source choice in the fingerprint");
    }

    /// PL_large: clip at 0.66 s from source 53.74 s, only proxy part 5 (50–60 s) finished. 3 s before
    /// the parts end the choice switches to the original; its stream is needed only from the parts end
    /// (timeline 6.92 s), not from clock + startup of the parts stream.
    #[test]
    fn switch_to_the_original_is_needed_from_the_parts_end() {
        use crate::proxy::parts::{choose_stream, Parting, PART_SECS};
        use crate::proxy::Pick;
        let mut c = Clip::new(ClipContent::Media { media: cl_core::MediaId::new(), kind: MediaKind::Video }, Time(658_843), Time(10_423_999));
        c.source_in = Time(53_740_753);
        let pt = Parting::new(300.0, Rational::new(60, 1), PART_SECS).unwrap();
        let ready: Vec<bool> = (0..pt.count).map(|k| k == 5).collect();
        let (end, margin) = ((c.source_in + c.source_span()).as_secs_f64(), crate::proxy::parts::SWITCH_MARGIN);
        let at = |t: f64| c.source_time(Time::from_secs_f64(t)).as_secs_f64();
        let parts = choose_stream(None, &ready, &pt, at(1.7), end, margin);
        assert_eq!(parts, Pick::Parts { first: 5, end: 6 });
        assert_eq!(want_start(&c, parts, Time::from_secs_f64(1.7), None), Time::from_secs_f64(1.7));
        let orig = choose_stream(Some(parts), &ready, &pt, at(3.93), end, margin);
        assert!(matches!(orig, Pick::Original { .. }), "{orig:?}");
        let parts_end = c.start.as_secs_f64() + 60.0 - c.source_in.as_secs_f64();
        let s = want_start(&c, orig, Time::from_secs_f64(3.93), None).as_secs_f64();
        assert!((s - parts_end).abs() < 0.02, "needed from {s:.3} s, parts end at {parts_end:.3} s");
        assert_eq!(want_start(&c, orig, Time::from_secs_f64(3.93), Some(Time::from_secs_f64(9.0))), Time::from_secs_f64(9.0), "opened ahead");
    }
}

#[cfg(test)]
mod shader_tests {
    use super::*;

    #[test]
    fn short_clip_between_two_long_transitions_matches_export() {
        // 0.2 s clip with two 0.5 s transitions: both limited to 0.2 s, at the neighbour too
        let tr = |s: f64, d: f64| {
            let mut c = Clip::new(ClipContent::Text(Default::default()), Time::from_secs_f64(s), Time::from_secs_f64(d));
            c.transition_out = Some(cl_core::TransitionRef { id: "fade".into(), duration: Time::from_secs_f64(0.5) });
            c
        };
        let clips = [tr(0.0, 2.0), tr(2.0, 0.2), tr(2.2, 2.0)];
        let span = |i: usize| transition_spans(&clips, i, &clips[i]);
        assert_eq!(span(0), (None, Some(0.2)));
        assert_eq!(span(1), (Some(0.2), Some(0.2)));
        assert_eq!(span(2), (Some(0.2), None));
        // half transitions together reach at most across the whole length of the short clip
        let (a, b) = span(1);
        assert!(a.unwrap() / 2.0 + b.unwrap() / 2.0 <= 0.2 + 1e-9);
    }

    #[test]
    fn speed_labels_are_short_and_local() {
        let _g = crate::paths::test_lock();
        cl_i18n::set_ui_lang(cl_i18n::Lang::De);
        assert_eq!(SPEEDS.map(speed_label), ["0,25×", "0,5×", "0,75×", "1×", "1,25×", "1,5×", "2×"]);
        cl_i18n::set_ui_lang(cl_i18n::Lang::En);
        assert_eq!(speed_label(0.25), "0.25×");
    }

    /// Reverse window only when playing forwards a video running in reverse from the
    /// original without effect graph; pause/stepping/scrubbing, proxy and effects as before.
    #[test]
    fn reverse_window_only_while_playing_a_plain_reversed_original() {
        let m = MediaRef {
            id: cl_core::MediaId::new(),
            path: "a.mp4".into(),
            kind: MediaKind::Video,
            duration: Time::from_secs_f64(10.0),
            width: 64,
            height: 36,
            fps: Some(Rational::new(30, 1)),
            has_audio: false,
            audio_streams: 0,
            video_codec: None,
            audio_codec: None,
            has_alpha: false,
        };
        let mut c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(10.0));
        let p = Rational::new(60, 1);
        assert_eq!(reverse_window(&c, &m, true, true, true, p), None, "clip running forwards");
        c.fx.reverse = true;
        assert_eq!(reverse_window(&c, &m, true, true, true, p), Some(Rational::new(30, 1)), "source rate");
        assert_eq!(reverse_window(&c, &m, true, true, false, p), None, "stopped, paused, scrubbing");
        assert_eq!(reverse_window(&c, &m, false, true, true, p), None, "Proxy");
        assert_eq!(reverse_window(&c, &m, true, false, true, p), None, "effect graph");
        let m2 = MediaRef { fps: None, ..m.clone() };
        assert_eq!(reverse_window(&c, &m2, true, true, true, p), Some(p), "without source rate: project rate");
        let uhd = MediaRef { width: 3840, height: 2160, ..m.clone() };
        assert_eq!(reverse_window(&c, &uhd, true, true, true, p), None, "above 1080p: single frames");
        let img = Clip { content: ClipContent::Media { media: m.id, kind: MediaKind::Image }, ..c };
        assert_eq!(reverse_window(&img, &m, true, true, true, p), None, "image");
    }

    /// Bug (0.27.0): after a compound's new render (and after undo) the preview showed the old
    /// render's frame: the clip's timing stays, only its file changes. Relink and replace likewise.
    #[test]
    fn a_new_media_file_gives_new_frame_and_stream_keys() {
        let m = MediaRef {
            id: cl_core::MediaId::new(),
            path: "render-a.mov".into(),
            kind: MediaKind::Video,
            duration: Time::from_secs_f64(3.0),
            width: 64,
            height: 36,
            fps: Some(Rational::new(30, 1)),
            has_audio: false,
            audio_streams: 0,
            video_codec: None,
            audio_codec: None,
            has_alpha: false,
        };
        let c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, m.duration);
        let fps = Rational::new(30, 1);
        let key = |m: &MediaRef| App::frame_key(c.id, &c, m, Time::from_secs_f64(1.0), 64, 36, Time::from_secs_f64(1.0), false, fx_hash_of(&c), fps);
        let renewed = MediaRef { path: "render-b.mov".into(), ..m.clone() };
        assert_ne!(key(&m), key(&renewed), "same clip, same media id, other file");
        assert_eq!(key(&m), key(&m.clone()), "same file keeps the key");
        let alias = |m: &MediaRef| stream_alias(&c, m, (64, 36), fps, 0);
        assert_ne!(alias(&m), alias(&renewed), "a running stream on the old file is not reused");
    }

    /// Preroll: Play takes the stream opened ahead only for exactly the same request
    #[test]
    fn preroll_only_fits_the_same_request() {
        let spec = PrerollSpec { id: 7, key: 42, alias: 9, at: Time::from_secs_f64(5.0), revision: 3 };
        let o = crate::playcore::Open { id: 7, key: 42, at: Time::from_secs_f64(5.0), gen: 0, seq: 1 };
        assert!(preroll_fits(&spec, &o, 9, 3));
        assert!(!preroll_fits(&spec, &crate::playcore::Open { at: Time::from_secs_f64(5.5), ..o }, 9, 3), "other place");
        assert!(!preroll_fits(&spec, &o, 9, 4), "edited");
        assert!(!preroll_fits(&spec, &crate::playcore::Open { key: 43, ..o }, 9, 3), "quality, size, effects, source");
        assert!(!preroll_fits(&spec, &crate::playcore::Open { id: 8, ..o }, 9, 3), "other layer");
        assert!(!preroll_fits(&spec, &o, 10, 3), "other source");
    }

    /// Which effect graphs the scrub window may run (real graphs from `cl_fx::preview_graph`): spatial
    /// ones yes; time expressions, per-frame noise, frame mixing, stabilise, denoise, deflicker and
    /// censor areas need single frames.
    #[test]
    fn a_held_arrow_key_is_no_rest() {
        let (a, b) = (Time::from_secs_f64(1.0), Time::from_secs_f64(1.0 + 1.0 / 30.0));
        assert!(playhead_rests(Some(a), a, false), "stood still, no key");
        // a step to a new place, although it may show the same source frame
        assert!(!playhead_rests(Some(a), b, false));
        // between two repeats of a held key the playhead stands, but the next step is coming
        assert!(!playhead_rests(Some(a), a, true));
        assert!(!playhead_rests(None, a, false), "first tick");
    }

    #[test]
    fn scrub_window_runs_only_frame_independent_graphs() {
        let base = Clip::new(ClipContent::Media { media: MediaId::new(), kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(10.0));
        let fx = |id: &str| cl_core::FxRef { id: id.into(), intensity: 0.7, params: Default::default() };
        let ok = |f: &dyn Fn(&mut Clip)| {
            let mut c = base.clone();
            f(&mut c);
            let g = cl_fx::preview_graph(&c, 64, 36, 2.5, None, None);
            scrub_graph_ok(&c, g.as_deref())
        };
        assert!(ok(&|_| {}), "plain clip");
        assert!(ok(&|c| (c.fx.adjust.brightness, c.fx.adjust.saturation, c.fx.adjust.hue) = (0.2, 0.3, 20.0)), "colour adjust");
        assert!(ok(&|c| c.fx.effects.push(fx("blur"))), "blur");
        assert!(ok(&|c| c.fx.effects.push(fx("sepia"))), "sepia");
        assert!(ok(&|c| c.fx.mask = Some(cl_core::Mask::new(cl_core::MaskShape::Circle))), "mask");
        assert!(ok(&|c| c.fx.flip_h = true), "flip");
        assert!(ok(&|c| c.fx.reverse = true), "reverse alone has no graph");
        for id in ["grain", "shake", "zoom-pulse", "motion-blur", "echo", "glitch", "strobe", "flash", "old-film", "warm-leak", "vhs"] {
            assert!(!ok(&|c| c.fx.effects.push(fx(id))), "{id}");
        }
        assert!(!ok(&|c| c.fx.adjust.grain = 0.5), "grain adjust");
        assert!(!ok(&|c| c.fx.stabilize = 0.5), "stabilise");
        assert!(!ok(&|c| c.fx.denoise = 0.5), "denoise");
        assert!(!ok(&|c| c.fx.deflicker = true), "deflicker");
        assert!(!ok(&|c| c.fx.censor.push(Default::default())), "censor");
        // names and labels are no time variables
        assert!(crate::preview::window_graph_ok("[0:v]drawbox=x=0:y=0:w=iw:h=ih:color=black:t=fill[in];[in]null[out]"));
        assert!(!crate::preview::window_graph_ok("[0:v]crop=10:10:x='t*5'[out]"));
    }

    #[test]
    fn still_seek_never_lands_behind_the_last_frame() {
        let fps = Rational { num: 25, den: 1 };
        let end = Time::from_millis(6400);
        // before: 6.38 s (end − 20 ms) rounded to the grid = 6.40 s → no frame
        let t = still_seek(Time::from_millis(6390), Time::ZERO, end, fps);
        assert!(t > Time::from_millis(6320) && t <= Time::from_millis(6360), "{t:?}");
        // in the middle of the clip unchanged on the grid
        assert_eq!(still_seek(Time::from_millis(1013), Time::ZERO, end, fps), Time::from_millis(1000));
        // never before the source start
        assert_eq!(still_seek(Time::ZERO, Time::from_millis(6390), end, fps), Time::from_millis(6390));
    }

    #[test]
    fn progress_is_centered_on_the_cut() {
        assert_eq!(transition_progress(0.69, 1.0, 0.6), None);
        assert_eq!(transition_progress(0.7, 1.0, 0.6), Some(0.0));
        assert!((transition_progress(1.0, 1.0, 0.6).unwrap() - 0.5).abs() < 1e-6);
        assert_eq!(transition_progress(1.3, 1.0, 0.6), None);
        assert_eq!(transition_progress(1.0, 1.0, 0.0), None);
    }

    #[test]
    fn transition_layers_are_placed_like_on_screen() {
        let id = Evaluated { x: 0.0, y: 0.0, scale: 1.0, rotation_deg: 0.0, opacity: 1.0, volume_db: 0.0, crop: Crop::default() };
        let frame = |w: u32, h: u32, a: u8| cl_media::RgbaFrame { width: w, height: h, data: [255, 0, 0, a].repeat((w * h) as usize) };
        let alpha = |img: &[u8], cw: u32, x: u32, y: u32| img[((y * cw + x) * 4 + 3) as usize];
        // unchanged: fills the area
        let full = place_on_canvas(&frame(16, 9, 255), &id, 32, 18, 1920.0, 1080.0);
        assert!(full.chunks_exact(4).all(|p| p == [255, 0, 0, 255]));
        // landscape in a portrait project, enlarged to frame height (K2_short): fills too
        let cover = place_on_canvas(&frame(16, 9, 255), &Evaluated { scale: 3.1605, ..id }, 18, 32, 1080.0, 1920.0);
        assert!(cover.chunks_exact(4).all(|p| p[3] == 255));
        // without enlargement: only a strip in the middle, empty above and below
        let strip = place_on_canvas(&frame(16, 9, 255), &id, 18, 32, 1080.0, 1920.0);
        assert_eq!((alpha(&strip, 18, 9, 16), alpha(&strip, 18, 9, 1)), (255, 0));
        // shrunk and moved right: empty on the left, picture on the right
        let moved = place_on_canvas(&frame(16, 9, 255), &Evaluated { scale: 0.5, x: 480.0, ..id }, 32, 18, 1920.0, 1080.0);
        assert_eq!((alpha(&moved, 32, 4, 9), alpha(&moved, 32, 24, 9)), (0, 255));
        // opacity and mask (alpha in the clip frame) are kept
        let faded = place_on_canvas(&frame(16, 9, 255), &Evaluated { opacity: 0.5, ..id }, 32, 18, 1920.0, 1080.0);
        assert_eq!(alpha(&faded, 32, 16, 9), 128);
        // outside the mask the colour is black too (as in the export): otherwise when blending
        // (pixelate in N_tr) the picture showed through without mask
        let masked = place_on_canvas(&frame(16, 9, 0), &id, 32, 18, 1920.0, 1080.0);
        assert!(masked.iter().all(|&v| v == 0));
        let half = place_on_canvas(&frame(16, 9, 128), &id, 32, 18, 1920.0, 1080.0);
        assert_eq!(&half[..4], &[128, 0, 0, 128]);
        // rotated 90°: the landscape stands upright, empty left and right
        let turned = place_on_canvas(&frame(16, 9, 255), &Evaluated { rotation_deg: 90.0, ..id }, 32, 18, 1920.0, 1080.0);
        assert_eq!((alpha(&turned, 32, 16, 1), alpha(&turned, 32, 2, 9)), (255, 0));
    }
}

/// Preview still without a window: the same steps as the player when stopped (layers,
/// decode size, single frame with effect chain, effect elements, blending of transitions), only
/// the composing of the layers on the CPU instead of in egui. Text is left out.
#[cfg(test)]
pub(crate) mod still {
    use super::*;

    fn over(dst: &mut [u8], src: &[u8], k: f32) {
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            let a = s[3] as f32 / 255.0 * k;
            for c in 0..3 {
                d[c] = (s[c] as f32 * a + d[c] as f32 * (1.0 - a)).round() as u8;
            }
        }
    }

    fn decode(project: &Project, c: &Clip, t_rel: Time, cw: u32, ch: u32) -> Option<cl_media::RgbaFrame> {
        let ClipContent::Media { media, .. } = &c.content else { return None };
        let m = project.media(*media)?;
        let (w, h) = decode_size(c, m, egui::vec2(cw as f32, ch as f32), 1.0);
        let lut = c.fx.lut.as_deref().filter(|p| std::path::Path::new(p).is_file()).map(cl_media::escape_path);
        let graph = cl_fx::preview_graph(c, w, h, t_rel.as_secs_f64(), None, lut);
        let src = still_src(c, m, t_rel, project.settings.fps);
        cl_media::decode_frame_fx(&m.path, src, w, h, graph.as_deref()).ok()
    }

    /// RGBA `cw`×`ch` of the project at time `t` on black.
    pub(crate) fn render(project: &Project, t: Time, cw: u32, ch: u32) -> Vec<u8> {
        let (pw, ph) = (project.settings.width.max(2) as f32, project.settings.height.max(2) as f32);
        let layers = layers_in(project, None, t);
        let pairs = mix_pairs(project, &layers, t);
        let mut out = [0u8, 0, 0, 255].repeat((cw * ch) as usize);
        for (i, l) in layers.iter().enumerate() {
            if pairs.iter().any(|p| p.1 == i) || !matches!(l.clip.content, ClipContent::Media { .. }) {
                continue;
            }
            let pair = pairs.iter().find(|p| p.0 == i);
            // the clip itself, then the versions with the effect elements on top (with their strength)
            let mut versions = vec![(None, 1.0)];
            for e in fx_elements_over(project, l.clip.id).into_iter().filter(|e| e.contains(t)) {
                versions.push((Some(e.clone()), 0.0));
            }
            // blended frame with the unmasked elements included (as in the player); otherwise on top
            let mut base: Option<Vec<u8>> = None;
            for (e, _) in versions {
                let with = |c: &Clip| match &e {
                    Some(e) => fx_version(c, e, t),
                    None => Some((c.clone(), 1.0)),
                };
                let Some((ca, k)) = with(&l.clip) else { continue };
                let Some(fa) = decode(project, &ca, l.t_rel, cw, ch) else { continue };
                let ea = l.clip.eval_at(l.t_rel, pw, ph);
                let img = match pair {
                    Some(&(_, bi, ref plan, p)) => {
                        let b = &layers[bi];
                        let Some((cb, _)) = with(&b.clip) else { continue };
                        let Some(fb) = decode(project, &cb, b.t_rel, cw, ch) else { continue };
                        let eb = b.clip.eval_at(b.t_rel, pw, ph);
                        let Some(m) = mix_layers(plan, (&fa, &ea), (&fb, &eb), (cw, ch), (pw, ph), p) else { continue };
                        m
                    }
                    None => place_on_canvas(&fa, &Evaluated { opacity: ea.opacity * l.alpha, ..ea }, cw, ch, pw, ph),
                };
                match (&mut base, pair, e.as_ref().map(|e| e.fx.mask.is_none())) {
                    (None, Some(_), None) => base = Some(img),
                    (Some(b), Some(_), Some(true)) => fold_fx(b, &img, k),
                    // shortcut: masked elements laid on top without mask (the player draws the shape)
                    _ => over(&mut out, &img, k),
                }
            }
            if let Some(b) = base {
                over(&mut out, &b, 1.0);
            }
        }
        out
    }

    /// Preview = export for transparent videos: the still (decode path of the stopped player)
    /// shows what is below (black here) in the transparent corner, also with a colour adjustment.
    #[test]
    fn transparent_video_stays_transparent_in_preview() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for f in cl_media::write_alpha_samples(dir.path()) {
            let m = cl_media::probe(&f).unwrap();
            for brightness in [0.0, 0.2] {
                let mut p = Project::new("Alpha");
                (p.settings.width, p.settings.height) = (64, 36);
                p.settings.fps = Rational { num: 25, den: 1 };
                let mut t = Track::new(TrackKind::Video);
                let mut c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(1.0));
                c.fx.adjust.brightness = brightness;
                t.clips.push(c);
                p.media = vec![m.clone()];
                p.timeline.tracks.push(t);
                let img = render(&p, Time::from_secs_f64(0.2), 64, 36);
                let px = |x: usize, y: usize| [img[(y * 64 + x) * 4], img[(y * 64 + x) * 4 + 1], img[(y * 64 + x) * 4 + 2]];
                let name = f.file_name().unwrap().to_string_lossy();
                assert!(px(4, 4).iter().all(|v| *v < 40), "{name} brightness {brightness}: corner shows the black below, got {:?}", px(4, 4));
                assert!(px(48, 27)[0] > 170 && px(48, 27)[1] > 170, "{name} brightness {brightness}: yellow box, got {:?}", px(48, 27));
            }
        }
    }

    /// Reproduce by hand: `CUTLINE_STILL="<project>;<sec>[,<sec>…];<output folder>"`.
    /// Tool, not a check: writes still images of a project; needs `CUTLINE_STILL`.
    /// `CUTLINE_STILL=… cargo test --release -p cl-app --bin cutline still_from_env -- --ignored`
    #[test]
    #[ignore]
    fn still_from_env() {
        let v = std::env::var("CUTLINE_STILL").expect("CUTLINE_STILL not set");
        let parts: Vec<&str> = v.split(';').collect();
        let project = Project::from_json(&std::fs::read_to_string(parts[0]).unwrap()).unwrap();
        let _g = crate::paths::test_lock();
        let reg = cl_plugin::Registry::scan([std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins"))]);
        cl_fx::catalog::load_packs(crate::contents::catalog_packs(&reg, "de"));
        let (cw, ch) = (640, 360);
        for t in parts[1].split(',') {
            let img = render(&project, Time::from_secs_f64(t.parse().unwrap()), cw, ch);
            let out = std::path::Path::new(parts[2]).join(format!("still_{t}.png"));
            image::save_buffer(&out, &img, cw, ch, image::ExtendedColorType::Rgba8).unwrap();
        }
    }
}

/// Preview transitions against the export (N_tr: cube, pixelate with mask, circle open).
#[cfg(test)]
mod transition_tests {
    use super::*;
    use std::path::Path;

    /// Replaces the global pack catalog: keep the returned test lock while using it (`App::new` replaces it too)
    #[must_use]
    fn load_shipped_packs() -> std::sync::MutexGuard<'static, ()> {
        let g = crate::paths::test_lock();
        let reg = cl_plugin::Registry::scan([Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins"))]);
        cl_fx::catalog::load_packs(crate::contents::catalog_packs(&reg, "de"));
        g
    }

    fn media(dir: &Path, name: &str, src: &str) -> MediaRef {
        let path = dir.join(name);
        let st = cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-y", "-threads", "2", "-f", "lavfi", "-i"])
            .arg(format!("{src}=size=320x180:rate=30:duration=2"))
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(st.success());
        cl_media::probe(&path).unwrap()
    }

    /// 320×180, 30 fps: A (0–1.5 s) → B (1.5–3 s), transition `tr` over 0.6 s (window 1.2–1.8 s);
    /// `mask_b`: B with circle mask; `filter`: filter element over both.
    fn project(dir: &Path, tr: &str, mask_b: bool, filter: Option<&str>) -> Project {
        let a = media(dir, "a.mp4", "testsrc2");
        let b = media(dir, "b.mp4", "smptebars");
        let mut p = Project::new("Transition");
        (p.settings.width, p.settings.height) = (320, 180);
        p.settings.fps = Rational { num: 30, den: 1 };
        let mut t = Track::new(TrackKind::Video);
        for (i, m) in [&a, &b].into_iter().enumerate() {
            let mut c = Clip::new(
                ClipContent::Media { media: m.id, kind: MediaKind::Video },
                Time::from_secs_f64(1.5 * i as f64),
                Time::from_secs_f64(1.5),
            );
            if i == 0 {
                c.transition_out = Some(TransitionRef { id: tr.into(), duration: Time::from_secs_f64(0.6) });
            } else if mask_b {
                c.fx.mask = Some(Mask::new(MaskShape::Circle));
            }
            t.clips.push(c);
        }
        p.media = vec![a, b];
        p.timeline.tracks.push(t);
        if let Some(f) = filter {
            let mut ft = Track::new(TrackKind::Filter);
            ft.clips.push(Clip::new(ClipContent::Filter(FxRef::new(f)), Time::from_secs_f64(1.0), Time::from_secs_f64(1.0)));
            p.timeline.tracks.push(ft);
        }
        p
    }

    /// Frame `n` of the export (frame-exact)
    fn export_frame(p: &Project, dir: &Path, n: usize) -> Vec<u8> {
        let out = dir.join("out.mp4");
        let job = cl_export::build(p, &cl_export::ExportSettings::from_project(p), &|_| None, &out).unwrap();
        cl_export::run(&job, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)), |_| {}).unwrap();
        let o = cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-threads", "2", "-i"])
            .arg(&out)
            .args(["-vf", &format!("select=eq(n\\,{n})"), "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .output()
            .unwrap();
        assert_eq!(o.stdout.len(), 320 * 180 * 4);
        o.stdout
    }

    /// Mean deviation of the colours in 16×16 blocks (encoding and shifted pixel blocks
    /// average out, shape and brightness do not)
    fn block_diff(a: &[u8], b: &[u8]) -> f64 {
        let (w, h, s) = (320usize, 180usize, 16usize);
        let mean = |img: &[u8], bx: usize, by: usize, c: usize| {
            let mut sum = 0u32;
            for y in by * s..((by + 1) * s).min(h) {
                for x in bx * s..(bx + 1) * s {
                    sum += img[(y * w + x) * 4 + c] as u32;
                }
            }
            sum as f64 / (s * s.min(h - by * s)) as f64
        };
        let (mut d, mut n) = (0.0, 0.0);
        for by in 0..h.div_ceil(s) {
            for bx in 0..w / s {
                for c in 0..3 {
                    d += (mean(a, bx, by, c) - mean(b, bx, by, c)).abs();
                    n += 1.0;
                }
            }
        }
        d / n
    }

    fn still_vs_export(tr: &str, mask_b: bool, filter: Option<&str>, t: f64) -> f64 {
        let dir = tempfile::tempdir().unwrap();
        let p = project(dir.path(), tr, mask_b, filter);
        let ex = export_frame(&p, dir.path(), (t * 30.0).round() as usize);
        let pv = still::render(&p, Time::from_secs_f64(t), 320, 180);
        if let Ok(d) = std::env::var("CUTLINE_STILL_DEBUG") {
            let (d, tr) = (Path::new(&d), tr.replace('/', "_"));
            image::save_buffer(d.join(format!("t_{tr}_pv.png")), &pv, 320, 180, image::ExtendedColorType::Rgba8).unwrap();
            image::save_buffer(d.join(format!("t_{tr}_ex.png")), &ex, 320, 180, image::ExtendedColorType::Rgba8).unwrap();
        }
        let d = block_diff(&pv, &ex);
        eprintln!("{tr} at {t} s: deviation preview/export {d:.2}");
        d
    }

    /// Pixelate with masked clip B (N_tr 32:13): outside the mask A turns to black as in the export,
    /// instead of B showing through without mask.
    #[test]
    fn masked_clip_pixelize_matches_export() {
        if !cl_media::test_tools() {
            return;
        }
        let d = still_vs_export("pixelize", true, None, 1.6);
        assert!(d < 8.0, "preview differs from the export: {d:.1}");
    }

    /// Crop (moved, shrunk, rotated) alone and in a blended transition with
    /// a different crop on B: preview like export.
    #[test]
    fn crop_matches_export() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = project(dir.path(), "circleopen", false, None);
        let clips = &mut p.timeline.tracks[0].clips;
        clips[0].crop = Crop { left: 0.3, right: 0.0, top: 0.2, bottom: 0.1 };
        clips[0].transform = Transform { x: 30.0, y: -10.0, scale: 0.7, rotation_deg: 20.0 };
        clips[1].crop = Crop { left: 0.0, right: 0.25, top: 0.0, bottom: 0.3 };
        for t in [0.5f64, 1.5, 2.5] {
            let ex = export_frame(&p, dir.path(), (t * 30.0).round() as usize);
            let pv = still::render(&p, Time::from_secs_f64(t), 320, 180);
            let d = block_diff(&pv, &ex);
            assert!(d < 8.0, "crop at {t} s: preview differs from the export: {d:.1}");
            // without crop in the preview it would be clearly different (checks that the test bites)
            let mut q = p.clone();
            q.timeline.tracks[0].clips.iter_mut().for_each(|c| c.crop = Crop::default());
            let d0 = block_diff(&still::render(&q, Time::from_secs_f64(t), 320, 180), &ex);
            assert!(d0 > 2.0 * d.max(2.0), "at {t} s: without crop {d0:.1}, with {d:.1}");
        }
    }

    /// Split screen from the layout action (crop + transform of two tracks): preview like export.
    #[test]
    fn splitscreen_matches_export() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = project(dir.path(), "fade", false, None);
        // B on its own track above A, both from 0
        let mut b = p.timeline.tracks[0].clips.pop().unwrap();
        p.timeline.tracks[0].clips[0].transition_out = None;
        b.start = Time::ZERO;
        let mut t = Track::new(TrackKind::Video);
        t.clips.push(b);
        p.timeline.tracks.push(t);
        let before = p.clone();
        let sizes: Vec<(f32, f32)> = p.media.iter().map(|m| (m.width as f32, m.height as f32)).collect();
        let geo = crate::arrange::arrange(320.0, 180.0, &sizes, crate::arrange::Arrange::Side);
        for (t, (tf, k)) in p.timeline.tracks.iter_mut().zip(geo) {
            (t.clips[0].transform, t.clips[0].crop) = (tf, k);
        }
        let ex = export_frame(&p, dir.path(), 15);
        let at = Time::from_secs_f64(0.5);
        let d = block_diff(&still::render(&p, at, 320, 180), &ex);
        assert!(d < 8.0, "split screen: preview differs from the export: {d:.1}");
        let d0 = block_diff(&still::render(&before, at, 320, 180), &ex);
        assert!(d0 > 2.0 * d.max(2.0), "without layout {d0:.1}, with {d:.1}");
    }

    /// Circle open under a filter element (N_tr 26:50): blended like the export (element on
    /// the finished transition), not cross-faded.
    #[test]
    fn circleopen_under_filter_matches_export() {
        if !cl_media::test_tools() {
            return;
        }
        let d = still_vs_export("circleopen", false, Some("noir"), 1.5);
        assert!(d < 8.0, "preview differs from the export: {d:.1}");
    }

    /// Cube (package shader) after a masked clip under a filter element (N_tr 37:90).
    #[test]
    fn shader_transition_under_filter_matches_export() {
        if !cl_media::test_tools() {
            return;
        }
        if cl_gpu::gpu().is_none() {
            eprintln!("skipped (no GPU): shader_transition_under_filter_matches_export");
            return;
        }
        let _packs = load_shipped_packs();
        let d = still_vs_export("cutline.transitions/cube", false, Some("noir"), 1.5);
        assert!(d < 8.0, "preview differs from the export: {d:.1}");
    }

    /// Decision "blend or cross-fade": an effect/filter element over the transition is
    /// no longer a reason to cross-fade (before: cube and circle open were missing in N_tr).
    /// Only built-in transitions: `transition_plan` resolves them before looking at the loaded packs,
    /// so the global catalog does not matter here.
    #[test]
    fn elements_above_do_not_force_a_crossfade() {
        let clip = |s: f64, tr: Option<&str>| {
            let mut c = Clip::new(
                ClipContent::Media { media: MediaId::new(), kind: MediaKind::Video },
                Time::from_secs_f64(s),
                Time::from_secs_f64(1.5),
            );
            c.transition_out = tr.map(|id| TransitionRef { id: id.into(), duration: Time::from_secs_f64(0.6) });
            c
        };
        let make = |tr: &str, filter: bool| {
            let mut p = Project::new("x");
            let mut t = Track::new(TrackKind::Video);
            t.clips = vec![clip(0.0, Some(tr)), clip(1.5, None)];
            p.timeline.tracks.push(t);
            if filter {
                let mut ft = Track::new(TrackKind::Filter);
                ft.clips.push(Clip::new(ClipContent::Filter(FxRef::new("noir")), Time::from_secs_f64(1.0), Time::from_secs_f64(1.0)));
                p.timeline.tracks.push(ft);
            }
            p
        };
        let at = Time::from_secs_f64(1.5);
        let pairs = |p: &Project| mix_pairs(p, &layers_in(p, None, at), at).into_iter().map(|x| (x.0, x.1, x.3)).collect::<Vec<_>>();
        for tr in ["circleopen", "pixelize", "fade"] {
            assert_eq!(pairs(&make(tr, true)), vec![(0, 1, 0.5)], "{tr} with filter on top");
        }
        assert_eq!(pairs(&make("circleopen", false)), vec![(0, 1, 0.5)]);
        // plain cross-fade without element: stays the (exact) cross-fade of the display
        assert!(pairs(&make("fade", false)).is_empty());
        // nothing outside the window
        let p = make("circleopen", true);
        assert!(mix_pairs(&p, &layers_in(&p, None, Time::from_secs_f64(1.1)), Time::from_secs_f64(1.1)).is_empty());
    }

    /// If a frame is missing when advancing, the last blended frame of the same transition stays;
    /// too slow during playback holds per transition until paused, a fast frame does
    /// not switch back.
    #[test]
    fn missing_frames_hold_and_slow_sticks_per_transition() {
        let ctx = egui::Context::default();
        let (a, b, c) = (ClipId::new(), ClipId::new(), ClipId::new());
        let mut sp = ShaderPreview::default();
        assert_eq!(sp.step((a, b), false), Step::Skip);
        assert_eq!(sp.step((a, b), true), Step::Mix);
        sp.tex = Some(ctx.load_texture("t", egui::ColorImage::new([1, 1], Color32::BLACK), Default::default()));
        sp.shown = Some((a, b));
        assert_eq!(sp.step((a, b), false), Step::Hold);
        assert_eq!(sp.step((b, c), false), Step::Skip, "other transition: not the old frame");
        let iv = 1.0 / 30.0;
        // a first slow frame (e.g. pipeline) alone does not switch
        sp.note_time((a, b), 0.2, iv);
        assert_eq!(sp.step((a, b), true), Step::Mix);
        sp.note_time((a, b), 0.01, iv);
        sp.note_time((a, b), 0.2, iv);
        assert_eq!(sp.step((a, b), true), Step::Skip);
        sp.note_time((a, b), 0.01, iv);
        assert_eq!(sp.step((a, b), true), Step::Skip, "stays until paused");
        // the next transition starts afresh
        sp.note_time((b, c), 0.2, iv);
        assert_eq!(sp.step((b, c), true), Step::Mix);
    }

    /// The assembly of `run_mix`: which frame pair becomes the base image, unmasked elements folded into
    /// it at their opacity, masked ones as their own frames with their sets. The pixel math itself
    /// (`mix_layers`, `fold_fx`) is used for the expectation and checked against the export by the
    /// `*_matches_export` tests.
    #[test]
    fn background_mix_folds_unmasked_elements_and_keeps_masked_ones_apart() {
        let ev = Evaluated { x: 0.0, y: 0.0, scale: 1.0, rotation_deg: 0.0, opacity: 1.0, volume_db: 0.0, crop: Crop::default() };
        let f = |v: u8| std::sync::Arc::new(cl_media::RgbaFrame { width: 32, height: 18, data: [v, 255 - v, 90, 255].repeat(32 * 18) });
        // built-in: independent of the global pack catalog
        let plan = cl_fx::catalog::transition_plan_in(&[], "circleopen");
        let mask = Mask::new(MaskShape::Circle);
        let job = MixJob {
            id: 7,
            pair: (ClipId::new(), ClipId::new()),
            plan: plan.clone(),
            frames: vec![(f(10), f(200)), (f(60), f(120)), (f(250), f(5))],
            sets: vec![(None, 0.5), (Some(mask), 0.8)],
            ev: (ev, ev),
            size: (32, 18),
            proj: (1920.0, 1080.0),
            p: 0.4,
        };
        let d = run_mix(job);
        assert_eq!((d.id, d.images.len(), d.masked.len()), (7, 2, 1));
        let mix = |a: u8, b: u8| mix_layers(&plan, (&f(a), &ev), (&f(b), &ev), (32, 18), (1920.0, 1080.0), 0.4).unwrap();
        let mut base = mix(10, 200);
        fold_fx(&mut base, &mix(60, 120), 0.5);
        assert_eq!(d.images[0], egui::ColorImage::from_rgba_unmultiplied([32, 18], &base));
        assert_eq!(d.images[1], egui::ColorImage::from_rgba_unmultiplied([32, 18], &mix(250, 5)));
        assert_eq!(d.masked[0], (Some(mask), 0.8));
    }

    #[test]
    fn mix_area_is_limited_while_playing() {
        let px = egui::vec2(2560.0, 1440.0);
        assert_eq!(mix_size(1920.0, 1080.0, px, false), (1920, 1080));
        assert_eq!(mix_size(1920.0, 1080.0, px, true), (960, 540));
        assert_eq!(mix_size(1080.0, 1920.0, egui::vec2(400.0, 700.0), true), (394, 700));
    }

    /// Time per blended frame (1080p project), needs nothing else: `cargo test --release -p cl-app mix_time -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn mix_time() {
        let _packs = load_shipped_packs();
        let ev = Evaluated { x: 0.0, y: 0.0, scale: 1.0, rotation_deg: 0.0, opacity: 1.0, volume_db: 0.0, crop: Crop::default() };
        for (cw, ch) in [(1920, 1080), (1600, 900), (1280, 720), (960, 540)] {
            let f = |v: u8| cl_media::RgbaFrame { width: cw, height: ch, data: [v, 255 - v, 90, 255].repeat((cw * ch) as usize) };
            let (fa, fb) = (f(30), f(200));
            let t0 = std::time::Instant::now();
            for _ in 0..5 {
                place_on_canvas(&fa, &ev, cw, ch, 1920.0, 1080.0);
            }
            eprintln!("{cw}x{ch} Ebene setzen: {:.1} ms", t0.elapsed().as_secs_f64() * 1e3 / 5.0);
            for id in ["circleopen", "pixelize", "cutline.transitions/cube"] {
                let plan = cl_fx::catalog::transition_plan(id);
                let t0 = std::time::Instant::now();
                mix_layers(&plan, (&fa, &ev), (&fb, &ev), (cw, ch), (1920.0, 1080.0), 0.4);
                let first = t0.elapsed();
                let t0 = std::time::Instant::now();
                for i in 0..5 {
                    mix_layers(&plan, (&fa, &ev), (&fb, &ev), (cw, ch), (1920.0, 1080.0), 0.5 + i as f32 * 0.01);
                }
                eprintln!("{cw}×{ch} {id}: erstes {:.1} ms, danach {:.1} ms", first.as_secs_f64() * 1e3, t0.elapsed().as_secs_f64() * 1e3 / 5.0);
            }
        }
    }

    /// Position of the yellow area (middle, left and right edge) relative to the text width in
    /// the preview: the same drawing as in the player, evaluated on the glyphs
    fn karaoke_preview(app: &App, st: &TextStyle, dur: Time, t: f64) -> (f32, f32, f32) {
        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput::default());
        let painter = egui::Painter::new(ctx.clone(), egui::LayerId::background(), Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 180.0)));
        app.draw_text(&painter, st, pos2(160.0, 90.0), 1.0, 0.0, 1.0, 320.0, st.karaoke_lit(dur, Time::from_secs_f64(t)));
        let out = ctx.end_pass();
        let hi = st.karaoke.as_ref().unwrap().color;
        let hi = Color32::from_rgba_unmultiplied(hi[0], hi[1], hi[2], hi[3]);
        let (mut all, mut lit) = ((f32::MAX, f32::MIN), (f32::MAX, f32::MIN));
        for s in &out.shapes {
            let egui::Shape::Text(ts) = &s.shape else { continue };
            // shadow copies are translucent, the text is not
            if ts.galley.job.sections[0].format.color.a() < 255 {
                continue;
            }
            for g in ts.galley.rows.iter().flat_map(|r| r.glyphs.iter()).filter(|g| !g.chr.is_whitespace()) {
                let (x0, x1) = (ts.pos.x + g.pos.x, ts.pos.x + g.pos.x + g.advance_width);
                all = (all.0.min(x0), all.1.max(x1));
                if ts.galley.job.sections[g.section_index as usize].format.color == hi {
                    lit = (lit.0.min(x0), lit.1.max(x1));
                }
            }
        }
        let fr = |x: f32| (x - all.0) / (all.1 - all.0);
        (fr((lit.0 + lit.1) / 2.0), fr(lit.0), fr(lit.1))
    }

    /// The same in the export frame: yellow columns against all text columns
    fn karaoke_export(img: &[u8]) -> (f32, f32, f32) {
        let (mut all, mut lit) = ((usize::MAX, 0), (usize::MAX, 0));
        for (i, c) in img.chunks_exact(4).enumerate() {
            let x = i % 320;
            let yellow = c[0] > 170 && c[1] > 140 && c[2] < 100;
            if yellow || c.iter().take(3).all(|&v| v > 170) {
                all = (all.0.min(x), all.1.max(x + 1));
            }
            if yellow {
                lit = (lit.0.min(x), lit.1.max(x + 1));
            }
        }
        assert!(lit.0 < lit.1, "no yellow word in the export");
        let fr = |x: usize| (x as f32 - all.0 as f32) / (all.1 - all.0) as f32;
        ((fr(lit.0) + fr(lit.1)) / 2.0, fr(lit.0), fr(lit.1))
    }

    /// Middle of each line (y, project pixels) in the preview: rows of the main text's galley
    fn preview_lines(app: &App, st: &TextStyle) -> Vec<f32> {
        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput::default());
        let painter = egui::Painter::new(ctx.clone(), egui::LayerId::background(), Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 360.0)));
        app.draw_text(&painter, st, pos2(320.0, 180.0), 1.0, 0.0, 1.0, 640.0, None);
        let out = ctx.end_pass();
        let ts = out.shapes.iter().rev().find_map(|s| match &s.shape {
            egui::Shape::Text(ts) => Some(ts.clone()),
            _ => None,
        });
        let ts = ts.unwrap();
        ts.galley.rows.iter().filter(|r| !r.glyphs.is_empty()).map(|r| ts.pos.y + r.rect.center().y).collect()
    }

    /// Middle of each line in the export frame: bands of bright pixels (capitals without descenders,
    /// so the middle of the cap height is measured, not that of the line box)
    fn export_lines(img: &[u8]) -> Vec<f32> {
        let ink: Vec<bool> = (0..360).map(|y| (0..640).any(|x| img[(y * 640 + x) * 4..][..3].iter().all(|&v| v > 160))).collect();
        let mut v = Vec::new();
        let mut start = None;
        for (y, &on) in ink.iter().chain([false].iter()).enumerate() {
            match (on, start) {
                (true, None) => start = Some(y),
                (false, Some(s)) => {
                    v.push((s + y) as f32 / 2.0);
                    start = None;
                }
                _ => {}
            }
        }
        v
    }

    /// Line position and spacing: two-line, three-line and automatically wrapped. The preview sets
    /// with egui (own font), the export with `drawtext`; compared are line count, spacing
    /// of the lines and the middle of the block.
    #[test]
    fn text_lines_match_export() {
        if !cl_media::test_tools() {
            return;
        }
        let app = crate::saving::tests::test_app();
        let dir = tempfile::tempdir().unwrap();
        for text in ["AAA BBB\nCCC DDD", "EINS\nZWEI\nDREI", "HHHH HHHH HHHH HHHH HHHH HHHH HHHH HHHH HHHH HHHH HHHH"] {
            let st = TextStyle { text: text.into(), size: 44.0, shadow: false, ..Default::default() };
            let mut p = Project::new("lines");
            (p.settings.width, p.settings.height) = (640, 360);
            p.settings.fps = Rational { num: 30, den: 1 };
            let mut t = Track::new(TrackKind::Text);
            t.clips.push(Clip::new(ClipContent::Text(st.clone()), Time::ZERO, Time::from_secs_f64(1.0)));
            p.timeline.tracks.push(t);
            let out = dir.path().join("z.mp4");
            let job = cl_export::build(&p, &cl_export::ExportSettings::from_project(&p), &|_| None, &out).unwrap();
            cl_export::run(&job, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)), |_| {}).unwrap();
            let o = cl_media::ffmpeg_command()
                .unwrap()
                .args(["-v", "error", "-i"])
                .arg(&out)
                .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
                .output()
                .unwrap();
            let (pv, ex) = (preview_lines(&app, &st), export_lines(&o.stdout));
            let pitch = |v: &[f32]| (v[v.len() - 1] - v[0]) / (v.len() - 1) as f32;
            let mid = |v: &[f32]| (v[0] + v[v.len() - 1]) / 2.0;
            eprintln!("{text:?}: preview {pv:.1?}, export {ex:.1?}");
            assert_eq!(pv.len(), ex.len(), "{text:?}: line count");
            assert!(pv.len() >= 2, "{text:?}");
            let (dp, dm) = ((pitch(&pv) - pitch(&ex)).abs(), (mid(&pv) - mid(&ex)).abs());
            eprintln!("{text:?}: deviation line spacing {dp:.1} px, block center {dm:.1} px (size 44)");
            assert!(dp < 2.0 && dm < 5.0, "{text:?}: spacing {dp:.1}, middle {dm:.1}");
        }
    }

    /// Text shapes of the preview (320×180, scale 1) in drawing order
    fn preview_shapes(app: &App, st: &TextStyle) -> Vec<egui::epaint::TextShape> {
        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput::default());
        let painter = egui::Painter::new(ctx.clone(), egui::LayerId::background(), Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 180.0)));
        app.draw_text(&painter, st, pos2(160.0, 90.0), 1.0, 0.0, 1.0, 320.0, None);
        let out = ctx.end_pass();
        out.shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(ts) => Some(ts),
                _ => None,
            })
            .collect()
    }

    /// Bounding box (x0, y0, x1, y1) of the export pixels within 50 of colour `c`
    fn ink_box(img: &[u8], c: [u8; 3]) -> Option<(i32, i32, i32, i32)> {
        let mut b: Option<(i32, i32, i32, i32)> = None;
        for (i, px) in img.chunks_exact(4).enumerate() {
            if (0..3).all(|k| (px[k] as i32 - c[k] as i32).abs() < 50) {
                let (x, y) = ((i % 320) as i32, (i / 320) as i32);
                b = Some(b.map_or((x, y, x + 1, y + 1), |b| (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1))));
            }
        }
        b
    }

    /// First frame of the export (320×180) with the bundled Anton font for every text
    fn anton_frame(p: &Project, dir: &Path) -> Vec<u8> {
        let out = dir.join("shadow.mp4");
        let font = |_: Option<&str>| Some((Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/fonts/Anton-Regular.ttf")).to_path_buf(), 0));
        let job = cl_export::build(p, &cl_export::ExportSettings::from_project(p), &font, &out).unwrap();
        cl_export::run(&job, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)), |_| {}).unwrap();
        let o = cl_media::ffmpeg_command().unwrap().args(["-v", "error", "-i"]).arg(&out).args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"]).output().unwrap();
        assert_eq!(o.stdout.len(), 320 * 180 * 4);
        o.stdout
    }

    /// One text clip (0–1 s) on a 320×180 project
    fn text_project(st: &TextStyle) -> Project {
        let mut p = Project::new("Shadow");
        (p.settings.width, p.settings.height) = (320, 180);
        p.settings.fps = Rational { num: 30, den: 1 };
        let mut t = Track::new(TrackKind::Text);
        t.clips.push(Clip::new(ClipContent::Text(st.clone()), Time::ZERO, Time::from_secs_f64(1.0)));
        p.timeline.tracks.push(t);
        p
    }

    /// Hard shadow over a video (grey) at 30 / 60 / 100 %: the export darkens the video as much as
    /// the preview's shadow colour says. drawtext alone would square the opacity on the transparent
    /// text layer (60 % → 36 %); on an opaque box that holds the shadow it must stay uncompensated
    /// (there the remaining error is the box turning partly see-through, see below).
    #[test]
    fn hard_shadow_darkness_matches_preview() {
        if !cl_media::test_tools() {
            return;
        }
        let app = crate::saving::tests::test_app();
        let dir = tempfile::tempdir().unwrap();
        let grey = dir.path().join("gray.mp4");
        let ok = cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-y", "-threads", "2", "-f", "lavfi", "-i", "color=c=0x808080:s=320x180:r=30:d=1", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&grey)
            .status()
            .unwrap();
        assert!(ok.success());
        let m = cl_media::probe(&grey).unwrap();
        let green = |img: &[u8], x: usize, y: usize| img[(y * 320 + x) * 4 + 1] as f32;
        // shadow level: median of the darker pixels of a band (the plateau, not the codec's ringing at its edges)
        let median = |mut v: Vec<f32>| {
            assert!(v.len() > 50, "too few shadow pixels: {}", v.len());
            v.sort_by(f32::total_cmp);
            v[v.len() / 2]
        };
        for a in [77u8, 153, 255] {
            // shadow 60 px below the text, on the video
            let st = TextStyle { text: "HIH".into(), size: 40.0, shadow_style: Some(Shadow { color: [0, 0, 0, a], dx: 0.0, dy: 60.0, blur: 0.0 }), ..Default::default() };
            let pv = preview_shapes(&app, &st)[0].galley.job.sections[0].format.color.a() as f32 / 255.0;
            let mut p = text_project(&st);
            let mut v = Track::new(TrackKind::Video);
            v.clips.push(Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(1.0)));
            p.media.push(m.clone());
            p.timeline.tracks.insert(0, v);
            let img = anton_frame(&p, dir.path());
            let t = ink_box(&img, [255, 255, 255]).expect("text in the export");
            let under = green(&img, 4, 4);
            let band = (t.3 as usize + 30..180).flat_map(|y| (0..320).map(move |x| (x, y)));
            let v = median(band.map(|(x, y)| green(&img, x, y)).filter(|g| *g < under - 6.0).collect());
            let ex = 1.0 - v / under;
            eprintln!("hard shadow {a}: preview {pv:.3}, export {ex:.3} (video {under}, shadow {v})");
            assert!((ex - pv).abs() < 0.05, "opacity {a}: export darkens by {ex:.3}, preview {pv:.3}");
        }
        // opaque white box holding the shadow (0/24, box margin 30 at size 120), blue text, black below.
        // drawtext also blends the box's alpha there (1 → 1 − a(1 − a)), so the box turns partly see-
        // through under the shadow: over black 1 − (1 − a)(1 − a(1 − a)) = 0.696 at 60 % (√a: 0.81)
        let st = TextStyle {
            text: "HIH".into(),
            size: 120.0,
            color: [0, 0, 255, 255],
            background: Some([255, 255, 255, 255]),
            shadow_style: Some(Shadow { color: [0, 0, 0, 153], dx: 0.0, dy: 24.0, blur: 0.0 }),
            ..Default::default()
        };
        let img = anton_frame(&text_project(&st), dir.path());
        // the band just below the letters lies on the box: grey shadow under the stems, white between
        let t = ink_box(&img, [0, 0, 255]).expect("text in the export");
        let band = (t.3 as usize + 4..t.3 as usize + 20).flat_map(|y| (t.0 as usize..t.2 as usize).map(move |x| (x, y)));
        let v = median(band.map(|(x, y)| green(&img, x, y)).filter(|g| *g < 240.0).collect());
        let ex = 1.0 - v / 255.0;
        eprintln!("hard shadow on an opaque box: export {ex:.3}");
        assert!((ex - 0.696).abs() < 0.04, "on the box: {ex:.3}");
    }

    /// Soft shadow of an „I“ (Anton 120, white; shadow red 60 % 40 px to the right, beside the text):
    /// - in the middle of the shadowed stroke (wider than the blur) preview and export have the
    ///   shadow's full opacity (the preview's copies all overlap there);
    /// - one sigma outside the hard shadow's edge the soft one is partly red, the hard one not; one
    ///   sigma inside the soft one is no longer full, the hard one is;
    /// - bold: the shadow layer carries the second print, so the soft shadow is wider.
    /// The hard shadow is only compared with itself: drawtext's own shadow on the transparent text
    /// layer comes out fainter than its colour says (see `text_sprite`).
    #[test]
    fn soft_text_shadow_matches_export() {
        if !cl_media::test_tools() {
            return;
        }
        let app = crate::saving::tests::test_app();
        let dir = tempfile::tempdir().unwrap();
        let style = |blur: f32, bold: bool| TextStyle {
            text: "I".into(),
            size: 120.0,
            bold,
            shadow_style: Some(Shadow { color: [255, 0, 0, 153], dx: 40.0, dy: 0.0, blur }),
            ..Default::default()
        };
        // red along the row through the middle of the text, and the middle of the shadow
        let profile = |st: &TextStyle| {
            let img = anton_frame(&text_project(st), dir.path());
            let t = ink_box(&img, [255, 255, 255]).expect("text in the export");
            let y = ((t.1 + t.3) / 2) as usize;
            let row: Vec<i32> = (0..320).map(|x| img[(y * 320 + x) * 4] as i32 - img[(y * 320 + x) * 4 + 1] as i32).collect();
            (row, (t.0 + t.2) / 2 + 40)
        };
        let at = |row: &[i32], x: i32| row[x as usize];
        let (hard, mid) = profile(&style(0.0, false));
        let (soft, _) = profile(&style(8.0, false));
        let (soft_bold, _) = profile(&style(8.0, true));
        let (ph, ps) = (at(&hard, mid), at(&soft, mid));
        // right edge: last column at half the shadow's own full opacity
        let edge = |row: &[i32], full: i32| row.iter().rposition(|&r| r > full / 2).unwrap() as i32;
        let (e, es, eb) = (edge(&hard, ph), edge(&soft, ps), edge(&soft_bold, ps));
        eprintln!("middle {mid}: hard {ph} soft {ps}; edge hard {e} soft {es} soft bold {eb}");
        // preview: the 17 faint copies laid over each other in the middle
        let shapes = preview_shapes(&app, &style(8.0, false));
        let alphas: Vec<f32> = shapes.iter().map(|s| s.galley.job.sections[0].format.color.a() as f32 / 255.0).filter(|a| *a < 1.0).collect();
        assert_eq!(alphas.len(), 17);
        let pv = 255.0 * (1.0 - alphas.iter().map(|a| 1.0 - a).product::<f32>());
        assert!((pv - 153.0).abs() < 6.0 && (ps as f32 - pv).abs() < 16.0, "middle: preview {pv:.0}, export {ps}");
        assert!(ph > 20, "hard shadow missing: {ph}");
        assert!(at(&hard, e + 4) < 6 && at(&soft, e + 4) > ps / 10 && at(&soft, e + 4) < ps * 8 / 10, "outside: hard {} soft {}", at(&hard, e + 4), at(&soft, e + 4));
        assert!(at(&hard, e - 4) > ph * 9 / 10 && at(&soft, e - 4) < ps * 95 / 100, "inside: hard {} soft {}", at(&hard, e - 4), at(&soft, e - 4));
        assert!(eb - es >= 2, "bold shadow: {eb} vs {es}");
        // italic: text and soft shadow sheared together, the shadow still there
        let (it, _) = profile(&TextStyle { italic: true, ..style(8.0, false) });
        assert!(it.iter().max().copied().unwrap_or(0) > ps * 8 / 10, "italic: no soft shadow");
    }

    /// Text with colored parts: preview and export give the same letters the same colors, in one line
    /// (also inside a word), across a wrapped line and after an uppercase letter that gets longer.
    /// Counted are the upright strokes of an „H“ (bundled font) per color along each line, because
    /// the preview sets the text in another font.
    #[test]
    fn colored_parts_match_export() {
        if !cl_media::test_tools() {
            return;
        }
        let app = crate::saving::tests::test_app();
        let dir = tempfile::tempdir().unwrap();
        let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        // (text, uppercase, size, red, blue, lines)
        let cases = [
            ("HHHHHHHH", false, 40.0, 2..4, 5..8, 1),
            ("HHHH HHHH", false, 40.0, 5..9, 0..1, 1),
            ("HHHH HHHH\nHHHH HHHH", false, 40.0, 7..12, 15..17, 2),
            ("ßHHHH", true, 40.0, 1..3, 4..5, 1),
        ];
        for (text, uppercase, size, r, b, lines) in cases {
            for align in [-1, 0, 1] {
                let mut st = TextStyle { text: text.into(), uppercase, size, align, shadow: false, ..Default::default() };
                st.color_chars(r.clone(), Some(red));
                st.color_chars(b.clone(), Some(blue));
                let ts = preview_shapes(&app, &st).pop().unwrap();
                // (color, strokes) along each line; other letters than H do not count
                let mut pv: Vec<Vec<([u8; 4], usize)>> = Vec::new();
                for row in &ts.galley.rows {
                    let mut v: Vec<([u8; 4], usize)> = Vec::new();
                    for g in row.glyphs.iter().filter(|g| g.chr == 'H') {
                        let c = ts.galley.job.sections[g.section_index as usize].format.color.to_srgba_unmultiplied();
                        match v.last_mut().filter(|e| e.0 == c) {
                            Some(e) => e.1 += 2,
                            None => v.push((c, 2)),
                        }
                    }
                    pv.push(v);
                }
                let img = anton_frame(&text_project(&st), dir.path());
                let ex = export_strokes(&img, text.starts_with('ß'));
                eprintln!("{text:?} {align}: preview {pv:?}, export {ex:?}");
                assert_eq!(pv.len(), lines, "{text:?}");
                assert_eq!(ex, pv, "{text:?} {align}");
            }
        }
    }

    /// Strokes of the letters per color along each line of the export frame, a quarter of the line's
    /// height above its lower edge (below the bar of the H); `skip`: without the two S of an „ß“.
    fn export_strokes(img: &[u8], skip: bool) -> Vec<Vec<([u8; 4], usize)>> {
        let color = |x: usize, y: usize| {
            let p = &img[(y * 320 + x) * 4..][..3];
            let on = [p[0] > 128, p[1] > 128, p[2] > 128].map(|v| if v { 255 } else { 0 });
            (on != [0; 3]).then_some([on[0], on[1], on[2], 255])
        };
        let mut bands: Vec<std::ops::Range<usize>> = Vec::new();
        for y in (0..180).filter(|y| (0..320).any(|x| color(x, *y).is_some())) {
            match bands.last_mut() {
                Some(l) if l.end == y => l.end = y + 1,
                _ => bands.push(y..y + 1),
            }
        }
        let mut out = Vec::new();
        for band in bands {
            let y = band.end - band.len() / 4;
            // the color in the middle of each stroke: its edges mix with the background
            let mut strokes = Vec::new();
            let mut start = None;
            for x in 0..320 {
                match (color(x, y), start) {
                    (Some(_), None) => start = Some(x),
                    (None, Some(s)) => {
                        strokes.push(color((s + x) / 2, y).unwrap());
                        start = None;
                    }
                    _ => {}
                }
            }
            if skip {
                // the H follow at the end: two strokes each
                strokes.drain(..strokes.len() - 8);
            }
            out.push(strokes.chunk_by(|a, b| a == b).map(|c| (c[0], c.len())).collect());
        }
        out
    }

    /// Colored part across an automatic line break: the export wraps the text in its own font, the
    /// colors stay on their letters. Every color has exactly the strokes of its letters.
    #[test]
    fn colored_part_spans_a_wrapped_line_in_the_export() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (white, red) = ([255, 255, 255, 255], [255, 0, 0, 255]);
        // two leading spaces (dropped at the wrap) must not shift the colors
        let mut st = TextStyle { text: "HHHHHHHH  HHHHHHHH".into(), size: 60.0, shadow: false, ..Default::default() };
        st.color_chars(6..13, Some(red));
        let ex = export_strokes(&anton_frame(&text_project(&st), dir.path()), false);
        assert_eq!(ex, [vec![(white, 12), (red, 4)], vec![(red, 6), (white, 10)]]);
    }

    /// Karaoke with colored parts: the spoken word has the highlight, the others their own color.
    #[test]
    fn karaoke_highlight_lies_over_colored_parts() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let app = crate::saving::tests::test_app();
        let (white, red, blue) = ([255, 255, 255, 255], [255, 0, 0, 255], [0, 0, 255, 255]);
        let mut st = TextStyle { text: "HHHH HHHH HHHH".into(), size: 40.0, shadow: false, ..Default::default() };
        st.color_chars(0..9, Some(red));
        st.karaoke = Some(Karaoke { color: blue, fill: false, words: Vec::new() });
        let ex = export_strokes(&anton_frame(&text_project(&st), dir.path()), false);
        assert_eq!(ex, [vec![(blue, 8), (red, 8), (white, 8)]]);
        // the preview lights the word the same way
        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput::default());
        let painter = egui::Painter::new(ctx.clone(), egui::LayerId::background(), Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 180.0)));
        app.draw_text(&painter, &st, pos2(160.0, 90.0), 1.0, 0.0, 1.0, 320.0, Some(0..1));
        let out = ctx.end_pass();
        let egui::Shape::Text(ts) = &out.shapes.last().unwrap().shape else { panic!() };
        let parts: Vec<_> = ts.galley.job.sections.iter().map(|s| (s.byte_range.clone(), s.format.color)).collect();
        assert_eq!(parts, [(0..5, Color32::BLUE), (5..10, Color32::RED), (10..14, Color32::WHITE)]);
    }

    /// Coloring a part must not move anything: parts in the text's own color look like the plain
    /// text, with kerned pairs, in every alignment, with outline, shadow, box, bold and italic.
    #[test]
    fn colored_parts_do_not_move_the_text_in_the_export() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let red = Shadow { color: [255, 0, 0, 153], dx: 5.0, dy: 5.0, blur: 0.0 };
        let base = TextStyle { text: "AVATAR To We\nLTAV 11".into(), size: 48.0, shadow: false, ..Default::default() };
        let styles = [
            ("left", TextStyle { align: -1, ..base.clone() }),
            ("center", base.clone()),
            ("right, odd size", TextStyle { align: 1, size: 47.6, ..base.clone() }),
            ("outline", TextStyle { outline: Some((4.0, [0, 90, 200, 255])), ..base.clone() }),
            ("hard shadow", TextStyle { shadow: true, shadow_style: Some(red), ..base.clone() }),
            ("soft shadow", TextStyle { shadow: true, shadow_style: Some(Shadow { blur: 8.0, ..red }), ..base.clone() }),
            ("box, spacing", TextStyle { background: Some([0, 120, 0, 255]), line_spacing: 1.4, ..base.clone() }),
            ("all", TextStyle { shadow: true, shadow_style: Some(red), outline: Some((3.0, [0, 90, 200, 255])), bold: true, italic: true, ..base.clone() }),
        ];
        for (name, plain) in styles {
            let mut st = plain.clone();
            for i in (0..st.text.chars().count()).step_by(2) {
                st.color_chars(i..i + 1, Some(st.color));
            }
            let (a, b) = (anton_frame(&text_project(&plain), dir.path()), anton_frame(&text_project(&st), dir.path()));
            let diff = || a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b));
            let off = diff().filter(|d| *d > 100).count();
            let ink = a.chunks_exact(4).filter(|p| p[..3].iter().any(|v| *v > 60)).count();
            let mean = diff().map(|d| d as f32).sum::<f32>() / (ink * 3) as f32;
            eprintln!("{name}: {off} values more than 100 off, mean difference {mean:.2}");
            assert!(ink > 1000 && off < 30 && mean < 4.0, "{name}: {off} values far off, mean {mean:.2}");
        }
    }

    /// Outline, shadow and bold print are set in the same pieces as the letters: every letter has
    /// its layers exactly below it, and only the letters are colored.
    #[test]
    fn colored_parts_keep_their_layers_in_the_preview() {
        let app = crate::saving::tests::test_app();
        let mut st = TextStyle { text: "AVAVAV".into(), size: 60.0, bold: true, outline: Some((4.0, [0, 0, 0, 255])), ..Default::default() };
        st.color_chars(1..4, Some([255, 0, 0, 255]));
        let shapes = preview_shapes(&app, &st);
        assert_eq!(shapes.len(), 15, "shadow, 12 x outline, text, bold print");
        let xs = |s: &egui::epaint::TextShape| s.galley.rows[0].glyphs.iter().map(|g| g.pos.x).collect::<Vec<_>>();
        assert!(shapes.iter().all(|s| xs(s) == xs(&shapes[13])));
        let red = |s: &egui::epaint::TextShape| s.galley.job.sections.iter().any(|x| x.format.color == Color32::RED);
        assert_eq!(shapes.iter().map(red).collect::<Vec<_>>(), [vec![false; 13], vec![true; 2]].concat());
    }

    /// Shadow: default look (black 60 % on a white box), red 12/−8 and red 40/40: the preview draws
    /// it at the export's offset in the export's colour, and the export does not cut it off at the
    /// edge of the text sprite. Measured on the edge of the shadow that sticks out past the text:
    /// straight-edged letters of a bundled font, not bold (the bold print has no shadow and would
    /// move the text's edge), so neither a round glyph nor the system's fallback font can skew it.
    #[test]
    fn text_shadow_matches_export() {
        if !cl_media::test_tools() {
            return;
        }
        let app = crate::saving::tests::test_app();
        let dir = tempfile::tempdir().unwrap();
        let red = |dx: f32, dy: f32| Some(Shadow { color: [255, 0, 0, 255], dx, dy, blur: 0.0 });
        // (shadow style, shadow pixel on the white box / black canvas, offset)
        let cases = [(None, [102, 102, 102], (3, 3)), (red(12.0, -8.0), [255, 0, 0], (12, -8)), (red(40.0, 40.0), [255, 0, 0], (40, 40))];
        for (style, ink, (dx, dy)) in cases {
            let st = TextStyle {
                text: "HIH".into(),
                size: 40.0,
                color: [0, 0, 255, 255],
                background: Some([255, 255, 255, 255]),
                shadow_style: style,
                ..Default::default()
            };
            // preview: shadow first, in its colour, offset from the first print of the text
            let shapes = preview_shapes(&app, &st);
            let col = |ts: &egui::epaint::TextShape| ts.galley.job.sections[0].format.color;
            let sh = style.unwrap_or_default();
            let want = Color32::from_rgba_unmultiplied(sh.color[0], sh.color[1], sh.color[2], sh.color[3]);
            assert_eq!(shapes.len(), 2, "{style:?}: shadow, text");
            assert_eq!(col(&shapes[0]), want, "{style:?}: shadow colour");
            let off = shapes[0].pos - shapes[1].pos;
            assert_eq!((off.x, off.y), (dx as f32, dy as f32), "{style:?}: preview offset");
            // export: the shadow's outer edge lies the same offset past the text's
            let p = text_project(&st);
            let img = anton_frame(&p, dir.path());
            let text = ink_box(&img, [0, 0, 255]).expect("text in the export");
            let shadow = ink_box(&img, ink).unwrap_or_else(|| panic!("{style:?}: no shadow colour in the export"));
            let ex = (if dx > 0 { shadow.2 - text.2 } else { shadow.0 - text.0 }, if dy > 0 { shadow.3 - text.3 } else { shadow.1 - text.1 });
            eprintln!("{style:?}: preview ({dx}, {dy}), export {ex:?}");
            assert!((ex.0 - dx).abs() <= 1 && (ex.1 - dy).abs() <= 1, "{style:?}: export offset {ex:?}, preview ({dx}, {dy})");
        }
    }

    /// Karaoke at three points in time (and „Fill“): in preview and export the same word is yellow.
    /// The preview uses egui's font, so the position relative to the text width is
    /// compared. Also with a soft shadow (its own layer under the highlighted text).
    #[test]
    fn karaoke_word_matches_export() {
        if !cl_media::test_tools() {
            return;
        }
        let app = crate::saving::tests::test_app();
        for shadow in [None, Some(Shadow { color: [0, 0, 0, 153], dx: 3.0, dy: 3.0, blur: 6.0 })] {
            karaoke_case(&app, shadow);
        }
    }

    fn karaoke_case(app: &App, shadow: Option<Shadow>) {
        let dir = tempfile::tempdir().unwrap();
        let mut p = Project::new("Karaoke");
        (p.settings.width, p.settings.height) = (320, 180);
        p.settings.fps = Rational { num: 30, den: 1 };
        let words = [0.0, 1.0, 2.0].map(Time::from_secs_f64).to_vec();
        let mut st = TextStyle {
            text: "AAA BBB CCC".into(),
            size: 36.0,
            shadow: shadow.is_some(),
            shadow_style: shadow,
            karaoke: Some(Karaoke { color: [255, 221, 0, 255], fill: false, words }),
            ..Default::default()
        };
        let dur = Time::from_secs_f64(3.0);
        let mut t = Track::new(TrackKind::Text);
        t.clips.push(Clip::new(ClipContent::Text(st.clone()), Time::ZERO, dur));
        p.timeline.tracks.push(t);
        for (t, word) in [(0.5f64, 0usize), (1.5, 1), (2.5, 2)] {
            let pv = karaoke_preview(app, &st, dur, t);
            let ex = karaoke_export(&export_frame(&p, dir.path(), (t * 30.0).round() as usize));
            eprintln!("Karaoke at {t} s ({shadow:?}): preview {pv:.2?}, export {ex:.2?}");
            assert_eq!(((pv.0 * 3.0) as usize, (ex.0 * 3.0) as usize), (word, word), "at {t} s");
            assert!((pv.0 - ex.0).abs() < 0.06, "at {t} s: preview {pv:?}, export {ex:?}");
            // only the one word: nothing colours into the neighbours
            assert!(ex.2 - ex.1 < 0.36 && pv.2 - pv.1 < 0.36, "at {t} s: {pv:?} {ex:?}");
        }
        // „Fill“: at 1.5 s the first two words are yellow
        st.karaoke.as_mut().unwrap().fill = true;
        p.timeline.tracks[0].clips[0].content = ClipContent::Text(st.clone());
        let pv = karaoke_preview(app, &st, dur, 1.5);
        let ex = karaoke_export(&export_frame(&p, dir.path(), 45));
        assert!(pv.1 < 0.05 && ex.1 < 0.05 && (0.55..0.72).contains(&pv.2) && (0.55..0.72).contains(&ex.2), "{pv:?} {ex:?}");
    }

    /// Fine checkerboard (2 px) over 2 s, losslessly encoded
    fn checker(dir: &Path) -> MediaRef {
        let path = dir.join("muster.mp4");
        let st = cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-y", "-threads", "2", "-f", "lavfi", "-i", "color=c=black:s=320x180:r=30:d=2"])
            .args(["-vf", "format=gray,geq=lum='255*mod(floor(X/2)+floor(Y/2),2)'", "-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(st.success());
        cl_media::probe(&path).unwrap()
    }

    /// One clip (0–2 s) with the checkerboard; censoring moves from left (x 0.3) to right (0.7)
    fn censor_project(dir: &Path, blur: bool) -> Project {
        let m = checker(dir);
        let mut p = Project::new("Censor");
        (p.settings.width, p.settings.height) = (320, 180);
        p.settings.fps = Rational { num: 30, den: 1 };
        let mut t = Track::new(TrackKind::Video);
        let mut c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(2.0));
        let key = |t: f64, cx: f32| CensorKey { t: Time::from_secs_f64(t), cx, cy: 0.5, w: 0.3, h: 0.5 };
        c.fx.censor = vec![Censor { blur, path: vec![key(0.0, 0.3), key(2.0, 0.7)], ..Default::default() }];
        t.clips.push(c);
        p.media = vec![m];
        p.timeline.tracks.push(t);
        p
    }

    /// Mean difference of neighbouring pixels (red) in the area – high for the fine pattern
    fn detail(img: &[u8], x0: usize, x1: usize, y0: usize, y1: usize) -> f64 {
        let at = |x: usize, y: usize| img[(y * 320 + x) * 4] as f64;
        let (mut d, mut n) = (0.0, 0.0);
        for y in y0..y1 {
            for x in x0..x1 {
                d += (at(x, y) - at(x + 1, y)).abs() + (at(x, y) - at(x, y + 1)).abs();
                n += 1.0;
            }
        }
        d / n
    }

    /// Fineness per 16×16 block: mean deviation of two frames
    fn detail_diff(a: &[u8], b: &[u8]) -> f64 {
        let (mut d, mut n) = (0.0, 0.0);
        for by in 0..11 {
            for bx in 0..19 {
                let r = (bx * 16, bx * 16 + 16, by * 16, by * 16 + 16);
                d += (detail(a, r.0, r.1, r.2, r.3) - detail(b, r.0, r.1, r.2, r.3)).abs();
                n += 1.0;
            }
        }
        d / n
    }

    /// Export: under the area the fine pattern is gone (pixelate and blur, weakest
    /// level), next to it the picture is unchanged, and the area lies left at 0.2 s, right at 1.8 s.
    #[test]
    fn censor_destroys_the_pattern_only_inside_and_moves() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut plain = censor_project(dir.path(), false);
        plain.timeline.tracks[0].clips[0].fx.censor.clear();
        let orig = [export_frame(&plain, dir.path(), 6), export_frame(&plain, dir.path(), 54)];
        // area at frame 6: x 61–157, at frame 54: x 163–259; y 45–135
        let (left, right) = ((66, 152), (168, 254));
        assert!(detail(&orig[0], left.0, left.1, 50, 130) > 60.0, "pattern arrives in the export");
        for blur in [false, true] {
            let p = censor_project(dir.path(), blur);
            for (n, inside, outside, o) in [(6, left, right, &orig[0]), (54, right, left, &orig[1])] {
                let f = export_frame(&p, dir.path(), n);
                let (di, dout) = (detail(&f, inside.0, inside.1, 50, 130), detail(&f, outside.0, outside.1, 50, 130));
                eprintln!("blur={blur} frame {n}: fineness inside {di:.1}, at the other spot {dout:.1}");
                assert!(di < 6.0, "blur={blur} frame {n}: pattern still there under the area ({di:.1})");
                assert!(dout > 60.0, "blur={blur} frame {n}: pattern next to the area missing ({dout:.1})");
                // far enough from the area: as without censoring
                let far = if n == 6 { 175..319 } else { 0..145 };
                let diff: f64 = (0..180).flat_map(|y| far.clone().map(move |x| (x, y))).map(|(x, y)| (f[(y * 320 + x) * 4] as f64 - o[(y * 320 + x) * 4] as f64).abs()).sum::<f64>()
                    / (180 * far.len()) as f64;
                assert!(diff < 3.0, "blur={blur} frame {n}: changed outside ({diff:.1})");
            }
        }
    }

    /// Preview against export at two points in time (the area moves in between).
    #[test]
    fn censor_preview_matches_export() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = censor_project(dir.path(), false);
        let mut q = p.clone();
        q.timeline.tracks[0].clips[0].fx.censor.clear();
        for (t, n) in [(0.2, 6), (1.8, 54)] {
            let ex = export_frame(&p, dir.path(), n);
            let pv = still::render(&p, Time::from_secs_f64(t), 320, 180);
            let (d, c) = (detail_diff(&pv, &ex), block_diff(&pv, &ex));
            let d0 = detail_diff(&still::render(&q, Time::from_secs_f64(t), 320, 180), &ex);
            eprintln!("censor at {t} s: fineness preview/export {d:.2} (without censor {d0:.2}), color {c:.2}");
            assert!(d < 6.0 && c < 8.0, "at {t} s: preview differs from the export ({d:.1}, {c:.1})");
            assert!(d0 > 3.0 * d.max(2.0), "at {t} s: test does not bite ({d0:.1} / {d:.1})");
        }
    }

    /// With crop, scaling and shift of the clip the area stays on the same
    /// place of the source frame – in preview and export.
    #[test]
    fn censor_follows_crop_scale_and_position() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = censor_project(dir.path(), false);
        let c = &mut p.timeline.tracks[0].clips[0];
        c.crop = Crop { left: 0.05, right: 0.05, top: 0.1, bottom: 0.0 };
        c.transform = Transform { x: 40.0, y: 0.0, scale: 0.6, rotation_deg: 0.0 };
        // frame 6: area u 0.19–0.49, v 0.25–0.75 → x 160+40+(u−0.5)·192 = 144–201, y 90+(v−0.5)·108 = 63–117
        let ex = export_frame(&p, dir.path(), 6);
        let pv = still::render(&p, Time::from_secs_f64(0.2), 320, 180);
        for (what, img) in [("Export", &ex), ("Preview", &pv)] {
            let (di, dout) = (detail(img, 148, 197, 67, 113), detail(img, 212, 250, 67, 113));
            eprintln!("{what}: fineness on the area {di:.1}, beside it {dout:.1}");
            assert!(di < 6.0, "{what}: area not on the subject ({di:.1})");
            assert!(dout > 15.0, "{what}: censored next to it ({dout:.1})");
        }
        // fineness next to it differs (scaling of the pattern), the colours do not
        let d = block_diff(&pv, &ex);
        assert!(d < 8.0, "preview differs from the export ({d:.1})");
    }
}

impl App {
    /// Take over finished decoder results.
    pub fn receive_decoded(&mut self, ctx: &egui::Context) {
        while let Ok(d) = self.decoder.rx.try_recv() {
            match d {
                Done::Frame { clip, key, frame, exact } => {
                    if if exact { self.core.still_done(lid(clip), key) } else { self.core.still_near(lid(clip), key) } {
                        self.set_frame(ctx, clip, key, &frame);
                    }
                }
                Done::FrameFailed { clip, key, error } => {
                    log::warn!("Decoder: {error}");
                    self.core.still_failed(lid(clip), key);
                }
                Done::Thumb { media, frame } => {
                    let tex = ctx.load_texture(
                        format!("thumb-{media}"),
                        to_color_image(&frame),
                        egui::TextureOptions::LINEAR,
                    );
                    self.thumbs.insert(media, tex);
                }
                Done::Wave { media, stream, peaks } => {
                    self.waves.insert((media, stream), peaks);
                }
                Done::SoundMeta { key, media, bars } => {
                    if self.sound_pending.as_deref() == Some(key.as_str()) {
                        self.sound_pending = None;
                        self.preview_media(key.clone(), media.clone());
                    }
                    crate::assets::put_capped(
                        &mut self.sound_meta,
                        &mut self.sound_meta_req,
                        key,
                        (media, bars),
                        crate::assets::SOUND_META_CAP,
                    );
                }
                Done::FxThumb { key, frame } => {
                    let tex = ctx.load_texture(
                        format!("fx-{key}"),
                        to_color_image(&frame),
                        egui::TextureOptions::LINEAR,
                    );
                    self.fx_thumbs.insert(key, tex);
                }
                Done::ProjectThumb { out } => self.home.thumb_ready(&out),
                Done::Skipped(key) => {
                    self.fx_thumbs_requested.remove(&key);
                }
                Done::Error(e) => log::warn!("Decoder: {e}"),
            }
        }
    }

    fn set_frame(&mut self, ctx: &egui::Context, clip: ClipId, key: u64, f: &cl_media::RgbaFrame) {
        self.scopes.feed(clip, f, self.playing, ctx.input(|i| i.time));
        if matches!(self.pick, Some(crate::pro::Pick::Chroma(c)) if c == clip) {
            self.frame_cpu = Some((clip, f.clone()));
        }
        if self.in_shader_transition(clip) || self.shader_preview.wanted.contains(&clip) {
            let cpu = &mut self.shader_preview.cpu;
            if cpu.len() >= 16 && !cpu.contains_key(&clip) {
                cpu.clear();
            }
            cpu.insert(clip, (key, std::sync::Arc::new(f.clone())));
        }
        let img = to_color_image(f);
        match self.frames.get_mut(&clip) {
            Some((k, t)) if t.size() == [f.width as usize, f.height as usize] => {
                t.set(img, egui::TextureOptions::LINEAR);
                *k = key;
            }
            _ => {
                let t =
                    ctx.load_texture(format!("frame-{clip}"), img, egui::TextureOptions::LINEAR);
                self.frames.insert(clip, (key, t));
            }
        }
    }

    /// Does the clip have a shader or blended `xfade` transition (not just a cross-fade) at the
    /// start or end? (Only then keep CPU frames.)
    fn in_shader_transition(&self, clip: ClipId) -> bool {
        let shader = |c: &Clip| {
            c.transition_out.as_ref().is_some_and(|t| {
                mixes(&cl_fx::catalog::transition_plan(&t.id))
            })
        };
        self.project.timeline.tracks.iter().any(|tr| {
            tr.clips.iter().enumerate().any(|(i, c)| {
                c.id == clip && (shader(c) || i.checked_sub(1).and_then(|p| tr.clips.get(p)).is_some_and(shader))
            })
        })
    }

    /// If the playhead is in a transition the preview blends (`mix_pairs`), blend A and B like
    /// the export (`mix_layers`), plus per effect element on top its versions of A
    /// and B. If a frame is missing, the last blended frame of this transition stays (the missing
    /// one requests a redraw when it arrives); if there was none yet or the transition is
    /// too slow during playback: cross-fade.
    fn shader_mix(&mut self, ctx: &egui::Context, layers: &[Layer], canvas_px: egui::Vec2) {
        let sp = &mut self.shader_preview;
        sp.current = None;
        let mixer = sp.mixer.get_or_insert_with(|| Mixer::spawn(ctx.clone()));
        while let Ok(d) = mixer.rx.try_recv() {
            sp.pending = None;
            sp.ready = Some(d);
        }
        if !sp.warmed || (self.playing && !sp.was_playing) {
            warm_shaders(&self.project);
            sp.warmed = true;
        }
        sp.was_playing = self.playing;
        if !self.playing {
            (sp.slow, sp.slow_pair) = (Vec::new(), None);
        }
        let s = &self.project.settings;
        let (pw, ph) = (s.width.max(2) as f32, s.height.max(2) as f32);
        let t = self.playhead;
        let div = self.play_quality().0 as f32;
        let mut wanted = Vec::new();
        for (ai, bi, plan, p) in mix_pairs(&self.project, layers, t) {
            let (a, b) = (&layers[ai], &layers[bi]);
            let pair = (a.clip.id, b.clip.id);
            // frame pairs: the clips themselves, then their versions with the effect elements on top
            let mut sets = vec![(pair.0, pair.1, None, 1.0)];
            for e in fx_elements_over(&self.project, pair.0).iter().filter(|e| e.contains(t)) {
                let Some((_, k)) = fx_version(&a.clip, e, t) else { continue };
                let d = e.id.0.as_u128();
                sets.push((pair.0.derived(d), pair.1.derived(d), e.fx.mask, k));
            }
            wanted.extend(sets.iter().flat_map(|x| [x.0, x.1]));
            let sp = &mut self.shader_preview;
            let frames: Option<Vec<_>> = sets.iter().map(|x| Some((sp.cpu.get(&x.0)?.clone(), sp.cpu.get(&x.1)?.clone()))).collect();
            match sp.step(pair, frames.is_some()) {
                Step::Skip => continue,
                Step::Hold => {
                    sp.current = Some(pair);
                    break;
                }
                Step::Mix => {}
            }
            let frames = frames.unwrap_or_default();
            let (ea, eb) = (a.clip.eval_at(a.t_rel, pw, ph), b.clip.eval_at(b.t_rel, pw, ph));
            let (cw, ch) = mix_size(pw, ph, canvas_px / div, self.playing);
            // other frames, other transition, other position or area: blend anew
            let id = {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (plan.xfade, &plan.shader.as_ref().map(|s| &s.0), p.to_bits(), cw, ch).hash(&mut h);
                for e in [&ea, &eb] {
                    let k = e.crop;
                    [e.x, e.y, e.scale, e.rotation_deg, e.opacity, k.left, k.right, k.top, k.bottom].map(f32::to_bits).hash(&mut h);
                }
                for ((ka, _), (kb, _)) in &frames {
                    (ka, kb).hash(&mut h);
                }
                h.finish()
            };
            // take over the finished blend of this transition
            if let Some(d) = sp.ready.take_if(|d| d.pair == pair) {
                let fps = self.project.settings.fps;
                let interval = fps.den.max(1) as f64 / fps.num.max(1) as f64;
                if self.core.mode() == Mode::Playing {
                    sp.note_time(pair, d.secs, interval);
                }
                if crate::app::perf() {
                    crate::applog::perf_line!("perf: transition mixed ({}×{}, {} frame(s)) in {:.1} ms (in background)", cw, ch, sets.len(), d.secs * 1e3);
                }
                sp.last = Some(d.id);
                if !d.images.is_empty() {
                    // reuse existing textures: blended frame, then per effect element
                    let mut old = sp.tex.take().into_iter().chain(sp.fx.drain(..).map(|f| f.0));
                    let mut texs: Vec<egui::TextureHandle> = d
                        .images
                        .into_iter()
                        .enumerate()
                        .map(|(i, ci)| match old.next() {
                            Some(mut t) => {
                                t.set(ci, egui::TextureOptions::LINEAR);
                                t
                            }
                            None => ctx.load_texture(format!("shader-mix-{i}"), ci, egui::TextureOptions::LINEAR),
                        })
                        .collect();
                    drop(old);
                    let rest = texs.split_off(1);
                    sp.tex = texs.pop();
                    sp.fx = rest.into_iter().zip(d.masked).map(|(t, (m, k))| (t, m, k)).collect();
                    sp.shown = Some(pair);
                }
            }
            // other frames, other transition, other position or area: blend anew (in the background)
            if sp.last != Some(id) && sp.pending.is_none() {
                let job = MixJob {
                    id,
                    pair,
                    plan: plan.clone(),
                    frames: frames.iter().map(|((_, a), (_, b))| (a.clone(), b.clone())).collect(),
                    sets: sets[1..].iter().map(|x| (x.2, x.3)).collect(),
                    ev: (ea, eb),
                    size: (cw, ch),
                    proj: (pw, ph),
                    p,
                };
                if let Some(m) = &sp.mixer {
                    if m.tx.send(job).is_ok() {
                        sp.pending = Some(id);
                    }
                }
            }
            // no blended frame of this transition yet: cross-fade until then
            if sp.shown != Some(pair) || sp.tex.is_none() {
                continue;
            }
            sp.current = Some(pair);
            break;
        }
        self.shader_preview.ready = None;
        self.shader_preview.wanted = wanted;
    }

    /// Signal "waiting for frame" for the wait line (see [`crate::playcore::PlayCore::waiting`]).
    pub(crate) fn waiting_for_frame(&self) -> bool {
        self.core.waiting()
    }

    /// Preview quality now: (divisor of the decode size, half frame rate). During playback the
    /// level of the automatic quality, when stopped the chosen one.
    pub(crate) fn play_quality(&self) -> (u32, bool) {
        let steps = self.quality_steps();
        if self.core.playing() {
            steps[self.core.quality.level.min(steps.len() - 1)]
        } else {
            steps[0]
        }
    }

    /// Fingerprint of a clip's effects: computed once per edit state (before, each
    /// UI frame serialized the effects of each layer to JSON). `cacheable` = unchanged
    /// from the project (not being dragged, no eyedropper).
    fn fx_hash(&mut self, id: ClipId, c: &Clip, cacheable: bool) -> u64 {
        let calc = || fx_hash_of(c);
        if !cacheable {
            return calc();
        }
        if self.fx_hashes.0 != self.revision {
            self.fx_hashes = (self.revision, Default::default());
        }
        *self.fx_hashes.1.entry(id).or_insert_with(calc)
    }

    /// A mask file appeared (or went) without an edit: fingerprints are computed anew, so the
    /// preview opens frames and streams with the mask.
    pub(crate) fn masks_changed(&mut self) {
        self.fx_hashes.1.clear();
    }

    fn layers_at(&self, t: Time) -> Vec<Layer> {
        layers_in(&self.project, self.live.as_ref(), t)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn frame_key(
        id: ClipId,
        c: &Clip,
        m: &MediaRef,
        src: Time,
        w: u32,
        h: u32,
        t_rel: Time,
        animated_fx: bool,
        fx: u64,
        fps: Rational,
    ) -> u64 {
        let mut hs = std::collections::hash_map::DefaultHasher::new();
        (id, src, w, h, fps.num, fps.den, fx).hash(&mut hs);
        // timing is part of the key: moved/trimmed clips need a new stream
        (c.start, c.duration, c.source_in, c.speed.to_bits()).hash(&mut hs);
        // the file too: a compound's new render, undo, relink and replace keep the clip's timing
        m.path.hash(&mut hs);
        if animated_fx {
            t_rel.hash(&mut hs);
        }
        hs.finish() | 1
    }

    /// Request frames for all visible media layers or fetch them from streams.
    ///
    /// Smooth playback: a clip's stream runs without interruption. Effect/filter elements
    /// on top run as their own version of the clip (own stream), which is laid on top when drawing with its
    /// strength and possibly only inside the mask. Streams for clips and
    /// elements about to begin are opened ahead so nothing hitches at cuts.
    fn update_layers(&mut self, ctx: &egui::Context, layers: &[Layer], canvas_px: egui::Vec2) {
        // During playback the decode size stays fixed (switching to the large player or
        // resizing the window does not restart the streams); when stopped it follows the view.
        let canvas_px = if self.playing {
            *self.play_canvas_px.get_or_insert(canvas_px)
        } else {
            self.play_canvas_px = None;
            canvas_px
        };
        // attach streams opened in the background (the core discards stale ones)
        let now = self.core_now();
        while let Ok((o, fps, alias, s)) = self.starter.rx.try_recv() {
            match s {
                // preroll: keep only if it is still wanted (otherwise it ends when discarded)
                _ if o.gen == PREROLL_GEN => {
                    if let (Some(p), Some(s)) = (self.preroll.as_mut().filter(|p| p.spec.id == o.id && p.spec.key == o.key && p.spec.at == o.at), s) {
                        p.stream = Some((fps, s));
                    }
                }
                Some(s) => {
                    self.core.attach_alias(o, fps, s, now, alias);
                }
                None => self.core.open_failed(o, now),
            }
        }
        // eyedropper: show the frame without chroma key so the colour stays visible
        let pick = match self.pick {
            Some(crate::pro::Pick::Chroma(id)) => Some(id),
            _ => None,
        };
        let needs = needs(&self.project, layers, self.playhead, self.playing, |c| {
            if pick == Some(c.id) {
                c.fx.chroma = None;
            }
        });
        let mut visible = Vec::with_capacity(needs.len());
        let mut overlays = Vec::new();
        let rest_id = egui::Id::new("playhead-rest");
        let before = ctx.data(|d| d.get_temp::<Time>(rest_id));
        ctx.data_mut(|d| d.insert_temp(rest_id, self.playhead));
        let rests = playhead_rests(before, self.playhead, ctx.input(|i| !i.keys_down.is_empty()));
        // scrub windows for the top media layers (`needs` lists them bottom first)
        let windowed: Vec<ClipId> = needs.iter().rev().filter(|n| n.prefetch.is_none() && n.overlay.is_none()).take(SCRUB_LAYERS).map(|n| n.id).collect();
        for n in &needs {
            visible.push(n.id);
            if let Some((base, mk, k)) = n.overlay {
                overlays.push((base, n.id, mk, k));
            }
            self.request_frame(ctx, n.id, &n.clip, &n.media, &n.layer, canvas_px, n.prefetch, windowed.contains(&n.id), rests);
        }
        self.fx_overlays = overlays;
        self.update_preroll(ctx, &needs, canvas_px);
        // frames of clips no longer under the playhead are discarded by `receive_decoded`
        // (when scrubbing across many tracks dozens came at once otherwise); if the playhead
        // returns, the frame comes again from the decoder's cache. Likewise the
        // textures: otherwise a large project held one per clip after scrubbing (1–8 MB each at preview size).
        self.core.visible(&visible.iter().map(|id| lid(*id)).collect::<Vec<_>>());
        self.frames.retain(|id, _| visible.contains(id));
    }

    /// Preroll when stopped: if the playhead rests [`PREROLL_REST`] on a heavy layer (original above
    /// 1080p or high frame rate, see `preview::stream_hw`) without proxy, its stream is already
    /// opened, exactly as Play will request it; Play attaches it instead of seeking anew from the keyframe
    /// (4K: ~1 s). At most one (one hardware decoder); every change of place,
    /// edit, project, quality or preview size changes the wish and discards it, as do
    /// playback, pause and a running export.
    fn update_preroll(&mut self, ctx: &egui::Context, needs: &[Need], canvas_px: egui::Vec2) {
        let wish = if self.core.mode() == Mode::Stopped && !self.playing { self.preroll_wish(needs, canvas_px) } else { None };
        let Some((spec, i, (w, h), sfps)) = wish else {
            self.preroll = None;
            return;
        };
        let now = self.core_now();
        match &mut self.preroll {
            Some(p) if p.spec == spec => {
                if p.sent {
                    return;
                }
                if now - p.since < PREROLL_REST {
                    // a quiet UI does not draw: check once more after the rest time
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(PREROLL_REST - (now - p.since) + 0.01));
                    return;
                }
                if self.export.current().is_some() {
                    return;
                }
                p.sent = true;
                let n = &needs[i];
                let o = crate::playcore::Open { id: spec.id, key: spec.key, at: spec.at, gen: PREROLL_GEN, seq: 0 };
                self.starter.send(open_job(o, &n.clip, &n.media, n.media.path.clone(), (w, h), sfps, spec.alias));
            }
            _ => {
                self.preroll = Some(Preroll { spec, since: now, sent: false, stream: None });
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(PREROLL_REST + 0.01));
            }
        }
    }

    /// The layer for the preroll and what Play will request for it (as in `request_frame`):
    /// (wish, index in `needs`, decode size, stream frame rate)
    fn preroll_wish(&mut self, needs: &[Need], canvas_px: egui::Vec2) -> Option<(PrerollSpec, usize, (u32, u32), Rational)> {
        let i = needs.iter().position(|n| {
            n.prefetch.is_none() && n.overlay.is_none() && streamable(&n.clip) && crate::preview::stream_hw(&n.media, &n.media.path) && self.presence.get(&n.media.path)
        })?;
        let (id, c, m) = (needs[i].id, &needs[i].clip, &needs[i].media);
        let fps = self.project.settings.fps;
        if self.settings.use_proxies {
            // no finished proxy (per search) and no parts: Play would otherwise take the
            if self.proxies.cached(m.id, (self.settings.proxy_h, fps)) != Some(None) {
                return None;
            }
            // choice of source as on Play, without changing the remembered choice
            let prev = self.proxy_picks.get(&lid(id)).copied();
            let pick = self.stream_pick(lid(id), c, m, self.playhead);
            match prev {
                Some(p) => self.proxy_picks.insert(lid(id), p),
                None => self.proxy_picks.remove(&lid(id)),
            };
            if pick != crate::proxy::Pick::Whole {
                return None;
            }
        }
        let (div, half) = self.play_quality();
        let sfps = if half { Rational::new(fps.num, fps.den * 2) } else { fps };
        let cacheable = self.live.as_ref().is_none_or(|lv| lv.id != needs[i].layer.clip.id)
            && !matches!(self.pick, Some(crate::pro::Pick::Chroma(p)) if p == needs[i].layer.clip.id);
        let fxh = self.fx_hash(id, c, cacheable);
        let (key, w, h) = stream_spec(id, c, m, canvas_px, div as f32, sfps, fxh);
        let alias = stream_alias(c, m, (w, h), sfps, fxh);
        Some((PrerollSpec { id: lid(id), key, alias, at: self.playhead, revision: self.revision }, i, (w, h), sfps))
    }

    /// Request a frame for the layer (stream during playback, otherwise single frame).
    #[allow(clippy::too_many_arguments)]
    fn request_frame(
        &mut self,
        ctx: &egui::Context,
        id: ClipId,
        c: &Clip,
        m: &MediaRef,
        l: &Layer,
        canvas_px: egui::Vec2,
        prefetch_at: Option<Time>,
        scrub: bool,
        rests: bool,
    ) {
        let (div, half) = self.play_quality();
        let div = div as f32;
        let fps = self.project.settings.fps;
        // automatic quality, last level: preview with half frame rate
        let stream_fps = if half { Rational::new(fps.num, fps.den * 2) } else { fps };
        if !matches!(&c.content, ClipContent::Media { .. }) {
            return;
        }
        let cacheable = self.live.as_ref().is_none_or(|lv| lv.id != l.clip.id)
            && !matches!(self.pick, Some(crate::pro::Pick::Chroma(p)) if p == l.clip.id);
        let fxh = self.fx_hash(id, c, cacheable);
        let now = self.core_now();
        // also during transitions: the stream opened ahead begins exactly at the clip start
        if self.core.streaming() && streamable(c) {
            let (key, w, h) = stream_spec(id, c, m, canvas_px, div, stream_fps, fxh);
            // source (original/proxy parts) in the key: a change opens a replacement stream
            let pick = self.stream_pick(lid(id), c, m, prefetch_at.unwrap_or(self.playhead));
            let key = key ^ pick.tag();
            // in the fingerprint too: after splitting no donor stream over other parts
            let alias = stream_alias(c, m, (w, h), stream_fps, fxh) ^ pick.tag();
            let want = Want {
                id: lid(id),
                key,
                start: want_start(c, pick, self.playhead, prefetch_at),
                end: c.end(),
                prefetch: prefetch_at.is_some(),
                alias,
            };
            // present per background check (no file access per layer and UI frame: on
            // a sleeping NAS it blocked the UI thread)
            if self.presence.get(&m.path) {
                // The core says whether and from where: first stream, replacement after a change (the old one
                // keeps showing until the new one delivers), catching up, stalled stream
                if let Some(o) = self.core.want(&want, now) {
                    let rev = self.revision;
                    if let Some((sfps, s)) = self.preroll.take_if(|p| preroll_fits(&p.spec, &o, alias, rev)).and_then(|p| p.stream) {
                        self.core.attach_alias(o, sfps, s, now, alias);
                    } else {
                        let (path, offset) = self.stream_source(m, h, pick);
                        let mut job = open_job(o, c, m, path, (w, h), stream_fps, alias);
                        job.source_at = Time((job.source_at - offset).0.max(0));
                        self.starter.send(job);
                    }
                }
            }
            if prefetch_at.is_some() {
                return;
            }
            let primary = id == l.clip.id;
            if let Some(f) = self.core.pull(lid(id), now, primary) {
                if primary && self.core.mode() == Mode::Playing {
                    self.perf_frame_shown();
                }
                self.set_frame(ctx, id, key, &f);
            }
            return;
        }
        if prefetch_at.is_some() {
            return;
        }
        let (w, h) = decode_size(c, m, canvas_px, div);
        let src = still_src(c, m, l.t_rel, fps);
        let animated_fx = c.fx.effects.iter().any(|e| {
            matches!(
                e.id.as_str(),
                "shake"
                    | "zoom-pulse"
                    | "glitch"
                    | "rainbow"
                    | "strobe"
                    | "flash"
                    | "old-film"
                    | "warm-leak"
            )
        });
        let key = Self::frame_key(id, c, m, src, w, h, l.t_rel, animated_fx, fxh, fps);
        // missing file (background check): do not request at all, otherwise the job would stay open
        if !self.presence.get(&m.path) {
            return;
        }
        if !self.core.still(lid(id), key, now) {
            // same frame on a later tick while it is still open: the playhead rests (scrub window: now
            // the exact frame is decoded)
            if rests && !self.core.playing() && self.core.still_open(lid(id), key) {
                self.decoder.rest(id, key);
            }
        } else {
            // check the LUT file only when requesting, not per UI frame
            let lut = c.fx.lut.as_deref().filter(|p| std::path::Path::new(p).is_file()).map(cl_media::escape_path);
            let graph = cl_fx::preview_graph(c, w, h, l.t_rel.as_secs_f64(), None, lut.clone());
            let (path, at) = self.still_source(m, h, src, false);
            let window = reverse_window(c, m, path == m.path, graph.is_none(), self.core.playing() && self.core.rate() > 0.0, fps);
            // Stopped: scrub window (proxy first), with the effect graph if it can run over a window
            let scrub = (scrub && !self.core.playing() && scrub_graph_ok(c, graph.as_deref()) && !animated_fx).then(|| self.window_source(m, (w, h), src)).flatten().map(|s| {
                // at the window size; the clip time does not matter for such a graph
                let graph = graph.as_ref().and_then(|_| cl_fx::preview_graph(c, s.w, s.h, 0.0, None, lut));
                crate::preview::ScrubSpec { graph, ..s }
            });
            if scrub.is_some() {
                // a quiet UI does not draw: the next tick (same frame = rest) must come by itself
                ctx.request_repaint_after(crate::preview::EXACT_REST + std::time::Duration::from_millis(10));
            }
            self.decoder.send(Job::Frame {
                clip: id,
                key,
                path,
                at,
                w,
                h,
                graph,
                window,
                scrub,
            });
        }
    }

    pub fn player(&mut self, ui: &mut egui::Ui) {
        let t_player = std::time::Instant::now();
        let s = self.project.settings.clone();
        let (pw, ph) = (s.width.max(2) as f32, s.height.max(2) as f32);
        let controls_h = 34.0;
        let avail = ui.available_size() - vec2(0.0, controls_h);
        let fit_scale = ((avail.x - 16.0) / pw).min((avail.y - 16.0) / ph).max(0.01);
        let (area, area_resp) = ui.allocate_exact_size(avail, egui::Sense::click_and_drag());
        self.player_zoom_input(ui, &area_resp, area, fit_scale, pw, ph);
        let scale = fit_scale * self.player_zoom;
        let canvas_size = vec2(pw * scale, ph * scale);
        let canvas = Rect::from_center_size(area.center() + self.player_pan, canvas_size);
        let ppp = ui.ctx().pixels_per_point();
        let layers = self.layers_at(self.playhead);
        self.update_layers(ui.ctx(), &layers, canvas_size * ppp);
        self.shader_mix(ui.ctx(), &layers, canvas_size * ppp);

        let painter = ui.painter_at(area);
        painter.rect_filled(canvas, 0.0, Color32::BLACK);
        let content = painter.with_clip_rect(canvas.intersect(area));
        let regions = self.draw_layers(&content, canvas, scale, &layers);
        // waiting for a frame: the last one stays, below it a thin running line. If nothing comes after
        // 8 s (file unreadable, removed medium), the line ends.
        let wait_id = egui::Id::new("player-wait");
        let waiting = self.waiting_for_frame();
        let now = ui.input(|i| i.time);
        let since = waiting.then(|| ui.data(|d| d.get_temp::<f64>(wait_id)).unwrap_or(now));
        ui.data_mut(|d| match since {
            Some(s) => d.insert_temp(wait_id, s),
            None => d.remove::<f64>(wait_id),
        });
        if theme::loading(ui.ctx(), wait_id, since.is_some_and(|s| now - s < 8.0)) {
            let vis = canvas.intersect(area);
            crate::widgets::busy_line(&painter, Rect::from_min_max(pos2(vis.left(), vis.bottom() - 2.0), vis.max));
        }
        if crate::app::perf() {
            let us = t_player.elapsed().as_micros() as u64;
            PERF_PLAYER_SUM_US.fetch_add(us, std::sync::atomic::Ordering::Relaxed);
            PERF_PLAYER_MAX_US.fetch_max(us, std::sync::atomic::Ordering::Relaxed);
        }
        // drop from the asset area directly in the player
        if let Some(payload) = area_resp.dnd_release_payload::<DragAsset>() {
            let on = area_resp
                .hover_pos()
                .and_then(|p| regions.iter().rev().find(|r| r.contains(p)).map(|r| r.clip));
            self.drop_asset(&payload, self.playhead, None, on);
        } else if area_resp.dnd_hover_payload::<DragAsset>().is_some() {
            painter.rect_stroke(
                canvas,
                0.0,
                egui::Stroke::new(2.0_f32, theme::ACCENT()),
                egui::StrokeKind::Inside,
            );
        }
        if area_resp.clicked() || area_resp.drag_started() {
            crate::app::release_text_focus(ui.ctx());
        }
        if !self.player_pick(ui, &area_resp, &regions) && !self.censor_gizmo(ui, &area_resp, &regions) {
            self.player_interact(ui, &area_resp, canvas, scale, &regions);
        }
        // platform controls (top ~10 %, bottom ~20 %, right ~12 %): preview only
        if self.safe_area && ph > pw {
            let (w, h) = (canvas.width(), canvas.height());
            let zones = [
                Rect::from_min_size(canvas.min, vec2(w, h * 0.10)),
                Rect::from_min_max(canvas.min + vec2(0.0, h * 0.80), canvas.max),
                Rect::from_min_max(canvas.min + vec2(w * 0.88, h * 0.10), canvas.max - vec2(0.0, h * 0.20)),
            ];
            let line = egui::Stroke::new(1.0_f32, Color32::from_white_alpha(70));
            for z in zones {
                content.rect_filled(z, 0.0, Color32::from_black_alpha(70));
                // hatching
                let hatch = content.with_clip_rect(z.intersect(canvas.intersect(area)));
                let mut x = z.left() - z.height();
                while x < z.right() {
                    hatch.line_segment([pos2(x, z.bottom()), pos2(x + z.height(), z.top())], egui::Stroke::new(1.0_f32, Color32::from_white_alpha(18)));
                    x += 12.0;
                }
                content.rect_stroke(z, 0.0, line, egui::StrokeKind::Inside);
            }
        }
        area_resp.context_menu(|ui| self.player_menu(ui));
        if self.voiceover.recorder.is_some() {
            painter.circle_filled(canvas.left_top() + vec2(14.0, 14.0), 5.0, theme::DANGER);
            painter.text(
                canvas.left_top() + vec2(24.0, 14.0),
                egui::Align2::LEFT_CENTER,
                crate::tr("REC"),
                egui::FontId::proportional(theme::FS_UI),
                Color32::WHITE,
            );
        }
        if self.project.duration() == Time::ZERO {
            painter.text(
                canvas.center() - vec2(0.0, 10.0),
                egui::Align2::CENTER_CENTER,
                icon::FILM_SLATE,
                egui::FontId::proportional(26.0), // icon glyph in the empty state
                theme::TEXT_FAINT(),
            );
            painter.text(
                canvas.center() + vec2(0.0, 18.0),
                egui::Align2::CENTER_CENTER,
                crate::tr(self.t("drop-hint")),
                egui::FontId::proportional(theme::FS_TEXT),
                theme::TEXT_DIM(),
            );
        }
        let ids: Vec<ClipId> = layers.iter().map(|l| l.clip.id).collect();
        self.scopes.show(ui, canvas.intersect(area), &ids);
        self.player_controls(ui, controls_h);
    }

    /// Draw all layers in `canvas` (player and external preview window).
    fn draw_layers(
        &self,
        content: &egui::Painter,
        canvas: Rect,
        scale: f32,
        layers: &[Layer],
    ) -> Vec<Region> {
        let s = &self.project.settings;
        let (pw, ph) = (s.width.max(2) as f32, s.height.max(2) as f32);
        let mut regions: Vec<Region> = Vec::new();
        // lowest shown frame: stays while the next clip has no frame yet
        // (only in the same project: another never shows the previous one's frame)
        let held_id = egui::Id::new("player-held-frame");
        let held_for = egui::Id::new(&self.project_path).value();
        let mut bottom = true;
        // layer with a blend mode: its shapes since this index are redrawn with the mode once it is done
        let mut blended: Option<(usize, Blend)> = None;
        // a layer reading the colours below: the whole stack is drawn offscreen
        let mut stack = crate::blend::stack(content, layers.iter().any(|l| l.clip.fx.blend.reads_backdrop()));
        for l in layers {
            if let Some((from, m)) = blended.take() {
                crate::blend::apply(content, from, m, stack.as_mut());
            }
            let c = &l.clip;
            if !c.fx.blend.is_normal() {
                blended = Some((crate::blend::mark(content), c.fx.blend));
            }
            let mut ev = c.eval_at(l.t_rel, pw, ph);
            if let Some((id, lt)) = self.gizmo.live {
                if id == c.id {
                    ev.x = lt.x;
                    ev.y = lt.y;
                    ev.scale = lt.scale;
                    ev.rotation_deg = lt.rotation_deg;
                }
            }
            if let Some((_, k)) = self.gizmo.live_crop.filter(|l| l.0 == c.id) {
                ev.crop = k;
            }
            let tr = Transform {
                x: ev.x,
                y: ev.y,
                scale: ev.scale,
                rotation_deg: ev.rotation_deg,
            };
            let alpha = (ev.opacity * l.alpha).clamp(0.0, 1.0);
            let center = canvas.center() + vec2(ev.x, ev.y) * scale;
            let angle = ev.rotation_deg.to_radians();
            match &c.content {
                ClipContent::Media { .. } => {
                    // shader transition: the blended frame (finished layers on the whole area) instead of A,
                    // B is dropped
                    let mixed = match (self.shader_preview.current, &self.shader_preview.tex) {
                        (Some((_, b)), _) if b == c.id => continue,
                        (Some((a, _)), Some(t)) if a == c.id => Some(t),
                        _ => None,
                    };
                    if let Some(t) = mixed {
                        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                        content.image(t.id(), canvas, uv, Color32::WHITE);
                        // effect elements on top: their blended version (as the export on the
                        // finished transition)
                        let corners = [canvas.left_top(), canvas.right_top(), canvas.right_bottom(), canvas.left_bottom()];
                        for (fx_tex, mk, k) in &self.shader_preview.fx {
                            draw_fx(content, t.id(), fx_tex.id(), corners, corners, mk, *k, canvas);
                        }
                    }
                    let Some(tex) = self.frames.get(&c.id).map(|f| &f.1) else {
                        if std::mem::take(&mut bottom) && mixed.is_none() {
                            let held = content.ctx().data(|d| d.get_temp::<(u64, egui::TextureHandle)>(held_id));
                            if let Some((_, h)) = held.filter(|h| h.0 == held_for) {
                                let hs = h.size_vec2();
                                let fit = (canvas.width() / hs.x).min(canvas.height() / hs.y);
                                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                                content.image(h.id(), Rect::from_center_size(canvas.center(), hs * fit), uv, Color32::WHITE);
                            }
                        }
                        continue;
                    };
                    if std::mem::take(&mut bottom) {
                        content.ctx().data_mut(|d| d.insert_temp(held_id, (held_for, tex.clone())));
                    }
                    let ts = tex.size_vec2();
                    let fit = (canvas.width() / ts.x).min(canvas.height() / ts.y) * ev.scale;
                    let region = Region {
                        clip: c.id,
                        center,
                        size: ts * fit,
                        angle,
                        tr,
                        crop: ev.crop,
                    };
                    if mixed.is_some() {
                        regions.push(region);
                        continue;
                    }
                    // crop as a section of the texture; the rest stays in its place
                    let k = ev.crop;
                    let uvs = [(k.left, k.top), (1.0 - k.right, k.top), (1.0 - k.right, 1.0 - k.bottom), (k.left, 1.0 - k.bottom)];
                    let shown = uvs.map(|(u, v)| region.corner(2.0 * u - 1.0, 2.0 * v - 1.0));
                    let mut mesh = egui::Mesh::with_texture(tex.id());
                    let col = Color32::from_white_alpha((alpha * 255.0) as u8);
                    for (pos, (u, v)) in shown.into_iter().zip(uvs) {
                        mesh.vertices.push(egui::epaint::Vertex { pos, uv: pos2(u, v), color: col });
                    }
                    mesh.indices.extend([0, 1, 2, 0, 2, 3]);
                    content.add(egui::Shape::mesh(mesh));
                    // masked effect/filter elements on top: second version only inside the mask
                    let corners = [
                        region.corner(-1.0, -1.0),
                        region.corner(1.0, -1.0),
                        region.corner(1.0, 1.0),
                        region.corner(-1.0, 1.0),
                    ];
                    for (base, did, mk, k) in &self.fx_overlays {
                        if *base != c.id || *k <= 0.001 {
                            continue;
                        }
                        let Some((_, fx_tex)) = self.frames.get(did) else {
                            continue;
                        };
                        draw_fx(content, tex.id(), fx_tex.id(), corners, shown, mk, alpha * k, canvas);
                    }
                    regions.push(region);
                }
                ClipContent::Effect(_) | ClipContent::Filter(_) => {
                    // show the mask of the selected element as an outline
                    if self.selected == Some(c.id) {
                        if let Some(mk) = &c.fx.mask {
                            let (polys, _) = crate::fx_mask::polygons(mk, canvas);
                            for poly in polys {
                                content.add(egui::Shape::closed_line(
                                    poly,
                                    egui::Stroke::new(1.5_f32, theme::ACCENT()),
                                ));
                            }
                        }
                    }
                }
                ClipContent::Text(st) => {
                    let size = self.draw_text(
                        content,
                        st,
                        center,
                        ev.scale * scale,
                        angle,
                        alpha,
                        canvas.width(),
                        st.karaoke_lit(c.duration, l.t_rel),
                    );
                    regions.push(Region {
                        clip: c.id,
                        center,
                        size,
                        angle,
                        tr,
                        crop: Crop::default(),
                    });
                }
            }
        }
        if let Some((from, m)) = blended {
            crate::blend::apply(content, from, m, stack.as_mut());
        }
        if let Some(s) = stack {
            s.finish(content);
        }
        regions
    }

    /// Preview in its own window (e.g. on the second screen, F11 = full screen).
    pub fn external_preview(&mut self, ctx: &egui::Context) {
        let init = egui::Id::new("ext-preview-init");
        if !self.ext_preview {
            ctx.data_mut(|d| d.remove::<u8>(init));
            return;
        }
        let vid = egui::ViewportId::from_hash_of("cutline-preview");
        // in the first frames after opening explicitly bring it to the front: a setting in the
        // builder has no effect on Windows, the window would lie behind the main window
        let n = ctx.data(|d| d.get_temp::<u8>(init)).unwrap_or(0);
        if n < 4 {
            ctx.data_mut(|d| d.insert_temp(init, n + 1));
            ctx.send_viewport_cmd_to(vid, egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            ctx.send_viewport_cmd_to(vid, egui::ViewportCommand::Focus);
            ctx.request_repaint();
        }
        let mut builder = egui::ViewportBuilder::default()
            .with_title(crate::tr("Cutline – Preview"))
            .with_inner_size([960.0, 540.0])
            .with_min_inner_size([320.0, 180.0]);
        // open on the main window's screen first; drag it to the second from there
        // only on opening: a permanently set position pins the window
        if let Some(r) = ctx.input(|i| i.viewport().outer_rect).filter(|_| n < 4) {
            builder = builder.with_position(r.min + vec2(80.0, 80.0));
        }
        let mut ext_full = self.ext_full;
        let mut toggle_full = false;
        ctx.show_viewport_immediate(vid, builder, |ctx, _| {
            egui::CentralPanel::default()
                .frame(egui::Frame::default().fill(Color32::BLACK))
                .show(ctx, |ui| {
                    let s = self.project.settings.clone();
                    let (pw, ph) = (s.width.max(2) as f32, s.height.max(2) as f32);
                    let area = ui.max_rect();
                    let scale = (area.width() / pw).min(area.height() / ph);
                    let canvas =
                        Rect::from_center_size(area.center(), vec2(pw * scale, ph * scale));
                    let layers = self.layers_at(self.playhead);
                    let painter = ui.painter_at(area);
                    self.draw_layers(&painter.with_clip_rect(canvas), canvas, scale, &layers);
                    let r = ui.interact(area, ui.id().with("ext"), egui::Sense::click());
                    if r.double_clicked() {
                        toggle_full = true;
                    }
                });
            if ctx.input(|i| i.key_pressed(egui::Key::F11) || (ext_full && i.key_pressed(egui::Key::Escape))) {
                toggle_full = true;
            }
            // full screen as a borderless, maximized window: real full screen of a second
            // viewport makes egui/winit hang on Windows.
            if toggle_full {
                let full = !ext_full;
                ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(!full));
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(full));
                ext_full = full;
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
                self.toggle_play();
            }
            if ctx.input(|i| i.viewport().close_requested()) {
                self.ext_preview = false;
                ext_full = false;
            }
        });
        self.ext_full = ext_full;
        if self.playing {
            ctx.request_repaint_of(vid);
        }
    }

    /// Text as in the export: box, outline, shadow, alignment, line spacing; `lit`: words
    /// in the karaoke colour. Returns the size of the text block (screen).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &self,
        p: &egui::Painter,
        st: &TextStyle,
        center: egui::Pos2,
        k: f32,
        angle: f32,
        alpha: f32,
        canvas_w: f32,
        lit: Option<std::ops::Range<usize>>,
    ) -> egui::Vec2 {
        let (txt, own) = st.shown();
        let px = (st.size * k).max(2.0);
        let font = egui::FontId::new(px, self.font_family(st.font_family.as_deref()));
        let wrap = if st.auto_wrap {
            canvas_w * 0.9
        } else {
            f32::INFINITY
        };
        let a = |c: [u8; 4]| {
            Color32::from_rgba_unmultiplied(c[0], c[1], c[2], (c[3] as f32 * alpha) as u8)
        };
        // karaoke: byte range of the highlighted words and their colour
        let hi = st.karaoke.as_ref().zip(lit).and_then(|(kar, lit)| {
            let w = cl_core::word_ranges(&txt);
            Some((w.get(lit.start)?.start..w.get(lit.end - 1)?.end, a(kar.color)))
        });
        // pieces of one color (whitespace shows none). All layers are laid out in the same pieces: there
        // is no kerning between them, so outline and shadow would not lie under their letters
        let mut runs: Vec<(std::ops::Range<usize>, Color32)> = Vec::new();
        for ((at, ch), own) in txt.char_indices().zip(own) {
            let col = match &hi {
                Some((r, hc)) if r.contains(&at) => *hc,
                _ => a(own.unwrap_or(st.color)),
            };
            let end = at + ch.len_utf8();
            match runs.last_mut() {
                Some((r, c)) if *c == col || ch.is_whitespace() => r.end = end,
                _ => runs.push((at..end, col)),
            }
        }
        // `all`: everything in one color (outline, shadow)
        let job = |all: Option<Color32>| {
            let mut j = egui::text::LayoutJob::default();
            let fmt = |color| egui::TextFormat {
                font_id: font.clone(),
                color,
                line_height: Some(px * 1.25 * st.line_spacing.max(0.5)),
                italics: st.italic,
                ..Default::default()
            };
            if runs.is_empty() {
                j.append("", 0.0, fmt(a(st.color)));
            }
            for (r, col) in &runs {
                j.append(&txt[r.clone()], 0.0, fmt(all.unwrap_or(*col)));
            }
            j.wrap.max_width = wrap;
            j.halign = match st.align {
                x if x < 0 => egui::Align::LEFT,
                x if x > 0 => egui::Align::RIGHT,
                _ => egui::Align::Center,
            };
            j
        };
        let galley = p.layout_job(job(None));
        let size = galley.size();
        let rot = |v: egui::Vec2| {
            let (s, c) = angle.sin_cos();
            vec2(v.x * c - v.y * s, v.x * s + v.y * c)
        };
        // anchor point for TextShape: top left of the galley (with centre alignment the
        // galley lies around x = 0)
        let x_off = match st.align {
            x if x < 0 => -size.x / 2.0,
            x if x > 0 => size.x / 2.0,
            _ => 0.0,
        };
        let anchor = center + rot(vec2(x_off, -size.y / 2.0));
        if let Some(bg) = st.background {
            let pad = (px * 0.25).max(3.0);
            let pts: Vec<egui::Pos2> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .iter()
                .map(|(sx, sy)| {
                    center
                        + rot(vec2(
                            sx * (size.x / 2.0 + pad),
                            sy * (size.y / 2.0 + pad * 0.6),
                        ))
                })
                .collect();
            p.add(egui::Shape::convex_polygon(pts, a(bg), egui::Stroke::NONE));
        }
        // like the export: whole project pixels × scale, under the first print only
        let sh = st.shadow_style.unwrap_or_default();
        let (dx, dy) = sh.offset();
        let sigma = sh.sigma();
        if st.shadow && sigma > 0.0 {
            // soft (approximation of the export's gaussian blur): 17 copies, one at the offset and
            // 8 each on rings of 1 and 2 sigma; each so faint that where all overlap (inside wide
            // strokes) they add up to the shadow's opacity, towards the edges fewer overlap
            let rings = [(0.0, 1), (1.0, 8), (2.0, 8)];
            let n = rings.iter().map(|r| r.1).sum::<usize>() as f32;
            let total = sh.color[3] as f32 / 255.0 * alpha;
            let each = ((1.0 - (1.0 - total).powf(1.0 / n)) * 255.0).round() as u8;
            let [r, g, b, _] = sh.color;
            let sg = p.layout_job(job(Some(Color32::from_rgba_unmultiplied(r, g, b, each))));
            for (ri, (radius, count)) in rings.into_iter().enumerate() {
                for i in 0..count {
                    // the outer ring between the inner one's copies
                    let ang = (i as f32 + if ri == 2 { 0.5 } else { 0.0 }) / count as f32 * std::f32::consts::TAU;
                    let off = vec2(dx as f32, dy as f32) + vec2(ang.cos(), ang.sin()) * radius * sigma;
                    p.add(egui::epaint::TextShape::new(anchor + rot(off * k), sg.clone(), Color32::BLACK).with_angle(angle));
                }
            }
        } else if st.shadow && (dx, dy) != (0, 0) {
            let sg = p.layout_job(job(Some(a(sh.color))));
            let off = rot(vec2(dx as f32, dy as f32) * k);
            p.add(egui::epaint::TextShape::new(anchor + off, sg, Color32::BLACK).with_angle(angle));
        }
        if let Some((w, col)) = st.outline {
            let og = p.layout_job(job(Some(a(col))));
            let r = (w * k).clamp(0.6, 12.0);
            for i in 0..12 {
                let ang = i as f32 / 12.0 * std::f32::consts::TAU;
                p.add(
                    egui::epaint::TextShape::new(
                        anchor + rot(vec2(ang.cos(), ang.sin()) * r),
                        og.clone(),
                        Color32::BLACK,
                    )
                    .with_angle(angle),
                );
            }
        }
        p.add(egui::epaint::TextShape::new(anchor, galley, a(st.color)).with_angle(angle));
        if st.bold {
            // imitate bold when the font has no bold face of its own
            let g2 = p.layout_job(job(None));
            p.add(
                egui::epaint::TextShape::new(anchor + rot(vec2(px * 0.03, 0.0)), g2, a(st.color))
                    .with_angle(angle),
            );
        }
        size
    }

    /// Control bar: time on the left, Play in the middle, chips on the right.
    /// Level meter (peak with decay and hold line), red from −1 dBFS
    fn level_meter(&mut self, ui: &mut egui::Ui) {
        let (l, r) = self
            .audio
            .as_ref()
            .map(|a| a.take_peaks())
            .unwrap_or((0.0, 0.0));
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        for (i, v) in [l, r].into_iter().enumerate() {
            let cur = &mut self.meter[i];
            cur.0 = v.max(cur.0 - dt * 1.2);
            if v >= cur.1 {
                cur.1 = v;
                cur.2 = 1.0;
            } else {
                cur.2 -= dt;
                if cur.2 <= 0.0 {
                    cur.1 = (cur.1 - dt * 0.6).max(cur.0);
                }
            }
        }
        let (rect, resp) = ui.allocate_exact_size(vec2(14.0, 22.0), egui::Sense::hover());
        let db = |v: f32| if v <= 1e-5 { -60.0 } else { 20.0 * v.log10() };
        let y_of = |v: f32| rect.bottom() - rect.height() * ((db(v) + 60.0) / 60.0).clamp(0.0, 1.0);
        let p = ui.painter();
        for i in 0..2 {
            let x0 = rect.left() + i as f32 * 7.0;
            let bar = Rect::from_min_max(pos2(x0, rect.top()), pos2(x0 + 5.0, rect.bottom()));
            p.rect_filled(bar, 1.0, theme::BG_HOVER());
            let (v, hold, _) = self.meter[i];
            let col = if db(v) > -1.0 {
                theme::DANGER
            } else if db(v) > -9.0 {
                theme::WARN
            } else {
                theme::SUCCESS
            };
            p.rect_filled(
                Rect::from_min_max(pos2(bar.left(), y_of(v)), bar.max),
                1.0,
                col,
            );
            if hold > 1e-4 {
                let y = y_of(hold);
                p.line_segment(
                    [pos2(bar.left(), y), pos2(bar.right(), y)],
                    egui::Stroke::new(
                        1.0_f32,
                        if db(hold) > -1.0 {
                            theme::DANGER
                        } else {
                            theme::TEXT_DIM()
                        },
                    ),
                );
            }
        }
        resp.on_hover_text(crate::tr(format!(
            "Level L {:.0} dB · R {:.0} dB",
            db(self.meter[0].1),
            db(self.meter[1].1)
        )));
        if self.playing {
            ui.ctx().request_repaint_after(self.play_repaint_delay());
        }
    }

    /// Set the playback volume; `save` only once the change is complete
    pub fn set_volume(&mut self, v: crate::audio::Volume, save: bool) {
        self.volume = v;
        crate::audio::set_volume(v);
        if save {
            self.save_last_used();
        }
    }

    pub fn step_volume(&mut self, up: bool) {
        self.set_volume(self.volume.step(up), true);
    }

    /// Speaker next to the level meter: click = mute/unmute, mouse wheel = 5 % steps, on
    /// hover a slider above it (own layer, takes no room from the bar).
    fn volume_button(&mut self, ui: &mut egui::Ui) {
        let v = self.volume;
        let glyph = if v.muted || v.percent <= 0.0 {
            icon::SPEAKER_SLASH
        } else if v.percent < 50.0 {
            icon::SPEAKER_LOW
        } else {
            icon::SPEAKER_HIGH
        };
        let tip = if v.muted {
            "Playback volume: muted".to_string()
        } else {
            format!("Playback volume: {:.0} %", v.percent)
        };
        let r = theme::icon_button(ui, glyph, crate::keymap::with_key(&tip, &self.key_of("playback_mute")), true, false);
        if r.clicked() {
            self.set_volume(crate::audio::Volume { muted: !v.muted, ..v }, true);
        }
        let pop = r.id.with("volume");
        if r.hovered() {
            // shortcut: one step per wheel event (touchpads deliver many small ones), enough for mouse wheels
            let steps: Vec<bool> = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::MouseWheel { delta, .. } if delta.y != 0.0 => Some(delta.y > 0.0),
                        _ => None,
                    })
                    .collect()
            });
            for up in steps {
                self.step_volume(up);
            }
        }
        // open while the mouse is on the icon or the slider (or drags it)
        let last: Option<Rect> = ui.data(|d| d.get_temp(pop));
        let keep = last.is_some_and(|rect| {
            let near = rect.expand(8.0);
            ui.input(|i| {
                i.pointer.hover_pos().is_some_and(|p| near.contains(p))
                    || (i.pointer.primary_down() && i.pointer.press_origin().is_some_and(|p| near.contains(p)))
            })
        });
        if !(r.hovered() || keep) {
            ui.data_mut(|d| d.remove::<Rect>(pop));
            return;
        }
        let area = egui::Area::new(pop)
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(r.rect.left_top() - vec2(0.0, 2.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(150.0);
                    let mut p = self.volume.percent;
                    let e = crate::widgets::Slider::new(&mut p, 0.0..=100.0).suffix("%").default(100.0).show(ui);
                    if e.changed {
                        self.set_volume(crate::audio::Volume { percent: p, muted: false }, false);
                    }
                    if e.commit {
                        self.save_last_used();
                    }
                });
            });
        ui.data_mut(|d| d.insert_temp(pop, area.response.rect));
    }

    fn player_controls(&mut self, ui: &mut egui::Ui, h: f32) {
        let fps = self.project.settings.fps;
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), egui::Sense::hover());
        let left = Rect::from_min_max(bar.min, pos2(bar.center().x - 24.0, bar.max.y));
        let right = Rect::from_min_max(pos2(bar.center().x + 24.0, bar.min.y), bar.max);
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(left)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.add_space(4.0);
                self.level_meter(ui);
                self.volume_button(ui);
                ui.label(
                    RichText::new(crate::tr(self.playhead.timecode(fps)))
                        .color(theme::TEXT())
                        .monospace(),
                );
                let total = format!("/ {}", self.project.duration().timecode(fps));
                let need = ui
                    .painter()
                    .layout_no_wrap(
                        total.clone(),
                        egui::TextStyle::Monospace.resolve(ui.style()),
                        theme::TEXT_DIM(),
                    )
                    .size()
                    .x
                    + 8.0;
                if ui.available_width() > need {
                    ui.label(
                        RichText::new(crate::tr(total))
                            .color(theme::TEXT_DIM())
                            .monospace(),
                    );
                }
            },
        );
        let pr = ui.put(
            Rect::from_center_size(bar.center(), vec2(36.0, 28.0)),
            egui::Button::new("").frame(false),
        );
        // icon changes smoothly: Play fades out, Pause in (and vice versa)
        let k = theme::fade(ui.ctx(), pr.id.with("glyph"), self.playing, theme::MOTION_FAST);
        for (glyph, a) in [(icon::PLAY, 1.0 - k), (icon::PAUSE, k)] {
            if a > 0.0 {
                // icon glyph: large play button
                ui.painter().text(pr.rect.center(), egui::Align2::CENTER_CENTER, glyph, egui::FontId::proportional(19.0), theme::TEXT().gamma_multiply(a));
            }
        }
        if pr
            .on_hover_text(crate::tr(format!(
                "{}  (Space)",
                if self.playing {
                    self.t("pause")
                } else {
                    self.t("play")
                }
            )))
            .clicked()
        {
            self.toggle_play();
        }
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(right).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            // the labelled chips need about 350 px; below that they ran under the play button
            let compact = ui.available_width() < 360.0;
            let (g, tip) = if self.player_max { (icon::CORNERS_IN, "Normal view (F)") } else { (icon::CORNERS_OUT, "Large player (F)") };
            if theme::icon_button(ui, g, tip, true, self.player_max).clicked() {
                self.player_max = !self.player_max;
            }
            if theme::icon_button(ui, icon::MONITOR_PLAY, "Preview in its own window (second screen, double-click or F11 = fullscreen)", true, self.ext_preview).clicked() {
                self.ext_preview = !self.ext_preview;
            }
            if theme::icon_button(ui, icon::CHART_BAR, "Scopes", true, self.scopes.on).clicked() {
                self.toggle_scopes();
            }
            self.player_zoom_chip(ui, compact);
            // chip short (½, ¼), tooltip with the same words as everywhere: Full, Half, Quarter
            let (q, word) = match self.settings.preview_div {
                1 => ("Full", "Full"),
                2 => ("½", "Half"),
                _ => ("¼", "Quarter"),
            };
            let qlabel = if compact { icon::MONITOR.to_string() } else { format!("{} {}", icon::MONITOR, crate::tr(q)) };
            if theme::chip(ui, &qlabel).on_hover_text(crate::tr(format!("Preview quality: {}", crate::tr(word)))).clicked() {
                self.settings.preview_div = match self.settings.preview_div {
                    1 => 2,
                    2 => 4,
                    _ => 1,
                };
                self.invalidate_preview();
            }
            // automatic quality during playback: small indicator next to the chip, fades in and out
            let auto_id = egui::Id::new("player-auto-quality");
            let k = theme::fade(ui.ctx(), auto_id, self.core.playing() && self.core.quality.level > 0, theme::MOTION);
            if self.core.quality.level > 0 {
                let (div, half) = self.play_quality();
                let fps = self.project.settings.fps.as_f64();
                let txt = format!(
                    "{}{}",
                    match div {
                        2 => "½",
                        4 => "¼",
                        _ => "",
                    },
                    if half { format!(" {:.0} fps", fps / 2.0) } else { String::new() }
                );
                ui.data_mut(|d| d.insert_temp(auto_id, txt));
            }
            if k > 0.01 {
                let txt = ui.data(|d| d.get_temp::<String>(auto_id)).unwrap_or_default();
                ui.add(egui::Label::new(RichText::new(txt.trim()).size(theme::FS_HINT).color(theme::ACCENT().gamma_multiply(k))))
                    .on_hover_text(crate::tr("Preview quality lowered automatically during playback"));
            }
            let aspect = AspectPreset::PRESETS.iter().find(|(_, p)| *p == self.project.settings.aspect).map(|(n, _)| *n).unwrap_or("Custom");
            let alabel = if compact { icon::FRAME_CORNERS.to_string() } else { format!("{} {aspect}", icon::FRAME_CORNERS) };
            let resp = theme::chip(ui, &alabel).on_hover_text(crate::tr(format!("{}: {aspect}", self.t("aspect"))));
            let popup = ui.make_persistent_id("aspect-popup");
            if resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup_above_or_below_widget(ui, popup, &resp, egui::AboveOrBelow::Above, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(120.0);
                for (n, p) in AspectPreset::PRESETS {
                    if ui.selectable_label(self.project.settings.aspect == p, crate::tr(n)).clicked() {
                        self.set_aspect(p);
                    }
                }
            });
            // preview speed: only how fast the player runs, never project or export
            let speed = self.core.speed();
            let resp = theme::chip(ui, &speed_label(speed)).on_hover_text(crate::tr("Playback speed"));
            let popup = ui.make_persistent_id("speed-popup");
            if resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup_above_or_below_widget(ui, popup, &resp, egui::AboveOrBelow::Above, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(64.0);
                for s in SPEEDS {
                    if ui.selectable_label((speed - s).abs() < 1e-6, speed_label(s)).clicked() {
                        self.core.set_speed(s, self.core_now());
                        self.run_core();
                        self.save_last_used();
                    }
                }
            });
        });
    }

    /// Right click in the player: the same commands as in the player bar and the quick actions.
    fn player_menu(&mut self, ui: &mut egui::Ui) {
        use crate::timeline::menu_item;
        if menu_item(ui, icon::IMAGE, "Save still frame …", "") {
            let ctx = ui.ctx().clone();
            self.tool_thumbnail(&ctx);
        }
        ui.separator();
        if menu_item(ui, icon::MAGNIFYING_GLASS, "Fit", "Alt+Shift+Z") {
            self.player_zoom = 1.0;
            self.player_pan = egui::Vec2::ZERO;
        }
        let ext = if self.ext_preview { icon::CHECK } else { icon::MONITOR_PLAY };
        if menu_item(ui, ext, "Preview in its own window", "") {
            self.ext_preview = !self.ext_preview;
        }
        let max = if self.player_max { icon::CHECK } else { icon::CORNERS_OUT };
        if menu_item(ui, max, "Large player", &self.key_of("max")) {
            self.player_max = !self.player_max;
        }
        let sa = if self.safe_area { icon::CHECK } else { icon::DEVICE_MOBILE };
        if menu_item(ui, sa, "Safe area", "") {
            self.safe_area = !self.safe_area;
            self.save_last_used();
        }
    }

    pub fn set_aspect(&mut self, p: AspectPreset) {
        let mut s = self.project.settings.clone();
        if p == AspectPreset::Original {
            if let Some(m) = self.project.media.iter().find(|m| m.width > 0) {
                s.width = m.width;
                s.height = m.height;
            }
            s.aspect = p;
        } else {
            s.apply_aspect(p);
        }
        if s.platform
            .as_deref()
            .and_then(crate::export_ui::platform)
            .is_some_and(|pl| !pl.fits(&s))
        {
            s.platform = None;
        }
        if s != self.project.settings {
            // format changes and there are frames: first ask how they should be fitted again
            if (s.width, s.height) != (self.project.settings.width, self.project.settings.height) && self.has_visual_clips() {
                self.aspect_fit = Some(s);
            } else {
                self.apply(EditOp::SetSettings { settings: s });
            }
        }
    }
}
