//! Right card: properties of the selected clip (tabs depending on the clip kind),
//! transition, multi-selection or – without a selection – project and history.
//! Changes run live via `App::live` and land as one undo step on release.

use cl_core::*;
use eframe::egui::{self, pos2, vec2, Color32, Rect, RichText, Sense, Stroke};

use crate::app::{App, ClipTab, InspectorTab, LeftTab};
use crate::theme::{self, icon};
use crate::widgets::{self, Edit, Kf, Slider};

fn tabs_for(c: &Clip) -> Vec<(ClipTab, &'static str)> {
    match &c.content {
        ClipContent::Effect(_) | ClipContent::Filter(_) => {
            vec![(ClipTab::Effects, "Effect"), (ClipTab::Basic, "Mask")]
        }
        ClipContent::Text(_) => vec![
            (ClipTab::Text, "Text"),
            (ClipTab::Basic, "Basic"),
            (ClipTab::Animation, "Animation"),
        ],
        ClipContent::Media {
            kind: MediaKind::Audio,
            ..
        } => vec![(ClipTab::Audio, "Audio"), (ClipTab::Speed, "Speed")],
        ClipContent::Media {
            kind: MediaKind::Image,
            ..
        } => vec![
            (ClipTab::Basic, "Basic"),
            (ClipTab::Effects, "Effects"),
            (ClipTab::Adjust, "Adjust"),
            (ClipTab::Smart, "Smart"),
            (ClipTab::Animation, "Animation"),
        ],
        // Volume is among the most frequent settings: „Audio“ right after „Basic“
        ClipContent::Media { .. } => vec![
            (ClipTab::Basic, "Basic"),
            (ClipTab::Audio, "Audio"),
            (ClipTab::Effects, "Effects"),
            (ClipTab::Adjust, "Adjust"),
            (ClipTab::Smart, "Smart"),
            (ClipTab::Animation, "Animation"),
            (ClipTab::Speed, "Speed"),
        ],
    }
}

/// Crop: four edges; per direction at least `Crop::MIN_REST` remains.
fn crop_ui(ui: &mut egui::Ui, k: &mut Crop) -> Edit {
    theme::section(ui, "Crop");
    let mut e = Edit::default();
    let max = 1.0 - Crop::MIN_REST;
    let pairs = [("Left", 0, 1), ("Right", 1, 0), ("Top", 2, 3), ("Bottom", 3, 2)];
    let mut v = [k.left, k.right, k.top, k.bottom];
    for (label, i, other) in pairs {
        let hi = (max - v[other]).max(0.0);
        e |= theme::row(ui, label, |ui| Slider::new(&mut v[i], 0.0..=hi).percent().default(0.0).show(ui));
    }
    [k.left, k.right, k.top, k.bottom] = v;
    ui.horizontal(|ui| {
        ui.add_space(theme::LABEL_W + 6.0);
        if ui.add(theme::ghost(format!("{}  Reset", icon::ARROW_COUNTER_CLOCKWISE))).clicked() {
            *k = Crop::default();
            e.commit = true;
        }
    });
    e
}

/// Mask picker and sliders (clip or effect element).
fn mask_ui(ui: &mut egui::Ui, mask: &mut Option<Mask>) -> Edit {
    let mut e = Edit::default();
    let shapes = [
        None,
        Some(MaskShape::Linear),
        Some(MaskShape::Mirror),
        Some(MaskShape::Circle),
        Some(MaskShape::Rect),
    ];
    let mut i = shapes
        .iter()
        .position(|s| *s == mask.map(|m| m.shape))
        .unwrap_or(0);
    if widgets::segmented(
        ui,
        &["None", "Linear", "Mirror", "Circle", "Rectangle"],
        &mut i,
    ) {
        *mask = shapes[i].map(|s| {
            let mut m = mask.unwrap_or(Mask::new(s));
            m.shape = s;
            m
        });
        e.commit = true;
    }
    if let Some(m) = mask.as_mut() {
        ui.add_space(4.0);
        let mut r = Edit::default();
        if matches!(m.shape, MaskShape::Circle | MaskShape::Rect) {
            r |= theme::row(ui, "Width", |ui| {
                Slider::new(&mut m.w, 0.02..=2.0)
                    .percent()
                    .default(0.6)
                    .show(ui)
            });
        }
        if m.shape != MaskShape::Linear {
            r |= theme::row(ui, "Height", |ui| {
                Slider::new(&mut m.h, 0.02..=2.0)
                    .percent()
                    .default(0.6)
                    .show(ui)
            });
        }
        r |= theme::row(ui, "Center X", |ui| {
            Slider::new(&mut m.cx, 0.0..=1.0)
                .percent()
                .default(0.5)
                .show(ui)
        });
        r |= theme::row(ui, "Center Y", |ui| {
            Slider::new(&mut m.cy, 0.0..=1.0)
                .percent()
                .default(0.5)
                .show(ui)
        });
        r |= theme::row(ui, "Rotation", |ui| {
            Slider::new(&mut m.rotation_deg, -180.0..=180.0)
                .suffix("°")
                .default(0.0)
                .show(ui)
        });
        r |= theme::row(ui, "Feather", |ui| {
            Slider::new(&mut m.feather, 0.0..=0.5)
                .percent()
                .default(0.05)
                .show(ui)
        });
        if widgets::toggle_row(ui, "Invert", &mut m.invert) {
            r.commit = true;
        }
        e |= r;
    }
    e
}

/// Width of the arrow buttons on an overflowing bar
const STRIP_ARROW: f32 = 24.0;

/// Start of each entry of a bar (sum of the widths before it)
fn strip_starts(widths: &[f32]) -> Vec<f32> {
    widths
        .iter()
        .scan(0.0, |x, w| {
            let s = *x;
            *x += w;
            Some(s)
        })
        .collect()
}

/// Offset at which entry `i` is fully visible (next to the arrow buttons), clamped to the
/// valid range.
fn strip_into_view(widths: &[f32], i: usize, off: f32, view: f32) -> f32 {
    let total: f32 = widths.iter().sum();
    let a = strip_starts(widths)[i];
    let b = a + widths[i];
    let off = if a - STRIP_ARROW < off {
        a - STRIP_ARROW
    } else if b + STRIP_ARROW > off + view {
        b + STRIP_ARROW - view
    } else {
        off
    };
    off.clamp(0.0, (total - view).max(0.0))
}

/// Shift by one entry to the left (`dir` < 0) or right
fn strip_step(widths: &[f32], off: f32, view: f32, dir: f32) -> f32 {
    let starts = strip_starts(widths);
    let i = if dir < 0.0 {
        // last entry that is (partly) hidden on the left
        starts.iter().rposition(|s| *s < off + STRIP_ARROW - 0.5)
    } else {
        (0..widths.len()).find(|&i| starts[i] + widths[i] > off + view - STRIP_ARROW + 0.5)
    };
    i.map_or(off, |i| strip_into_view(widths, i, off, view))
}

/// Horizontal bar in `rect` with entries of widths `widths`. If not everything fits,
/// it scrolls by mouse wheel; entry `keep` is brought fully into view on change (or a different
/// width). Returns the offset; the caller draws the entries (clipped
/// to `rect`) and then calls `strip_end` for the arrow buttons.
pub fn strip_begin(ui: &mut egui::Ui, rect: Rect, salt: &str, widths: &[f32], keep: Option<usize>) -> f32 {
    let id = ui.id().with(("strip", salt));
    let total: f32 = widths.iter().sum();
    let view = rect.width();
    let (mut off, last): (f32, (Option<usize>, f32)) = ui.data(|d| d.get_temp(id)).unwrap_or((0.0, (None, 0.0)));
    if total <= view + 0.5 {
        return 0.0;
    }
    if ui.rect_contains_pointer(rect) {
        let d = ui.input(|i| i.smooth_scroll_delta);
        if d != egui::Vec2::ZERO {
            off -= d.x + d.y;
            // the wheel belongs to the bar, not to the page behind it
            ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
        }
    }
    if let Some(i) = keep.filter(|_| last != (keep, view)) {
        off = strip_into_view(widths, i, off, view);
    }
    off = off.clamp(0.0, total - view);
    ui.data_mut(|d| d.insert_temp(id, (off, (keep, view))));
    off
}

/// Arrow buttons at the ends when entries still lie there (click: one entry further).
/// `bg` = background of the bar, so the button does not float above half an entry.
pub fn strip_end(ui: &mut egui::Ui, rect: Rect, salt: &str, widths: &[f32], off: f32, bg: Color32) {
    let id = ui.id().with(("strip", salt));
    let total: f32 = widths.iter().sum();
    let view = rect.width();
    if total <= view + 0.5 {
        return;
    }
    for (show, dir, glyph, x) in [
        (off > 0.5, -1.0, icon::CARET_LEFT, rect.left()),
        (off < total - view - 0.5, 1.0, icon::CARET_RIGHT, rect.right() - STRIP_ARROW),
    ] {
        if !show {
            continue;
        }
        let r = Rect::from_min_size(pos2(x, rect.top()), vec2(STRIP_ARROW, rect.height()));
        ui.painter().rect_filled(r, 0.0, bg);
        let resp = ui.interact(r, id.with(glyph), Sense::click());
        let col = if resp.hovered() { theme::TEXT() } else { theme::TEXT_DIM() };
        // icon glyph: 14 px as in `icon_button`
        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, glyph, egui::FontId::proportional(14.0), col);
        if resp.clicked() {
            let n = strip_step(widths, off, view, dir);
            let last: (f32, (Option<usize>, f32)) = ui.data(|d| d.get_temp(id)).unwrap_or((off, (None, view)));
            ui.data_mut(|d| d.insert_temp(id, (n, last.1)));
            ui.ctx().request_repaint();
        }
    }
}

/// Tab bar with underline. Free space is spread evenly; if the width is not
/// enough (7 tabs in English), the bar scrolls horizontally (mouse wheel, arrow buttons), and
/// the active tab stays fully visible.
fn tab_bar<T: Copy + PartialEq>(ui: &mut egui::Ui, tabs: &[(T, &str)], cur: &mut T) {
    let w = ui.available_width();
    let font = egui::FontId::proportional(theme::FS_UI);
    // the translated text is measured (as it is drawn)
    let labels: Vec<String> = tabs.iter().map(|(_, l)| crate::tr(*l)).collect();
    let text: Vec<f32> = labels
        .iter()
        .map(|l| ui.painter().layout_no_wrap(l.clone(), font.clone(), theme::TEXT()).size().x)
        .collect();
    let sum: f32 = text.iter().sum();
    let pad = ((w - sum) / tabs.len() as f32).clamp(6.0, 28.0);
    let line_y = ui.cursor().top() + 28.0;
    let widths: Vec<f32> = text.iter().map(|t| t + pad).collect();
    let (bar, _) = ui.allocate_exact_size(vec2(w, 28.0), Sense::hover());
    let keep = tabs.iter().position(|(t, _)| *t == *cur);
    let off = strip_begin(ui, bar, "itab", &widths, keep);
    {
        let painter = ui.painter_at(bar);
        let mut x = bar.left() - off;
        let rects: Vec<Rect> = widths
            .iter()
            .map(|w| {
                x += w;
                Rect::from_min_size(pos2(x - w, bar.top()), vec2(*w, bar.height()))
            })
            .collect();
        // the underline glides to the chosen tab
        if let Some(k) = keep {
            let at = theme::glide(ui.ctx(), ui.id().with(("itab-mark", tabs.len())), k as f32, theme::MOTION)
                .clamp(0.0, (rects.len() - 1) as f32);
            let (a, b, f) = (rects[at.floor() as usize], rects[at.ceil() as usize], at.fract());
            let inset = pad.min(12.0) / 2.0;
            let (l, r) = (egui::lerp(a.left()..=b.left(), f) + inset, egui::lerp(a.right()..=b.right(), f) - inset);
            painter.line_segment([pos2(l, bar.bottom() - 1.0), pos2(r, bar.bottom() - 1.0)], Stroke::new(2.0_f32, theme::ACCENT()));
        }
        for (i, (t, l)) in tabs.iter().enumerate() {
            let r = rects[i];
            let hit = r.intersect(bar);
            if hit.width() <= 0.0 {
                continue;
            }
            let resp = ui.interact(hit, ui.id().with(("itab", *l)), Sense::click());
            let active = *cur == *t;
            // active tab: text neutral, only the underline in the accent
            let col = if active || resp.hovered() { theme::TEXT() } else { theme::TEXT_DIM() };
            painter.text(r.center(), egui::Align2::CENTER_CENTER, &labels[i], font.clone(), col);
            if resp.clicked() {
                *cur = *t;
            }
        }
    }
    strip_end(ui, bar, "itab", &widths, off, theme::BG_CARD());

    let r = ui.max_rect();
    ui.painter().line_segment(
        [pos2(r.left() - 10.0, line_y), pos2(r.right() + 10.0, line_y)],
        Stroke::new(1.0_f32, theme::BORDER()),
    );
    ui.add_space(8.0);
    // content of the new tab fades in briefly
    let k = tabs.iter().position(|(t, _)| *t == *cur).unwrap_or(0);
    ui.multiply_opacity(theme::fade_on_change(ui.ctx(), ui.id().with(("itab-fade", tabs.len())), k as u64));
}

impl App {
    pub fn inspector_panel(&mut self, ui: &mut egui::Ui) {
        if let Some(t) = self.selected_transition {
            if let Some((_, c)) = self
                .project
                .find_clip(t)
                .map(|(a, b)| (a.clone(), b.clone()))
            {
                if let Some(tr) = c.transition_out.clone() {
                    self.transition_inspector(ui, &c, &tr);
                    return;
                }
            }
        }
        let sel = self.selection();
        if sel.len() > 1 {
            self.multi_inspector(ui, sel.len());
            if self.selected.is_none() {
                self.selected = sel.last().copied();
            }
        }
        match self.selected.and_then(|s| self.clip_view(s)) {
            // widgets per clip: a drag started on one clip never continues on the next one
            Some(clip) => {
                ui.push_id(clip.id, |ui| self.clip_inspector(ui, clip));
            }
            None => {
                let mut t = self.inspector_tab;
                tab_bar(
                    ui,
                    &[
                        (InspectorTab::Project, "Project"),
                        (InspectorTab::History, "History"),
                        (InspectorTab::Markers, "Markers"),
                    ],
                    &mut t,
                );
                self.inspector_tab = t;
                egui::ScrollArea::vertical()
                    .id_salt("insp-p")
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.inspector_tab {
                        InspectorTab::Project => self.project_inspector(ui),
                        InspectorTab::History => self.history_inspector(ui),
                        InspectorTab::Markers => self.marker_list(ui),
                    });
            }
        }
    }

    fn multi_inspector(&mut self, ui: &mut egui::Ui, n: usize) {
        theme::card_header(ui, &format!("{n} clips selected"), |ui| {
            if theme::icon_button(ui, icon::X, "Clear selection (Esc)", true, false).clicked() {
                self.select_only(None);
            }
        });
        ui.horizontal(|ui| {
            if theme::icon_button(ui, icon::COPY, "Copy", true, false).clicked() {
                self.copy_selection();
            }
            if theme::icon_button(ui, icon::COPY_SIMPLE, "Duplicate", true, false).clicked() {
                self.duplicate_selection();
            }
            if theme::icon_button(
                ui,
                icon::EYE_SLASH,
                "Disable / enable",
                true,
                false,
            )
            .clicked()
            {
                self.toggle_disabled();
            }
            if theme::icon_button(ui, icon::TRASH, "Delete", true, false).clicked() {
                self.delete_selected();
            }
        });
        ui.label(RichText::new(crate::tr("Applies to all selected clips")).small().color(theme::TEXT_DIM()));
        ui.add_space(6.0);
    }

    fn transition_inspector(&mut self, ui: &mut egui::Ui, c: &Clip, tr: &TransitionRef) {
        theme::card_header(ui, "Transition", |ui| {
            if theme::icon_button(ui, icon::X, "Close", true, false).clicked() {
                self.selected_transition = None;
            }
        });
        theme::row(ui, "Type", |ui| {
            ui.label(RichText::new(crate::tr(cl_fx::transition_name(&tr.id))).strong())
        });
        // Pack transition without the pack switched on: the substitute is rendered
        let plan = cl_fx::catalog::transition_plan(&tr.id);
        if plan.shader.is_none() && !cl_fx::TRANSITIONS.iter().any(|t| t.0 == tr.id) {
            let alt = crate::tr(cl_fx::transition_name(plan.xfade));
            let why = if cl_fx::catalog::name_any(&tr.id).is_some() { "Pack switched off" } else { "Pack missing" };
            ui.label(RichText::new(crate::tr(format!("{}  {why} – rendered as “{alt}”", icon::WARNING))).small().color(theme::WARN_TEXT()));
        }
        let next_len = self
            .next_adjacent(c.id)
            .and_then(|n| self.project.find_clip(n))
            .map(|(_, n)| n.duration.as_secs_f64())
            .unwrap_or(1.0);
        let max = (c.duration.as_secs_f64().min(next_len)).clamp(0.1, 5.0) as f32;
        let mut d = tr.duration.as_secs_f64() as f32;
        let e = theme::row(ui, "Duration", |ui| {
            Slider::new(&mut d, 0.1..=max)
                .suffix(" s")
                .decimals(1)
                .default(self.settings.transition_duration)
                .show(ui)
        });
        if e.commit {
            self.apply(EditOp::SetTransition {
                clip: c.id,
                transition: Some(TransitionRef {
                    id: tr.id.clone(),
                    duration: Time::from_secs_f64(d as f64),
                }),
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui
                .add(theme::secondary(format!("{}  Transitions", icon::INTERSECT)))
                .clicked()
            {
                self.tab = LeftTab::Transitions;
            }
            if ui
                .add(theme::secondary(format!("{}  Remove", icon::TRASH)))
                .clicked()
            {
                self.set_transition(c.id, None);
            }
        });
    }

    fn kf_state(&self, c: &Clip, p: Prop) -> Kf {
        if c.keyframes.get(p).is_empty() {
            Kf::None
        } else if c.keyframes.has_at(p, self.rel_time(c)) {
            Kf::Here
        } else {
            Kf::Elsewhere
        }
    }

    /// Slider for a keyframeable property.
    #[allow(clippy::too_many_arguments)]
    fn prop_slider(
        &self,
        ui: &mut egui::Ui,
        c: &mut Clip,
        label: &str,
        p: Prop,
        range: std::ops::RangeInclusive<f32>,
        def: f32,
        fmt: (&str, usize, f32),
        kf: &mut Option<Vec<Prop>>,
    ) -> Edit {
        let (w, h) = (
            self.project.settings.width as f32,
            self.project.settings.height as f32,
        );
        let ev = c.eval_at(self.rel_time(c), w, h);
        let mut v = if c.keyframes.get(p).is_empty() {
            match p {
                Prop::X => c.transform.x,
                Prop::Y => c.transform.y,
                Prop::Scale => c.transform.scale,
                Prop::Rotation => c.transform.rotation_deg,
                Prop::Opacity => c.opacity,
                Prop::Volume => c.volume_db,
                Prop::Strength => c.strength_at(Time::ZERO),
            }
        } else {
            match p {
                Prop::X => c.keyframes.eval(p, self.rel_time(c)).unwrap_or(ev.x),
                Prop::Y => c.keyframes.eval(p, self.rel_time(c)).unwrap_or(ev.y),
                _ => c.keyframes.eval(p, self.rel_time(c)).unwrap_or(0.0),
            }
        };
        let state = self.kf_state(c, p);
        // playhead outside the clip: no key could be seen there, so neither diamond nor a keyed value
        let inside = self.playhead_in(c);
        let e = theme::row(ui, label, |ui| {
            ui.add_enabled_ui(inside || state == Kf::None, |ui| {
            let r = ui.allocate_ui(
                vec2(
                    ui.available_width() - 18.0 - ui.spacing().item_spacing.x - 1.0,
                    20.0,
                ),
                |ui| {
                    let mut s = Slider::new(&mut v, range).default(def).decimals(fmt.1);
                    s = if fmt.2 == 100.0 {
                        s.percent()
                    } else {
                        s.suffix(fmt.0)
                    };
                    s.show(ui)
                },
            );
            if ui.add_enabled_ui(inside, |ui| widgets::kf_button(ui, state)).inner.clicked() {
                *kf = Some(vec![p]);
            }
            r.inner
            })
            .inner
        });
        if e.changed {
            self.set_prop(c, p, v);
        }
        e
    }

    fn clip_inspector(&mut self, ui: &mut egui::Ui, mut c: Clip) {
        let tabs = tabs_for(&c);
        if !tabs.iter().any(|t| t.0 == self.clip_tab) {
            self.clip_tab = tabs[0].0;
        }
        self.preset_bar(ui, &c);
        let mut tab = self.clip_tab;
        tab_bar(ui, &tabs, &mut tab);
        if tab != self.clip_tab {
            self.commit_live();
            self.clip_tab = tab;
        }
        let orig = c.clone();
        let mut e = Edit::default();
        let mut kf: Option<Vec<Prop>> = None;
        egui::ScrollArea::vertical()
            .id_salt(("insp", c.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                match self.clip_tab {
                    ClipTab::Basic
                        if matches!(c.content, ClipContent::Effect(_) | ClipContent::Filter(_)) =>
                    {
                        theme::section(ui, "Mask");
                        e |= mask_ui(ui, &mut c.fx.mask);
                    }
                    ClipTab::Basic => {
                        self.basic_tab(ui, &mut c, &mut e, &mut kf);
                        // images and texts have no speed tab: time here
                        if !matches!(
                            c.content,
                            ClipContent::Media {
                                kind: MediaKind::Video | MediaKind::Audio,
                                ..
                            }
                        ) {
                            let now = c.clone();
                            self.timing_section(ui, &now);
                        }
                    }
                    ClipTab::Text => self.text_props(ui, &mut c, &mut e),
                    ClipTab::Effects
                        if matches!(c.content, ClipContent::Effect(_) | ClipContent::Filter(_)) =>
                    {
                        self.fx_clip_props(ui, &mut c, &mut e, &mut kf);
                        let now = c.clone();
                        self.timing_section(ui, &now);
                    }
                    ClipTab::Effects => self.effects_props(ui, &mut c, &mut e),
                    ClipTab::Adjust => self.adjust_props(ui, &mut c, &mut e),
                    ClipTab::Smart => self.pro_visual(ui, &mut c, &mut e),
                    ClipTab::Animation => self.anim_props(ui, &mut c, &mut e),
                    ClipTab::Speed => {
                        self.speed_props(ui, &mut c, &mut e);
                        let now = c.clone();
                        self.timing_section(ui, &now);
                    }
                    ClipTab::Audio => self.audio_props(ui, &mut c, &mut e, &mut kf),
                }
                if matches!(self.clip_tab, ClipTab::Basic | ClipTab::Audio | ClipTab::Effects | ClipTab::Animation) {
                    e |= self.curve_ui(ui, &mut c);
                }
                ui.add_space(10.0);
                let fps = self.project.settings.fps;
                ui.label(
                    RichText::new(format!(
                        "{} · {} · {}",
                        match &c.content {
                            ClipContent::Effect(r) | ClipContent::Filter(r) => crate::tr(cl_fx::fx_name(&r.id)),
                            _ => crate::contents::clip_title(&c, &self.project),
                        },
                        theme::secs(c.duration.as_secs_f64(), 2),
                        crate::tr(format!("from {}", c.start.timecode(fps)))
                    ))
                    .small()
                    .color(theme::TEXT_DIM()),
                );
            });
        if let Some(props) = kf {
            self.live = Some(c);
            self.toggle_keyframe(orig.id, &props);
            return;
        }
        if e.changed || e.commit {
            if c != orig || self.live.is_some() {
                self.live = Some(c);
            }
        }
        if e.commit {
            self.commit_live();
        }
    }

    /// Effect or filter element on its own track: kind and strength.
    fn fx_clip_props(
        &mut self,
        ui: &mut egui::Ui,
        c: &mut Clip,
        e: &mut Edit,
        kf: &mut Option<Vec<Prop>>,
    ) {
        let id = match &c.content {
            ClipContent::Effect(r) | ClipContent::Filter(r) => r.id.clone(),
            _ => return,
        };
        theme::section(ui, "Details~more");
        theme::row(ui, "Name", |ui| {
            ui.label(RichText::new(crate::tr(cl_fx::fx_name(&id))).strong())
        });
        *e |= self.prop_slider(
            ui,
            c,
            "Strength",
            Prop::Strength,
            0.0..=1.0,
            1.0,
            ("", 0, 100.0),
            kf,
        );
    }

    fn basic_tab(
        &mut self,
        ui: &mut egui::Ui,
        c: &mut Clip,
        e: &mut Edit,
        kf: &mut Option<Vec<Prop>>,
    ) {
        let visual = c.kind() == TrackKind::Video || matches!(c.content, ClipContent::Text(_));
        if !visual {
            return;
        }
        theme::section(ui, "Transform");
        *e |= self.prop_slider(
            ui,
            c,
            "Size",
            Prop::Scale,
            0.05..=5.0,
            1.0,
            ("", 0, 100.0),
            kf,
        );
        let (w, h) = (
            self.project.settings.width as f32,
            self.project.settings.height as f32,
        );
        *e |= self.prop_slider(ui, c, "Position X", Prop::X, -w..=w, 0.0, ("", 0, 1.0), kf);
        *e |= self.prop_slider(ui, c, "Position Y", Prop::Y, -h..=h, 0.0, ("", 0, 1.0), kf);
        *e |= self.prop_slider(
            ui,
            c,
            "Rotation",
            Prop::Rotation,
            -180.0..=180.0,
            0.0,
            ("°", 0, 1.0),
            kf,
        );
        ui.horizontal(|ui| {
            ui.add_space(theme::LABEL_W + 6.0);
            if ui
                .add(theme::ghost(format!(
                    "{}  Reset",
                    icon::ARROW_COUNTER_CLOCKWISE
                )))
                .clicked()
            {
                c.transform = Transform::default();
                for p in [Prop::X, Prop::Y, Prop::Scale, Prop::Rotation] {
                    c.keyframes.0.remove(&p);
                }
                e.commit = true;
            }
            let any = [Prop::X, Prop::Y, Prop::Scale, Prop::Rotation]
                .iter()
                .any(|p| !c.keyframes.get(*p).is_empty());
            if ui
                .add_enabled(self.playhead_in(c), theme::ghost(format!(
                    "{}  Keyframe all",
                    if any { "◆" } else { "◇" }
                )))
                .on_hover_text(crate::tr(
                    "Keyframe position, size and rotation at the playhead",
                ))
                .clicked()
            {
                *kf = Some(vec![Prop::X, Prop::Y, Prop::Scale, Prop::Rotation]);
            }
        });
        if matches!(c.content, ClipContent::Media { .. }) {
            *e |= crop_ui(ui, &mut c.crop);
        }
        theme::section(ui, "Blend");
        *e |= self.prop_slider(
            ui,
            c,
            "Opacity",
            Prop::Opacity,
            0.0..=1.0,
            1.0,
            ("", 0, 100.0),
            kf,
        );
        theme::row(ui, "Blend mode", |ui| {
            egui::ComboBox::from_id_salt("clip-blend-mode")
                .selected_text(crate::tr(c.fx.blend.name()))
                .width((ui.available_width() - 12.0).max(60.0))
                .show_ui(ui, |ui| {
                    for m in Blend::ALL {
                        if ui.selectable_value(&mut c.fx.blend, m, crate::tr(m.name())).changed() {
                            e.commit = true;
                        }
                    }
                });
        });
        if matches!(c.content, ClipContent::Media { .. }) {
            theme::row(ui, "Flip", |ui| {
                if theme::icon_button(ui, icon::FLIP_HORIZONTAL, "Horizontal", true, c.fx.flip_h).clicked() {
                    c.fx.flip_h = !c.fx.flip_h;
                    e.commit = true;
                }
                if theme::icon_button(ui, icon::FLIP_VERTICAL, "Vertical", true, c.fx.flip_v).clicked() {
                    c.fx.flip_v = !c.fx.flip_v;
                    e.commit = true;
                }
            });
        }
        disabled_toggle(ui, c, e, &self.key_of("disable"));
        if matches!(c.content, ClipContent::Media { .. }) {
            theme::section(ui, "Mask");
            *e |= mask_ui(ui, &mut c.fx.mask);
        } else {
            // Text: only „Motion tracking“; video/image have the „Smart“ tab for that
            self.pro_visual(ui, c, e);
        }
    }

    /// Names of all fonts, sorted. Do not rebuild every frame: at most every 2 s
    pub fn font_name_list(&mut self) -> std::sync::Arc<Vec<String>> {
        match &self.font_names {
            Some((t, v)) if t.elapsed() < std::time::Duration::from_secs(2) => v.clone(),
            _ => {
                let mut v: Vec<String> = self.font_files().into_keys().collect();
                v.sort();
                let v = std::sync::Arc::new(v);
                self.font_names = Some((std::time::Instant::now(), v.clone()));
                v
            }
        }
    }

    /// Font picker with a search field (inspector text tab and brand kit). `none` names the entry for
    /// "no font" ("System" / "None"). Returns the picked entry, `Some(None)` for the no-font entry.
    pub fn font_picker(
        &mut self,
        ui: &mut egui::Ui,
        salt: impl std::hash::Hash,
        current: Option<&str>,
        none: &str,
        brand: &[String],
        width: f32,
    ) -> Option<Option<String>> {
        let id = egui::Id::new(salt);
        let state = id.with("search");
        let fonts = self.font_name_list();
        let mut picked = None;
        let mut close = false;
        let open = egui::ComboBox::from_id_salt(id)
            .selected_text(current.unwrap_or(none))
            .width(width)
            .height(320.0)
            // clicks into the search field must not close the popup
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                let (mut q, mut sel): (String, usize) = ui.data(|d| d.get_temp(state)).unwrap_or_default();
                // keys before the field: the single-line field would otherwise drop the focus on Enter.
                // Esc while typing is consumed by `App::shortcuts` (selection stays) and marked for fields.
                let (esc, enter, up, down) = ui.input_mut(|i| {
                    let k = |i: &mut egui::InputState, k| i.consume_key(egui::Modifiers::NONE, k);
                    (k(i, egui::Key::Escape), k(i, egui::Key::Enter), k(i, egui::Key::ArrowUp), k(i, egui::Key::ArrowDown))
                });
                let field = ui.add(
                    egui::TextEdit::singleline(&mut q)
                        .hint_text(crate::tr(format!("{}  Search", icon::MAGNIFYING_GLASS)))
                        .desired_width(f32::INFINITY),
                );
                field.request_focus();
                if field.changed() {
                    sel = 0;
                }
                let mut recent: Vec<(usize, &String)> = fonts
                    .iter()
                    .filter_map(|f| self.library.recent_rank(&format!("font:{f}")).map(|r| (r, f)))
                    .collect();
                recent.sort();
                let recent: Vec<String> = recent.into_iter().map(|(_, f)| f.clone()).collect();
                let rows = font_rows(&fonts, brand, &|f| self.library.is_favorite(&format!("font:{f}")), &recent, none, &q);
                let pickable: Vec<usize> = (0..rows.len()).filter(|&k| rows[k] != FontRow::Separator).collect();
                let last = pickable.len().saturating_sub(1);
                if down {
                    sel = (sel + 1).min(last);
                }
                if up {
                    sel = sel.saturating_sub(1);
                }
                let mut hit = pickable.get(sel).filter(|_| enter).copied();
                close = esc || crate::widgets::field_esc(ui.ctx());
                ui.separator();
                egui::ScrollArea::vertical().max_height(276.0).show(ui, |ui| {
                    for (k, row) in rows.iter().enumerate() {
                        let txt = match row {
                            FontRow::Separator => {
                                ui.separator();
                                continue;
                            }
                            FontRow::NoFont => RichText::new(none),
                            FontRow::Font(f) => {
                                let fav = self.library.is_favorite(&format!("font:{f}"));
                                RichText::new(if fav { format!("★ {f}") } else { f.clone() })
                                    .font(egui::FontId::new(15.0, self.font_family(Some(f))))
                            }
                        };
                        let name = match row {
                            FontRow::Font(f) => Some(f.as_str()),
                            _ => None,
                        };
                        let mark = ui.painter().add(egui::Shape::Noop);
                        let r = ui.selectable_label(current == name, txt);
                        if pickable.get(sel) == Some(&k) {
                            ui.painter().set(mark, egui::Shape::rect_filled(r.rect, theme::R_CTRL, theme::BG_HOVER()));
                            if up || down {
                                r.scroll_to_me(None);
                            }
                        }
                        if r.clicked() {
                            hit = Some(k);
                        }
                    }
                    ui.separator();
                    if ui.button(crate::tr(format!("{}  Import font …", icon::UPLOAD_SIMPLE))).clicked() {
                        let ctx = ui.ctx().clone();
                        self.pick_fonts(&ctx);
                    }
                });
                if let Some(k) = hit {
                    picked = Some(match &rows[k] {
                        FontRow::Font(f) => Some(f.clone()),
                        _ => None,
                    });
                    close = true;
                }
                ui.data_mut(|d| d.insert_temp(state, (q, sel)));
            })
            .inner
            .is_some();
        if close {
            ui.memory_mut(|m| m.close_popup());
        }
        // closed: next time the search starts empty
        if !open || close {
            ui.data_mut(|d| d.remove::<(String, usize)>(state));
        }
        if let Some(Some(f)) = &picked {
            self.library.mark_used(&format!("font:{f}"));
        }
        picked
    }

    fn text_props(&mut self, ui: &mut egui::Ui, c: &mut Clip, e: &mut Edit) {
        let fonts = self.font_name_list();
        // brand fonts at the top, where present
        let brand: Vec<String> = self.brand.font_list().into_iter().filter(|f| fonts.contains(f)).collect();
        let ClipContent::Text(st) = &mut c.content else {
            return;
        };
        let mut text = st.text.clone();
        let out = egui::TextEdit::multiline(&mut text)
            .id_salt(("clip-text", c.id))
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            .hint_text(crate::tr("Enter text"))
            .show(ui);
        let chars = text.chars().count();
        let cursor = out.state.cursor.char_range();
        st.set_text(text, cursor.map(|c| c.primary.index));
        // marked characters; they stay marked, and visibly so, while the color is picked
        let sel = cursor.map_or(0..0, |c| {
            let [a, b] = c.sorted();
            a.index.min(chars)..b.index.min(chars)
        });
        let r = out.response;
        if !sel.is_empty() && !r.has_focus() {
            let at = |i| out.galley.from_ccursor(egui::text::CCursor::new(i));
            let mut marked = out.galley.clone();
            let range = egui::text::CursorRange { primary: at(sel.end), secondary: at(sel.start) };
            egui::text_selection::visuals::paint_text_selection(&mut marked, ui.visuals(), &range, None);
            ui.painter().with_clip_rect(out.text_clip_rect).galley(out.galley_pos, marked, ui.visuals().text_color());
        }
        if self.focus_text {
            r.request_focus();
            self.focus_text = false;
        }
        if r.changed() {
            e.changed = true;
        }
        if r.lost_focus() {
            e.commit = true;
        }
        theme::section(ui, "Font");
        theme::row(ui, "Typeface", |ui| {
            let w = (ui.available_width() - 12.0).max(60.0);
            if let Some(f) = self.font_picker(ui, "font", st.font_family.as_deref(), &crate::tr("System"), &brand, w) {
                st.font_family = f;
                e.commit = true;
            }
        });
        *e |= theme::row(ui, "Size", |ui| {
            Slider::new(&mut st.size, 8.0..=400.0)
                .default(64.0)
                .show(ui)
        });
        theme::row(ui, "Style", |ui| {
            for (on, g, tip) in [
                (&mut st.bold, icon::TEXT_B, "Bold"),
                (&mut st.italic, icon::TEXT_ITALIC, "Italic"),
                (&mut st.uppercase, icon::TEXT_AA, "Uppercase"),
                (
                    &mut st.auto_wrap,
                    icon::ARROW_ELBOW_DOWN_LEFT,
                    "Auto wrap",
                ),
            ] {
                if theme::icon_button(ui, g, tip, true, *on).clicked() {
                    *on = !*on;
                    e.commit = true;
                }
            }
        });
        theme::row(ui, "Alignment", |ui| {
            for (v, g) in [
                (-1i8, icon::TEXT_ALIGN_LEFT),
                (0, icon::TEXT_ALIGN_CENTER),
                (1, icon::TEXT_ALIGN_RIGHT),
            ] {
                if theme::icon_button(ui, g, "", true, st.align == v).clicked() {
                    st.align = v;
                    e.commit = true;
                }
            }
        });
        *e |= theme::row(ui, "Line spacing", |ui| {
            Slider::new(&mut st.line_spacing, 0.6..=3.0)
                .decimals(1)
                .suffix("×")
                .default(1.0)
                .show(ui)
        });
        theme::row(ui, "Color", |ui| {
            // everything marked counts as the whole text
            let part = !sel.is_empty() && sel.len() < chars;
            let own = st.char_colors();
            let mut col = own.get(sel.start).copied().flatten().filter(|_| part).unwrap_or(st.color);
            let changed = widgets::color_button(ui, &mut col);
            if changed {
                if part {
                    st.color_chars(sel.clone(), Some(col));
                } else {
                    st.color = col;
                    if !sel.is_empty() {
                        st.colors.clear();
                    }
                }
                e.changed = true;
            }
            // dragging in the picker is one step, taken over on release
            let (down, released) = ui.input(|i| (i.pointer.any_down(), i.pointer.any_released()));
            if (changed && !down) || (released && self.live.is_some() && !r.has_focus()) {
                e.commit = true;
            }
            let shown = if sel.is_empty() { 0..chars } else { sel };
            if own[shown.clone()].iter().any(Option::is_some) && theme::icon_button(ui, icon::ERASER, "Remove word colors", true, false).clicked() {
                st.color_chars(shown, None);
                e.commit = true;
            }
        });
        let mut on = st.karaoke.is_some();
        if widgets::toggle_row(ui, "Karaoke", &mut on) {
            st.karaoke = on.then(|| Karaoke { color: crate::captions::KARAOKE_YELLOW, fill: false, words: Vec::new() });
            e.commit = true;
        }
        if let Some(k) = &mut st.karaoke {
            theme::row(ui, "Highlight", |ui| {
                if widgets::color_button(ui, &mut k.color) {
                    e.commit = true;
                }
            });
            if widgets::toggle_row(ui, "Fill", &mut k.fill) {
                e.commit = true;
            }
        }
        theme::section(ui, "Outline");
        let mut on = st.outline.is_some();
        if widgets::toggle_row(ui, "Outline", &mut on) {
            st.outline = if on {
                Some((4.0, [0, 0, 0, 255]))
            } else {
                None
            };
            e.commit = true;
        }
        if let Some((w, col)) = &mut st.outline {
            *e |= theme::row(ui, "Strength", |ui| {
                Slider::new(w, 0.5..=20.0).decimals(1).default(4.0).show(ui)
            });
            theme::row(ui, "Color", |ui| {
                if widgets::color_button(ui, col) {
                    e.commit = true;
                }
            });
        }
        theme::section(ui, "Background and shadow");
        let mut on = st.background.is_some();
        if widgets::toggle_row(ui, "Background box", &mut on) {
            st.background = if on { Some([0, 0, 0, 170]) } else { None };
            e.commit = true;
        }
        if let Some(bg) = &mut st.background {
            theme::row(ui, "Box color", |ui| {
                if widgets::color_button(ui, bg) {
                    e.commit = true;
                }
            });
        }
        if widgets::toggle_row(ui, "Shadow", &mut st.shadow) {
            e.commit = true;
        }
        if st.shadow {
            // any change turns the default look into an own style
            let mut sh = st.shadow_style.unwrap_or_default();
            let mut ed = Edit::default();
            theme::row(ui, "Color", |ui| ed.commit |= widgets::color_button(ui, &mut sh.color));
            let mut op = sh.color[3] as f32 / 255.0;
            ed |= theme::row(ui, "Opacity", |ui| Slider::new(&mut op, 0.0..=1.0).percent().default(0.6).show(ui));
            sh.color[3] = (op * 255.0).round() as u8;
            let (mut dist, mut deg) = sh.polar();
            let mut geo = theme::row(ui, "Distance", |ui| Slider::new(&mut dist, 0.0..=40.0).decimals(1).suffix(" px").default(18f32.sqrt()).show(ui));
            geo |= theme::row(ui, "Angle", |ui| Slider::new(&mut deg, 0.0..=360.0).suffix("°").default(135.0).show(ui));
            if geo.changed || geo.commit {
                sh.set_polar(dist, deg);
            }
            ed |= geo;
            ed |= theme::row(ui, "Softness", |ui| Slider::new(&mut sh.blur, 0.0..=40.0).decimals(1).suffix(" px").default(0.0).show(ui));
            if ed.changed || ed.commit {
                st.shadow_style = Some(sh);
            }
            *e |= ed;
        }
        theme::section(ui, "Text effects");
        let mut chosen = None;
        widgets::grid(
            ui,
            cl_fx::text::TEXT_EFFECTS,
            52.0,
            1.0,
            0.0,
            |ui, r, fx| {
                let mut s2 = TextStyle {
                    text: "Aa".into(),
                    size: 64.0,
                    bold: true,
                    ..Default::default()
                };
                (fx.apply)(&mut s2);
                let resp = widgets::tile(
                    ui,
                    egui::Id::new(("teff-i", fx.id)),
                    r,
                    "",
                    false,
                    |p, a| {
                        p.rect_filled(a, theme::R_CARD, theme::STAGE);
                        let k = (a.height() * 0.5) / 64.0;
                        self.draw_text(p, &s2, a.center(), k, 0.0, 1.0, a.width(), None);
                    },
                );
                if resp.on_hover_text(crate::tr(fx.name)).clicked() {
                    chosen = Some(fx.apply);
                }
            },
        );
        if let Some(apply) = chosen {
            apply(st);
            e.commit = true;
        }
    }

    fn effects_props(&mut self, ui: &mut egui::Ui, c: &mut Clip, e: &mut Edit) {
        theme::section(ui, "Filters");
        match &mut c.fx.filter {
            Some(f) => {
                let name = cl_fx::fx_name(&f.id);
                let mut remove = false;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(crate::tr(format!("{}  {name}", icon::CIRCLE_HALF))).strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        remove = theme::icon_button(ui, icon::X, "Remove filter", true, false)
                            .clicked();
                    });
                });
                *e |= theme::row(ui, "Strength", |ui| {
                    Slider::new(&mut f.intensity, 0.0..=1.0)
                        .percent()
                        .default(1.0)
                        .show(ui)
                });
                if remove {
                    c.fx.filter = None;
                    e.commit = true;
                }
            }
            None => {
                if ui
                    .add(theme::secondary(format!(
                        "{}  Choose filter",
                        icon::CIRCLE_HALF
                    )))
                    .clicked()
                {
                    self.tab = LeftTab::Filters;
                }
            }
        }
        theme::section(ui, "Effects");
        let mut remove = None;
        for (i, fx) in c.fx.effects.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(crate::tr(format!(
                        "{}  {}",
                        icon::SPARKLE,
                        cl_fx::fx_name(&fx.id)
                    )))
                    .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::icon_button(ui, icon::X, "Remove effect", true, false).clicked() {
                        remove = Some(i);
                    }
                });
            });
            *e |= theme::row(ui, "Strength", |ui| {
                Slider::new(&mut fx.intensity, 0.0..=1.0)
                    .percent()
                    .default(1.0)
                    .show(ui)
            });
            ui.add_space(4.0);
        }
        if let Some(i) = remove {
            c.fx.effects.remove(i);
            e.commit = true;
        }
        if ui
            .add(theme::secondary(format!(
                "{}  Add effect",
                icon::PLUS
            )))
            .clicked()
        {
            self.tab = LeftTab::Effects;
        }
        theme::section(ui, "LUT");
        let mut clear = false;
        match &c.fx.lut {
            Some(l) => {
                ui.horizontal(|ui| {
                    let name = std::path::Path::new(l)
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    ui.add(
                        egui::Label::new(RichText::new(crate::tr(name)).color(theme::TEXT()))
                            .truncate(),
                    )
                    .on_hover_text(crate::tr(l));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        clear =
                            theme::icon_button(ui, icon::X, "Remove LUT", true, false).clicked()
                    });
                });
            }
            None => {
                if ui
                    .add(theme::secondary(format!(
                        "{}  Load LUT (.cube)",
                        icon::UPLOAD_SIMPLE
                    )))
                    .clicked()
                {
                    if let Some(f) = crate::dialog().add_filter("LUT", &["cube"]).pick_file() {
                        c.fx.lut = Some(f.to_string_lossy().into_owned());
                        e.commit = true;
                    }
                }
            }
        }
        if clear {
            c.fx.lut = None;
            e.commit = true;
        }
    }

    fn adjust_props(&mut self, ui: &mut egui::Ui, c: &mut Clip, e: &mut Edit) {
        let idle = self.tasks.running("autocolor").is_none();
        if ui.add_enabled(idle, theme::secondary(format!("{}  Auto", icon::MAGIC_WAND))).clicked() {
            self.auto_color(&ui.ctx().clone());
        }
        let a = &mut c.fx.adjust;
        theme::section(ui, "Light");
        for (label, v) in [
            ("Brightness", &mut a.brightness),
            ("Contrast", &mut a.contrast),
            ("Highlights~tones", &mut a.highlights),
            ("Shadow", &mut a.shadows),
            ("Fade", &mut a.fade),
        ] {
            *e |= theme::row(ui, label, |ui| {
                Slider::new(v, -1.0..=1.0).percent().default(0.0).show(ui)
            });
        }
        theme::section(ui, "Color");
        for (label, v) in [
            ("Saturation", &mut a.saturation),
            ("Temperature", &mut a.temperature),
            ("Tint", &mut a.tint),
        ] {
            *e |= theme::row(ui, label, |ui| {
                Slider::new(v, -1.0..=1.0).percent().default(0.0).show(ui)
            });
        }
        *e |= theme::row(ui, "Hue", |ui| {
            Slider::new(&mut a.hue, -180.0..=180.0)
                .suffix("°")
                .default(0.0)
                .show(ui)
        });
        theme::section(ui, "HSL");
        let mut k = self
            .asset_cat
            .get("hsl")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            .min(5);
        ui.horizontal(|ui| {
            ui.add_space(2.0);
            for (i, (_, name, rgb)) in HSL_COLORS.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                ui.painter().circle_filled(
                    r.center(),
                    8.0,
                    Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                );
                if i == k {
                    ui.painter().circle_stroke(
                        r.center(),
                        10.5,
                        Stroke::new(1.5_f32, theme::ACCENT()),
                    );
                }
                if a.hsl[i] != [0.0; 3] {
                    ui.painter()
                        .circle_filled(r.center() + vec2(7.0, -7.0), 2.5, theme::ACCENT());
                }
                if resp.on_hover_text(crate::tr(*name)).clicked() {
                    k = i;
                }
            }
        });
        self.asset_cat.insert("hsl", k.to_string());
        let [h, s, l] = &mut a.hsl[k];
        *e |= theme::row(ui, "Hue", |ui| {
            Slider::new(h, -1.0..=1.0).percent().default(0.0).show(ui)
        });
        *e |= theme::row(ui, "Saturation", |ui| {
            Slider::new(s, -1.0..=1.0).percent().default(0.0).show(ui)
        });
        *e |= theme::row(ui, "Brightness", |ui| {
            Slider::new(l, -1.0..=1.0).percent().default(0.0).show(ui)
        });
        theme::section(ui, "Details");
        for (label, v, lo) in [
            ("Sharpness", &mut a.sharpen, -1.0),
            ("Vignette", &mut a.vignette, 0.0),
            ("Grain", &mut a.grain, 0.0),
        ] {
            *e |= theme::row(ui, label, |ui| {
                Slider::new(v, lo..=1.0).percent().default(0.0).show(ui)
            });
        }
        ui.add_space(6.0);
        if ui
            .add(theme::secondary(format!(
                "{}  Reset all",
                icon::ARROW_COUNTER_CLOCKWISE
            )))
            .clicked()
        {
            c.fx.adjust = Adjust::default();
            e.commit = true;
        }
    }

    fn anim_props(&mut self, ui: &mut egui::Ui, c: &mut Clip, e: &mut Edit) {
        let mut slot = self.anim_slot;
        widgets::segmented(ui, &["On", "Off", "Combo"], &mut slot);
        self.anim_slot = slot;
        ui.add_space(8.0);
        let list: Vec<(&str, &str)> = if slot == 2 {
            cl_core::COMBO_ANIMATIONS.to_vec()
        } else {
            cl_core::ANIMATIONS.to_vec()
        };
        let mut items = vec![("", "None")];
        items.extend(list);
        let cur = match slot {
            0 => c.anim.intro.as_ref(),
            1 => c.anim.outro.as_ref(),
            _ => c.anim.combo.as_ref(),
        }
        .map(|a| a.id.clone())
        .unwrap_or_default();
        let time = ui.input(|i| i.time);
        let mut chosen: Option<String> = None;
        widgets::grid(ui, &items, 66.0, 1.0, 16.0, |ui, r, (id, name)| {
            // without animations the idle display stays
            let hovered = theme::animations_on() && ui.rect_contains_pointer(r);
            let resp = widgets::tile(
                ui,
                egui::Id::new(("anim", slot, *id)),
                r,
                name,
                cur == *id,
                |p, a| {
                    if id.is_empty() {
                        p.text(
                            a.center(),
                            egui::Align2::CENTER_CENTER,
                            icon::PROHIBIT,
                            // icon glyph in the tile
                            egui::FontId::proportional(18.0),
                            theme::TEXT_FAINT(),
                        );
                        return;
                    }
                    // Mini preview: square, animated on hover
                    let phase = if hovered {
                        ((time * 0.8).fract()) as f32
                    } else {
                        0.62
                    };
                    let d = if slot == 2 {
                        cl_core::combo_delta(id, phase * 1.2, 1.2)
                    } else {
                        cl_core::anim_delta(id, if slot == 1 { 1.0 - phase } else { phase })
                    };
                    let base = a.width().min(a.height()) * 0.42;
                    let ctr = a.center() + vec2(d.dx * a.width() * 0.5, d.dy * a.height() * 0.5);
                    let size = base * d.scale_mul;
                    let col =
                        Color32::from_white_alpha((d.opacity_mul.clamp(0.0, 1.0) * 230.0) as u8);
                    let rot = d.rot_add.to_radians();
                    let pts: Vec<egui::Pos2> =
                        [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                            .iter()
                            .map(|(x, y)| {
                                let v = vec2(x * size / 2.0, y * size / 2.0);
                                let (s, cc) = rot.sin_cos();
                                ctr + vec2(v.x * cc - v.y * s, v.x * s + v.y * cc)
                            })
                            .collect();
                    p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
                },
            );
            if hovered {
                ui.ctx().request_repaint();
            }
            if resp.clicked() {
                chosen = Some(id.to_string());
            }
        });
        let def = Time::from_secs_f64(self.settings.anim_duration as f64);
        if let Some(id) = chosen {
            let combo_def = Time::from_secs_f64(1.2);
            let slot_ref = match slot {
                0 => &mut c.anim.intro,
                1 => &mut c.anim.outro,
                _ => &mut c.anim.combo,
            };
            *slot_ref = if id.is_empty() {
                None
            } else {
                Some(AnimRef {
                    id,
                    duration: slot_ref
                        .as_ref()
                        .map(|a| a.duration)
                        .unwrap_or(if slot == 2 { combo_def } else { def }),
                })
            };
            e.commit = true;
        }
        let max = if slot == 2 {
            5.0
        } else {
            (c.duration.as_secs_f64() as f32).min(5.0).max(0.1)
        };
        let slot_ref = match slot {
            0 => &mut c.anim.intro,
            1 => &mut c.anim.outro,
            _ => &mut c.anim.combo,
        };
        if let Some(a) = slot_ref {
            ui.add_space(6.0);
            let mut d = a.duration.as_secs_f64() as f32;
            let r = theme::row(ui, if slot == 2 { "Speed" } else { "Duration" }, |ui| {
                Slider::new(&mut d, 0.1..=max)
                    .suffix(" s")
                    .decimals(1)
                    .default(0.5)
                    .show(ui)
            });
            if r.changed {
                a.duration = Time::from_secs_f64(d as f64);
            }
            *e |= r;
        }
    }

    fn speed_props(&mut self, ui: &mut egui::Ui, c: &mut Clip, e: &mut Edit) {
        // The chosen „Curve“ page applies even before a curve is chosen (otherwise „Normal“ stays highlighted)
        let mut mode = if c.fx.speed_curve.is_some() {
            1
        } else {
            self.asset_cat.get("speed-mode").and_then(|s| s.parse().ok()).unwrap_or(0)
        };
        if widgets::segmented(ui, &["Normal", "Curve"], &mut mode) {
            if mode == 0 {
                c.fx.speed_curve = None;
                e.commit = true;
            }
            self.asset_cat.insert("speed-mode", mode.to_string());
        }
        let mode = if c.fx.speed_curve.is_some() {
            1
        } else {
            self.asset_cat
                .get("speed-mode")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0)
        };
        ui.add_space(8.0);
        if mode == 0 {
            let mut s = c.speed;
            let r = theme::row(ui, "Speed", |ui| {
                Slider::new(&mut s, 0.1..=10.0)
                    .log()
                    .decimals(2)
                    .suffix("×")
                    .default(1.0)
                    .show(ui)
            });
            ui.horizontal_wrapped(|ui| {
                ui.add_space(theme::LABEL_W + 6.0);
                for v in [0.5f32, 1.0, 1.5, 2.0, 3.0] {
                    if theme::cat_chip(ui, &format!("{}×", theme::local_num(v.to_string())), (c.speed - v).abs() < 1e-3).clicked()
                    {
                        self.commit_live();
                        self.apply(EditOp::SetSpeed {
                            clip: c.id,
                            speed: v,
                        });
                        return;
                    }
                }
            });
            let new_dur = c.source_span().as_secs_f64() / s.max(0.01) as f64;
            theme::row(ui, "New duration", |ui| {
                ui.label(
                    RichText::new(theme::secs(new_dur, 2)).color(theme::TEXT_DIM()),
                )
            });
            if r.commit && (s - c.speed).abs() > 1e-4 {
                self.commit_live();
                self.apply(EditOp::SetSpeed {
                    clip: c.id,
                    speed: s,
                });
                return;
            }
        } else {
            let mut items: Vec<(&str, &str)> = vec![("", "None")];
            items.extend(cl_core::SPEED_CURVES.iter().map(|c| (c.0, c.1)));
            let cur = c.fx.speed_curve.clone().unwrap_or_default();
            let mut chosen = None;
            widgets::grid(ui, &items, 80.0, 1.6, 16.0, |ui, r, (id, name)| {
                let resp = widgets::tile(
                    ui,
                    egui::Id::new(("curve", *id)),
                    r,
                    name,
                    cur == *id,
                    |p, a| {
                        if id.is_empty() {
                            p.line_segment(
                                [
                                    pos2(a.left() + 8.0, a.center().y),
                                    pos2(a.right() - 8.0, a.center().y),
                                ],
                                Stroke::new(1.5_f32, theme::TEXT_DIM()),
                            );
                            return;
                        }
                        let g = a.shrink(8.0);
                        let pts: Vec<egui::Pos2> = (0..=40)
                            .map(|k| {
                                let u = k as f32 / 40.0;
                                let v = (cl_core::curve_speed_at(id, u).ln() / 6f32.ln())
                                    .clamp(-1.0, 1.0);
                                pos2(
                                    g.left() + u * g.width(),
                                    g.center().y - v * g.height() / 2.0,
                                )
                            })
                            .collect();
                        p.line_segment(
                            [pos2(g.left(), g.center().y), pos2(g.right(), g.center().y)],
                            Stroke::new(1.0_f32, theme::BORDER()),
                        );
                        p.add(egui::Shape::line(pts, Stroke::new(1.6_f32, theme::TEXT())));
                    },
                );
                if resp.clicked() {
                    chosen = Some(id.to_string());
                }
            });
            if let Some(id) = chosen {
                c.fx.speed_curve = if id.is_empty() { None } else { Some(id) };
                e.commit = true;
            }
        }
        if matches!(
            c.content,
            ClipContent::Media {
                kind: MediaKind::Video,
                ..
            }
        ) {
            // Slow motion and direction belong to speed – no separate section for one toggle each
            ui.add_space(8.0);
            if c.speed < 0.999 || c.fx.speed_curve.is_some() {
                if widgets::toggle_row(ui, "Smooth slow motion", &mut c.fx.smooth_slowmo) {
                    e.commit = true;
                }
                ui.label(RichText::new(crate::tr("Preview approximated, export exact")).small().color(theme::TEXT_DIM()));
            }
            if widgets::toggle_row(ui, "Reverse", &mut c.fx.reverse) {
                e.commit = true;
            }
        }
    }

    fn audio_props(
        &mut self,
        ui: &mut egui::Ui,
        c: &mut Clip,
        e: &mut Edit,
        kf: &mut Option<Vec<Prop>>,
    ) {
        theme::section(ui, "Volume");
        *e |= self.prop_slider(
            ui,
            c,
            "Volume",
            Prop::Volume,
            -60.0..=crate::timeline::VOL_MAX,
            0.0,
            (" dB", 1, 1.0),
            kf,
        );
        // same limit as the handles in the timeline: clip length minus the other fade
        let dur = c.duration.as_secs_f64();
        let mut fi = c.fade_in.as_secs_f64() as f32;
        let mut fo = c.fade_out.as_secs_f64() as f32;
        let max_in = crate::timeline::fade_max(dur, fo as f64) as f32;
        let max_out = crate::timeline::fade_max(dur, fi as f64) as f32;
        let r1 = theme::row(ui, "Fade in", |ui| {
            Slider::new(&mut fi, 0.0..=max_in.max(0.01))
                .suffix(" s")
                .decimals(1)
                .default(0.0)
                .show(ui)
        });
        let r2 = theme::row(ui, "Fade out", |ui| {
            Slider::new(&mut fo, 0.0..=max_out.max(0.01))
                .suffix(" s")
                .decimals(1)
                .default(0.0)
                .show(ui)
        });
        c.fade_in = Time::from_secs_f64(fi as f64);
        c.fade_out = Time::from_secs_f64(fo as f64);
        *e |= r1;
        *e |= r2;
        // File with several audio tracks (e.g. game and microphone): which one this clip plays
        let streams = match &c.content {
            ClipContent::Media { media, .. } => self.project.media(*media).map_or(0, |m| m.audio_streams),
            _ => 0,
        };
        if streams > 1 {
            let mut cur = c.audio_stream.unwrap_or(0).min(streams - 1);
            theme::row(ui, "Audio track of the file", |ui| {
                egui::ComboBox::from_id_salt("clip-audio-stream")
                    .selected_text(format!("{} {}", crate::tr("Track"), cur + 1))
                    .width((ui.available_width() - 12.0).max(60.0))
                    .show_ui(ui, |ui| {
                        for n in 0..streams {
                            if ui.selectable_value(&mut cur, n, format!("{} {}", crate::tr("Track"), n + 1)).changed() {
                                c.audio_stream = (cur > 0).then_some(cur);
                                e.commit = true;
                            }
                        }
                    });
            });
        }
        if matches!(c.content, ClipContent::Media { kind: MediaKind::Audio, .. }) {
            disabled_toggle(ui, c, e, &self.key_of("disable"));
        }
        let taken = match c.content {
            ClipContent::Media { media, kind: MediaKind::Video } => self.project.media(media).map(|m| c.played_stream(m)).filter(|n| c.extracted_streams.contains(n)),
            _ => None,
        };
        if let Some(n) = taken {
            // stream already has its own clip: bring it back into the video instead
            ui.add_space(8.0);
            if ui.add(theme::secondary(format!("{}  Restore audio", icon::WAVEFORM))).clicked() {
                c.extracted_streams.retain(|&s| s != n);
                e.commit = true;
            }
        } else if let ClipContent::Media {
            kind: MediaKind::Video,
            ..
        } = c.content
        {
            ui.add_space(8.0);
            if ui
                .add(theme::secondary(format!(
                    "{}  Extract audio",
                    icon::WAVEFORM
                )))
                .on_hover_text(crate::tr("Put the audio on an audio track as its own clip"))
                .clicked()
            {
                let id = c.id;
                self.commit_live();
                self.extract_audio(id);
            }
        }
        if let ClipContent::Media {
            kind: MediaKind::Audio,
            media,
        } = c.content
        {
            if let Some(m) = self.project.media(media) {
                let src = (m.duration - c.source_in).as_secs_f64() / c.speed.max(0.01) as f64;
                if c.duration.as_secs_f64() > src + 0.01 {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(crate::tr(format!(
                            "{}  Extended: {} of silence at the end",
                            icon::INFO,
                            theme::secs(c.duration.as_secs_f64() - src, 1)
                        )))
                        .small()
                        .color(theme::TEXT_DIM()),
                    );
                }
            }
        }
        self.pro_audio(ui, c, e);
    }

    fn project_inspector(&mut self, ui: &mut egui::Ui) {
        let mut settings = self.project.settings.clone();
        let mut changed = false;
        // While the field has focus, the input lives in an intermediate state (otherwise every frame would reset
        // the project name and typed text would be lost); it is taken over on leaving.
        let name_id = ui.make_persistent_id("project-name");
        let mut name = ui
            .data(|d| d.get_temp::<String>(name_id))
            .unwrap_or_else(|| self.project.name.clone());
        let r = theme::row(ui, &self.t("project-name"), |ui| {
            // without focus shorten long names with „…“ in the field instead of cutting mid-character
            let id = name_id;
            let focused = ui.memory(|m| m.has_focus(id));
            let mut layouter = |ui: &egui::Ui, s: &str, w: f32| {
                let font = egui::FontSelection::default().resolve(ui.style());
                let col = ui.visuals().override_text_color.unwrap_or_else(|| ui.visuals().widgets.inactive.text_color());
                let mut job = egui::text::LayoutJob::simple_singleline(s.to_owned(), font, col);
                if !focused {
                    job.wrap = egui::text::TextWrapping::truncate_at_width(w);
                }
                ui.fonts(|f| f.layout_job(job))
            };
            ui.add(
                egui::TextEdit::singleline(&mut name)
                    .id(id)
                    .desired_width(ui.available_width())
                    .layouter(&mut layouter),
            )
        });
        if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(name_id, name.clone()));
        } else {
            ui.data_mut(|d| d.remove::<String>(name_id));
        }
        // Esc discards the typed name, as in the value fields
        if r.lost_focus() && !widgets::field_esc(ui.ctx()) {
            if let Some(name) = renamed(&name, &self.project.name) {
                self.apply(EditOp::Rename { name });
            }
        }
        if let Some(p) = &self.project_path {
            theme::row(ui, "Location", |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::paths::shown(p))
                            .small()
                            .color(theme::TEXT_DIM()),
                    )
                    .truncate(),
                )
                .on_hover_text(crate::paths::shown(p));
            });
        }
        theme::section(ui, "Format");
        let mut picked: Option<Option<&'static crate::export_ui::Platform>> = None;
        theme::row(ui, "Platform", |ui| {
            let cur = settings
                .platform
                .as_deref()
                .and_then(crate::export_ui::platform);
            egui::ComboBox::from_id_salt("proj-platform")
                .selected_text(crate::tr(cur.map(|p| p.name).unwrap_or("None")))
                .width((ui.available_width() - 12.0).max(60.0))
                // shorten long names instead of making the column wider
                .truncate()
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(cur.is_none(), crate::tr("None"))
                        .clicked()
                    {
                        picked = Some(None);
                    }
                    for pl in crate::export_ui::PLATFORMS {
                        if ui
                            .selectable_label(
                                cur.is_some_and(|c| c.id == pl.id),
                                crate::tr(pl.name),
                            )
                            .clicked()
                        {
                            picked = Some(Some(pl));
                        }
                    }
                })
                .response
                .on_hover_text(crate::tr(
                    "Sets size and frame rate; export uses the matching preset",
                ));
        });
        if let Some(pl) = picked {
            match pl {
                Some(pl) => pl.apply_to(&mut settings),
                None => settings.platform = None,
            }
            if settings != self.project.settings {
                self.apply(EditOp::SetSettings { settings });
            }
            return;
        }
        let aspect_name = AspectPreset::PRESETS
            .iter()
            .find(|(_, p)| *p == settings.aspect)
            .map(|(n, _)| n.to_string())
            .unwrap_or_else(|| "Custom".into());
        let mut new_aspect = None;
        theme::row(ui, &self.t("aspect"), |ui| {
            egui::ComboBox::from_id_salt("aspect")
                .selected_text(crate::tr(aspect_name))
                .width((ui.available_width() - 12.0).max(60.0))
                .show_ui(ui, |ui| {
                    for (n, p) in AspectPreset::PRESETS {
                        if ui
                            .selectable_label(settings.aspect == p, crate::tr(n))
                            .clicked()
                        {
                            new_aspect = Some(p);
                        }
                    }
                });
        });
        if let Some(p) = new_aspect {
            self.set_aspect(p);
            return;
        }
        theme::row(ui, &self.t("resolution"), |ui| {
            let (mut w, mut h) = (settings.width, settings.height);
            let a = ui.add(egui::DragValue::new(&mut w).range(16..=16384));
            ui.label(RichText::new("×").color(theme::TEXT_DIM()));
            let b = ui.add(egui::DragValue::new(&mut h).range(16..=16384));
            // Enter only reports the focus loss, the number came while typing (as in
            // `widgets::Slider`): keep what was typed, or Enter threw the input away. Esc discards.
            let typed = a.id.with("typed");
            if a.changed() || b.changed() {
                ui.data_mut(|d| d.insert_temp(typed, (w, h)));
            }
            let done = a.drag_stopped() || a.lost_focus() || b.drag_stopped() || b.lost_focus();
            let kept = if done { ui.data_mut(|d| d.remove_temp(typed)) } else { None };
            if let Some((w, h)) = kept.filter(|v| *v != (settings.width, settings.height) && !crate::widgets::field_esc(ui.ctx())) {
                settings.width = w & !1;
                settings.height = h & !1;
                settings.aspect = AspectPreset::Custom;
                settings.platform = None;
                changed = true;
            }
        });
        theme::row(ui, &self.t("frame-rate"), |ui| {
            egui::ComboBox::from_id_salt("fps")
                .selected_text(crate::tr(format!("{} fps", theme::dec(settings.fps.as_f64(), 3))))
                .width((ui.available_width() - 12.0).max(60.0))
                .show_ui(ui, |ui| {
                    for f in crate::settings::FPS_CHOICES {
                        let r = Rational::parse(f).unwrap();
                        if ui
                            .selectable_label(settings.fps == r, crate::tr(format!("{f} fps")))
                            .clicked()
                        {
                            settings.fps = r;
                            changed = true;
                        }
                    }
                });
        });
        // Channels of the project (the default for new projects is in Settings → Audio)
        theme::row(ui, "Channels", |ui| {
            egui::ComboBox::from_id_salt("proj-channels")
                .selected_text(crate::tr(settings.channels.name()))
                .width((ui.available_width() - 12.0).max(60.0))
                .show_ui(ui, |ui| {
                    for (c, n) in cl_core::Channels::ALL {
                        changed |= ui.selectable_value(&mut settings.channels, c, crate::tr(n)).changed();
                    }
                });
        });
        // Magnet and snapping: only the timeline bar and keys (P / N)
        if changed && settings != self.project.settings {
            self.apply(EditOp::SetSettings { settings });
        }
        theme::section(ui, "Overview");
        let clips: usize = self
            .project
            .timeline
            .tracks
            .iter()
            .map(|t| t.clips.len())
            .sum();
        theme::row(ui, "Content", |ui| {
            // wrap with a large UI instead of running out of the panel
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "{} · {} · {}",
                        crate::tr(theme::count_text(self.project.timeline.tracks.len(), "{} track", "{} tracks")),
                        crate::tr(theme::count_text(clips, "{} clip", "{} clips")),
                        crate::tr(theme::count_text(self.project.media.len(), "{} media item", "{} media"))
                    ))
                    .color(theme::TEXT_DIM()),
                )
                .wrap(),
            )
        });
        theme::row(ui, "Length", |ui| {
            ui.label(
                RichText::new(crate::tr(
                    self.project.duration().timecode(self.project.settings.fps),
                ))
                .monospace()
                .color(theme::TEXT_DIM()),
            )
        });
    }

    /// History: undone steps at the top (faded), then „Now“, below that the
    /// changes so far. Clicking an entry jumps to the state after that step.
    fn history_inspector(&mut self, ui: &mut egui::Ui) {
        type Row = (String, OpSource, std::time::SystemTime);
        let (done, undone): (Vec<Row>, Vec<Row>) = {
            let d = self.doc.lock().unwrap_or_else(|e| e.into_inner());
            let map = |e: &cl_core::HistoryEntry| (e.label.clone(), e.source.clone(), e.at);

            (d.undo_entries().iter().map(map).collect(), d.redo_entries().iter().map(map).collect())
        };
        // Header: undo/redo and count
        ui.horizontal(|ui| {
            if theme::icon_button(ui, icon::ARROW_COUNTER_CLOCKWISE, crate::keymap::with_key(&self.t("undo"), &self.key_of("undo")), !done.is_empty(), false).clicked() {
                self.history_step(-1);
            }
            if theme::icon_button(ui, icon::ARROW_CLOCKWISE, crate::keymap::with_key(&self.t("redo"), &self.key_of("redo")), !undone.is_empty(), false).clicked() {
                self.history_step(1);
            }
            ui.label(
                RichText::new(crate::tr(if done.len() == 1 { "1 step".to_string() } else { format!("{} steps", done.len()) }))
                    .small()
                    .color(theme::TEXT_DIM()),
            );
        });
        if done.is_empty() && undone.is_empty() {
            theme::empty_state(
                ui,
                icon::CLOCK_COUNTER_CLOCKWISE,
                &self.t("history-empty"),
                "",
            );
            return;
        }
        let mut q = self.asset_cat.get("hist-q").cloned().unwrap_or_default();
        ui.add(
            egui::TextEdit::singleline(&mut q)
                .hint_text(crate::tr(format!("{}  Search", icon::MAGNIFYING_GLASS)))
                .desired_width(f32::INFINITY),
        );
        self.asset_cat.insert("hist-q", q.clone());
        let ql = q.to_lowercase();
        let matches = |l: &str| ql.is_empty() || crate::tr(l).to_lowercase().contains(&ql);
        let mut jump: Option<isize> = None;
        egui::ScrollArea::vertical().id_salt("history").auto_shrink([false, false]).show(ui, |ui| {
            // Future (undone): the furthest step at the top
            for (i, (label, src, at)) in undone.iter().enumerate() {
                if !matches(label) {
                    continue;
                }
                // distance from the current state: the next redo step is the last
                let dist = (undone.len() - i) as isize;
                if history_row(ui, label, src, *at, false).on_hover_text(crate::tr("Redo up to here")).clicked() {
                    jump = Some(dist);
                }
            }
            // Now
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::CARET_RIGHT).color(theme::ACCENT()));
                ui.label(RichText::new(crate::tr("Now")).strong().color(theme::TEXT()));
            });
            for (k, (label, src, at)) in done.iter().rev().enumerate() {
                if !matches(label) {
                    continue;
                }
                if k > 0
                    && history_row(ui, label, src, *at, true)
                        .on_hover_text(crate::tr("Go back to this state"))
                        .clicked()
                {
                    jump = Some(-(k as isize));
                } else if k == 0 {
                    history_row(ui, label, src, *at, true);
                }
            }
            // Origin
            if !done.is_empty()
                && ui
                    .add(theme::menu_row(crate::tr(format!("{}   Project start", icon::FLAG))))
                    .on_hover_text(crate::tr("Undo all steps"))
                    .clicked()
            {
                jump = Some(-(done.len() as isize));
            }
        });
        if let Some(n) = jump {
            self.history_step(n);
        }
    }
}

/// Icon per kind of change
fn history_icon(label: &str) -> &'static str {
    let l = label.to_lowercase();
    let has = |w: &str| l.contains(w);
    if has("delete") || has("remove") {
        icon::TRASH
    } else if has("split") {
        icon::SCISSORS
    } else if has("move") {
        icon::ARROWS_OUT_CARDINAL
    } else if has("trim") || has("clip timing") || has("shorten") {
        icon::ARROWS_IN_LINE_HORIZONTAL
    } else if has("text") {
        icon::TEXT_T
    } else if has("volume") || has("fade") || has("audio") {
        icon::SPEAKER_HIGH
    } else if has("effect") || has("filter") {
        icon::SPARKLE
    } else if has("transition") {
        icon::INTERSECT
    } else if has("keyframe") || has("animation") {
        icon::DIAMOND
    } else if has("track") {
        icon::ROWS
    } else if has("import") || has("insert") || has("paste") || has("add") {
        icon::PLUS
    } else if has("speed") {
        icon::GAUGE
    } else if has("marker") {
        icon::BOOKMARK_SIMPLE
    } else if has("project") {
        icon::GEAR_SIX
    } else {
        icon::PENCIL_SIMPLE
    }
}

/// One row of the history; `done = false` → undone (faded)
fn history_row(
    ui: &mut egui::Ui,
    label: &str,
    src: &OpSource,
    at: std::time::SystemTime,
    done: bool,
) -> egui::Response {
    let who = match src {
        OpSource::Ui => String::new(),
        OpSource::Mcp(c) => format!("  · {} {c}", icon::PLUGS_CONNECTED),
        OpSource::Plugin(n) => format!("  · {} {n}", icon::PUZZLE_PIECE),
    };
    let when = crate::home::ago(at);
    let text = format!("{}   {}{who}", history_icon(label), crate::tr(label));
    let r = ui.add(theme::menu_row(text).hint(&when).min_width(ui.available_width()));
    if !done {
        // cover undone steps faded
        ui.painter().rect_filled(r.rect, theme::R_CTRL, theme::BG_CARD().linear_multiply(0.55));
    }
    r
}

/// „Deaktiviert  (Taste)“ – in the „Blend“ (image) or „Volume“ (audio) section.
fn disabled_toggle(ui: &mut egui::Ui, c: &mut Clip, e: &mut Edit, key: &str) {
    let mut dis = c.disabled;
    if widgets::toggle_row(ui, &crate::keymap::with_key("Disabled", key), &mut dis) {

        c.disabled = dis;
        e.commit = true;
    }
}

/// One row of the font picker
#[derive(Debug, Clone, PartialEq)]
pub enum FontRow {
    Font(String),
    /// "System" / "None"
    NoFont,
    Separator,
}

/// Rows of the font picker: brand fonts, up to 5 recently used ones (`recent`, newest first; only with an
/// empty query), the no-font entry (`none`), then all fonts with favourites first. A query keeps only the
/// entries whose name contains it (case-insensitive), in the same order.
pub fn font_rows(all: &[String], brand: &[String], fav: &dyn Fn(&str) -> bool, recent: &[String], none: &str, query: &str) -> Vec<FontRow> {
    let q = query.trim().to_lowercase();
    let hit = |f: &str| f.to_lowercase().contains(&q);
    let fonts = |v: &mut dyn Iterator<Item = &String>| v.filter(|f| hit(f)).map(|f| FontRow::Font(f.clone())).collect::<Vec<_>>();
    let mut sorted: Vec<&String> = all.iter().collect();
    sorted.sort_by_key(|f| !fav(f));
    let mut rest: Vec<FontRow> = if hit(none) { vec![FontRow::NoFont] } else { Vec::new() };
    rest.extend(fonts(&mut sorted.into_iter()));
    let recent = if q.is_empty() { fonts(&mut recent.iter().filter(|f| !brand.contains(f)).take(5)) } else { Vec::new() };
    let mut rows = Vec::new();
    for block in [fonts(&mut brand.iter()), recent, rest] {
        if block.is_empty() {
            continue;
        }
        if !rows.is_empty() {
            rows.push(FontRow::Separator);
        }
        rows.extend(block);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// Empty query and no recents: the order the picker had before the search (brand, separator,
    /// System, favourites first, then the rest)
    #[test]
    fn font_rows_without_query_keep_the_old_order() {
        use FontRow::*;
        let all = names(&["Arial", "Georgia", "Impact"]);
        let fav = |f: &str| f == "Impact";
        let f = |s: &str| Font(s.into());
        assert_eq!(
            font_rows(&all, &names(&["Georgia"]), &fav, &[], "System", ""),
            vec![f("Georgia"), Separator, NoFont, f("Impact"), f("Arial"), f("Georgia")]
        );
        assert_eq!(font_rows(&all, &[], &fav, &[], "System", ""), vec![NoFont, f("Impact"), f("Arial"), f("Georgia")]);
    }

    #[test]
    fn font_rows_filter_by_query() {
        use FontRow::*;
        let all = names(&["Arial", "Georgia", "Impact", "Arimo"]);
        let fav = |f: &str| f == "Arimo";
        let f = |s: &str| Font(s.into());
        // case-insensitive, fixed entries that do not match are gone, favourites stay first
        assert_eq!(font_rows(&all, &names(&["Georgia"]), &fav, &names(&["Arial"]), "System", "aR"), vec![f("Arimo"), f("Arial")]);
        // a matching fixed entry stays
        assert_eq!(font_rows(&all, &names(&["Georgia"]), &fav, &[], "System", "geo"), vec![f("Georgia"), Separator, f("Georgia")]);
        assert_eq!(font_rows(&all, &[], &fav, &[], "System", "sys"), vec![NoFont]);
        assert!(font_rows(&all, &names(&["Georgia"]), &fav, &[], "System", "xyz").is_empty());
    }

    #[test]
    fn font_rows_show_at_most_five_recents_without_query() {
        use FontRow::*;
        let all = names(&["A", "B", "C", "D", "E", "F", "G"]);
        let no = |_: &str| false;
        let recent = names(&["G", "B", "F", "E", "D", "C"]);
        let rows = font_rows(&all, &names(&["B"]), &no, &recent, "System", "");
        let f = |s: &str| Font(s.into());
        // brand font B is not repeated among the recents
        assert_eq!(rows[..8], [f("B"), Separator, f("G"), f("F"), f("E"), f("D"), f("C"), Separator]);
        assert_eq!(rows[8], NoFont);
        assert_eq!(rows.len(), 9 + all.len());
        assert!(!font_rows(&all, &[], &no, &recent, "System", "g").contains(&Separator), "no recents while searching");
    }

    #[test]
    fn strip_keeps_entry_visible_and_steps() {
        let w = [60.0, 60.0, 60.0, 60.0, 60.0];
        let view = 150.0;
        // Entry 3 (180..240) outside on the right: fully visible, left of the arrow button
        let off = strip_into_view(&w, 3, 0.0, view);
        assert!(180.0 - STRIP_ARROW >= off && 240.0 + STRIP_ARROW <= off + view + 0.01, "{off}");
        // already visible: stays
        assert_eq!(strip_into_view(&w, 1, 30.0, view), 30.0);
        // Edge: never beyond the ends
        assert_eq!(strip_into_view(&w, 0, 100.0, view), 0.0);
        assert_eq!(strip_into_view(&w, 4, 0.0, view), 300.0 - view);
        // Arrows: one entry further, nothing more at the end
        let r = strip_step(&w, 0.0, view, 1.0);
        assert!(r > 0.0);
        assert!(strip_step(&w, r, view, -1.0) < r);
        assert_eq!(strip_step(&w, 300.0 - view, view, 1.0), 300.0 - view);
        assert_eq!(strip_step(&w, 0.0, view, -1.0), 0.0);
    }

    #[test]
    fn audio_tab_follows_basic_for_video() {
        let c = Clip::new(ClipContent::Media { media: MediaId::new(), kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(1.0));
        let t = tabs_for(&c);
        assert!(t[0].0 == ClipTab::Basic && t[1].0 == ClipTab::Audio);
    }

    /// Audit findings: a key set after a pause landed between frames (2.0123 s into the clip), and
    /// with the playhead outside the clip a slider move or the diamond wrote a key on the clip's
    /// end (never shown) or over its first key.
    #[test]
    fn keyframes_stay_on_the_frame_grid_and_inside_the_clip() {
        let mut app = crate::saving::tests::test_app();
        let mut p = Project::new("Keys");
        p.settings.fps = Rational::new(30, 1);
        let mut tr = Track::new(TrackKind::Text);
        let c = Clip::new(ClipContent::Text(TextStyle::default()), Time::from_secs_f64(1.0), Time::from_secs_f64(5.0));
        let id = c.id;
        tr.clips.push(c);
        p.timeline.tracks.push(tr);
        app.set_doc(p);
        let clip = |app: &App| app.project.find_clip(id).unwrap().1.clone();
        let keys = |app: &App| clip(app).keyframes.get(Prop::Opacity).iter().map(|k| k.t).collect::<Vec<_>>();
        app.playhead = Time::from_secs_f64(3.0123);
        app.toggle_keyframe(id, &[Prop::Opacity]);
        assert_eq!(keys(&app), [Time::from_secs_f64(2.0)], "on the playhead's frame");
        app.playhead = Time::from_secs_f64(3.0);
        assert!(app.kf_state(&clip(&app), Prop::Opacity) == Kf::Here, "the diamond agrees with the frame");
        for at in [0.5, 6.0, 12.0] {
            app.playhead = Time::from_secs_f64(at);
            let mut c = clip(&app);
            app.set_prop(&mut c, Prop::Opacity, 0.2);
            assert!(c == clip(&app), "{at}: a slider move outside the clip changes nothing");
            app.toggle_keyframe(id, &[Prop::Opacity]);
            assert_eq!(keys(&app), [Time::from_secs_f64(2.0)], "{at}: nor does the diamond");
        }
    }

    /// Esc in the project name field discarded nothing: leaving the field renamed anyway.
    #[test]
    fn esc_in_the_project_name_keeps_the_name() {
        let mut app = crate::saving::tests::test_app();
        app.set_doc(Project::new("Keys"));
        app.inspector_tab = InspectorTab::Project;
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.inspector_panel(ui));
            });
            app.sync_project();
        };
        let key = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        frame(&mut app, vec![]);
        let ids: Vec<egui::Id> = ctx.viewport(|v| v.prev_pass.widgets.layers().flat_map(|(_, w)| w.iter().map(|w| w.id)).collect());
        let type_in = |app: &mut App, end: egui::Key| {
            for id in &ids {
                ctx.memory_mut(|m| m.request_focus(*id));
                frame(app, vec![]);
                if crate::app::typing(&ctx) {
                    frame(app, vec![egui::Event::Text("Zed".into())]);
                    frame(app, vec![key(end)]);
                    frame(app, vec![]);
                    return;
                }
            }
            panic!("no text field among {} widgets", ids.len());
        };
        type_in(&mut app, egui::Key::Escape);
        assert_eq!(app.project.name, "Keys", "Esc keeps the name");
        type_in(&mut app, egui::Key::Enter);
        assert!(app.project.name.contains("Zed"), "Enter renames: {}", app.project.name);
    }
}

/// New project name from the input field: only if it changed and is not empty.
fn renamed(typed: &str, current: &str) -> Option<String> {
    let t = typed.trim();
    (!t.is_empty() && t != current).then(|| t.to_string())
}

#[cfg(test)]
mod rename_tests {
    #[test]
    fn typed_project_name_is_taken_only_when_changed_and_not_empty() {
        assert_eq!(super::renamed("New", "Alt").as_deref(), Some("New"));
        assert_eq!(super::renamed("  New  ", "Alt").as_deref(), Some("New"));
        assert_eq!(super::renamed("Alt", "Alt"), None);
        assert_eq!(super::renamed("   ", "Alt"), None);
    }
}
