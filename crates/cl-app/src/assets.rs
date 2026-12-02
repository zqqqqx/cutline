//! Left card: vertical icon bar (fits at any window width)
//! and the libraries: media, audio (sound effects, music, recordings), text (templates,
//! text effects, fonts), stickers, effects, transitions, filters, captions, plugins.
//! Everything can be clicked (at the playhead or onto the selection), added via „+“ or
//! dragged into the timeline/player.

use std::path::PathBuf;

use cl_core::*;
use eframe::egui::{self, pos2, vec2, Color32, Rect, RichText, Sense};

use crate::app::{App, ClipTab, DragAsset, LeftTab};
use crate::preview::{sample_source, Job};
use crate::theme::{self, icon};
use crate::timeline::menu_item;
use crate::widgets;

const RAIL_W: f32 = 58.0;
/// Height of the toolbar when it is at the top; width per entry (as at the side: 48 + gap)
const RAIL_TOP_H: f32 = 56.0;
const RAIL_ITEM_W: f32 = 52.0;

const TABS: [(LeftTab, &str, &str); 8] = [
    (LeftTab::Media, icon::FILM_STRIP, "Media"),
    (LeftTab::Audio, icon::MUSIC_NOTES, "Audio"),
    (LeftTab::Text, icon::TEXT_T, "Text"),
    (LeftTab::Stickers, icon::STICKER, "Elements"),
    (LeftTab::Effects, icon::SPARKLE, "Effects"),
    (LeftTab::Transitions, icon::INTERSECT, "Transitions"),
    (LeftTab::Filters, icon::CIRCLE_HALF, "Filters"),
    (LeftTab::Captions, icon::SUBTITLES, "Captions"),
];

const THUMB: (u32, u32) = (192, 108);
/// Frames per transition film strip
const STRIP: u32 = 16;
/// Frames for scrubbing through videos on hover
const SCRUB_N: u32 = 24;

/// Unedited sample image (hover comparison for effects/filters)
fn orig_graph() -> String {
    format!(
        "{},trim=start=0.5,setpts=PTS-STARTPTS,format=rgba[out]",
        sample_source(THUMB.0, THUMB.1, true)
    )
}

/// Tile graph for an effect or filter on the sample image
fn fx_tile_graph(id: &str, filters: bool) -> String {
    let mut fx = ClipFx::default();
    if filters {
        fx.filter = Some(FxRef::new(id.to_string()));
    } else {
        fx.effects.push(FxRef {
            id: id.to_string(),
            intensity: 0.8,
            params: Default::default(),
        });
    }
    let mut lines = vec![format!(
        "{},trim=start=0.5,setpts=PTS-STARTPTS[s0]",
        sample_source(THUMB.0, THUMB.1, true)
    )];
    lines.extend(cl_fx::fx_graph(
        &fx,
        cl_fx::Src {
            w: THUMB.0,
            h: THUMB.1,
            has_alpha: false,
        },
        &cl_fx::ChainOpts {
            t_offset: 0.3,
            apply_reverse: false,
            lut: None,
            matte: None,
        },
        "s0",
        "fx",
        "t",
    ));
    lines.push("[fx]format=rgba[out]".into());
    lines.join(";")
}

/// Transition from image A (beach) to image B (lake) as a film strip: `STRIP` frames over 1 s
fn transition_strip_graph(id: &str) -> String {
    format!(
        "{}[a];{}[b];[a]format=gbrap[a1];[b]format=gbrap[b1];[a1][b1]xfade=transition={id}:duration=1:offset=0.2,trim=start=0.2,setpts=PTS-STARTPTS,fps={STRIP},format=rgba[out]",
        sample_source(THUMB.0, THUMB.1, true),
        sample_source(THUMB.0, THUMB.1, false)
    )
}

/// Image A (beach) and B (lake) side by side, for shader transitions (cl-gpu mixes itself)
fn transition_pair_graph() -> String {
    format!(
        "{}[a];{}[b];[a][b]hstack=inputs=2,format=rgba[out]",
        sample_source(THUMB.0, THUMB.1, true),
        sample_source(THUMB.0, THUMB.1, false)
    )
}

/// Tile of a transition: shader (if a pack transition) and `xfade` fallback
fn transition_tile(id: &str) -> (String, Option<crate::preview::ShaderTile>) {
    let plan = cl_fx::catalog::transition_plan(id);
    let shader = plan.shader.map(|(file, params)| crate::preview::ShaderTile {
        file,
        params,
        pair_graph: transition_pair_graph(),
    });
    (transition_strip_graph(plan.xfade), shader)
}

/// Folders of a tab: built-in categories, behind them new categories from packs
/// (in order of first appearance).
fn tab_cats(builtin: &[&str], entries: &[cl_fx::catalog::Entry]) -> Vec<String> {
    let mut v: Vec<String> = builtin.iter().map(|s| s.to_string()).collect();
    for e in entries {
        let c = e.category();
        if !c.is_empty() && !v.iter().any(|x| x == c) {
            v.push(c.to_string());
        }
    }
    v
}

/// Entry of the sound or elements tab: built in (static ID) or a file from a pack.
fn catalog_item(
    e: cl_fx::catalog::Entry,
    builtin_key: &str,
    find: impl Fn(&str) -> Option<&'static str>,
) -> Option<crate::library::Item> {
    let (key, builtin, path) = match &e.payload {
        cl_fx::catalog::Payload::Builtin => (format!("{builtin_key}{}", e.id), Some(find(&e.id)?), None),
        cl_fx::catalog::Payload::File(p) => (format!("pack:{}", e.id), None, Some(p.clone())),
        cl_fx::catalog::Payload::Ffmpeg(_) | cl_fx::catalog::Payload::Shader { .. } => return None,
    };
    Some(crate::library::Item {
        key,
        folder: e.category().to_string(),
        name: e.name,
        builtin,
        path,
        // pack files: do not rename, move or delete
        linked: true,
        tags: e.tags,
    })
}

impl App {
    /// Provide waveforms of all sounds from catalog and library in the background (at startup
    /// and after pack changes), so the Sounds tab already has them when opened.
    pub fn prewarm_sounds(&mut self) {
        use crate::library::Kind;
        // the first audio window with a pitch voice asks FFmpeg for rubberband (≈0.3 s): not on the UI thread
        let _ = std::thread::Builder::new().name("cl-warm-rubberband".into()).spawn(|| {
            cl_fx::audio::rubberband_available();
        });
        let mut all: Vec<crate::library::Item> = cl_fx::catalog::list_all(cl_fx::catalog::Kind::Sound)
            .into_iter()
            .filter_map(|e| catalog_item(e, "builtin:sfx:", |id| cl_fx::sfx::sfx(id).map(|s| s.id)))
            .collect();
        all.extend(self.library.own_items(Kind::Sound));
        for it in all {
            let key = format!("sfx:{}", it.key);
            match (it.builtin.and_then(cl_fx::sfx::sfx), &it.path) {
                (Some(s), _) => self.sound_bars.ensure(&key, &App::sfx_path(s.id), Some(s.id)),
                (None, Some(p)) => self.sound_bars.ensure(&key, p, None),
                _ => {}
            }
        }
    }
}

/// Minimum width of the sound tiles: four columns at the normal width of the media menu (≈ 290 px)
const SOUND_TILE_W: f32 = 64.0;

/// Upper limit of the sound cache (length and waveform per entry)
pub const SOUND_META_CAP: usize = 400;

/// Put into the bounded cache. If it is full, another entry is evicted and may
/// be requested again (`req`) as soon as its tile becomes visible.
pub fn put_capped<V>(
    map: &mut std::collections::HashMap<String, V>,
    req: &mut std::collections::HashSet<String>,
    key: String,
    v: V,
    cap: usize,
) {
    while map.len() >= cap.max(1) && !map.contains_key(&key) {
        let Some(old) = map.keys().next().cloned() else { break };
        map.remove(&old);
        req.remove(&old);
    }
    map.insert(key, v);
}

/// Playback position as a fraction 0…1 (from the real position of the preview)
pub fn play_fraction(pos: Time, len: Time) -> f32 {
    (pos.as_secs_f64() / len.as_secs_f64().max(0.01)).clamp(0.0, 1.0) as f32
}

/// Length of a sound: "2.4 s" or "1:05"
fn sound_len(d: Time) -> String {
    let s = d.as_secs_f64();
    if s >= 60.0 {
        format!("{}:{:02}", (s / 60.0) as u32, s as u32 % 60)
    } else {
        theme::secs(s, 1)
    }
}

/// Audio files in the user's music folder (searched once in the background).
static MUSIC_LIST: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
static MUSIC_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn music_files() -> Option<&'static [PathBuf]> {
    if !MUSIC_STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        std::thread::spawn(|| {
            fn walk(d: &std::path::Path, out: &mut Vec<PathBuf>, depth: u8) {
                let Ok(rd) = std::fs::read_dir(d) else { return };
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() && depth < 3 {
                        walk(&p, out, depth + 1);
                    } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| {
                        ["mp3", "wav", "flac", "m4a", "aac", "ogg", "opus"]
                            .contains(&x.to_ascii_lowercase().as_str())
                    }) {
                        out.push(p);
                    }
                    if out.len() > 400 {
                        return;
                    }
                }
            }
            let mut out = Vec::new();
            if let Some(b) = std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(PathBuf::from)
            {
                for d in ["Music", "Music"] {
                    walk(&b.join(d), &mut out, 0);
                }
            }
            out.sort();
            let _ = MUSIC_LIST.set(out);
        });
    }
    MUSIC_LIST.get().map(|v| v.as_slice())
}

/// Gap between the entries of the vertical toolbar and whether only icons are shown.
/// If the height is not enough for all entries with labels, they move closer together.
fn rail_step(height: f32, n: usize, top: bool) -> (f32, bool) {
    if top {
        return (50.0, false);
    }
    let step = ((height - 16.0) / n.max(1) as f32).clamp(30.0, 50.0);
    (step, step < 44.0)
}

impl App {
    pub fn assets_panel(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        // the width belongs to the panel (otherwise it shrinks to the content)
        ui.expand_to_include_rect(full);
        let (right, top) = (self.settings.layout.assets_right, self.settings.layout.rail_top);
        // Toolbar: at the top across the full width or at the side on the outer edge
        // (media on the right: mirrored at the right window edge)
        let rail = if top {
            Rect::from_min_max(full.min, pos2(full.right(), full.top() + RAIL_TOP_H))
        } else if right {
            Rect::from_min_max(pos2(full.right() - RAIL_W, full.top()), full.max)
        } else {
            Rect::from_min_max(full.min, pos2(full.left() + RAIL_W, full.bottom()))
        };
        let (rr, no) = (theme::RADIUS, 0);
        let corners = match (top, right) {
            (true, _) => egui::CornerRadius { nw: rr, ne: rr, sw: no, se: no },
            (false, true) => egui::CornerRadius { nw: no, sw: no, ne: rr, se: rr },
            (false, false) => egui::CornerRadius { nw: rr, sw: rr, ne: no, se: no },
        };
        ui.painter().rect_filled(rail, corners, theme::BG_INPUT());
        // Entries: stacked vertically or horizontal at the top (scrolls if the width is not enough)
        let strip = rail.shrink2(vec2(4.0, 0.0));
        let widths = [RAIL_ITEM_W; TABS.len()];
        let off = if top {
            crate::inspector::strip_begin(ui, strip, "rail", &widths, TABS.iter().position(|t| t.0 == self.tab))
        } else {
            0.0
        };
        let painter = ui.painter_at(if top { strip } else { rail });
        let mut y = rail.top() + 8.0;
        let (step, compact) = rail_step(rail.height(), TABS.len(), top);
        for (i, (tab, glyph, label)) in TABS.into_iter().enumerate() {
            let r = if top {
                Rect::from_min_size(pos2(strip.left() - off + i as f32 * RAIL_ITEM_W + 2.0, rail.top() + 5.0), vec2(RAIL_W - 10.0, 46.0))
            } else {
                Rect::from_min_size(pos2(rail.left() + 5.0, y), vec2(RAIL_W - 10.0, step - 4.0))
            };
            let hit = r.intersect(strip);
            if top && hit.width() <= 0.0 {
                continue;
            }
            let resp = ui.interact(if top { hit } else { r }, ui.id().with(("rail", label)), Sense::click());
            let active = self.tab == tab;
            if active {
                painter.rect_filled(r, theme::R_CARD, theme::BG_RAISED());
            } else if resp.hovered() {
                painter.rect_filled(r, theme::R_CARD, theme::overlay(10));
            }
            let col = if active {
                theme::ACCENT()
            } else if resp.hovered() {
                theme::TEXT()
            } else {
                theme::TEXT_DIM()
            };
            painter.text(
                r.center() - vec2(0.0, if compact { 0.0 } else { 7.0 }),
                egui::Align2::CENTER_CENTER,
                crate::tr(glyph),
                // icon glyph of the bar
                egui::FontId::proportional(17.0),
                col,
            );
            // accent only on the icon (state), the text stays neutral
            if !compact {
                painter.text(
                    r.center() + vec2(0.0, 12.0),
                    egui::Align2::CENTER_CENTER,
                    crate::tr(label),
                    egui::FontId::proportional(theme::FS_HINT),
                    if active { theme::TEXT() } else { col },
                );
            }
            if resp.clicked() {
                self.tab = tab;
            }
            if compact {
                resp.on_hover_text(crate::tr(label));
            }
            y += step;
        }
        if top {
            crate::inspector::strip_end(ui, strip, "rail", &widths, off, theme::BG_INPUT());
        }
        let content = if top {
            Rect::from_min_max(pos2(full.left() + 8.0, rail.bottom() + 8.0), pos2(full.right() - 8.0, full.bottom() - 6.0))
        } else if right {
            Rect::from_min_max(pos2(full.left() + 8.0, full.top() + 8.0), pos2(rail.left() - 10.0, full.bottom() - 6.0))
        } else {
            Rect::from_min_max(pos2(rail.right() + 10.0, full.top() + 8.0), pos2(full.right() - 8.0, full.bottom() - 6.0))
        };
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(content)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_clip_rect(content.expand2(vec2(2.0, 4.0)));
                // tab change: new content fades in briefly
                let k = TABS.iter().position(|t| t.0 == self.tab).unwrap_or(0);
                ui.multiply_opacity(theme::fade_on_change(ui.ctx(), egui::Id::new("asset-tab-fade"), k as u64));
                match self.tab {
                    LeftTab::Media => self.media_tab(ui),
                    LeftTab::Audio => self.audio_tab(ui),
                    LeftTab::Text => self.text_tab(ui),
                    LeftTab::Stickers => self.sticker_tab(ui),
                    LeftTab::Effects => self.effects_tab(ui, false),
                    LeftTab::Filters => self.effects_tab(ui, true),
                    LeftTab::Transitions => self.transitions_tab(ui),
                    LeftTab::Captions => self.captions_tab(ui),
                }
            },
        );
    }

    fn tab_title(ui: &mut egui::Ui, title: &str, actions: impl FnOnce(&mut egui::Ui)) {
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            ui.label(RichText::new(crate::tr(title)).strong().size(theme::FS_TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
        });
        ui.add_space(4.0);
    }

    // ------------------------------------------------------------------ media

    fn media_tab(&mut self, ui: &mut egui::Ui) {
        let _s = crate::app::section("media tab");
        Self::tab_title(ui, "Media", |_| {});
        ui.horizontal(|ui| {
            if ui
                .add(theme::secondary(format!("{}  Import~verb", icon::PLUS)))
                .on_hover_text(crate::tr("Ctrl+I"))
                .clicked()
            {
                self.pick_media();
            }
            if ui
                .add(theme::secondary(icon::MICROPHONE))
                .on_hover_text(crate::tr(format!("{} (R)", self.t("voiceover"))))
                .clicked()
            {
                self.voiceover.open = true;
            }
        });
        ui.add_space(6.0);
        // Project · library (across all projects) · Pexels (plugin)
        let mut srcs = vec![("", "Project"), ("lib", "Library")];
        if self.stock_enabled(crate::stock::PEXELS) {
            srcs.push(("pexels", "Pexels"));
        }
        let cur = self.asset_cat.get("media-src").cloned().unwrap_or_default();
        let mut sel = srcs.iter().position(|s| s.0 == cur).unwrap_or(0);
        let labels: Vec<&str> = srcs.iter().map(|s| s.1).collect();
        if widgets::segmented(ui, &labels, &mut sel) {
            self.asset_cat.insert("media-src", srcs[sel].0.into());
        }
        ui.add_space(4.0);
        match srcs[sel].0 {
            "pexels" => {
                self.stock_panel(ui, crate::stock::PEXELS);
                return;
            }
            "lib" => {
                self.library_media(ui);
                return;
            }
            _ => {}
        }
        // Folders and favorites apply per project
        let area = crate::library_ui::intern(format!("media/{}", self.project.name));
        let (cat, q) = self.asset_bar(ui, area, &["Video", "Audio", "Images"]);
        if self.project.media.is_empty() {
            theme::empty_state(
                ui,
                icon::FILE_ARROW_DOWN,
                &self.t("media-empty"),
                "",
            );
            return;
        }
        let kind_cat = |k: MediaKind| match k {
            MediaKind::Video => "Video",
            MediaKind::Audio => "Audio",
            MediaKind::Image => "Images",
        };
        let (stickers, sfx) = (crate::paths::data_dir().join("Stickers"), crate::paths::data_dir().join("Sfx"));
        let mut media: Vec<MediaRef> = self
            .project
            .media
            .iter()
            .filter(|m| {
                let name = m
                    .path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.library.visible(
                    area,
                    &cat,
                    &q,
                    &format!("media:{}", m.id),
                    &name,
                    kind_cat(m.kind),
                )
            })
            // shortcut: compound renders stay out until the panel lists compounds by name (stage 3)
            .filter(|m| !m.path.starts_with(&stickers) && !m.path.starts_with(&sfx) && !cl_core::is_compound_path(&m.path))
            .cloned()
            .collect();
        let ed = self.lib_arrange(ui, area, &cat, &q, &mut media, |m| format!("media:{}", m.id));
        let used: std::collections::HashSet<MediaId> = self
            .project
            .timeline
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .filter_map(|c| match &c.content {
                ClipContent::Media { media, .. } => Some(*media),
                _ => None,
            })
            .collect();
        let mut add: Option<MediaId> = None;
        let mut play: Option<(String, PathBuf)> = None;
        let mut menus: Vec<(egui::Response, MediaRef)> = Vec::new();
        // Strips cost 25 FFmpeg calls each: only load visible ones while few are pending
        let mut outstanding = self
            .fx_thumbs_requested
            .iter()
            .filter(|k| k.starts_with("strip:") && !self.fx_thumbs.contains_key(*k))
            .count();
        let mut wanted = std::collections::HashSet::new();
        let list = egui::ScrollArea::vertical()
            .id_salt("media")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                widgets::grid(ui, &media, 104.0, 16.0 / 9.0, 16.0, |ui, r, m| {
                    let name = m
                        .path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    // Hover over videos: scrub the content (mouse position = time)
                    let scrub = (m.kind == MediaKind::Video)
                        .then(|| ui.ctx().pointer_hover_pos().filter(|p| r.contains(*p)))
                        .flatten()
                        .map(|p| ((p.x - r.left()) / r.width()).clamp(0.0, 0.999));
                    // (texture, size of one frame, v range in the strip)
                    let mut thumb = self.thumbs.get(&m.id).map(|t| (t.id(), t.size_vec2(), (0.0, 1.0)));
                    // Preload the preview strip as soon as the tile is visible (then scrubbing
                    // works on the first hover); the hovered tile always immediately
                    let strip_key = format!("strip:{}", m.id);
                    if m.kind == MediaKind::Video && ui.is_rect_visible(r) {
                        wanted.insert(strip_key.clone());
                    }
                    // Film strip for scrubbing only once the tile's thumbnail is there
                    // (unless already hovering): the image should never wait for the strip
                    if m.kind == MediaKind::Video
                        && ui.is_rect_visible(r)
                        && (scrub.is_some() || (outstanding < 4 && self.thumbs.contains_key(&m.id)))
                        && self.fx_thumbs_requested.insert(strip_key.clone())
                        && self.presence.get(&m.path)
                    {
                        outstanding += 1;
                        // register as wanted right away, otherwise the worker might skip the job
                        // before the list is in place at the end of this frame
                        self.decoder.strips_wanted.lock().unwrap_or_else(|e| e.into_inner()).insert(strip_key.clone());
                        self.decoder.send(crate::preview::Job::MediaStrip {
                            key: strip_key.clone(),
                            path: self.preview_path(m, 90),
                            dur: m.duration,
                            n: SCRUB_N,
                            size: (m.width, m.height),
                        });
                    }
                    if let (Some(f), Some(t)) = (scrub, self.fx_thumbs.get(&strip_key)) {
                        let k = ((f * SCRUB_N as f32) as u32).min(SCRUB_N - 1) as f32;
                        let n = SCRUB_N as f32;
                        let sz = t.size_vec2();
                        thumb = Some((t.id(), vec2(sz.x, sz.y / n), (k / n, (k + 1.0) / n)));
                    }
                    // Audio: waveform and preview as in the Sounds tab (key = file, valid in every project)
                    let snd_key = format!("file:{}", m.path.display());
                    let snd = (m.kind == MediaKind::Audio).then(|| self.sound_look(ui, r, &snd_key, &m.path, None));
                    let dims = if m.kind == MediaKind::Audio { String::new() } else { format!("{}×{}", m.width, m.height) };
                    let present = self.presence.get(&m.path);
                    let resp = widgets::tile_tip(
                        ui,
                        egui::Id::new(("media", m.id)),
                        r,
                        &name,
                        &dims,
                        false,
                        |p, a| {
                            let g = match m.kind {
                                MediaKind::Audio => icon::WAVEFORM,
                                MediaKind::Image => icon::IMAGE,
                                MediaKind::Video => icon::FILM_STRIP,
                            };
                            match (&snd, thumb) {
                                (Some(st), None) => st.paint(p, a, false),
                                // placeholder until the thumbnail is there; then fade in
                                (_, tex) if present || tex.is_some() => widgets::tile_image(
                                    p,
                                    egui::Id::new(("media", m.id)),
                                    a,
                                    tex.map(|(tid, ts, (v0, v1))| (tid, ts, Rect::from_x_y_ranges(0.0..=1.0, v0..=v1))),
                                    g,
                                ),
                                _ => {
                                    p.text(
                                        a.center(),
                                        egui::Align2::CENTER_CENTER,
                                        g,
                                        // icon glyph as a placeholder
                                        egui::FontId::proportional(22.0),
                                        theme::TEXT_DIM(),
                                    );
                                }
                            }
                            if let Some(f) = scrub {
                                let x = a.left() + a.width() * f;
                                p.line_segment([pos2(x, a.top()), pos2(x, a.bottom())], egui::Stroke::new(1.5_f32, Color32::WHITE));
                            }
                            if m.kind != MediaKind::Image {
                                let s = m.duration.as_secs_f64();
                                let g = p.layout_no_wrap(
                                    format!("{}:{:02}", (s / 60.0).floor(), s.floor() as i64 % 60),
                                    egui::FontId::proportional(theme::FS_HINT),
                                    Color32::WHITE,
                                );
                                let br = Rect::from_min_size(
                                    a.left_bottom() + vec2(5.0, -g.size().y - 7.0),
                                    g.size() + vec2(6.0, 2.0),
                                );
                                p.rect_filled(br, theme::R_CTRL, Color32::from_black_alpha(170));
                                p.galley(br.min + vec2(3.0, 1.0), g, Color32::WHITE);
                            }
                            if used.contains(&m.id) {
                                p.text(
                                    a.left_top() + vec2(6.0, 5.0),
                                    egui::Align2::LEFT_TOP,
                                    icon::CHECK_CIRCLE,
                                    // icon glyph
                                    egui::FontId::proportional(12.0),
                                    theme::ACCENT(),
                                );
                            }
                            if self.library.is_favorite(&format!("media:{}", m.id)) {
                                // next to the pin, if pinned
                                let pin = if ed.pinned(&format!("media:{}", m.id)) { 18.0 } else { 0.0 };
                                crate::library_ui::badge(p, a.right_top() + vec2(-11.0 - pin, 10.0), icon::STAR);
                            }
                        },
                    );
                    let editing = ed.tile(ui, &resp, &format!("media:{}", m.id), true);
                    if !editing {
                        resp.dnd_set_drag_payload(DragAsset::Media(m.id));
                    }
                    let on_plus = widgets::hit_plus(&resp, r, 16.0);
                    if !editing && widgets::tile_adds(&resp, on_plus, true) {
                        add = Some(m.id);
                    } else if !editing && snd.is_some() && resp.clicked() && !on_plus && !resp.double_clicked() {
                        play = Some((snd_key, m.path.clone()));
                    }
                    menus.push((resp, m.clone()));
                });
            });
        self.reorder_done(ui, ed, list.inner_rect);
        if let Some((key, path)) = play {
            self.preview_sound(key, &path, None);
        }
        *self.decoder.strips_wanted.lock().unwrap_or_else(|e| e.into_inner()) = wanted;
        for (resp, m) in menus {
            let key = format!("media:{}", m.id);
            let mut ins = false;
            let mut props = false;
            let mut to_lib = false;
            let save_kind = crate::library::save_kind(&m.path);
            let folders = save_kind.map(|k| self.library.folders(k)).unwrap_or_default();
            let mut save = None;
            self.asset_menu_with(&resp, area, &key, None, &cat, &mut |ui| {
                if menu_item(ui, icon::INFO, "Properties", "") {
                    props = true;
                }
                if ui
                    .add(theme::menu_row(crate::tr(format!("{}   Add to library", icon::BOOKMARKS))).min_width(210.0))
                    .on_hover_text(crate::tr("In every project under Media → Library"))
                    .clicked()
                {
                    to_lib = true;
                    ui.close_menu();
                }
                crate::library_ui::save_as_menu(ui, save_kind, &folders, &mut save);
                if menu_item(ui, icon::PLUS, "Insert at playhead", "") {
                    ins = true;
                }
                if menu_item(ui, icon::FOLDER_OPEN, "Show in Explorer", "") {
                    crate::home::reveal(&m.path);
                }
                ui.separator();
            });
            if ins {
                add = Some(m.id);
            }
            if let (Some(k), Some(f)) = (save_kind, save) {
                self.save_as(k, f, m.path.clone());
            }
            if props {
                self.props = Some(crate::props::Props::Media(m.id));
            }
            if to_lib {
                let n = self.library.import(crate::library::Kind::Media, crate::library::Kind::DEFAULT_FOLDER, std::slice::from_ref(&m.path));
                if n > 0 {
                    self.toast(format!("{} {}", icon::BOOKMARKS, crate::tr("Added to library")));
                } else {
                    self.toast_err("File not found");
                }
            }
        }
        if let Some(m) = add {
            self.add_media_at(m, self.playhead, None);
        }
    }

    /// Media → library: files for all projects (own folders and linked folders)
    fn library_media(&mut self, ui: &mut egui::Ui) {
        use crate::library::Kind;
        let (cat, q) = self.asset_bar(ui, "libmedia", &[]);
        let items = self.lib_items("libmedia", Kind::Media, Vec::new(), &cat, &q);
        let ed = self.reorder(ui, "libmedia", &cat, &items, |i| i.key.clone());
        let mut menus: Vec<(egui::Response, crate::library::Item)> = Vec::new();
        let mut add: Option<PathBuf> = None;
        let mut play: Option<(String, PathBuf)> = None;
        let area = egui::ScrollArea::vertical()
            .id_salt("libmedia")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if items.is_empty() {
                    theme::empty_state(
                        ui,
                        icon::BOOKMARKS,
                        "Library is empty",
                        "",
                    );
                }
                widgets::grid(ui, &items, 104.0, 16.0 / 9.0, 16.0, |ui, r, it| {
                    let Some(path) = it.path.clone() else { return };
                    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                    let audio = crate::library::SOUND_EXT.contains(&ext.as_str());
                    let key = format!("lib:{}", it.key);
                    let tex = self.fx_thumbs.get(&key).map(|t| (t.id(), t.size_vec2()));
                    if tex.is_none() && !audio && ui.is_rect_visible(r) && self.fx_thumbs_requested.insert(key.clone()) {
                        self.decoder.send(crate::preview::Job::FileThumb {
                            key,
                            path: path.clone(),
                            at: Time::from_secs_f64(0.5),
                        });
                    }
                    let fav = self.library.is_favorite(&it.key);
                    let snd_key = format!("file:{}", path.display());
                    let snd = audio.then(|| self.sound_look(ui, r, &snd_key, &path, None));
                    let resp = widgets::tile_tip(ui, egui::Id::new(("libm", it.key.as_str())), r, &it.name, &it.folder, false, |p, a| {
                        match (&snd, tex) {
                            (Some(st), None) => st.paint(p, a, true),
                            (_, tex) => widgets::tile_image(
                                p,
                                egui::Id::new(("libm", it.key.as_str())),
                                a,
                                tex.map(|(tid, ts)| (tid, ts, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)))),
                                if audio { icon::WAVEFORM } else { icon::IMAGE },
                            ),
                        }
                        if fav {
                            crate::library_ui::fav_badge(p, a);
                        }
                    });
                    let editing = ed.tile(ui, &resp, &it.key, true);
                    if !editing {
                        resp.dnd_set_drag_payload(DragAsset::File(path.clone()));
                    }
                    let on_plus = widgets::hit_plus(&resp, r, 16.0);
                    if !editing && widgets::tile_adds(&resp, on_plus, true) {
                        add = Some(path);
                    } else if !editing && snd.is_some() && resp.clicked() && !on_plus && !resp.double_clicked() {
                        play = Some((snd_key, path));
                    }
                    menus.push((resp, it.clone()));
                });
            });
        self.reorder_done(ui, ed, area.inner_rect);
        if let Some((key, path)) = play {
            self.preview_sound(key, &path, None);
        }
        self.lib_drop = Some((Kind::Media, area.inner_rect));
        for (r, it) in menus {
            let Some(path) = it.path.clone() else { continue };
            let save_kind = crate::library::save_kind(&path);
            let folders = save_kind.map(|k| self.library.folders(k)).unwrap_or_default();
            let mut save = None;
            self.asset_menu_with(&r, "libmedia", &it.key, it.is_own().then_some(&it), &cat, &mut |ui| {
                crate::library_ui::save_as_menu(ui, save_kind, &folders, &mut save);
            });
            if let (Some(k), Some(f)) = (save_kind, save) {
                self.save_as(k, f, path);
            }
        }
        if let Some(p) = add {
            self.library.mark_used(&format!("file:{}", p.display()));
            self.add_file_at(p, self.playhead, None);
        }
    }

    // ------------------------------------------------------------------ audio

    fn audio_tab(&mut self, ui: &mut egui::Ui) {
        Self::tab_title(ui, "Audio", |ui| {
            if ui
                .add(theme::secondary(format!("{}  Import~verb", icon::PLUS)))
                .clicked()
            {
                self.pick_media();
            }
        });
        // Epidemic Sound only appears when the plugin is switched on
        let mut modes: Vec<(&str, &str)> = vec![("sfx", "Sounds"), ("music", "Music")];
        if self.epidemic_enabled() {
            modes.push(("es", "Epidemic"));
        }
        if self.stock_enabled(crate::stock::FREESOUND) {
            modes.push(("fs", "Freesound"));
        }
        modes.push(("rec", "Recordings"));
        let cur = self
            .asset_cat
            .get("audio-mode")
            .cloned()
            .unwrap_or_default();
        let mut sel = modes.iter().position(|(k, _)| *k == cur).unwrap_or(0);
        let labels: Vec<&str> = modes.iter().map(|m| m.1).collect();
        if widgets::segmented(ui, &labels, &mut sel) {
            self.asset_cat.insert("audio-mode", modes[sel].0.into());
        }
        ui.add_space(8.0);
        let sel = match modes[sel].0 {
            "sfx" => 0,
            "music" => 1,
            "es" => {
                self.epidemic_panel(ui);
                return;
            }
            "fs" => {
                self.stock_panel(ui, crate::stock::FREESOUND);
                return;
            }
            _ => 2,
        };
        match sel {
            0 => {
                use crate::library::{Item, Kind};
                let entries = cl_fx::catalog::list(cl_fx::catalog::Kind::Sound);
                let cats = tab_cats(&cl_fx::sfx::SFX_CATEGORIES, &entries);
                let cats: Vec<&str> = cats.iter().map(String::as_str).collect();
                let (cat, q) = self.asset_bar(ui, "sfx", &cats);
                let builtin: Vec<Item> = entries
                    .into_iter()
                    .filter_map(|e| catalog_item(e, "builtin:sfx:", |id| cl_fx::sfx::sfx(id).map(|s| s.id)))
                    .collect();
                let items = self.lib_items("sfx", Kind::Sound, builtin, &cat, &q);
                let ed = self.reorder(ui, "sfx", &cat, &items, |i| i.key.clone());
                let mut menu: Vec<(egui::Response, Item)> = Vec::new();
                let area = egui::ScrollArea::vertical()
                    .id_salt("sfx")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if items.is_empty() {
                            theme::empty_state(
                                ui,
                                icon::SPEAKER_HIGH,
                                "No sounds found",
                                "",
                            );
                        }
                        widgets::grid(ui, &items, SOUND_TILE_W, 4.0 / 3.0, 16.0, |ui, r, it| {
                            let key = format!("sfx:{}", it.key);
                            let fav = self.library.is_favorite(&it.key);
                            let builtin = it.builtin.and_then(cl_fx::sfx::sfx);
                            let (path, sfx) = match (builtin, &it.path) {
                                (Some(s), _) => (App::sfx_path(s.id), Some(s.id)),
                                (None, Some(p)) => (p.clone(), None),
                                _ => return,
                            };
                            let folder = if it.folder.is_empty() { String::new() } else { crate::tr(&it.folder) };
                            let (play, add, resp) = self.sound_tile(ui, r, &key, &it.name, &folder, fav, &path, sfx);
                            // Edit mode: dragging reorders, clicks play nothing and insert nothing
                            let editing = ed.tile(ui, &resp, &it.key, true);
                            let (play, add) = (play && !editing, add && !editing);
                            if !editing {
                                resp.dnd_set_drag_payload(match sfx {
                                    Some(id) => DragAsset::Sfx(id),
                                    None => DragAsset::File(path.clone()),
                                });
                            }
                            menu.push((resp, it.clone()));
                            if add {
                                if let Some(s) = builtin {
                                    if cl_fx::sfx::render(s, &path).is_err() {
                                        return;
                                    }
                                }
                            }
                            if play {
                                self.preview_sound(key.clone(), &path, sfx);
                            }
                            if add {
                                if it.key.starts_with("pack:") {
                                    self.library.mark_used(&it.key);
                                }
                                self.add_file_at(path, self.playhead, None);
                            }
                        });
                    });
                self.reorder_done(ui, ed, area.inner_rect);
                self.lib_drop = Some((Kind::Sound, area.inner_rect));
                for (r, it) in menu {
                    self.asset_menu(&r, "sfx", &it.key, it.is_own().then_some(&it), &cat);
                }
            }
            1 => {
                let list = music_files();
                match list {
                    None => widgets::busy_row(ui, egui::Id::new("music-scan"), true),
                    Some(l) if l.is_empty() => theme::empty_state(
                        ui,
                        icon::MUSIC_NOTES,
                        "No music found",
                        "",
                    ),
                    Some(l) => {
                        ui.label(
                            RichText::new(crate::tr(format!(
                                "{} tracks from your Music folder",
                                l.len()
                            )))
                            .small()
                            .color(theme::TEXT_DIM()),
                        );
                        ui.add_space(4.0);
                        // Subfolders of the music folder as categories (display only: renaming,
                        // sorting, hiding change nothing about your files)
                        let dir_of = |p: &PathBuf| {
                            p.parent()
                                .and_then(|d| d.file_name())
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        };
                        let mut dirs: Vec<String> = l.iter().map(dir_of).collect();
                        dirs.sort();
                        dirs.dedup();
                        let dir_refs: Vec<&str> = dirs.iter().map(|s| s.as_str()).collect();
                        let (cat, q) = self.asset_bar(ui, "music", &dir_refs);
                        let mut l: Vec<PathBuf> = l
                            .iter()
                            .filter(|p| {
                                let name = p
                                    .file_stem()
                                    .map(|s| s.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                self.library.visible(
                                    "music",
                                    &cat,
                                    &q,
                                    &format!("music:{}", p.display()),
                                    &name,
                                    &dir_of(p),
                                )
                            })
                            .cloned()
                            .collect();
                        let ed = self.lib_arrange(ui, "music", &cat, &q, &mut l, |p| format!("music:{}", p.display()));
                        let mut menus: Vec<(egui::Response, String)> = Vec::new();
                        let list = egui::ScrollArea::vertical()
                            .id_salt("music")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for p in l {
                                    let key = format!("music:{}", p.display());
                                    let name = p
                                        .file_stem()
                                        .map(|s| s.to_string_lossy().into_owned())
                                        .unwrap_or_default();
                                    let dir = dir_of(&p);
                                    let info = if self.library.is_favorite(&key) {
                                        format!("{}  {dir}", icon::STAR)
                                    } else {
                                        dir
                                    };
                                    let (play, add, drag) =
                                        self.sound_row(ui, &key, &name, &info, &p, None);
                                    let editing = drag.as_ref().is_some_and(|r| ed.tile(ui, r, &key, true));
                                    if let Some(r) = drag {
                                        if !editing {
                                            r.dnd_set_drag_payload(DragAsset::File(p.clone()));
                                        }
                                        menus.push((r, key.clone()));
                                    }
                                    if play && !editing {
                                        self.preview_sound(key.clone(), &p, None);
                                    }
                                    if add && !editing {
                                        self.add_file_at(p.clone(), self.playhead, None);
                                    }
                                }
                            });
                        self.reorder_done(ui, ed, list.inner_rect);
                        for (r, k) in menus {
                            self.asset_menu(&r, "music", &k, None, &cat);
                        }
                    }
                }
            }
            _ => {
                let r = egui::Frame::default()
                    .fill(theme::BG_RAISED())
                    .corner_radius(theme::R_CARD)
                    .inner_margin(theme::PAD_CARD_L)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                // icon glyph
                                RichText::new(icon::MICROPHONE)
                                    .size(22.0)
                                    .color(theme::TEXT_DIM()),
                            );
                            ui.vertical(|ui| {
                                ui.label(RichText::new(crate::tr(self.t("voiceover"))).strong());
                            });
                        });
                    });
                if r.response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.voiceover.open = true;
                }
                ui.add_space(8.0);
                let recs: Vec<MediaRef> = self
                    .project
                    .media
                    .iter()
                    .filter(|m| {
                        m.path
                            .file_name()
                            .is_some_and(|n| n.to_string_lossy().starts_with("Voiceover-"))
                    })
                    .cloned()
                    .collect();
                if recs.is_empty() {
                    theme::empty_state(
                        ui,
                        icon::MICROPHONE,
                        "No recordings in this project yet",
                        "",
                    );
                }
                for m in recs {
                    let key = format!("rec:{}", m.id);
                    let name = m
                        .path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let (play, add, drag) = self.sound_row(ui, &key, &name, "", &m.path, None);
                    if let Some(r) = drag {
                        r.dnd_set_drag_payload(DragAsset::Media(m.id));
                    }
                    if play {
                        self.preview_sound(key.clone(), &m.path, None);
                    }
                    if add {
                        self.add_media_at(m.id, self.playhead, None);
                    }
                }
            }
        }
    }

    /// Row with play, name, info and „+“. Returns (play, add, drag response).
    /// Row of a sound: play button, name, category · length, waveform with progress,
    /// „+“ on hover. Clicking the row plays, double-click or „+“ inserts at the playhead.
    /// Returns (play, add, drag response).
    fn sound_row(
        &mut self,
        ui: &mut egui::Ui,
        key: &str,
        name: &str,
        info: &str,
        path: &std::path::Path,
        sfx: Option<&'static str>,
    ) -> (bool, bool, Option<egui::Response>) {
        let (r, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click_and_drag());
        if ui.is_rect_visible(r) {
            self.request_sound_meta(key, path, sfx);
        }
        let playing = self
            .sfx_preview
            .as_ref()
            .filter(|(k, _)| k == key)
            .map(|(_, a)| play_fraction(a.position(), self.sfx_preview_len));
        let loading = self.sound_pending.as_deref() == Some(key);
        let meta = self.sound_meta.get(key);
        let hover = theme::fade(ui.ctx(), resp.id.with("h"), resp.hovered(), theme::MOTION_FAST);
        let p = ui.painter();
        if hover > 0.0 || playing.is_some() {
            p.rect_filled(r, theme::R_CARD, theme::BG_RAISED().linear_multiply(if playing.is_some() { 1.0 } else { hover }));
        }
        // Play button
        let play_r = Rect::from_center_size(r.left_center() + vec2(22.0, 0.0), vec2(30.0, 30.0));
        let on = playing.is_some() || loading;
        p.rect_filled(play_r, theme::R_CARD, if on { theme::ACCENT() } else { theme::BG_HOVER() });
        if loading {
            // without animations, static dots
            let t = if theme::animations_on() { ui.input(|i| i.time) as f32 } else { 0.0 };
            let c = play_r.center();
            for k in 0..3 {
                let a = t * 6.0 + k as f32 * 2.1;
                p.circle_filled(c + vec2(a.cos(), a.sin()) * 6.0, 1.8, theme::ACCENT_INK());
            }
            ui.ctx().request_repaint();
        } else {
            p.text(
                play_r.center(),
                egui::Align2::CENTER_CENTER,
                if playing.is_some() { icon::PAUSE } else { icon::PLAY },
                // icon glyph
                egui::FontId::proportional(12.0),
                if on { theme::ACCENT_INK() } else { theme::TEXT() },
            );
        }
        // Right: waveform (or „+“ on hover)
        let wave_w = (r.width() * 0.32).clamp(0.0, 96.0);
        let wave = Rect::from_min_max(
            pos2(r.right() - 12.0 - wave_w, r.top() + 11.0),
            pos2(r.right() - 12.0, r.bottom() - 11.0),
        );
        let text_right = if wave_w > 30.0 { wave.left() - 8.0 } else { r.right() - 36.0 };
        let text_clip = Rect::from_min_max(pos2(r.left() + 44.0, r.top()), pos2(text_right, r.bottom()));
        let tp = p.with_clip_rect(text_clip);
        tp.text(
            r.left_center() + vec2(46.0, -8.0),
            egui::Align2::LEFT_CENTER,
            crate::tr(name),
            egui::FontId::proportional(theme::FS_TEXT),
            theme::TEXT(),
        );
        let len = meta.map(|(m, _)| sound_len(m.duration));
        let sub = match (info.is_empty(), len) {
            (false, Some(l)) => format!("{} · {l}", crate::tr(info)),
            (true, Some(l)) => l,
            (_, None) => crate::tr(info),
        };
        tp.text(
            r.left_center() + vec2(46.0, 8.0),
            egui::Align2::LEFT_CENTER,
            sub,
            egui::FontId::proportional(theme::FS_HINT),
            theme::TEXT_DIM(),
        );
        if wave_w > 30.0 {
            if let Some((_, bars)) = meta {
                let n = bars.len().max(1);
                let bw = wave.width() / n as f32;
                for (i, v) in bars.iter().enumerate() {
                    let x = wave.left() + (i as f32 + 0.5) * bw;
                    let h = (v.sqrt() * wave.height()).max(2.0);
                    let done = playing.is_some_and(|f| (i as f32 + 0.5) / n as f32 <= f);
                    let col = if done {
                        theme::ACCENT()
                    } else {
                        theme::TEXT_FAINT().linear_multiply(1.0 - 0.6 * hover)
                    };
                    p.line_segment(
                        [pos2(x, wave.center().y - h / 2.0), pos2(x, wave.center().y + h / 2.0)],
                        egui::Stroke::new((bw * 0.6).clamp(1.0, 2.0), col),
                    );
                }
            }
        }
        let plus_r = Rect::from_center_size(r.right_center() - vec2(24.0, 0.0), vec2(24.0, 24.0));
        if hover > 0.01 {
            let c = theme::ACCENT().linear_multiply(hover);
            p.circle_filled(plus_r.center(), 11.0 * (0.8 + 0.2 * hover), c);
            p.text(
                plus_r.center(),
                egui::Align2::CENTER_CENTER,
                icon::PLUS,
                // icon glyph
                egui::FontId::proportional(12.0),
                theme::ACCENT_INK().linear_multiply(hover),
            );
        }
        let pos = resp.interact_pointer_pos();
        let clicked = resp.clicked();
        let on_plus = pos.is_some_and(|q| plus_r.expand(4.0).contains(q));
        let add = widgets::tile_adds(&resp, on_plus, true);
        let play = clicked && !on_plus && !resp.double_clicked();
        (
            play,
            add,
            Some(resp.on_hover_text(crate::tr("Click to play · double-click, + or drag to add"))),
        )
    }

    /// Small sound tile: waveform, duration bottom right; hover shows play, click plays/stops,
    /// during playback the waveform fills up to the playback position. Double-click or „+“ inserts.
    /// Returns (play, add, response).
    #[allow(clippy::too_many_arguments)]
    fn sound_tile(
        &mut self,
        ui: &mut egui::Ui,
        r: Rect,
        key: &str,
        name: &str,
        folder: &str,
        fav: bool,
        path: &std::path::Path,
        sfx: Option<&'static str>,
    ) -> (bool, bool, egui::Response) {
        let st = self.sound_look(ui, r, key, path, sfx);
        let resp = widgets::tile_tip(ui, egui::Id::new(("sfx-tile", key)), r, name, folder, false, |p, a| {
            st.paint(p, a, true);
            if fav {
                crate::library_ui::fav_badge(p, a);
            }
        });
        let on_plus = widgets::hit_plus(&resp, r, 16.0);
        let add = widgets::tile_adds(&resp, on_plus, true);
        let play = resp.clicked() && !on_plus && !resp.double_clicked();
        (play, add, resp)
    }

    /// State of an audio tile for this frame (waveform from the remembered store; missing ones
    /// are computed in the background). `key` is also the key of the preview.
    fn sound_look(&mut self, ui: &egui::Ui, r: Rect, key: &str, path: &std::path::Path, sfx: Option<&'static str>) -> SoundLook {
        self.sound_bars.ensure(key, path, sfx);
        let loading = self.sound_pending.as_deref() == Some(key);
        let moving = theme::animations_on();
        if loading && moving {
            ui.ctx().request_repaint();
        }
        let bars = self.sound_bars.get(key);
        SoundLook {
            // the waveform fades in if it was computed later
            shown: widgets::reveal(ui.ctx(), egui::Id::new(("sfx-wave", key)), bars.as_ref().is_some_and(|b| !b.bars.is_empty())),
            playing: self
                .sfx_preview
                .as_ref()
                .filter(|(k, _)| k == key)
                .map(|(_, a)| play_fraction(a.position(), self.sfx_preview_len)),
            loading,
            bars,
            // Edit mode (order): no play circle, a click plays nothing there
            hover: theme::fade(
                ui.ctx(),
                egui::Id::new(("sfx-tile", key, "h")),
                ui.rect_contains_pointer(r) && !ui.data(|d| d.get_temp::<bool>(widgets::no_plus_id()).unwrap_or(false)),
                theme::MOTION_FAST,
            ),
            moving,
            t: ui.input(|i| i.time) as f32,
        }
    }
}

/// Look of an audio tile: waveform, playback position, play/stop.
struct SoundLook {
    shown: f32,
    playing: Option<f32>,
    loading: bool,
    bars: Option<crate::soundbars::Bars>,
    hover: f32,
    moving: bool,
    t: f32,
}

impl SoundLook {
    /// Draw into the tile area `a`; `len`: duration bottom right (tiles without their own time display).
    fn paint(&self, p: &egui::Painter, a: Rect, len: bool) {
        let (playing, loading, hover, moving, t) = (self.playing, self.loading, self.hover, self.moving, self.t);
        let meta = &self.bars;
        {
            // free at the top for star and pin (corner badges), at the bottom for the duration
            let wave = Rect::from_min_max(a.min + vec2(8.0, 20.0), a.max - vec2(8.0, 16.0));
            match meta {
                Some(b) if !b.bars.is_empty() => {
                    let n = b.bars.len();
                    let bw = wave.width() / n as f32;
                    for (i, v) in b.bars.iter().enumerate() {
                        let v = *v as f32 / 255.0;
                        let x = wave.left() + (i as f32 + 0.5) * bw;
                        let at = (i as f32 + 0.5) / n as f32;
                        let mut h = (v.sqrt() * wave.height()).max(2.0);
                        let col = match playing {
                            Some(f) => {
                                // bars at the playback position rise slightly
                                if moving {
                                    let near = (1.0 - (at - f).abs() * n as f32 / 2.5).max(0.0);
                                    h = (h * (1.0 + near * (0.25 + 0.1 * (t * 10.0 + i as f32).sin()))).min(wave.height() + 4.0);
                                }
                                if at <= f { theme::ACCENT() } else { theme::TEXT_FAINT() }
                            }
                            None => theme::TEXT_FAINT().linear_multiply(1.0 - 0.4 * hover),
                        };
                        p.line_segment(
                            [pos2(x, wave.center().y - h / 2.0), pos2(x, wave.center().y + h / 2.0)],
                            egui::Stroke::new((bw * 0.4).clamp(1.0, 1.5), col.gamma_multiply(self.shown)),
                        );
                    }
                }
                // Placeholder until the values are there: a calm baseline
                _ => {
                    p.line_segment(
                        [wave.left_center(), wave.right_center()],
                        egui::Stroke::new(1.0_f32, theme::TEXT_FAINT().linear_multiply(0.6)),
                    );
                }
            }
            if let Some(b) = meta.as_ref().filter(|_| len && hover < 0.99) {
                // Duration bottom right; on hover the „+“ is there
                p.text(
                    a.right_bottom() - vec2(6.0, 4.0),
                    egui::Align2::RIGHT_BOTTOM,
                    sound_len(Time::from_secs_f64(b.secs as f64)),
                    egui::FontId::proportional(theme::FS_HINT),
                    theme::TEXT_DIM().linear_multiply(1.0 - hover),
                );
            }
            // Play/stop centered (on hover or during playback)
            let shown = if playing.is_some() || loading { 0.7 + 0.3 * hover } else { hover };
            if shown > 0.01 {
                let c = wave.center();
                // smaller and slightly translucent: the fill during playback stays visible
                p.circle_filled(c, 9.0, theme::ACCENT().linear_multiply(0.8 * shown));
                if loading {
                    let t = if moving { t } else { 0.0 };
                    for k in 0..3 {
                        let w = t * 6.0 + k as f32 * 2.1;
                        p.circle_filled(c + vec2(w.cos(), w.sin()) * 5.0, 1.6, theme::ACCENT_INK().linear_multiply(shown));
                    }
                } else {
                    p.text(
                        c,
                        egui::Align2::CENTER_CENTER,
                        if playing.is_some() { icon::STOP } else { icon::PLAY },
                        // icon glyph in the 18 px circle
                        egui::FontId::proportional(9.0),
                        theme::ACCENT_INK().linear_multiply(shown),
                    );
                }
            }
        }
    }
}

impl App {
    // ------------------------------------------------------------------ text

    fn text_tab(&mut self, ui: &mut egui::Ui) {
        Self::tab_title(ui, "Text", |ui| {
            if ui
                .add(theme::secondary(format!(
                    "{}  Import font",
                    icon::UPLOAD_SIMPLE
                )))
                .clicked()
            {
                let ctx = ui.ctx().clone();
                self.pick_fonts(&ctx);
            }
        });
        let mut mode = match self.asset_cat.get("text-mode").map(|s| s.as_str()) {
            Some("effects") => 1,
            Some("fonts") => 2,
            _ => 0,
        };
        if widgets::segmented(ui, &["Templates", "Text effects", "Fonts"], &mut mode) {
            self.asset_cat
                .insert("text-mode", ["tpl", "effects", "fonts"][mode].into());
        }
        ui.add_space(8.0);
        match mode {
            0 => {
                let (cat, q) = self.asset_bar(ui, "text", &cl_fx::text::TEMPLATE_CATEGORIES);
                let mut menus: Vec<(egui::Response, String)> = Vec::new();
                let mut ed = None;
                let list = egui::ScrollArea::vertical()
                    .id_salt("tpl")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // default text first
                        let mut items: Vec<Option<&'static cl_fx::text::TextTemplate>> = Vec::new();
                        if self
                            .library
                            .visible("text", &cat, &q, "tt:default", "Default text", "")
                        {
                            items.push(None);
                        }
                        items.extend(
                            cl_fx::text::TEMPLATES
                                .iter()
                                .filter(|t| {
                                    self.library.visible(
                                        "text",
                                        &cat,
                                        &q,
                                        &format!("tt:{}", t.id),
                                        t.name,
                                        t.category,
                                    )
                                })
                                .map(Some),
                        );
                        let tkey = |t: &Option<&cl_fx::text::TextTemplate>| format!("tt:{}", t.map_or("default", |t| t.id));
                        let e = ed.insert(self.lib_arrange(ui, "text", &cat, &q, &mut items, tkey));
                        let mut add: Option<Option<&'static str>> = None;
                        widgets::grid(ui, &items, 120.0, 16.0 / 10.0, 16.0, |ui, r, t| {
                            let (id, name) = match t {
                                Some(t) => (t.id, t.name),
                                None => ("default", "Default text"),
                            };
                            let style = t.map(|t| t.make()).unwrap_or_else(|| TextStyle {
                                text: "Text".into(),
                                ..Default::default()
                            });
                            let akey = format!("tt:{id}");
                            let fav = self.library.is_favorite(&akey);
                            let resp = widgets::tile(
                                ui,
                                egui::Id::new(("tpl", id)),
                                r,
                                name,
                                false,
                                |p, a| {
                                    p.rect_filled(a, theme::R_CARD, theme::STAGE);
                                    self.text_preview(p, &style, a);
                                    if fav {
                                        crate::library_ui::fav_badge(p, a);
                                    }
                                },
                            );
                            if !e.tile(ui, &resp, &akey, true) {
                                resp.dnd_set_drag_payload(DragAsset::Text(t.map(|t| t.id)));
                                if widgets::tile_adds(&resp, false, false) {
                                    add = Some(t.map(|t| t.id));
                                }
                            }
                            menus.push((resp, akey));
                        });
                        if let Some(t) = add {
                            self.add_text_at(self.playhead, t, None);
                        }
                    });
                if let Some(e) = ed {
                    self.reorder_done(ui, e, list.inner_rect);
                }
                for (r, k) in menus {
                    self.asset_menu(&r, "text", &k, None, &cat);
                }
            }
            1 => {
                let sel_text = self
                    .selected
                    .and_then(|s| self.project.find_clip(s))
                    .is_some_and(|(_, c)| matches!(c.content, ClipContent::Text(_)));
                ui.add_space(6.0);
                let (cat, q) = self.asset_bar(ui, "texteffect", &[]);
                let mut items: Vec<&'static cl_fx::text::TextEffect> = cl_fx::text::TEXT_EFFECTS
                    .iter()
                    .filter(|e| {
                        self.library.visible(
                            "texteffect",
                            &cat,
                            &q,
                            &format!("te:{}", e.id),
                            e.name,
                            "",
                        )
                    })
                    .collect();
                let ed = self.lib_arrange(ui, "texteffect", &cat, &q, &mut items, |e| format!("te:{}", e.id));
                let mut menus: Vec<(egui::Response, String)> = Vec::new();
                let mut chosen = None;
                let list = egui::ScrollArea::vertical()
                    .id_salt("teff")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        widgets::grid(ui, &items, 76.0, 1.0, 16.0, |ui, r, e| {
                            let mut st = TextStyle {
                                text: "Aa".into(),
                                size: 64.0,
                                bold: true,
                                ..Default::default()
                            };
                            (e.apply)(&mut st);
                            let akey = format!("te:{}", e.id);
                            let fav = self.library.is_favorite(&akey);
                            let resp = widgets::tile(
                                ui,
                                egui::Id::new(("teff", e.id)),
                                r,
                                e.name,
                                false,
                                |p, a| {
                                    p.rect_filled(a, theme::R_CARD, theme::STAGE);
                                    self.text_preview(p, &st, a);
                                    if fav {
                                        crate::library_ui::fav_badge(p, a);
                                    }
                                },
                            );
                            if !ed.tile(ui, &resp, &akey, true) && widgets::tile_adds(&resp, false, false) {
                                chosen = Some(e.apply);
                            }
                            menus.push((resp, akey));
                        });
                    });
                self.reorder_done(ui, ed, list.inner_rect);
                for (r, k) in menus {
                    self.asset_menu(&r, "texteffect", &k, None, &cat);
                }
                if let Some(apply) = chosen {
                    if sel_text {
                        self.modify_selection(|c| {
                            if let ClipContent::Text(s) = &mut c.content {
                                apply(s);
                            }
                        });
                    } else if let Some(id) = self.add_text_at(self.playhead, None, None) {
                        self.modify_selection(|c| {
                            if let ClipContent::Text(s) = &mut c.content {
                                apply(s);
                            }
                        });
                        let _ = id;
                    }
                }
            }
            _ => self.fonts_section(ui),
        }
    }

    /// Draw text fitted into a tile.
    fn text_preview(&self, p: &egui::Painter, st: &TextStyle, a: Rect) {
        let mut s = st.clone();
        s.auto_wrap = false;
        // the sample text of a template in the language of the interface (as it is inserted)
        s.text = crate::tr(&s.text);
        let probe = p.layout_no_wrap(
            if s.uppercase {
                s.text.to_uppercase()
            } else {
                s.text.clone()
            },
            egui::FontId::new(s.size, self.font_family(s.font_family.as_deref())),
            Color32::WHITE,
        );
        let k = ((a.width() * 0.8) / probe.size().x.max(1.0))
            .min((a.height() * 0.6) / probe.size().y.max(1.0))
            .min(1.0);
        self.draw_text(p, &s, a.center(), k, 0.0, 1.0, a.width(), None);
    }

    fn fonts_section(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (g, pr) = (self.t("font-scope-global"), self.t("font-scope-project"));
            ui.label(
                RichText::new(crate::tr(self.t("font-scope")))
                    .small()
                    .color(theme::TEXT_DIM()),
            );
            ui.radio_value(&mut self.font_scope_project, false, crate::tr(g));
            ui.radio_value(&mut self.font_scope_project, true, crate::tr(pr));
        });
        let fam_count = self.fonts.lock().unwrap().families().len() as i64;
        let sys = (*self.system_font_count.lock().unwrap())
            .map(|n| format!(" · {n} system fonts"))
            .unwrap_or_default();
        ui.label(
            RichText::new(crate::tr(format!(
                "{}{sys} · Drop TTF, OTF, TTC, WOFF here",
                self.i18n.t_num("fonts-count", "count", fam_count)
            )))
            .small()
            .color(theme::TEXT_DIM()),
        );
        ui.add_space(6.0);
        let (cat, q) = self.asset_bar(ui, "font", &[]);
        let all_fams: Vec<(String, Vec<cl_fonts::FaceInfo>)> = self
            .fonts
            .lock()
            .unwrap()
            .families()
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().map(|f| f.info.clone()).collect()))
            .collect();
        let none_imported = all_fams.is_empty();
        let mut families: Vec<(String, Vec<cl_fonts::FaceInfo>)> = all_fams
            .into_iter()
            .filter(|(f, _)| {
                self.library
                    .visible("font", &cat, &q, &format!("font:{f}"), f, "")
            })
            .collect();
        let ed = self.lib_arrange(ui, "font", &cat, &q, &mut families, |(f, _)| format!("font:{f}"));
        let mut menus: Vec<(egui::Response, String)> = Vec::new();
        if none_imported {
            theme::empty_state(
                ui,
                icon::TEXT_AA,
                "No custom fonts yet",
                "",
            );
        }
        let mut remove = None;
        let mut use_font = None;
        let list = egui::ScrollArea::vertical()
            .id_salt("fonts")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (fam, faces) in families {
                    let akey = format!("font:{fam}");
                    let fav = self.library.is_favorite(&akey);
                    let fr = egui::Frame::default()
                        .fill(theme::BG_RAISED())
                        .corner_radius(theme::R_CARD)
                        .inner_margin(theme::PAD_CARD_L)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(crate::tr(&fam)).strong());
                                let styles: Vec<&str> =
                                    faces.iter().map(|f| f.style.as_str()).collect();
                                ui.label(
                                    RichText::new(crate::tr(styles.join(" · ")))
                                        .small()
                                        .color(theme::TEXT_DIM()),
                                );
                                if faces.iter().any(|f| f.is_variable()) {
                                    ui.label(
                                        RichText::new(crate::tr(self.t("font-variable")))
                                            .small()
                                            .color(theme::TEXT_DIM()),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if theme::icon_button(
                                            ui,
                                            icon::TRASH,
                                            self.t("font-remove"),
                                            true,
                                            false,
                                        )
                                        .clicked()
                                        {
                                            remove = Some(fam.clone());
                                        }
                                        if theme::icon_button(
                                            ui,
                                            icon::TEXT_T,
                                            "Use for selected text",
                                            true,
                                            false,
                                        )
                                        .clicked()
                                        {
                                            use_font = Some(fam.clone());
                                        }
                                        if theme::icon_button(
                                            ui,
                                            icon::STAR,
                                            if fav {
                                                "Remove from favorites"
                                            } else {
                                                "Add to favorites"
                                            },
                                            true,
                                            fav,
                                        )
                                        .clicked()
                                        {
                                            self.library.toggle_favorite(&akey);
                                        }
                                    },
                                );
                            });
                            ui.label(
                                RichText::new(include_str!("../../../translations/font-sample.txt").trim())
                                    .font(egui::FontId::new(20.0, self.font_family(Some(&fam)))),
                            );
                            if faces
                                .iter()
                                .any(|f| f.embedding == cl_fonts::Embedding::Restricted)
                            {
                                ui.label(
                                    RichText::new(crate::tr(format!(
                                        "{} {}",
                                        icon::WARNING,
                                        self.t("font-restricted")
                                    )))
                                    .small()
                                    .color(theme::WARN_TEXT()),
                                );
                            }
                        });
                    let r = fr.response.interact(Sense::click_and_drag());
                    ed.tile(ui, &r, &akey, true);
                    menus.push((r, akey));
                    ui.add_space(6.0);
                }
            });
        self.reorder_done(ui, ed, list.inner_rect);
        for (r, k) in menus {
            self.asset_menu(&r, "font", &k, None, &cat);
        }
        if let Some(f) = use_font {
            self.modify_selection(|c| {
                if let ClipContent::Text(s) = &mut c.content {
                    s.font_family = Some(f.clone());
                }
            });
        }
        if let Some(f) = remove {
            let res = self.fonts.lock().unwrap().remove_family(&f);
            if let Err(e) = res {
                self.toast_err(e.to_string());
            }
            let ctx = ui.ctx().clone();
            self.register_fonts(&ctx);
        }
    }

    // ------------------------------------------------------------------ stickers

    fn sticker_tab(&mut self, ui: &mut egui::Ui) {
        use crate::library::{Item, Kind};
        Self::tab_title(ui, "Elements", |_| {});
        let entries = cl_fx::catalog::list(cl_fx::catalog::Kind::Sticker);
        // do not show built-in folders without content (e.g. without the emoji pack)
        let filled: Vec<&str> = cl_fx::stickers::STICKER_CATEGORIES
            .into_iter()
            .filter(|c| entries.iter().any(|e| e.category() == *c))
            .collect();
        let cats = tab_cats(&filled, &entries);
        let cats: Vec<&str> = cats.iter().map(String::as_str).collect();
        let (cat, q) = self.asset_bar(ui, "sticker", &cats);
        let builtin: Vec<Item> = entries
            .into_iter()
            .filter_map(|e| catalog_item(e, "builtin:st:", |id| cl_fx::stickers::sticker(id).map(|s| s.id)))
            .collect();
        let mut items = self.lib_items("sticker", Kind::Sticker, builtin, &cat, &q);
        let ed = self.reorder(ui, "sticker", &cat, &items, |i| i.key.clone());
        // Logo from the Brand Kit as the first tile (not sortable or draggable)
        if let Some(p) = self.brand.logo.clone().filter(|_| cat == "All" && q.is_empty()) {
            let name = crate::tr(crate::keymap::name("brand_logo"));
            items.insert(0, Item { key: format!("brand:{}", p.display()), name, folder: String::new(), builtin: None, path: Some(p), linked: false, tags: Vec::new() });
        }
        let ctx = ui.ctx().clone();
        let mut add: Option<Item> = None;
        let mut logo = false;
        let mut menu: Vec<(egui::Response, Item)> = Vec::new();
        let area = egui::ScrollArea::vertical()
            .id_salt("stickers")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if items.is_empty() {
                    theme::empty_state(
                        ui,
                        icon::STICKER,
                        "No elements found",
                        "",
                    );
                }
                widgets::grid(ui, &items, 70.0, 1.0, 16.0, |ui, r, it| {
                    // rasterize built-in stickers only when their row becomes visible
                    if let Some(st) = it.builtin.filter(|id| !self.sticker_tex.contains_key(id)).and_then(cl_fx::stickers::sticker) {
                        if let Some(px) = cl_fx::stickers::render_rgba(st, 128) {
                            let img = egui::ColorImage::from_rgba_premultiplied([128, 128], &px);
                            let t = ui.ctx().load_texture(format!("st-{}", st.id), img, egui::TextureOptions::LINEAR);
                            self.sticker_tex.insert(st.id, t);
                        }
                    }
                    let tex = match (it.builtin, &it.path) {
                        (Some(id), _) => self.sticker_tex.get(id).map(|t| t.id()),
                        (None, Some(p)) => self.lib_thumbs.get(&ctx, &it.key, p),
                        _ => None,
                    };
                    let size = self
                        .lib_thumbs
                        .tex
                        .get(&it.key)
                        .map(|t| t.size_vec2())
                        .unwrap_or(vec2(1.0, 1.0));
                    let fav = self.library.is_favorite(&it.key);
                    let resp = widgets::tile(
                        ui,
                        egui::Id::new(("st", &it.key)),
                        r,
                        &it.name,
                        false,
                        |p, a| {
                            let shown = widgets::reveal(p.ctx(), egui::Id::new(("st", &it.key)), tex.is_some());
                            if shown < 1.0 {
                                widgets::skeleton(p, egui::Id::new(("st", &it.key)), a, theme::R_CARD);
                            }
                            if let Some(t) = tex {
                                let side = a.height() * 0.72;
                                let k = side / size.x.max(size.y).max(1.0);
                                let inner = Rect::from_center_size(
                                    a.center(),
                                    if it.builtin.is_some() {
                                        vec2(side, side)
                                    } else {
                                        size * k
                                    },
                                );
                                p.image(
                                    t,
                                    inner,
                                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                    Color32::WHITE.gamma_multiply(shown),
                                );
                            }
                            if fav {
                                p.text(
                                    a.left_top() + vec2(5.0, 4.0),
                                    egui::Align2::LEFT_TOP,
                                    icon::STAR,
                                    // icon glyph
                                    egui::FontId::proportional(11.0),
                                    theme::ACCENT(),
                                );
                            }
                        },
                    );
                    if it.key.starts_with("brand:") {
                        logo |= widgets::tile_adds(&resp, false, false);
                        return;
                    }
                    let editing = ed.tile(ui, &resp, &it.key, true);
                    match (it.builtin.and_then(cl_fx::stickers::sticker), &it.path) {
                        _ if editing => {}
                        (Some(st), _) => resp.dnd_set_drag_payload(DragAsset::Sticker(st.id)),
                        (None, Some(p)) => {
                            resp.dnd_set_drag_payload(DragAsset::OwnSticker(p.clone()))
                        }
                        _ => {}
                    }
                    if widgets::tile_adds(&resp, false, false) && !editing {
                        add = Some(it.clone());
                    }
                    menu.push((resp, it.clone()));
                });
            });
        self.reorder_done(ui, ed, area.inner_rect);
        self.lib_drop = Some((Kind::Sticker, area.inner_rect));
        for (r, it) in menu {
            self.asset_menu(&r, "sticker", &it.key, it.is_own().then_some(&it), &cat);
        }
        if logo {
            self.insert_logo();
        }
        if let Some(it) = add {
            match (it.builtin.and_then(cl_fx::stickers::sticker), it.path) {
                (Some(st), _) => {
                    self.add_sticker_at(st.id, self.playhead, None);
                }
                (None, Some(p)) => {
                    if it.key.starts_with("pack:") {
                        self.library.mark_used(&it.key);
                    }
                    self.add_own_sticker_at(&p, self.playhead, None);
                }
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------------ effects / filters

    fn fx_thumb(&mut self, key: &str, graph: impl FnOnce() -> String) -> Option<egui::TextureId> {
        self.fx_strip(key, 1, graph)
    }

    /// Tile or film strip with `frames` frames stacked (one texture, one FFmpeg run)
    fn fx_strip(&mut self, key: &str, frames: u32, graph: impl FnOnce() -> String) -> Option<egui::TextureId> {
        self.fx_strip_tile(key, frames, || (graph(), None))
    }

    /// Like [`Self::fx_strip`], optionally with a shader transition (fallback: the graph).
    fn fx_strip_tile(
        &mut self,
        key: &str,
        frames: u32,
        job: impl FnOnce() -> (String, Option<crate::preview::ShaderTile>),
    ) -> Option<egui::TextureId> {
        if let Some(t) = self.fx_thumbs.get(key) {
            return Some(t.id());
        }
        if self.fx_thumbs_requested.insert(key.to_string()) {
            let cache = crate::paths::cache_dir()
                .join("fx")
                .join(format!("v3_{}.rgba", key.replace([':', '/', '\\'], "_")));
            let (graph, shader) = job();
            self.decoder.send(Job::FxThumb {
                key: key.to_string(),
                graph,
                shader,
                w: THUMB.0,
                h: THUMB.1,
                frames,
                cache,
            });
        }
        None
    }

    /// Preload all tiles (effects, filters, transitions) in the background – then everything is
    /// already there when the tabs are first opened.
    pub fn preload_fx_thumbs(&mut self) {
        self.fx_thumb("orig", orig_graph);
        for filters in [false, true] {
            let pre = if filters { "flt" } else { "fx" };
            let kind = if filters { cl_fx::catalog::Kind::Filter } else { cl_fx::catalog::Kind::Effect };
            for d in cl_fx::catalog::list(kind) {
                self.fx_thumb(&format!("{pre}:{}", d.id), || fx_tile_graph(&d.id, filters));
            }
        }
        for t in cl_fx::catalog::list(cl_fx::catalog::Kind::Transition) {
            self.fx_strip_tile(&format!("trs:{}", t.id), STRIP, || transition_tile(&t.id));
        }
    }

    fn effects_tab(&mut self, ui: &mut egui::Ui, filters: bool) {
        let target = self.selected.filter(|s| {
            self.project.find_clip(*s).is_some_and(|(_, c)| {
                matches!(
                    c.content,
                    ClipContent::Media {
                        kind: MediaKind::Video | MediaKind::Image,
                        ..
                    }
                )
            })
        });
        Self::tab_title(ui, if filters { "Filters" } else { "Effects" }, |ui| {
            if filters
                && ui
                    .add(theme::secondary(format!("{}  LUT", icon::UPLOAD_SIMPLE)))
                    .on_hover_text(crate::tr("Apply a LUT (.cube) to the selected clip"))
                    .clicked()
            {
                match target {
                    Some(c) => {
                        if let Some(f) = crate::dialog().add_filter("LUT", &["cube"]).pick_file() {
                            let path = f.to_string_lossy().into_owned();
                            self.modify_selection(|x| x.fx.lut = Some(path.clone()));
                            let _ = c;
                        }
                    }
                    None => self.toast_err("Select a video or image clip first"),
                }
            }
        });
        ui.add_space(6.0);
        let entries = cl_fx::catalog::list(if filters {
            cl_fx::catalog::Kind::Filter
        } else {
            cl_fx::catalog::Kind::Effect
        });
        let cats = tab_cats(
            if filters { &cl_fx::FILTER_CATEGORIES } else { &cl_fx::EFFECT_CATEGORIES },
            &entries,
        );
        let cats: Vec<&str> = cats.iter().map(String::as_str).collect();
        let area: &'static str = if filters { "filter" } else { "effect" };
        let pre = if filters { "flt" } else { "fx" };
        let (cat, q) = self.asset_bar(ui, area, &cats);
        let mut items: Vec<(String, String)> = entries
            .into_iter()
            .filter(|e| {
                self.library
                    .visible_tagged(area, &cat, &q, &format!("{pre}:{}", e.id), &e.name, e.category(), &e.tags)
            })
            .map(|e| (e.id, e.name))
            .collect();
        let ed = self.lib_arrange(ui, area, &cat, &q, &mut items, |(id, _)| format!("{pre}:{id}"));
        let mut menus: Vec<(egui::Response, String)> = Vec::new();
        let current: Vec<String> = target
            .and_then(|t| self.project.find_clip(t))
            .map(|(_, c)| {
                if filters {
                    c.fx.filter.iter().map(|f| f.id.clone()).collect()
                } else {
                    c.fx.effects.iter().map(|e| e.id.clone()).collect()
                }
            })
            .unwrap_or_default();
        let mut chosen = None;
        let orig = self.fx_thumb("orig", orig_graph);
        let list = egui::ScrollArea::vertical()
            .id_salt(if filters { "flt" } else { "eff" })
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if filters && cat == "All" && q.is_empty() {
                    // "No filter"
                    let none_sel = target.is_some() && current.is_empty();
                    let mut list = vec![("".to_string(), "None~without".to_string())];
                    list.extend(items.clone());
                    items = list;
                    let _ = none_sel;
                }
                if items.is_empty() {
                    let (glyph, t) = if filters {
                        (icon::CIRCLE_HALF, "No filters found")
                    } else {
                        (icon::SPARKLE, "No effects found")
                    };
                    theme::empty_state(ui, glyph, t, "");
                }
                widgets::grid(ui, &items, 84.0, 16.0 / 9.0, 16.0, |ui, r, (id, name)| {
                    let key = format!("{}:{id}", if filters { "flt" } else { "fx" });
                    let tex = if id.is_empty() {
                        orig
                    } else {
                        self.fx_thumb(&key, || fx_tile_graph(id, filters))
                    };
                    let selected = if id.is_empty() {
                        target.is_some() && current.is_empty()
                    } else {
                        current.contains(id)
                    };
                    let akey = format!("{pre}:{id}");
                    let fav = self.library.is_favorite(&akey);
                    // Hover: before/after wipe over the sample image
                    let wipe = (!id.is_empty() && theme::animations_on() && ui.rect_contains_pointer(r)).then(|| {
                        ui.ctx().request_repaint();
                        0.5 + 0.45 * (ui.input(|i| i.time) as f32 * 2.4).sin()
                    });
                    let resp = widgets::tile(
                        ui,
                        egui::Id::new(("fx", key.as_str())),
                        r,
                        name,
                        selected,
                        |p, a| {
                            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                            let glyph = if filters { icon::CIRCLE_HALF } else { icon::SPARKLE };
                            widgets::tile_image(p, egui::Id::new(("fx", key.as_str())), a, tex.map(|t| (t, a.size(), uv)), glyph);
                            if let (Some(w), Some(o), Some(_)) = (wipe, orig, tex) {
                                let x = a.left() + a.width() * w;
                                let left = Rect::from_min_max(a.min, pos2(x, a.bottom()));
                                p.with_clip_rect(left).add(
                                    egui::epaint::RectShape::filled(a, theme::R_CARD, Color32::WHITE).with_texture(o, uv),
                                );
                                p.line_segment([pos2(x, a.top()), pos2(x, a.bottom())], egui::Stroke::new(1.5_f32, Color32::WHITE));
                            }
                            if fav {
                                crate::library_ui::fav_badge(p, a);
                            }
                        },
                    );
                    let editing = ed.tile(ui, &resp, &akey, true);
                    if !id.is_empty() && !editing {
                        resp.dnd_set_drag_payload(if filters {
                            DragAsset::Filter(id.clone())
                        } else {
                            DragAsset::Effect(id.clone())
                        });
                    }
                    if widgets::tile_adds(&resp, false, false) && !editing {
                        chosen = Some(id.clone());
                    }
                    if !id.is_empty() {
                        menus.push((resp, akey));
                    }
                });
            });
        self.reorder_done(ui, ed, list.inner_rect);
        for (r, k) in menus {
            self.asset_menu(&r, area, &k, None, &cat);
        }
        if let Some(id) = chosen {
            match target {
                Some(c) if filters => {
                    self.set_filter(c, if id.is_empty() { None } else { Some(id) })
                }
                Some(c) => {
                    if current.contains(&id) {
                        self.modify_selection(|x| x.fx.effects.retain(|e| e.id != id));
                    } else {
                        self.add_effect(c, &id);
                    }
                }
                None if id.is_empty() => {}
                None => {
                    let at = self.playhead;
                    if self.add_fx_clip(&id, filters, at, None).is_some() {
                        self.toast(if filters {
                            "Filter added as a clip – affects all tracks below"
                        } else {
                            "Effect added as a clip – affects all tracks below"
                        });
                    }
                }
            }
            self.clip_tab = ClipTab::Effects;
        }
    }

    fn transitions_tab(&mut self, ui: &mut egui::Ui) {
        Self::tab_title(ui, "Transitions", |_| {});
        ui.add_space(6.0);
        // built-in ones and transitions from packs (new folders behind)
        let entries = cl_fx::catalog::list(cl_fx::catalog::Kind::Transition);
        let cats = tab_cats(&cl_fx::TRANSITION_CATEGORIES, &entries);
        let cats: Vec<&str> = cats.iter().map(String::as_str).collect();
        let (cat, q) = self.asset_bar(ui, "transition", &cats);
        let mut items: Vec<(String, String)> = entries
            .into_iter()
            .filter(|e| {
                self.library
                    .visible_tagged("transition", &cat, &q, &format!("tr:{}", e.id), &e.name, e.category(), &e.tags)
            })
            .map(|e| (e.id, e.name))
            .collect();
        let ed = self.lib_arrange(ui, "transition", &cat, &q, &mut items, |(id, _)| format!("tr:{id}"));
        let mut menus: Vec<(egui::Response, String)> = Vec::new();
        let current = self
            .selected_transition
            .and_then(|c| self.project.find_clip(c))
            .and_then(|(_, c)| c.transition_out.as_ref().map(|t| t.id.clone()));
        let mut chosen = None;
        let list = egui::ScrollArea::vertical().id_salt("trans").auto_shrink([false, false]).show(ui, |ui| {
            if items.is_empty() {
                theme::empty_state(ui, icon::INTERSECT, "No transitions found", "");
            }
            widgets::grid(ui, &items, 84.0, 16.0 / 9.0, 16.0, |ui, r, (id, name)| {
                let tex = self.fx_strip_tile(&format!("trs:{id}"), STRIP, || transition_tile(id));
                // Idle: frame in the middle of the transition (both images visible). Hover: the whole transition,
                // pausing briefly at the start and end.
                let mut k = STRIP as f32 * 0.55;
                if theme::animations_on() && ui.rect_contains_pointer(r) {
                    let t = (ui.input(|i| i.time) * 0.75) % 1.5;
                    k = (((t - 0.2) / 1.0).clamp(0.0, 1.0) * (STRIP - 1) as f64) as f32;
                    ui.ctx().request_repaint();
                }
                let frame = k.round().min((STRIP - 1) as f32);
                let uv = Rect::from_min_max(
                    pos2(0.0, frame / STRIP as f32),
                    pos2(1.0, (frame + 1.0) / STRIP as f32),
                );
                let akey = format!("tr:{id}");
                let fav = self.library.is_favorite(&akey);
                let resp = widgets::tile(ui, egui::Id::new(("tr", id.as_str())), r, name, current.as_deref() == Some(id.as_str()), |p, a| {
                    widgets::tile_image(p, egui::Id::new(("tr", id.as_str())), a, tex.map(|t| (t, a.size(), uv)), icon::INTERSECT);
                    if fav {
                        crate::library_ui::fav_badge(p, a);
                    }
                });
                if !ed.tile(ui, &resp, &akey, true) {
                    resp.dnd_set_drag_payload(DragAsset::Transition(id.clone()));
                    if widgets::tile_adds(&resp, false, false) {
                        chosen = Some(id.clone());
                    }
                }
                menus.push((resp, akey));
            });
        });
        self.reorder_done(ui, ed, list.inner_rect);
        for (r, k) in menus {
            self.asset_menu(&r, "transition", &k, None, &cat);
        }
        if let Some(id) = chosen {
            match self.selected_transition {
                Some(c) => self.set_transition(c, Some(&id)),
                None => self.apply_transition_near_playhead(&id),
            }
        }
    }

    // ------------------------------------------------------------------ captions

    fn captions_tab(&mut self, ui: &mut egui::Ui) {
        Self::tab_title(ui, "Captions", |_| {});
        egui::ScrollArea::vertical()
            .id_salt("captions-tab")
            .auto_shrink([false, false])
            .show(ui, |ui| self.captions_pro(ui));
    }

    pub(crate) fn import_srt(&mut self, path: &std::path::Path) {
        let Ok(bytes) = std::fs::read(path) else {
            self.toast_err("File can't be read");
            return;
        };
        let style = cl_fx::text::TEMPLATES
            .iter()
            .find(|t| t.id == "subtitle-clean")
            .map(|t| t.make())
            .unwrap_or_default();
        let (cues, dropped) = parse_subtitles(&bytes);
        let mut clips = Vec::new();
        for (a, b, txt) in cues {
            let mut c = Clip::new(
                ClipContent::Text(TextStyle {
                    text: txt,
                    ..style.clone()
                }),
                a,
                b - a,
            );
            c.transform.y = self.project.settings.height as f32 * 0.36;
            clips.push(c);
        }
        if clips.is_empty() {
            self.toast_err("No captions found");
            return;
        }
        let n = clips.len();
        // a caption track (the caption tools work on it), track and clips as ONE undo step
        let done = self.one_step(|app| {
            let t = app.new_caption_track()?;
            app.apply_batch(clips.into_iter().map(|clip| EditOp::AddClip { track: Some(t), clip }).collect())
        });
        if done.is_some() {
            match dropped {
                0 => self.toast(format!("{n} captions imported")),
                d => self.toast(format!("{n} captions imported, {d} skipped")),
            }
        }
    }

}

/// Read SRT/WebVTT: (start, end, text) per caption, sorted by start, and the number of cues dropped
/// for zero or negative length. UTF-8 (with/without BOM), UTF-16 with BOM or Windows Latin-1, hours
/// optional (VTT `MM:SS.mmm`), cue settings after the time are ignored. A cue starts at its time line
/// (also without a blank line before it); tags (`<i>`, `<font …>`, `{\an8}`) are removed, basic
/// entities decoded. Overlapping cues end where the next one starts: captions never overlap (the
/// caption list and „Add caption“ rely on it). Broken time lines (negative, infinite) are skipped.
pub(crate) fn parse_subtitles(bytes: &[u8]) -> (Vec<(Time, Time, String)>, usize) {
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    let text = match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, true),
        [0xfe, 0xff, rest @ ..] => utf16(rest, false),
        _ => match std::str::from_utf8(bytes) {
            Ok(t) => t.to_string(),
            // shortcut: Latin-1 instead of Windows-1252 (only €, „“ … differ), enough for old SRT files
            Err(_) => bytes.iter().map(|&b| b as char).collect(),
        },
    };
    let ts = |s: &str| -> Option<Time> {
        let s = s.split_whitespace().next()?.replace(',', ".");
        let parts: Vec<f64> = s.split(':').map(|p| p.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)).collect::<Option<_>>()?;
        let secs = match parts[..] {
            [h, m, s] => h * 3600.0 + m * 60.0 + s,
            [m, s] => m * 60.0 + s,
            _ => return None,
        };
        (secs < Time::LIMIT.as_secs_f64()).then(|| Time::from_secs_f64(secs))
    };
    let times = |l: &str| l.split_once("-->").and_then(|(a, b)| Some((ts(a)?, ts(b)?)));
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut dropped = 0;
    let mut i = 0;
    while i < lines.len() {
        let Some((a, b)) = times(lines[i]) else {
            i += 1;
            continue;
        };
        i += 1;
        let from = i;
        while i < lines.len() && !lines[i].trim().is_empty() && times(lines[i]).is_none() {
            i += 1;
        }
        let mut body = &lines[from..i];
        // no blank line before the next cue: its number ends this one
        if i < lines.len() && body.last().is_some_and(|l| !l.trim().is_empty() && l.trim().bytes().all(|b| b.is_ascii_digit())) && times(lines[i]).is_some() {
            body = &body[..body.len() - 1];
        }
        if b > a {
            out.push((a, b, strip_markup(&body.join("\n"))));
        } else {
            dropped += 1;
        }
    }
    out.sort_by_key(|c| c.0);
    for k in 1..out.len() {
        out[k - 1].1 = out[k - 1].1.min(out[k].0);
    }
    let n = out.len();
    // cues with the same start: only the last one keeps a length
    out.retain(|c| c.1 > c.0);
    dropped += n - out.len();
    (out, dropped)
}

/// Subtitle text without tags (`<i>`, `</font>`, `<00:01.000>`, `{\an8}`) and with `&amp;`, `&lt;`,
/// `&gt;`, `&quot;`, `&apos;`, `&nbsp;` decoded. A `<` that opens no tag (`<3`, `a < b`) stays.
fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let tag = match c {
            '<' => rest.find('>').filter(|&e| {
                let inner = &rest[1..e];
                inner.starts_with(|c: char| c.is_alphabetic() || c == '/') || (!inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit() || b == b':' || b == b'.'))
            }),
            '{' if rest[1..].starts_with('\\') => rest.find('}'),
            _ => None,
        };
        match tag {
            Some(e) => rest = &rest[e + 1..],
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    // &amp; last: "&amp;lt;" stays "&lt;"
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&nbsp;", " ").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_cache_is_capped_and_evicted_keys_can_be_requested_again() {
        let mut map = std::collections::HashMap::new();
        let mut req = std::collections::HashSet::new();
        for i in 0..10 {
            req.insert(format!("k{i}"));
            put_capped(&mut map, &mut req, format!("k{i}"), i, 4);
            assert!(map.len() <= 4);
        }
        assert!(map.contains_key("k9"), "newest stays");
        assert_eq!(req.len(), 4, "evicted keys can be requested again");
        assert!(map.keys().all(|k| req.contains(k)));
        // the same key only replaces
        put_capped(&mut map, &mut req, "k9".into(), 99, 4);
        assert_eq!((map.len(), map["k9"]), (4, 99));
    }

    #[test]
    fn sound_tiles_stand_four_in_a_row_in_the_normal_panel() {
        assert_eq!(widgets::grid_cols(290.0, SOUND_TILE_W, 8.0).0, 4);
    }

    #[test]
    fn sound_length_uses_the_decimal_comma_in_german() {
        let _g = crate::paths::test_lock();
        cl_i18n::set_ui_lang(cl_i18n::Lang::De);
        assert_eq!(sound_len(Time::from_secs_f64(0.8)), "0,8 s");
        assert_eq!(sound_len(Time::from_secs_f64(65.0)), "1:05");
        cl_i18n::set_ui_lang(cl_i18n::Lang::En);
    }

    #[test]
    fn play_fraction_follows_position_and_is_bounded() {
        let s = Time::from_secs_f64;
        assert_eq!(play_fraction(s(1.0), s(4.0)), 0.25);
        assert_eq!(play_fraction(s(9.0), s(4.0)), 1.0);
        assert_eq!(play_fraction(Time::ZERO, Time::ZERO), 0.0);
        assert!(play_fraction(s(0.5), Time::ZERO) <= 1.0);
    }

    /// Built-in elements have unique English names: no edit action („Split“ → „Split“) and
    /// no name that a bundled pack element already has.
    #[test]
    fn builtin_sticker_names_translate_distinctly() {
        let dict: std::collections::HashMap<_, _> = cl_i18n::ui_entries().into_iter().collect();
        let en: Vec<&str> = cl_fx::stickers::STICKERS.iter().map(|s| dict.get(s.name).copied().unwrap_or(s.name)).collect();
        let packs = [
            include_str!("../../../plugins/cutline-emoji/plugin.toml"),
            include_str!("../../../plugins/cutline-elements/plugin.toml"),
        ];
        for (i, n) in en.iter().enumerate() {
            assert!(!en[..i].contains(n), "duplicate: {n}");
            assert!(!["Split", "Cut"].contains(n), "edit word: {n}");
            let tag = format!("en = \"{n}\" }}");
            assert!(packs.iter().all(|p| !p.contains(&tag)), "same as a pack element: {n}");
        }
    }

    #[test]
    fn rail_keeps_all_entries_when_short() {
        // enough height: full gap with labels
        assert_eq!(rail_step(600.0, 9, false), (50.0, false));
        // little height: tighter and only icons, but all nine fit
        let (step, compact) = rail_step(300.0, 9, false);
        assert!(compact && step * 9.0 <= 300.0);
        // the horizontal bar is not affected by this
        assert_eq!(rail_step(40.0, 9, true), (50.0, false));
    }

    /// Pack categories: known name → built-in folder, otherwise a new folder behind.
    #[test]
    fn pack_categories_join_builtin_folders() {
        let e = |c: &str| {
            let mut x = cl_fx::catalog::list_in(&[], cl_fx::catalog::Kind::Effect).remove(0);
            x.categories = vec![c.into()];
            x
        };
        let cats = tab_cats(&["Basic", "Light"], &[e("Light"), e("New"), e("Alt"), e("New")]);
        assert_eq!(cats, ["Basic", "Light", "New", "Alt"]);
    }

    /// SRT/VTT import: own exports come back unchanged, broken entries are dropped,
    /// old Latin-1 files and VTT without hours/with cue settings work.
    #[test]
    fn subtitles_import_tolerates_odd_files() {
        let s = |x: f64| Time::from_secs_f64(x);
        let mut p = Project::new("U");
        let mut t = Track::new(TrackKind::Text);
        for (i, txt) in ["First line\nsecond", "a --> b & <i>", "Ümläut 🎬"].iter().enumerate() {
            t.clips.push(Clip::new(ClipContent::Text(TextStyle { text: txt.to_string(), ..Default::default() }), s(i as f64 * 2.0), s(1.5)));
        }
        p.timeline.tracks.push(t);
        let srt = parse_subtitles(cl_export::to_srt(&p).as_bytes()).0;
        assert_eq!(srt.len(), 3);
        assert_eq!(srt[0], (s(0.0), s(1.5), "First line\nsecond".to_string()));
        assert_eq!(srt[2], (s(4.0), s(5.5), "Ümläut 🎬".to_string()));
        assert_eq!(parse_subtitles(cl_export::to_vtt(&p).as_bytes()).0.len(), 3, "own VTT");
        let vtt = "WEBVTT\n\n01:02.500 --> 01:04.000 align:start position:10%\nShort\n";
        assert_eq!(parse_subtitles(vtt.as_bytes()).0, vec![(s(62.5), s(64.0), "Short".to_string())]);
        // BOM, CRLF, Latin-1
        let mut latin = b"\xef\xbb\xbf1\r\n00:00:01,000 --> 00:00:02,000\r\nok\r\n\r\n".to_vec();
        assert_eq!(parse_subtitles(&latin).0.len(), 1);
        latin = b"1\n00:00:01,000 --> 00:00:02,000\nGr\xfc\xdfe\n".to_vec();
        assert_eq!(parse_subtitles(&latin).0[0].2, "Grüße");
        // Broken input: none of it may get through or crash
        for bad in [
            "", "\n\n\n", "-->", "1\n-->\nx", "00:00:02,000 --> 00:00:01,000\nbackwards", "-1:00:00,000 --> 00:00:01,000\nneg",
            "NaN:00:00 --> 00:00:01\nnan", "inf:00:00 --> inf:00:01\ninf", "99999999999999:00:00 --> 99999999999999:00:01\nriesig",
            "00:00:01 --> \nleer", "a:b:c --> d:e:f\nx", "1:2:3:4 --> 1:2:3:5\nzu viele",
        ] {
            assert!(parse_subtitles(bad.as_bytes()).0.is_empty(), "{bad:?}");
        }
        // an entry without text stays (empty caption), a time without decimals works
        assert_eq!(parse_subtitles(b"00:00:01 --> 00:00:03\n").0.len(), 1);
    }

    /// Foreign subtitle files: cues without blank lines between them, a whitespace-only separator,
    /// CRLF, tags and entities, UTF-16, out-of-order and overlapping (rolling) cues, zero-length cues
    #[test]
    fn subtitles_import_cleans_foreign_files() {
        let s = |x: f64| Time::from_secs_f64(x);
        let cue = |a: f64, b: f64, t: &str| (s(a), s(b), t.to_string());
        let srt = "1\r\n00:00:01,000 --> 00:00:02,000\r\n<i>Hello</i> &amp; <font color=\"#ff0\">you</font>\r\n2\r\n00:00:03,000 --> 00:00:04,000 X1:10 X2:20\r\n{\\an8}Top &lt;3\r\n \r\n3\r\n00:00:05,000 --> 00:00:06,000\r\n<3 B --> C\r\n";
        let (cues, dropped) = parse_subtitles(srt.as_bytes());
        assert_eq!(cues, [cue(1.0, 2.0, "Hello & you"), cue(3.0, 4.0, "Top <3"), cue(5.0, 6.0, "<3 B --> C")]);
        assert_eq!(dropped, 0);
        // YouTube VTT: word timestamps and <c> tags; rolling cues overlap and are sorted out of order
        let vtt = "WEBVTT\n\n00:02.000 --> 00:05.000 align:start\nsecond<00:02.500><c> word</c>\n\n00:00.000 --> 00:04.000\nfirst\n\n00:06.000 --> 00:06.000\nzero\n\n00:07.000 --> 00:08.000\na\n\n00:07.000 --> 00:09.000\nb\n";
        let (cues, dropped) = parse_subtitles(vtt.as_bytes());
        assert_eq!(cues, [cue(0.0, 2.0, "first"), cue(2.0, 5.0, "second word"), cue(7.0, 9.0, "b")]);
        assert_eq!(dropped, 2, "zero length and the cue with the same start");
        // UTF-16 LE and BE with BOM
        let text = "1\n00:00:01,000 --> 00:00:02,000\nGrüße\n";
        let le: Vec<u8> = [0xff, 0xfe].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let be: Vec<u8> = [0xfe, 0xff].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect();
        assert_eq!(parse_subtitles(&le).0, [cue(1.0, 2.0, "Grüße")]);
        assert_eq!(parse_subtitles(&be).0, [cue(1.0, 2.0, "Grüße")]);
    }

    /// Hostile input never panics and never gives a cue without length (fuzz-style over cut, mixed
    /// and byte-flipped samples)
    #[test]
    fn subtitles_import_never_panics() {
        let base = b"\xff\xfe1\n00:00:01,000 --> 00:00:02,000\n<i>x</b>{\\an8}<\n\n-->\n00:00 --> 00:01\n&amp;&;<1:2.>{\\\n\r\n2\n99:59:59.999 --> 0:0:0\n\xc3\xa4\xe2\x82";
        let mut seed = 7u32;
        for i in 0..4000usize {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let mut b: Vec<u8> = base[(i % 3)..(base.len() - i % 5)].to_vec();
            let at = seed as usize % b.len();
            b[at] = (seed >> 16) as u8;
            b.truncate(b.len() - (seed >> 8) as usize % 8);
            let (cues, _) = parse_subtitles(&b);
            assert!(cues.iter().all(|c| c.1 > c.0) && cues.windows(2).all(|w| w[0].1 <= w[1].0), "{b:?}");
        }
    }

    /// SRT import: rolling (overlapping) cues land on ONE caption track, the caption tools see them,
    /// and one undo removes track and captions
    #[test]
    fn subtitles_import_is_one_caption_track_and_one_step() {
        let mut app = crate::saving::tests::test_app();
        app.set_doc(Project::new("k"));
        let before = app.doc.lock().unwrap().project().clone();
        let steps = app.doc.lock().unwrap().undo_entries().len();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("roll.srt");
        let srt: String = (0..40).map(|i| format!("{}\n00:00:{:02},000 --> 00:00:{:02},000\nline {i}\n\n", i + 1, i, i + 2)).collect();
        std::fs::write(&path, srt).unwrap();
        app.import_srt(&path);
        assert_eq!(app.project.timeline.tracks.len(), 1, "one track for overlapping cues");
        assert_eq!(app.caption_clips().len(), 40, "the caption tools see the imported cues");
        assert_eq!(app.doc.lock().unwrap().undo_entries().len(), steps + 1, "one undo step");
        app.undo();
        assert!(app.doc.lock().unwrap().project() == &before, "undo removes track and captions");
    }
}
