//! Fine cutting: time by number input (start, duration, source start), nudging by frames
//! (Alt+←/→), roll and slip by Alt-dragging, paste attributes (Ctrl+Alt+V) and groups.

use cl_core::{Clip, ClipContent, ClipId, CoreError, Edge, EditOp, MediaKind, OpSource, Time};
use eframe::egui::{self, RichText};

use crate::app::App;
use crate::theme;

/// What „Paste attributes“ takes over
#[derive(Debug, Clone, Copy)]
pub struct PasteAttrs {
    pub look: bool,
    pub transform: bool,
    pub opacity: bool,
    pub anim: bool,
    pub audio: bool,
    pub speed: bool,
    pub text: bool,
}

impl Default for PasteAttrs {
    fn default() -> Self {
        Self {
            look: true,
            transform: false,
            opacity: true,
            anim: true,
            audio: false,
            speed: false,
            text: true,
        }
    }
}

impl PasteAttrs {
    pub fn apply(&self, src: &Clip, dst: &mut Clip) {
        if self.look {
            let mut fx = src.fx.clone();
            fx.keep_bound(&dst.fx);
            dst.fx = fx;
        }
        if self.transform {
            dst.transform = src.transform;
            dst.crop = src.crop;
            dst.keyframes = src.keyframes.clone();
        }
        if self.opacity {
            dst.opacity = src.opacity;
        }
        if self.anim {
            dst.anim = src.anim.clone();
        }
        if self.audio {
            dst.volume_db = src.volume_db;
            dst.audio = src.audio.clone();
            dst.fade_in = src.fade_in;
            dst.fade_out = src.fade_out;
        }
        if self.speed {
            dst.fx.speed_curve = src.fx.speed_curve.clone();
            dst.fx.reverse = src.fx.reverse;
        }
        if self.text {
            if let (ClipContent::Text(s), ClipContent::Text(d)) = (&src.content, &mut dst.content) {
                let (text, colors) = (std::mem::take(&mut d.text), std::mem::take(&mut d.colors));
                *d = cl_core::TextStyle { text, colors, ..s.clone() };
            }
        }
    }
}

/// Limits for a clip's source start (video/audio: length of the source)
pub fn source_limit(app: &App, c: &Clip) -> Option<f64> {
    match &c.content {
        ClipContent::Media {
            media,
            kind: MediaKind::Video | MediaKind::Audio,
        } => {
            let len = app.project.media(*media)?.duration.as_secs_f64();
            Some((len - c.duration.as_secs_f64() * c.speed.max(0.01) as f64).max(0.0))
        }
        _ => None,
    }
}

/// Input in the „Timing“ section → new values, rounded to frames. `None` if nothing
/// changes or the duration drops below one frame (0, negative: input is discarded).
fn timing_edit(c: &Clip, start: f64, dur: f64, src: f64, fps: f64) -> Option<(Time, Time, Time)> {
    let snap = |v: f64| Time::from_secs_f64((v.max(0.0) * fps).round() / fps);
    let new = (snap(start), snap(dur), snap(src));
    (new.1 > Time::ZERO && new != (c.start, c.duration, c.source_in)).then_some(new)
}

/// Typed time of a „Timing“ field in seconds: the shown `m:ss.ff` (frames after the point or
/// comma), `h:mm:ss:ff`, plain seconds („3.5“, „3,5“) or frames („12f“). A leading `+`/`-`
/// adds to or subtracts from `cur`.
fn parse_timing(s: &str, fps: f64, cur: f64) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let (sign, body) = match (s.strip_prefix('+'), s.strip_prefix('-')) {
        (Some(r), _) => (1.0, r),
        (_, Some(r)) => (-1.0, r),
        _ => (0.0, s.as_str()),
    };
    let body = body.trim();
    let v = if let Some(n) = body.strip_suffix(['f', 'F']) {
        n.trim().parse::<f64>().ok()? / fps
    } else if body.contains(':') {
        let mut parts: Vec<&str> = body.split(':').collect();
        let frames = if parts.len() == 4 {
            parts.pop()?
        } else {
            let last = parts.pop()?;
            let (sec, f) = last.split_once('.').unwrap_or((last, "0"));
            parts.push(sec);
            f
        };
        if parts.len() > 3 {
            return None;
        }
        let whole = parts.iter().try_fold(0.0, |acc, p| Some(acc * 60.0 + p.trim().parse::<u32>().ok()? as f64))?;
        whole + frames.trim().parse::<u32>().ok()? as f64 / fps
    } else {
        body.parse::<f64>().ok()?
    };
    let v = if sign == 0.0 { v } else { cur + sign * v };
    v.is_finite().then_some(v)
}

/// Audit finding: „0:04.19“ (the shown format) was ignored and „1,5“ too.
#[test]
fn timing_fields_take_the_shown_format() {
    let p = |s: &str| parse_timing(s, 30.0, 10.0);
    let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() < 1e-9);
    assert!(near(p("0:04.19"), 4.0 + 19.0 / 30.0), "m:ss.ff");
    assert!(near(p("1:02,05"), 62.0 + 5.0 / 30.0), "decimal comma");
    assert!(near(p("0:01:02:03"), 62.0 + 3.0 / 30.0), "timecode");
    assert!(near(p("1:05"), 65.0), "m:ss");
    assert!(near(p("3.5"), 3.5) && near(p("3,5"), 3.5), "plain seconds");
    assert!(near(p("12f"), 0.4), "frames");
    assert!(near(p("+12f"), 10.4) && near(p("-1,5"), 8.5) && near(p("+0:01.00"), 11.0), "relative");
    for bad in ["", "abc", "1:2:3:4:5", "0:04.x", "f", "1:-2"] {
        assert_eq!(p(bad), None, "{bad:?}");
    }
}

impl App {
    /// „Timing“ section in the inspector: start, duration and (for media) source start as numbers.
    pub fn timing_section(&mut self, ui: &mut egui::Ui, c: &Clip) {
        theme::section(ui, "Timing");
        let fps = self.project.settings.fps.as_f64();
        let mut start = c.start.as_secs_f64();
        let mut dur = c.duration.as_secs_f64();
        let mut src = c.source_in.as_secs_f64();
        let limit = source_limit(self, c);
        let fps_r = self.project.settings.fps;
        // the same rounding as the timecode („ab 00:00:03:19“)
        let fmt = move |v: f64, _: std::ops::RangeInclusive<usize>| {
            let (s, f) = Time::from_secs_f64(v).secs_frames(fps_r);
            format!("{}:{:02}.{:02}", s / 60, s % 60, f)
        };
        let step = 1.0 / fps;
        let parse = |cur: f64| move |s: &str| parse_timing(s, fps, cur);
        let mut changed = false;
        theme::row(ui, "Start", |ui| {
            changed |= ui
                .add(
                    egui::DragValue::new(&mut start)
                        .range(0.0..=36000.0)
                        .speed(step)
                        .update_while_editing(false)
                        .clamp_existing_to_range(false)
                        .custom_formatter(fmt)
                        .custom_parser(parse(c.start.as_secs_f64())),
                )
                .on_hover_text(crate::tr("Drag or type; frames as m:ss.ff"))
                .changed();
        });
        theme::row(ui, "Duration", |ui| {
            changed |= ui
                .add(
                    egui::DragValue::new(&mut dur)
                        .range(0.0..=36000.0)
                        .speed(step)
                        .update_while_editing(false)
                        .clamp_existing_to_range(false)
                        .custom_formatter(fmt)
                        .custom_parser(parse(c.duration.as_secs_f64())),
                )
                .changed();
        });
        if let Some(max) = limit {
            let max = max + c.source_in.as_secs_f64() - c.source_in.as_secs_f64();
            theme::row(ui, "Source from", |ui| {
                changed |= ui.add(egui::DragValue::new(&mut src).range(0.0..=max.max(0.0)).speed(step).update_while_editing(false).clamp_existing_to_range(false).custom_formatter(fmt).custom_parser(parse(c.source_in.as_secs_f64()))).on_hover_text(crate::tr("Slip: different part of the source, position and length stay (Alt+drag on the clip)")).changed();
            });
        }
        if changed {
            if let Some((start, duration, source_in)) = timing_edit(c, start, dur, src, fps) {
                self.apply(EditOp::SetClipTiming { clip: c.id, start, duration, source_in });
            }
        }
    }

    /// Alt+←/→: nudge selected clips by frames.
    pub fn nudge(&mut self, frames: i64) {
        self.commit_live();
        let ids: Vec<(ClipId, f64)> =
            self.editable_selection().into_iter().filter_map(|id| self.project.find_clip(id).map(|(_, c)| (id, c.start.as_secs_f64()))).collect();
        let Some(&(first, st)) = ids.first() else {
            return;
        };
        // on the frame grid: a rounded one-frame step added press after press drifts off it
        let moves = crate::timeline::group_moves(&ids, first, Time::from_secs_f64(st).step_frames(self.project.settings.fps, frames));
        match crate::timeline::group_in_time(&self.project, &moves) {
            Ok(op) => {
                self.apply(op);
            }
            Err((row, upper)) => {
                self.clips_to_new_tracks(row, upper, &moves);
            }
        }
    }

    /// Clips (id, new start) onto new tracks next to display row `row` – one history step; false
    /// (with a message) if that is not possible
    pub fn clips_to_new_tracks(&mut self, row: usize, upper: bool, moves: &[(ClipId, Time)]) -> bool {
        let r = cl_core::move_to_new_tracks(&mut self.doc.lock().unwrap_or_else(|e| e.into_inner()), row, upper, moves);
        match r {
            Ok(()) => {
                self.sync_project();
                true
            }
            Err(e) => {
                self.toast_err(e.to_string());
                false
            }
        }
    }

    /// Roll: move the cut between two adjacent clips (both adapt).
    pub fn roll_edit(&mut self, left: ClipId, right: ClipId, to: f64) {
        let (Some((_, l)), Some((tr, r))) =
            (self.project.find_clip(left), self.project.find_clip(right))
        else {
            return;
        };
        let magnet = tr.main && self.project.settings.main_track_magnet;
        let (l_start, r_start, r_end) = (l.start, r.start, r.end());
        let fps = self.project.settings.fps.as_f64();
        let to = (to * fps).round() / fps;
        let min = l_start.as_secs_f64() + 1.0 / fps;
        let max = r_end.as_secs_f64() - 1.0 / fps;
        // both clips together shorter than two frames: no room for the cut
        if min > max {
            return;
        }
        let cut = Time::from_secs_f64(to.clamp(min, max));
        // Two trims: they keep reverse, speed and the source limits right
        let mut ops = vec![
            EditOp::TrimClip { clip: left, edge: Edge::End, to: cut },
            EditOp::TrimClip { clip: right, edge: Edge::Start, to: cut },
        ];
        // The clip that gets shorter first, else the other one's trim stops at it. On the magnet main
        // track the right one always first: the left one's trim pulls it along
        if cut > r_start || magnet {
            ops.reverse();
        }
        // a trim clamped at a source limit leaves the cut elsewhere: then nothing changes
        let mut short = None;
        let res = self.doc.lock().unwrap_or_else(|e| e.into_inner()).transaction(|d| {
            d.apply(EditOp::Batch { label: String::new(), ops }, OpSource::Ui)?;
            let p = d.project();
            if p.find_clip(left).map(|(_, c)| c.end()) != Some(cut) {
                short = Some("No more media at the end of the left clip");
            } else if p.find_clip(right).map(|(_, c)| (c.start, c.end())) != Some((cut, r_end)) {
                short = Some("No more media at the start of the right clip");
            }
            short.map_or(Ok(()), |_| Err(CoreError::InvalidDuration))
        });
        self.sync_project();
        if let Err(e) = res {
            self.toast_err(short.map_or(e.to_string(), str::to_string));
        }
    }

    /// Slip: move the source start, position and length stay.
    pub fn slip_edit(&mut self, clip: ClipId, src_secs: f64) {
        let Some((_, c)) = self.project.find_clip(clip).map(|(t, c)| (t.id, c.clone())) else {
            return;
        };
        let Some(lim) = source_limit(self, &c) else {
            return;
        };
        let fps = self.project.settings.fps.as_f64();
        let v = ((src_secs.clamp(0.0, lim)) * fps).round() / fps;
        self.apply(EditOp::SetClipTiming {
            clip,
            start: c.start,
            duration: c.duration,
            source_in: Time::from_secs_f64(v),
        });
    }

    /// „Paste attributes“ dialog (Ctrl+Alt+V).
    pub fn paste_attrs_dialog(&mut self, ctx: &egui::Context) {
        if !self.paste_attrs_open {
            return;
        }
        let Some(src) = self.clipboard.first().cloned() else {
            self.paste_attrs_open = false;
            self.toast_err("Copy a clip first (Ctrl+C)");
            return;
        };
        let mut a = self.paste_attrs;
        // Esc closes, Enter confirms like „Paste“
        let (mut close, mut ok) = crate::dialog::keys(ctx);
        crate::dialog::window(ctx, crate::tr("Paste attributes"), "paste-attrs")
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, -60.0))
            .show(ctx, |ui| {
                close |= crate::dialog::title(ui, "Paste attributes");
                ui.label(
                    RichText::new(crate::tr(format!(
                        "Transfer from “{}” to the selection:",
                        src.label(&self.project)
                    )))
                    .small()
                    .color(theme::TEXT_DIM()),
                );
                ui.add_space(4.0);
                crate::widgets::check(ui, 
                    &mut a.look,
                    crate::tr("Look (adjustments, filter, effects, LUT, mask, key color)"),
                );
                crate::widgets::check(ui, 
                    &mut a.transform,
                    crate::tr("Position, scale, rotation and keyframes"),
                );
                crate::widgets::check(ui, &mut a.opacity, crate::tr("Opacity"));
                crate::widgets::check(ui, &mut a.anim, crate::tr("Animations"));
                crate::widgets::check(ui, 
                    &mut a.audio,
                    crate::tr("Audio (volume, processing, fades)"),
                );
                crate::widgets::check(ui, &mut a.speed, crate::tr("Speed curve and direction"));
                crate::widgets::check(ui, &mut a.text, crate::tr("Text style (for texts)"));
                let (m, c) = crate::dialog::buttons(ui, theme::primary("Paste"), true);
                ok |= m;
                close |= c;
            });
        self.paste_attrs = a;
        if ok {
            let src2 = src.clone();
            self.modify_selection(|c| a.apply(&src2, c));
            self.toast("Attributes pasted");
            close = true;
        }
        if close {
            self.paste_attrs_open = false;
        }
    }

    /// Ctrl+G: group the selection (move and select together), Ctrl+Shift+G ungroups.
    pub fn group_selection(&mut self, on: bool) {
        let sel = self.selection();
        if on && sel.len() < 2 {
            self.toast_err("Select at least two clips to group");
            return;
        }
        let gid = if on {
            Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(1),
            )
        } else {
            None
        };
        // When ungrouping, also the other members of the group
        let groups: Vec<u64> = sel
            .iter()
            .filter_map(|id| self.project.find_clip(*id).and_then(|(_, c)| c.group))
            .collect();
        let ids: Vec<ClipId> = if on {
            sel
        } else {
            self.project
                .timeline
                .tracks
                .iter()
                .flat_map(|t| t.clips.iter())
                .filter(|c| c.group.is_some_and(|g| groups.contains(&g)))
                .map(|c| c.id)
                .collect()
        };
        let ops: Vec<EditOp> = ids
            .iter()
            .filter_map(|id| self.project.find_clip(*id).map(|(_, c)| c.clone()))
            .map(|mut c| {
                c.group = gid;
                EditOp::ReplaceClip { clip: c }
            })
            .collect();
        let n = ops.len();
        self.apply_batch(ops);
        self.toast(if on {
            format!("{n} clips grouped")
        } else {
            "Group removed".to_string()
        });
    }

    /// Alt+G: the selection (whole groups) becomes one compound clip, named „Compound 1“, „Compound 2“ …
    pub fn create_compound(&mut self) {
        self.expand_groups();
        let clips = self.selection();
        if clips.is_empty() {
            return;
        }
        let taken = |n: &String| self.project.sequences.iter().any(|s| &s.name == n);
        let name = (1..).map(|n| crate::tr(format!("Compound {n}"))).find(|n| !taken(n)).expect("a free number");
        if let Some(cl_core::OpOutput::Clip(c)) = self.apply(EditOp::CreateCompound { clips, name }) {
            self.select_only(Some(c));
        }
    }

    /// The selected compound clips back into their clips, as one step. Their own speed, effects
    /// and look go: a message says so.
    pub fn dissolve_compounds(&mut self) {
        let compounds: Vec<Clip> = self
            .selection()
            .iter()
            .filter_map(|id| self.project.find_clip(*id).map(|(_, c)| c.clone()))
            .filter(|c| matches!(c.content, ClipContent::Media { media, .. } if self.project.compound_of(media).is_some()))
            .collect();
        let own = compounds.iter().any(|c| {
            let plain = Clip::new(c.content.clone(), c.start, c.duration);
            (c.speed, &c.fx, c.transform, c.opacity, &c.keyframes, &c.anim, c.crop, c.volume_db, &c.audio, &c.transition_out)
                != (plain.speed, &plain.fx, plain.transform, plain.opacity, &plain.keyframes, &plain.anim, plain.crop, plain.volume_db, &plain.audio, &plain.transition_out)
        });
        let ops: Vec<EditOp> = compounds.iter().map(|c| EditOp::DissolveCompound { clip: c.id }).collect();
        if ops.is_empty() {
            return;
        }
        let label = ops[0].label();
        if self.apply(EditOp::Batch { label, ops }).is_some() {
            self.select_only(None);
            if own {
                self.toast("The compound clip's own speed, effects and look were dropped");
            }
        }
    }

    /// Add all clips of the same group(s) to the selection.
    pub fn expand_groups(&mut self) {
        // one pass over the project with hash sets: a selection of thousands of clips stays cheap
        let sel: std::collections::HashSet<ClipId> = self.selection().into_iter().collect();
        let groups: std::collections::HashSet<u64> =
            self.project.timeline.tracks.iter().flat_map(|t| &t.clips).filter(|c| sel.contains(&c.id)).filter_map(|c| c.group).collect();
        if groups.is_empty() {
            return;
        }
        let members: Vec<ClipId> = self
            .project
            .timeline
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .filter(|c| c.group.is_some_and(|g| groups.contains(&g)))
            .map(|c| c.id)
            .collect();
        for m in members {
            if Some(m) != self.selected {
                self.sel_extra.insert(m);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The crop goes with the transform attributes, not with the look.
    #[test]
    fn paste_attrs_carries_crop_with_transform() {
        let m = ClipContent::Media { media: cl_core::MediaId::new(), kind: MediaKind::Video };
        let mut src = Clip::new(m, Time::ZERO, Time::from_secs_f64(1.0));
        src.crop.left = 0.25;
        let mut dst = src.clone();
        dst.crop = Default::default();
        PasteAttrs::default().apply(&src, &mut dst);
        assert!(dst.crop.is_none());
        PasteAttrs { transform: true, ..Default::default() }.apply(&src, &mut dst);
        assert_eq!(dst.crop.left, 0.25);
    }

    /// Pasted attributes and saved looks carry the text's look, never its colored parts; the
    /// target keeps its own text and parts.
    #[test]
    fn looks_leave_colored_parts_with_their_text() {
        let mk = |text: &str, part: std::ops::Range<usize>, color: [u8; 4]| {
            let mut s = cl_core::TextStyle { text: text.into(), ..Default::default() };
            s.color_chars(part, Some(color));
            s
        };
        let mut look = mk("from here", 0..4, [255, 0, 0, 255]);
        look.size = 99.0;
        let dst = mk("there", 2..3, [0, 0, 255, 255]);
        let want = cl_core::TextStyle { size: 99.0, ..dst.clone() };
        let clip = |s: &cl_core::TextStyle| Clip::new(ClipContent::Text(s.clone()), Time::ZERO, Time::from_secs_f64(1.0));
        let (src, mut a, mut b) = (clip(&look), clip(&dst), clip(&dst));
        PasteAttrs { text: true, ..Default::default() }.apply(&src, &mut a);
        assert_eq!(a.content, ClipContent::Text(want.clone()));
        let preset = crate::presets::Preset::from_clip("Look", &src);
        assert!(preset.text.as_ref().unwrap().colors.is_empty());
        preset.apply(&mut b);
        assert_eq!(b.content, ClipContent::Text(want));
    }

    /// The look carries chroma and filters; mask, person effect and edge stay with the target clip.
    #[test]
    fn paste_look_keeps_the_clip_bound_cutout() {
        let m = ClipContent::Media { media: cl_core::MediaId::new(), kind: MediaKind::Video };
        let mut src = Clip::new(m, Time::ZERO, Time::from_secs_f64(1.0));
        src.fx.chroma = Some(Default::default());
        src.fx.cutout = Some("src.mkv".into());
        src.fx.edge.feather = 0.5;
        let mut dst = src.clone();
        dst.fx = Default::default();
        dst.fx.cutout = Some("dst.mkv".into());
        dst.fx.edge.invert = true;
        PasteAttrs::default().apply(&src, &mut dst);
        assert_eq!(dst.fx.chroma, src.fx.chroma);
        assert_eq!(dst.fx.cutout.as_deref(), Some("dst.mkv"));
        assert_eq!(dst.fx.edge, cl_core::MatteEdge { invert: true, ..Default::default() });
    }

    #[test]
    fn timing_edit_writes_only_real_changes() {
        let m = ClipContent::Media { media: cl_core::MediaId::new(), kind: MediaKind::Video };
        let mut c = Clip::new(m, Time::ZERO, Time::from_secs_f64(1.0 / 30.0));
        c.source_in = Time::from_secs_f64(2.0);
        let (s, d, src) = (0.0, c.duration.as_secs_f64(), 2.0);
        // the same value (also after rounding to frames) writes nothing
        assert_eq!(timing_edit(&c, s, d, src, 30.0), None);
        assert_eq!(timing_edit(&c, s, d - 1e-9, src, 30.0), None);
        // 0 and negative: discarded
        assert_eq!(timing_edit(&c, s, 0.0, src, 30.0), None);
        assert_eq!(timing_edit(&c, s, -3.0, src, 30.0), None);
        // real change: one value
        let t = Time::from_secs_f64;
        assert_eq!(timing_edit(&c, s, 2.0, src, 30.0), Some((Time::ZERO, t(2.0), t(2.0))));
    }

    /// Roll in both directions: the cut moves, nothing overlaps (the core rejects
    /// overlap, so the clip that gets shorter must be set first). Text has
    /// no source: rolling left works even without material before the right clip.
    #[test]
    fn roll_edit_moves_the_cut_both_ways() {
        let mut app = crate::saving::tests::test_app();
        let t = Time::from_secs_f64;
        let mut p = cl_core::Project::new("R");
        let mut tr = cl_core::Track::new(cl_core::TrackKind::Text);
        let text = || ClipContent::Text(cl_core::TextStyle::default());
        let (a, b) = (Clip::new(text(), t(0.0), t(2.0)), Clip::new(text(), t(2.0), t(2.0)));
        let (ia, ib) = (a.id, b.id);
        tr.clips = vec![a, b];
        p.timeline.tracks.push(tr);
        app.set_doc(p);
        for to in [3.0, 1.0] {
            app.roll_edit(ia, ib, to);
            app.sync_project();
            let (l, r) = (app.project.find_clip(ia).unwrap().1, app.project.find_clip(ib).unwrap().1);
            assert_eq!((l.end(), r.start, r.end()), (t(to), t(to), t(4.0)), "cut to {to}");
        }
    }

    /// Two clips shorter than two frames together: no room for the cut, nothing changes (before: a
    /// clamp with crossed bounds panicked)
    #[test]
    fn roll_edit_between_tiny_clips_does_nothing() {
        let mut app = crate::saving::tests::test_app();
        let t = Time::from_secs_f64;
        let mut p = cl_core::Project::new("R");
        p.settings.fps = cl_core::Rational::new(60, 1);
        let mut tr = cl_core::Track::new(cl_core::TrackKind::Text);
        let text = || ClipContent::Text(cl_core::TextStyle::default());
        let (a, b) = (Clip::new(text(), t(18.3), t(0.01)), Clip::new(text(), t(18.31), t(0.01)));
        let (ia, ib) = (a.id, b.id);
        tr.clips = vec![a, b];
        p.timeline.tracks.push(tr);
        app.set_doc(p);
        let before = app.project.clone();
        app.roll_edit(ia, ib, 18.31);
        assert_eq!(app.project, before);
    }

    /// Roll next to a reversed clip: its end shows source 2 s and keeps it, only the head grows or
    /// shrinks (before: its whole picture shifted by the roll distance). Also on the magnet main track.
    #[test]
    fn roll_edit_keeps_a_reversed_clips_picture() {
        let t = Time::from_secs_f64;
        for main in [false, true] {
            let mut app = crate::saving::tests::test_app();
            let mut p = cl_core::Project::new("R");
            p.settings.main_track_magnet = true;
            let m = cl_core::MediaRef {
                id: cl_core::MediaId::new(),
                path: "m".into(),
                kind: MediaKind::Video,
                duration: t(20.0),
                width: 64,
                height: 36,
                fps: None,
                has_audio: false,
                audio_streams: 0,
                video_codec: None,
                audio_codec: None,
                has_alpha: false,
            };
            let content = ClipContent::Media { media: m.id, kind: MediaKind::Video };
            let a = Clip::new(content.clone(), t(0.0), t(10.0));
            let mut b = Clip::new(content, t(10.0), t(6.0));
            b.source_in = t(2.0);
            b.fx.reverse = true;
            let (ia, ib) = (a.id, b.id);
            let mut tr = cl_core::Track::new(cl_core::TrackKind::Video);
            tr.main = main;
            tr.clips = vec![a, b];
            p.timeline.tracks.push(tr);
            p.media.push(m);
            app.set_doc(p);
            for to in [9.0, 11.0] {
                app.roll_edit(ia, ib, to);
                let (l, r) = (app.project.find_clip(ia).unwrap().1, app.project.find_clip(ib).unwrap().1);
                assert_eq!((l.source_in, l.end()), (t(0.0), t(to)), "left, cut to {to}, main {main}");
                assert_eq!((r.start, r.end(), r.source_in), (t(to), t(16.0), t(2.0)), "right, cut to {to}, main {main}");
            }
        }
    }

    /// Alt+← twice at 30 fps lands exactly on frame 58 (before: 1 µs off the grid, a black frame at
    /// the cut to a clip ending there)
    #[test]
    fn nudge_stays_on_the_frame_grid() {
        let mut app = crate::saving::tests::test_app();
        let t = Time::from_secs_f64;
        let mut p = cl_core::Project::new("N");
        p.settings.fps = cl_core::Rational::new(30, 1);
        let mut tr = cl_core::Track::new(cl_core::TrackKind::Text);
        let c = Clip::new(ClipContent::Text(cl_core::TextStyle::default()), t(2.0), t(1.0));
        let id = c.id;
        tr.clips.push(c);
        p.timeline.tracks.push(tr);
        app.set_doc(p);
        app.select_only(Some(id));
        app.nudge(-1);
        app.nudge(-1);
        assert_eq!(app.project.find_clip(id).unwrap().1.start, t(58.0 / 30.0));
    }
}
