//! Quick actions (menu in the timeline):
//! remove pauses (jump cuts), remove filler words, highlights as markers, auto ducking,
//! zoom punch-in, sync recordings by audio, multicam editing, create a recap,
//! vertical layout, export thumbnail, import speaker recordings.
//! Analyses run in the background; the result is applied as one undo step.
//! Pauses, filler words, ducking and punch-in first open the settings window (`quick.rs`).

use std::path::{Path, PathBuf};

use cl_core::*;
use eframe::egui;

use crate::app::App;
use crate::tasks::TaskDone;

/// Results of a background analysis refer to the clip positions at its start: if the
/// project has changed since, do not take them over.
fn still_current(app: &mut App, rev: u64) -> bool {
    let ok = app.revision == rev;
    if !ok {
        app.toast_err("The project has changed – please run again");
    }
    ok
}

/// Audio of a clip: (file, source start, source length, speed)
pub fn clip_audio(app: &App, c: &Clip) -> Option<(PathBuf, f64, f64, f64)> {
    let ClipContent::Media { media, kind } = &c.content else {
        return None;
    };
    let m = app.project.media(*media)?;
    if !(m.has_audio || *kind == MediaKind::Audio) {
        return None;
    }
    let sp = c.speed.max(0.01) as f64;
    Some((
        m.path.clone(),
        c.source_in.as_secs_f64(),
        c.duration.as_secs_f64() * sp,
        sp,
    ))
}

/// Time in the source range (from source start, s) → clip time; reversed, the source start is at the clip end
pub fn src_to_clip(t: f64, span: f64, sp: f64, reverse: bool) -> f64 {
    if reverse { (span - t) / sp } else { t / sp }
}

/// Source range (a, b) → clip range (from, to); reversed, start and end swap
pub fn src_range_to_clip(a: f64, b: f64, span: f64, sp: f64, reverse: bool) -> (f64, f64) {
    let (x, y) = (src_to_clip(a, span, sp, reverse), src_to_clip(b, span, sp, reverse));
    (x.min(y), x.max(y))
}

/// Sort speech ranges and merge them if the gap is shorter than two ramps
/// (otherwise the music would get loud again in the middle of speech)
pub fn merge_speech(mut speech: Vec<(f64, f64)>, ramp: f64) -> Vec<(f64, f64)> {
    let gap = 0.5f64.max(2.0 * ramp);
    speech.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for s in speech {
        match merged.last_mut() {
            Some(l) if s.0 <= l.1 + gap => l.1 = l.1.max(s.1),
            _ => merged.push(s),
        }
    }
    merged
}

/// Multicam piece [a, b) of a clip: fade-in/intro only on the first, fade-out/outro/transition
/// only on the last piece, so the continuous audio does not fade out and in at the switches.
pub fn multicam_piece(c: &Clip, a: Time, b: Time) -> Clip {
    let mut n = c.clone();
    n.id = ClipId::new();
    n.start = a;
    n.duration = Time(b.0 - a.0);
    let off = |t: Time| ((t.0 - c.start.0) as f64 * c.speed as f64) as i64;
    n.source_in = if c.fx.reverse {
        // reversed: the piece ends (in the source) where it starts on the timeline
        Time(c.source_in.0 + c.source_span().0 - off(b))
    } else {
        Time(c.source_in.0 + off(a))
    };
    if a > c.start {
        n.fade_in = Time::ZERO;
        n.anim.intro = None;
    }
    if b < c.end() {
        n.fade_out = Time::ZERO;
        n.anim.outro = None;
        n.transition_out = None;
    }
    n
}

impl App {
    fn selected_clip(&self) -> Option<Clip> {
        self.selected
            .and_then(|s| self.project.find_clip(s).map(|(_, c)| c.clone()))
    }

    /// Is quick action `id` (ID from `keymap::ACTIONS`) possible right now? Otherwise with a reason.
    pub fn quick_check(&self, id: &str) -> (bool, &'static str) {
        let sel = || self.selected_clip();
        match id {
            "quick_pauses" | "quick_fillers" | "quick_ducking" | "quick_highlights" => (
                sel().is_some_and(|c| clip_audio(self, &c).is_some()),
                "Select a clip with audio first",
            ),
            "quick_sync" | "quick_multicam" => (self.selection().len() >= 2, "Select two or more clips"),
            "quick_punch" | "quick_vertical" => {
                (sel().is_some_and(|c| c.kind() == TrackKind::Video), "Select a video clip")
            }
            "quick_recap" => (!self.project.timeline.markers.is_empty(), "Add markers first"),
            l if l.starts_with("quick_layout_") => {
                (crate::arrange::Arrange::from_id(l).is_some_and(|a| a.fits(self.layout_clips(a).len())), "")
            }
            _ => (true, ""),
        }
    }

    /// „Quick Actions“ menu (in the timeline toolbar). Entries are actions from
    /// `keymap::ACTIONS` (name, icon) and run via `run_action` as in the command search.
    pub fn tools_menu(&mut self, ui: &mut egui::Ui) {
        const SECTIONS: &[(&str, &[(&str, &str)])] = &[
            (
                "Sound and speech",
                &[
                    ("quick_pauses", "Cuts silent parts out of the selected clip"),
                    ("quick_fillers", "Detects filler words locally (Parakeet) and cuts them out"),
                    ("quick_ducking", "The selected music clip gets quieter wherever someone speaks on other tracks"),
                    ("quick_highlights", "Adds markers at screams, explosions and cheers in the selected clip"),
                ],
            ),
            (
                "Several recordings",
                &[
                    ("quick_sync", "Aligns all selected clips to the audio of the first one selected (e.g. several angles of the same scene)"),
                    ("quick_multicam", "Synced clips on their own tracks: pick the angle with 1–9 during playback"),
                    ("quick_speakers", "One file per person (e.g. from a call recording, ZIP works too): one named audio track each at the playhead"),
                ],
            ),
            (
                "Picture and format",
                &[
                    ("quick_punch", "Short zoom to 125 % with keyframes (adjustable afterwards)"),
                    ("quick_vertical", "Switches to 1080×1920: gameplay at the bottom, a copy of the clip on top as facecam crop"),
                    ("quick_thumbnail", "1280×720 thumbnail with cut-out person, outline and text"),
                    ("quick_recap", "New project with 3 s around each marker, with crossfades (“previously on”)"),
                ],
            ),
        ];
        let ctx = ui.ctx().clone();
        let mut act: Option<&str> = None;
        for (i, (title, items)) in SECTIONS.iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            // Section title on the icon edge (indent like `theme::menu_row`)
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(crate::tr(title)).small().color(crate::theme::TEXT_DIM()));
            });
            for (id, tip) in *items {
                // `why`: reason in the tooltip while the entry is grayed out
                let (enabled, why) = self.quick_check(id);
                let text = format!("{}   {}", crate::keymap::icon(id), crate::keymap::name(id));
                if ui
                    .add_enabled(enabled, crate::theme::menu_row(crate::tr(text)).min_width(250.0))
                    .on_hover_text(crate::tr(tip))
                    .on_disabled_hover_text(crate::tr(why))
                    .clicked()
                {
                    act = Some(id);
                }
                if *id == "quick_vertical" {
                    crate::theme::submenu(ui, crate::theme::icon::GRID_FOUR, "Layout", |ui| {
                        for (i, id) in crate::arrange::IDS.iter().enumerate() {
                            // Groups: 2 clips, 3 clips, 4 clips, picture-in-picture, reset
                            if matches!(i, 2 | 4 | 5 | 9) {
                                ui.separator();
                            }
                            let name = crate::keymap::name(id).trim_start_matches("Layout: ");
                            let on = self.quick_check(id).0;
                            if ui.add_enabled_ui(on, |ui| crate::timeline::menu_item(ui, crate::keymap::icon(id), name, "")).inner {
                                act = Some(id);
                            }
                        }
                    });
                }
            }
        }
        if crate::story::enabled(self) {
            ui.separator();
            self.story_menu(ui);
        }
        if let Some(a) = act {
            ui.close_menu();
            self.run_action(&ctx, a);
        }
    }

    /// Lower the music: `drop_db` below the base level, `ramp` seconds of transition
    pub fn tool_ducking(&mut self, ctx: &egui::Context, drop_db: f32, ramp: f32) {
        let Some(music) = self.selected_clip() else {
            return;
        };
        // Speech = all other clips with audio that overlap the music clip
        let voices: Vec<(PathBuf, f64, f64, f64, f64)> = self
            .project
            .timeline
            .tracks
            .iter()
            .filter(|t| !t.muted)
            .flat_map(|t| t.clips.iter())
            .filter(|c| {
                c.id != music.id && !c.disabled && c.start < music.end() && c.end() > music.start
            })
            .filter_map(|c| {
                clip_audio(self, c).map(|(p, s, l, sp)| (p, s, l, sp, c.start.as_secs_f64()))
            })
            .collect();
        if voices.is_empty() {
            self.toast_err("No other audio tracks under the music clip");
            return;
        }
        let (m0, m1, id) = (
            music.start.as_secs_f64(),
            music.end().as_secs_f64(),
            music.id,
        );
        let base = music.volume_db;
        let rev = self.revision;
        self.tasks
            .spawn(ctx, "tool", "Detecting speech …", move |p, _| {
                // collect speech ranges in project time
                let mut speech: Vec<(f64, f64)> = Vec::new();
                for (i, (path, src, span, sp, start)) in voices.iter().enumerate() {
                    p(i as f32 / voices.len() as f32);
                    let Ok(env) = cl_analyze::audio::envelope(path, *src, Some(*span)) else {
                        continue;
                    };
                    let len = env.len() as f64 / cl_analyze::audio::ENV_RATE as f64;
                    let mut pos = 0.0;
                    for (a, b) in cl_analyze::audio::silences(&env, -30.0, 0.8)
                        .into_iter()
                        .chain(std::iter::once((len, len)))
                    {
                        if a > pos {
                            speech.push((start + pos / sp, start + a / sp));
                        }
                        pos = b;
                    }
                }
                let merged = merge_speech(speech, ramp as f64);
                TaskDone::Run(Box::new(move |app: &mut App| {
                    if !still_current(app, rev) {
                        return;
                    }
                    let Some(mut c) = app.project.find_clip(id).map(|(_, c)| c.clone()) else {
                        return;
                    };
                    let low = base - drop_db;
                    let ramp = ramp as f64;
                    let rel = |t: f64| Time::from_secs_f64((t - m0).clamp(0.0, m1 - m0));
                    let mut n = 0;
                    c.keyframes.0.remove(&Prop::Volume);
                    for (a, b) in merged.iter().filter(|(a, b)| *b > m0 && *a < m1) {
                        c.keyframes.set(Prop::Volume, rel(a - ramp), base);
                        c.keyframes.set(Prop::Volume, rel(*a), low);
                        c.keyframes.set(Prop::Volume, rel(*b), low);
                        c.keyframes.set(Prop::Volume, rel(b + ramp), base);
                        n += 1;
                    }
                    if n == 0 {
                        app.toast("No speech found under the music");
                        return;
                    }
                    app.apply(EditOp::SetKeyframes {
                        clip: id,
                        keyframes: c.keyframes,
                    });
                    let db = format!("{drop_db:.0}");
                    app.toast(app.i18n.t_args("music-ducked", &[("count", n.into()), ("db", db.as_str().into())]));
                }))
            });
    }

    pub fn tool_highlights(&mut self, ctx: &egui::Context) {
        let Some(c) = self.selected_clip() else {
            return;
        };
        let Some((path, src, span, sp)) = clip_audio(self, &c) else {
            return;
        };
        let (start, rev, id, at_rev) = (c.start.as_secs_f64(), c.fx.reverse, c.id, self.revision);
        self.tasks
            .spawn(ctx, "tool", "Looking for highlights …", move |p, _| {
                p(0.3);
                match cl_analyze::audio::envelope(&path, src, Some(span)) {
                    Ok(env) => {
                        let n = ((span / 60.0).ceil() as usize * 3).clamp(3, 40);
                        // time in the source → project time, strength from the envelope
                        let hits: Vec<crate::shorts::Hit> = cl_analyze::audio::loud_moments(&env, n, 8.0)
                            .into_iter()
                            .map(|t| crate::shorts::Hit {
                                at: start + src_to_clip(t, span, sp, rev),
                                strength: crate::shorts::strength(&env, t),
                                on: true,
                            })
                            .collect();
                        TaskDone::Run(Box::new(move |app: &mut App| {
                            if app.project.find_clip(id).is_none() || !still_current(app, at_rev) {
                                return;
                            }
                            if hits.is_empty() {
                                app.toast("No notably loud moments found");
                                return;
                            }
                            app.shorts = Some(crate::shorts::ShortsState {
                                hits,
                                len: 30.0,
                                captions: false,
                            });
                        }))
                    }
                    Err(e) => TaskDone::Failed(e),
                }
            });
    }

    pub fn tool_sync(&mut self, ctx: &egui::Context) {
        let Some(ref_clip) = self.selected_clip() else {
            return;
        };
        let Some((rp, rs, rl, _)) = clip_audio(self, &ref_clip) else {
            self.toast_err("The first selected clip needs audio");
            return;
        };
        let others: Vec<(ClipId, PathBuf, f64, f64)> = self
            .selection()
            .into_iter()
            .filter(|id| *id != ref_clip.id)
            .filter_map(|id| self.project.find_clip(id).map(|(_, c)| c.clone()))
            .filter_map(|c| clip_audio(self, &c).map(|(p, s, l, _)| (c.id, p, s, l)))
            .collect();
        let r_start = ref_clip.start.as_secs_f64();
        let rev = self.revision;
        self.tasks.spawn(
            ctx,
            "tool",
            "Syncing recordings …",
            move |p, _| {
                let Ok(a) = cl_analyze::audio::envelope(&rp, rs, Some(rl.min(120.0))) else {
                    return TaskDone::Failed("Audio can't be read".into());
                };
                let mut moves = Vec::new();
                for (i, (id, path, src, len)) in others.iter().enumerate() {
                    p(i as f32 / others.len().max(1) as f32);
                    let Ok(b) = cl_analyze::audio::envelope(path, *src, Some(len.min(120.0)))
                    else {
                        continue;
                    };
                    if let Some((o, score)) = cl_analyze::audio::offset(&a, &b, 60.0) {
                        if score > 0.05 {
                            moves.push((*id, (r_start - o).max(0.0)));
                        }
                    }
                }
                TaskDone::Run(Box::new(move |app: &mut App| apply_sync(app, rev, &moves)))
            },
        );
    }

    /// Multicam: selected clips as camera angles; 1–9 during playback picks one.
    pub fn tool_multicam_start(&mut self) {
        let mut angles: Vec<(usize, ClipId)> = self
            .selection()
            .into_iter()
            .filter_map(|id| {
                self.project
                    .timeline
                    .tracks
                    .iter()
                    .position(|t| t.clips.iter().any(|c| c.id == id))
                    .map(|ti| (ti, id))
            })
            .collect();
        angles.sort_by_key(|a| a.0);
        if angles.len() < 2 {
            return;
        }
        self.multicam = Some((angles.into_iter().map(|a| a.1).collect(), Vec::new()));
        self.multicam_audio = 0; // hint window (templates.rs) shows explanation and audio source
    }

    /// Key 1–9 in multicam mode
    pub fn multicam_switch(&mut self, n: usize) {
        if let Some((angles, cuts)) = &mut self.multicam {
            if n < angles.len() {
                cuts.push((self.playhead, n));
                self.toast(format!("Angle {}", n + 1));
            }
        }
    }

    /// On stop: apply cuts (angles not chosen are disabled per segment).
    pub fn multicam_finish(&mut self) {
        let Some((angles, mut cuts)) = self.multicam.take() else {
            return;
        };
        if cuts.is_empty() {
            return;
        }
        cuts.sort_by_key(|c| c.0);
        let mut ops = Vec::new();
        for (ai, id) in angles.iter().enumerate() {
            let Some((t, c)) = self.project.find_clip(*id).map(|(t, c)| (t.id, c.clone())) else {
                continue;
            };
            // segments of this clip at all switch points
            let mut bounds: Vec<Time> = cuts
                .iter()
                .map(|c| c.0)
                .filter(|x| *x > c.start && *x < c.end())
                .collect();
            bounds.dedup();
            let mut pieces = Vec::new();
            let mut s = c.start;
            for b in bounds.iter().chain(std::iter::once(&c.end())) {
                pieces.push((s, *b));
                s = *b;
            }
            ops.push(EditOp::RemoveClip { clip: c.id });
            for (a, b) in pieces {
                // active angle at the segment start
                let active = cuts
                    .iter()
                    .rev()
                    .find(|x| x.0 <= a)
                    .map(|x| x.1)
                    .unwrap_or(0);
                let mut n = multicam_piece(&c, a, b);
                // audio only from the main source, the picture switches
                let (off, op, mute) = crate::templates::cam_piece(ai, self.multicam_audio, active == ai);
                n.disabled = off;
                n.opacity = c.opacity * op;
                if mute {
                    n.volume_db = -60.0;
                }
                n.keyframes = Keyframes::default();
                ops.push(EditOp::AddClip {
                    track: Some(t),
                    clip: n,
                });
            }
        }
        self.apply(EditOp::Batch {
            label: "Multicam edit".into(),
            ops,
        });
        self.toast(self.i18n.t_num("multicam-done", "count", cuts.len() as i64));
    }

    pub fn tool_speakers(&mut self, _ctx: &egui::Context) {
        let Some(mut files) = crate::dialog()
            .add_filter(
                crate::tr("Audio or ZIP"),
                &["wav", "flac", "mp3", "ogg", "m4a", "opus", "aac", "zip"],
            )
            .pick_files()
        else {
            return;
        };
        // Unpack a ZIP (e.g. a call recording with one file per person)
        let mut extra = Vec::new();
        for f in files
            .iter()
            .filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")))
        {
            let dir = recordings_dir(f);
            if cl_update::extract_zip(f, &dir).is_ok() {
                let mut found: Vec<PathBuf> = walk_audio(&dir);
                found.sort();
                extra.extend(found);
            }
        }
        files.retain(|f| !f.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")));
        files.extend(extra);
        let at = self.playhead;
        let mut n = 0;
        for f in files {
            let name = f
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            // Craig & co.: „1-Name.flac“ → „Name“
            let name = name
                .split_once('-')
                .filter(|(a, _)| a.chars().all(|c| c.is_ascii_digit()))
                .map(|(_, b)| b.to_string())
                .unwrap_or(name);
            let Some(media) = self.import_media(vec![f]).first().copied() else {
                continue;
            };
            let Some(OpOutput::Track(t)) = self.apply(EditOp::InsertTrack {
                index: self.project.timeline.tracks.len(),
                kind: TrackKind::Audio,
            }) else {
                continue;
            };
            self.apply(EditOp::RenameTrack {
                track: t,
                name: Some(name),
            });
            self.add_media_at(media, at, Some(t));
            n += 1;
        }
        if n > 0 {
            self.toast(self.i18n.t_num("speakers-done", "count", n as i64));
        }
    }

    /// Zoom to `zoom` (1.25 = 125 %) for `dur` seconds from the playhead
    pub fn tool_punch_in(&mut self, zoom: f32, dur: f32) {
        let Some(mut c) = self.selected_clip() else {
            return;
        };
        let rel = (self.playhead.as_secs_f64() - c.start.as_secs_f64())
            .clamp(0.0, c.duration.as_secs_f64());
        let base = c
            .keyframes
            .eval(Prop::Scale, Time::from_secs_f64(rel))
            .unwrap_or(c.transform.scale);
        let end = c.duration.as_secs_f64();
        let k = |t: f64| Time::from_secs_f64(t.clamp(0.0, end));
        c.keyframes.set(Prop::Scale, k(rel), base);
        let dur = (dur as f64).max(0.6);
        c.keyframes.set(Prop::Scale, k(rel + 0.2), base * zoom);
        c.keyframes.set(Prop::Scale, k(rel + dur - 0.3), base * zoom);
        c.keyframes.set(Prop::Scale, k(rel + dur), base);
        self.apply(EditOp::SetKeyframes {
            clip: c.id,
            keyframes: c.keyframes,
        });
        self.toast("Zoom punch-in added (keyframes adjustable in the Basic tab)");
    }

    pub fn tool_vertical(&mut self) {
        let Some(c) = self.selected_clip() else {
            return;
        };
        let mut s = self.project.settings.clone();
        s.width = 1080;
        s.height = 1920;
        s.aspect = AspectPreset::Ratio(9, 16);
        let mut ops = vec![EditOp::SetSettings { settings: s }];
        // Gameplay at the bottom (fills the width), facecam copy at the top, strongly enlarged
        let mut game = c.clone();
        game.transform = Transform {
            x: 0.0,
            y: 420.0,
            scale: 1.25,
            rotation_deg: 0.0,
        };
        ops.push(EditOp::ReplaceClip { clip: game });
        let mut cam = c.clone();
        cam.id = ClipId::new();
        cam.transform = Transform {
            x: -400.0,
            y: -260.0,
            scale: 3.0,
            rotation_deg: 0.0,
        };
        cam.audio = AudioFx::default();
        cam.volume_db = -60.0;
        cam.fx.mask = Some(Mask {
            cx: 0.5,
            cy: 0.5,
            w: 0.5,
            h: 0.5,
            feather: 0.02,
            ..Mask::new(MaskShape::Rect)
        });
        let above = self
            .project
            .timeline
            .tracks
            .iter()
            .position(|t| t.clips.iter().any(|x| x.id == c.id))
            .map(|i| i + 1)
            .unwrap_or(1);
        ops.push(EditOp::InsertTrack {
            index: above,
            kind: TrackKind::Video,
        });
        self.apply(EditOp::Batch {
            label: "Vertical layout".into(),
            ops,
        });
        // the track was just created: facecam on it
        if let Some(t) = self.project.timeline.tracks.get(above).map(|t| t.id) {
            self.apply(EditOp::AddClip {
                track: Some(t),
                clip: cam,
            });
        }
        self.toast("Vertical layout: align the facecam on top to your face with position X/Y");
    }

    pub fn tool_thumbnail(&mut self, ctx: &egui::Context) {
        let base = self
            .project_path
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(crate::paths::data_dir);
        let Some(out) = crate::dialog()
            .set_directory(&base)
            .set_file_name(format!("{} – Thumbnail.png", self.project.name))
            .add_filter("PNG", &["png"])
            .save_file()
        else {
            return;
        };
        // the video's thumbnail: the whole project at its own playhead, also from inside a compound
        let (p, t) = {
            let (p, t, _) = self.root_view();
            (p.into_owned(), t)
        };
        let fonts = self.font_files();
        self.tasks
            .spawn(ctx, "tool", "Creating thumbnail …", move |_, _| {
                // 16:9 → 1280×720, otherwise project size
                let size = if p.settings.width * 9 == p.settings.height * 16 {
                    (1280, 720)
                } else {
                    (p.settings.width, p.settings.height)
                };
                let tmp =
                    std::env::temp_dir().join(format!("cutline-thumb-{}.mp4", std::process::id()));
                let res = crate::thumb::export_frames(&p, t, size, &fonts, &tmp)
                    .and_then(|_| crate::thumb::first_png(&tmp, &out));
                let _ = std::fs::remove_file(&tmp);
                if let Err(e) = res {
                    return TaskDone::Failed(e);
                }
                TaskDone::Run(Box::new(move |app: &mut App| {
                    app.toast(format!("Thumbnail saved: {}", out.display()));
                    crate::home::reveal(&out);
                }))
            });
    }

    /// New project with 3 s around each marker (audio and video of all tracks).
    pub fn tool_recap(&mut self) {
        // the whole project's markers, also from inside a compound
        let src = self.root_view().0.into_owned();
        let mut ms = src.timeline.markers.clone();
        ms.sort_by_key(|m| m.at);
        let mut p = Project::new(format!("{} – Recap", src.name));
        p.settings = src.settings.clone();
        p.media = src.media.clone();
        // compound clips bring their content along
        p.sequences = src.sequences.clone();
        p.timeline.tracks = src
            .timeline
            .tracks
            .iter()
            .map(|t| Track {
                clips: vec![],
                ..t.clone()
            })
            .collect();
        let len = 3.0;
        let mut at = 0.0;
        for m in &ms {
            let (a, b) = (
                (m.at.as_secs_f64() - 1.0).max(0.0),
                m.at.as_secs_f64() + len - 1.0,
            );
            for (ti, t) in src.timeline.tracks.iter().enumerate() {
                for c in t.clips.iter().filter(|c| {
                    !c.disabled && c.start.as_secs_f64() < b && c.end().as_secs_f64() > a
                }) {
                    let (s, e) = (a.max(c.start.as_secs_f64()), b.min(c.end().as_secs_f64()));
                    let mut n = c.clone();
                    n.id = ClipId::new();
                    n.start = Time::from_secs_f64(at + s - a);
                    n.duration = Time::from_secs_f64(e - s);
                    n.source_in = Time::from_secs_f64(
                        c.source_in.as_secs_f64() + (s - c.start.as_secs_f64()) * c.speed as f64,
                    );
                    n.keyframes = Keyframes::default();
                    n.anim = Animations::default();
                    n.transition_out = t.main.then(|| TransitionRef {
                        id: "fade".into(),
                        duration: Time::from_secs_f64(0.4),
                    });
                    p.timeline.tracks[ti].clips.push(n);
                }
            }
            at += b - a;
        }
        if !self.new_project() {
            return;
        }
        self.set_doc(p);
        self.toast(self.i18n.t_num("recap-done", "count", ms.len() as i64));
    }
}

fn walk_audio(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk_audio(&p));
        } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["wav", "flac", "mp3", "ogg", "m4a", "opus", "aac"]
                .contains(&e.to_ascii_lowercase().as_str())
        }) {
            out.push(p);
        }
    }
    out
}

/// Result of „Synchronisieren“: start times relative to the reference clip at analysis start.
fn apply_sync(app: &mut App, rev: u64, moves: &[(ClipId, f64)]) {
    if !still_current(app, rev) {
        return;
    }
    if moves.is_empty() {
        app.toast_err("No shared audio found");
        return;
    }
    let moves: Vec<(ClipId, Time)> = moves
        .iter()
        .filter(|(id, _)| app.project.find_clip(*id).is_some())
        .map(|(id, s)| (*id, Time::from_secs_f64(*s)))
        .collect();
    let n = moves.len();
    // like a group move: park, then place on their own tracks, so no synced clip lands on one not
    // yet moved; blocked by another clip, the synced clips go onto a new track together
    match crate::timeline::group_in_time(&app.project, &moves) {
        Ok(EditOp::Batch { ops, .. }) => {
            app.apply(EditOp::Batch { label: "Synchronize".into(), ops });
        }
        Ok(op) => {
            app.apply(op);
        }
        Err((row, upper)) => {
            if !app.clips_to_new_tracks(row, upper, &moves) {
                return;
            }
        }
    }
    app.toast(app.i18n.t_num("sync-done", "count", n as i64));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_result_is_dropped_after_the_project_changed() {
        let mut app = crate::saving::tests::test_app();
        let s = Time::from_secs_f64;
        let mut p = Project::new("Sync");
        let mut t = Track::new(TrackKind::Video);
        let c = Clip::new(ClipContent::Text(TextStyle::default()), s(0.0), s(2.0));
        let id = c.id;
        t.clips.push(c);
        p.timeline.tracks.push(t);
        app.set_doc(p);
        let start = |app: &App| app.project.find_clip(id).unwrap().1.start;
        // analysis starts, then the user moves the clip
        let rev = app.revision;
        let track = app.project.timeline.tracks[0].id;
        app.apply(EditOp::MoveClip { clip: id, track: Some(track), start: s(5.0) });
        apply_sync(&mut app, rev, &[(id, 1.0)]);
        assert_eq!(start(&app), s(5.0), "outdated result taken over");
        // the current result is applied
        let rev = app.revision;
        apply_sync(&mut app, rev, &[(id, 1.0)]);
        assert_eq!(start(&app), s(1.0));
    }

    /// Text tracks with clips (start, length); returns the project and the clip ids per track
    fn sync_lanes(rows: &[&[(f64, f64)]]) -> (Project, Vec<Vec<ClipId>>) {
        let s = Time::from_secs_f64;
        let mut p = Project::new("Sync");
        let mut ids = Vec::new();
        for row in rows {
            let mut t = Track::new(TrackKind::Text);
            ids.push(row.iter().map(|(a, l)| {
                let c = Clip::new(ClipContent::Text(TextStyle::default()), s(*a), s(*l));
                t.clips.push(c.clone());
                c.id
            }).collect());
            p.timeline.tracks.push(t);
        }
        (p, ids)
    }

    /// (track index, start, end) per clip
    fn spots(app: &App, ids: &[ClipId]) -> Vec<(usize, Time, Time)> {
        let p = &app.project;
        ids.iter().map(|id| {
            let (t, c) = p.find_clip(*id).unwrap();
            (p.timeline.tracks.iter().position(|x| x.id == t.id).unwrap(), c.start, c.end())
        }).collect()
    }

    fn permutations(v: &[(ClipId, f64)]) -> Vec<Vec<(ClipId, f64)>> {
        if v.len() <= 1 {
            return vec![v.to_vec()];
        }
        (0..v.len()).flat_map(|i| {
            let mut rest = v.to_vec();
            let x = rest.remove(i);
            permutations(&rest).into_iter().map(move |mut p| { p.insert(0, x); p })
        }).collect()
    }

    /// Synced clips whose new places overlap the old places of other synced clips stay on their
    /// tracks, each at its own new start, whatever the order of the results; one undo step
    /// restores everything. Before, each clip was moved on its own and landed on a not yet moved
    /// one: a new track.
    #[test]
    fn sync_keeps_clips_on_their_tracks_in_any_order() {
        let s = Time::from_secs_f64;
        let cases: Vec<(Vec<&[(f64, f64)]>, Vec<(usize, usize, f64)>)> = vec![
            // one track: reference at 0, the other two shift right onto each other's old places
            (vec![&[(0.0, 2.0), (2.0, 2.0), (4.0, 2.0)]], vec![(0, 1, 4.0), (0, 2, 6.5)]),
            // shifted left onto each other
            (vec![&[(0.0, 1.0), (3.0, 2.0), (5.0, 2.0)]], vec![(0, 1, 1.5), (0, 2, 3.5)]),
            // two tracks, different shifts per clip
            (vec![&[(0.0, 2.0), (2.0, 2.0)], &[(0.0, 2.0), (2.0, 2.0)]], vec![(0, 0, 2.0), (0, 1, 4.5), (1, 0, 1.0), (1, 1, 3.25)]),
        ];
        for (rows, want) in cases {
            let (p, ids) = sync_lanes(&rows);
            let moves: Vec<(ClipId, f64)> = want.iter().map(|&(t, k, at)| (ids[t][k], at)).collect();
            let all: Vec<ClipId> = ids.concat();
            for order in permutations(&moves) {
                let mut app = crate::saving::tests::test_app();
                app.set_doc(p.clone());
                let before = spots(&app, &all);
                let undo = app.doc.lock().unwrap().undo_entries().len();
                let rev = app.revision;
                apply_sync(&mut app, rev, &order);
                let case = format!("{rows:?} {order:?}");
                assert_eq!(app.project.timeline.tracks.len(), rows.len(), "no new track: {case}");
                for &(t, k, at) in &want {
                    let got = spots(&app, &[ids[t][k]])[0];
                    assert_eq!((got.0, got.1), (t, s(at)), "own track, synced start: {case}");
                }
                assert_eq!(app.doc.lock().unwrap().undo_entries().len(), undo + 1, "one undo step: {case}");
                app.undo();
                app.sync_project();
                assert_eq!(spots(&app, &all), before, "undo restores: {case}");
            }
        }
    }

    /// A synced result that overlaps a clip outside the sync: as a blocked group move, the synced
    /// clips go onto a new track together (never clip by clip), the other clip stays; one undo step.
    #[test]
    fn sync_onto_an_unselected_clip_moves_the_synced_clips_to_a_new_track_together() {
        let s = Time::from_secs_f64;
        // reference 0–2, synced 2–4 and 4–6, a clip outside the sync at 9–11
        let (p, ids) = sync_lanes(&[&[(0.0, 2.0), (2.0, 2.0), (4.0, 2.0), (9.0, 2.0)]]);
        let moves = vec![(ids[0][1], 6.0), (ids[0][2], 8.0)];
        for order in permutations(&moves) {
            let mut app = crate::saving::tests::test_app();
            app.set_doc(p.clone());
            let before = spots(&app, &ids[0]);
            let rev = app.revision;
            apply_sync(&mut app, rev, &order);
            let at = spots(&app, &ids[0]);
            assert_eq!(app.project.timeline.tracks.len(), 2, "one new track: {order:?}");
            assert_eq!((at[1].1, at[2].1), (s(6.0), s(8.0)), "synced starts: {order:?}");
            assert_eq!(at[1].0, at[2].0, "together: {order:?}");
            assert_ne!(at[1].0, at[3].0, "not on the blocking clip's track: {order:?}");
            assert_eq!(at[3].0, at[0].0, "the other clips stay together: {order:?}");
            assert_eq!(app.doc.lock().unwrap().undo_entries().len(), 1, "one undo step: {order:?}");
            app.undo();
            app.sync_project();
            assert_eq!(spots(&app, &ids[0]), before, "undo restores: {order:?}");
        }
    }

    #[test]
    fn source_times_map_into_reversed_clips() {
        // 10 s reversed, the pause at source 1–2 s lies at 8–9 s in the clip
        assert_eq!(src_range_to_clip(1.0, 2.0, 10.0, 1.0, true), (8.0, 9.0));
        assert_eq!(src_range_to_clip(1.0, 2.0, 10.0, 2.0, false), (0.5, 1.0));
        assert_eq!(src_to_clip(3.0, 10.0, 2.0, true), 3.5);
    }

    #[test]
    fn speech_merges_across_gaps_shorter_than_two_ramps() {
        let sp = vec![(4.8, 6.0), (2.0, 4.0)];
        assert_eq!(merge_speech(sp.clone(), 1.0), vec![(2.0, 6.0)]);
        assert_eq!(merge_speech(sp, 0.2), vec![(2.0, 4.0), (4.8, 6.0)]);
    }

    #[test]
    fn multicam_pieces_keep_fades_at_outer_edges_and_reverse_source() {
        let s = Time::from_secs_f64;
        let mut c = Clip::new(ClipContent::Text(TextStyle::default()), s(0.0), s(10.0));
        c.fade_in = s(0.5);
        c.fade_out = s(0.5);
        c.transition_out = Some(TransitionRef { id: "fade".into(), duration: s(0.4) });
        let (p1, p2, p3) = (multicam_piece(&c, s(0.0), s(3.0)), multicam_piece(&c, s(3.0), s(6.0)), multicam_piece(&c, s(6.0), s(10.0)));
        assert_eq!((p1.fade_in, p1.fade_out, p1.transition_out.is_some()), (s(0.5), Time::ZERO, false));
        assert_eq!((p2.fade_in, p2.fade_out, p2.transition_out.is_some()), (Time::ZERO, Time::ZERO, false));
        assert_eq!((p3.fade_in, p3.fade_out, p3.transition_out.is_some()), (Time::ZERO, s(0.5), true));
        assert_eq!(p2.source_in, s(3.0));
        c.fx.reverse = true;
        let p = multicam_piece(&c, s(3.0), s(6.0));
        assert_eq!(p.source_time(p.start), c.source_time(s(3.0)));
        assert_eq!(p.source_in, s(4.0));
    }
}

/// Fresh folder `Recordings/<zip name>` (` (2)` … when taken): unpacking truncates files, an
/// earlier import with the same name must stay intact.
fn recordings_dir(zip: &Path) -> PathBuf {
    let stem = zip.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    crate::library::unique(&crate::paths::data_dir().join("Recordings"), stem)
}

#[test]
fn second_zip_import_does_not_overwrite_the_first() {
    let home = crate::paths::TestHome::new();
    let first = recordings_dir(Path::new("C:/x/Call.zip"));
    assert_eq!(first, home.path().join("Recordings").join("Call"));
    std::fs::create_dir_all(&first).unwrap();
    let second = recordings_dir(Path::new("D:/y/Call.zip"));
    assert!(second != first && !second.exists(), "{}", second.display());
}
