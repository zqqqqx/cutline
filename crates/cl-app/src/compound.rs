//! Background renders of compound clips (`cl_core::Sequence`): one at a time, inner ones first,
//! below normal priority and paused while playback needs the machine (the proxy rule). A render
//! whose content is no longer wanted (edited, undone, other project) stops.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use cl_core::{Clip, ClipContent, ClipId, MediaId, Project, Time};
use eframe::egui;

use crate::app::App;
use crate::tasks::TaskDone;
use crate::theme;

/// The renders folder is shared by all projects: above this size the oldest renders the open
/// project does not use go (5 GB per minute at 1080p: about ten minutes of compound content).
pub const CACHE_CAP: u64 = 50_000_000_000;

#[derive(Default)]
pub struct Compounds {
    /// Task key and target of the running render
    running: Option<(String, PathBuf)>,
    /// Failed this session: not tried again until the content (and so the file name) changes
    failed: HashSet<PathBuf>,
    /// The view of each level around the open compounds (outermost first), back on leaving
    levels: Vec<Level>,
    /// The finished render each compound showed last: once a newer one is done, the older goes
    shown: HashMap<MediaId, PathBuf>,
    /// Size of the renders folder (Settings), counted at most every 2 s
    pub size: Option<(std::time::Instant, u64)>,
}

impl Compounds {
    pub fn clear_levels(&mut self) {
        self.levels.clear();
    }
}

/// Render files in `dir` beyond `cap` bytes, oldest first, that are not in `keep` (the open
/// project's renders) and not a render being written right now (a part file younger than a day).
/// `cap` 0: every file not kept. Returns the bytes freed.
pub fn evict(dir: &Path, cap: u64, keep: &HashSet<PathBuf>) -> u64 {
    let day = std::time::Duration::from_secs(86_400);
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    let mut freed = 0;
    for (at, len, path) in files {
        if total <= cap {
            break;
        }
        let writing = path.file_name().is_some_and(|n| n.to_string_lossy().contains(".part.")) && at.elapsed().is_ok_and(|a| a < day);
        if keep.contains(&path) || writing || std::fs::remove_file(&path).is_err() {
            continue;
        }
        total -= len;
        freed += len;
    }
    freed
}

/// Playhead, view, selection and In/Out of a level
struct Level {
    playhead: Time,
    scroll: f64,
    pps: f32,
    selected: Option<ClipId>,
    sel_extra: HashSet<ClipId>,
    range: (Option<Time>, Option<Time>),
}

impl App {
    /// Names of the open compounds, outermost first
    pub fn compound_names(&self) -> Vec<String> {
        self.project.open.iter().filter_map(|o| self.project.sequences.iter().find(|s| s.id == o.0).map(|s| s.name.clone())).collect()
    }

    /// Open the compound clip `clip` to edit its content (double-click, menu). Not an undo step.
    pub fn open_compound(&mut self, clip: ClipId) {
        let Some(seq) = self.project.find_clip(clip).and_then(|(_, c)| match c.content {
            ClipContent::Media { media, .. } => self.project.compound_of(media).map(|s| s.id),
            _ => None,
        }) else {
            return;
        };
        self.commit_live();
        self.stop_playback();
        let level = self.view_level();
        if self.doc.lock().unwrap_or_else(|e| e.into_inner()).enter(seq) {
            self.compounds.levels.push(level);
            (self.playhead, self.timeline.scroll, self.range_in, self.range_out) = (Time::ZERO, 0.0, None, None);
            self.select_only(None);
            self.sync_project();
        }
    }

    /// Leave open compounds until `depth` are left open (0 = the project); each one left renders
    /// again with its edits.
    pub fn leave_compound_to(&mut self, depth: usize) {
        self.commit_live();
        self.stop_playback();
        {
            let mut d = self.doc.lock().unwrap_or_else(|e| e.into_inner());
            while d.project().open.len() > depth && d.leave() {}
        }
        self.sync_project();
    }

    fn view_level(&self) -> Level {
        Level {
            playhead: self.playhead,
            scroll: self.timeline.scroll,
            pps: self.timeline.pps,
            selected: self.selected,
            sel_extra: self.sel_extra.clone(),
            range: (self.range_in, self.range_out),
        }
    }

    /// After every project change: one saved view per open level. Leaving (also by undo) brings
    /// the outer view back; entering by undo or redo keeps the outer view to come back to.
    pub(crate) fn sync_levels(&mut self) {
        let open = self.project.open.len();
        if self.compounds.levels.len() < open {
            let l = self.view_level();
            self.compounds.levels.resize_with(open, || Level { sel_extra: l.sel_extra.clone(), ..l });
            self.select_only(None);
        }
        while self.compounds.levels.len() > open {
            let l = self.compounds.levels.pop().expect("longer than open");
            (self.playhead, self.timeline.scroll, self.timeline.pps) = (l.playhead, l.scroll, l.pps);
            (self.range_in, self.range_out) = l.range;
            self.selected = l.selected.filter(|c| self.project.find_clip(*c).is_some());
            self.sel_extra = l.sel_extra.into_iter().filter(|c| self.project.find_clip(*c).is_some()).collect();
        }
    }

    /// Above the timeline while inside: „Project › Scene 3“; a click leaves up to that level.
    pub fn compound_crumbs(&mut self, ui: &mut egui::Ui) {
        let names = self.compound_names();
        if names.is_empty() {
            return;
        }
        let mut to = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(egui::RichText::new(theme::icon::STACK).color(theme::TEXT_DIM()));
            if ui.add(theme::ghost("Project")).clicked() {
                to = Some(0);
            }
            for (i, n) in names.iter().enumerate() {
                ui.label(egui::RichText::new("›").color(theme::TEXT_DIM()));
                if i + 1 == names.len() {
                    ui.label(egui::RichText::new(n).strong().color(theme::TEXT()));
                } else if ui.add(egui::Button::new(egui::RichText::new(n).size(theme::FS_UI)).frame(false)).clicked() {
                    to = Some(i + 1);
                }
            }
        });
        if let Some(d) = to {
            self.leave_compound_to(d);
        }
    }

    /// What a tool for the whole video works on: the project with every compound closed, and the
    /// project level's playhead and In/Out (inside a compound those wait in the saved view).
    pub fn root_view(&self) -> (Cow<'_, Project>, Time, Option<(Time, Time)>) {
        match self.compounds.levels.first().filter(|_| !self.project.open.is_empty()) {
            Some(l) => (self.project.closed(), l.playhead, l.range.0.zip(l.range.1)),
            None => (Cow::Borrowed(&self.project), self.playhead, self.range_in.zip(self.range_out)),
        }
    }

    /// The export dialog: always the whole project with its own In/Out, also from inside a compound
    pub fn open_export(&mut self) {
        let (whole, _, range) = self.root_view();
        let whole = whole.into_owned();
        self.export.open_for(&whole, self.project_path.as_deref(), self.revision, range);
    }

    /// Every render file the open project refers to (main timeline, compounds, open levels)
    fn renders_in_use(&self) -> HashSet<PathBuf> {
        self.project.media.iter().filter(|m| cl_core::is_compound_path(&m.path)).map(|m| m.path.clone()).collect()
    }

    /// Settings: remove every render the open project does not use (others render again when needed)
    pub fn clear_unused_renders(&mut self) -> u64 {
        self.compounds.size = None;
        evict(cl_core::compound_dir(), 0, &self.renders_in_use())
    }

    fn stop_compound_render(&mut self) {
        if let Some((key, _)) = self.compounds.running.take() {
            if let Some(t) = self.tasks.running(&key) {
                t.cancel();
            }
            self.tasks.retire(&key);
        }
    }

    /// Every frame: stop a render nobody wants any more, start the next missing one. Only for the
    /// project in the editor (on the start page the closed project renders nothing).
    pub fn tick_compounds(&mut self, ctx: &egui::Context) {
        if self.screen != crate::app::Screen::Editor {
            self.stop_compound_render();
            return;
        }
        if self.project.sequences.is_empty() && self.compounds.running.is_none() {
            return;
        }
        // compounds a clip shows: a deleted or replaced one renders no longer
        let used: HashSet<PathBuf> = self.project.used_compounds(None).iter().filter_map(|m| self.project.media(*m)).map(|m| m.path.clone()).collect();
        if let Some((key, path)) = &self.compounds.running {
            match self.tasks.running(key) {
                Some(_) if !used.contains(path) => self.stop_compound_render(),
                Some(_) => return,
                // finished (its result came through `compound_done`) or cancelled
                None => self.compounds.running = None,
            }
        }
        let present = |p: &std::path::Path| self.presence.get(p) || self.compounds.failed.contains(p);
        let Some(media) = cl_export::missing_compounds(&self.project, &present, None).into_iter().next() else { return };
        let Some(m) = self.project.media(media) else { return };
        let (path, secs) = (m.path.clone(), m.duration.as_secs_f64());
        let key = format!("compound:{}", path.display());
        let (p, fonts) = (self.project.clone(), self.font_files());
        let target = path.clone();
        self.tasks.spawn(ctx, key.clone(), "Rendering compound clip", move |progress, cancel| {
            let t0 = std::time::Instant::now();
            let resolver = move |fam: Option<&str>| fam.and_then(|f| fonts.get(f).cloned());
            let r = cl_export::render_compound(&p, media, &resolver, cancel, progress, Some(crate::proxy::pause_now));
            let r = crate::applog::outcome("compound", &format!("render of {secs:.1} s"), t0, r);
            // stopped on purpose (edited, undone, another project): no result, no message
            if cancel.load(std::sync::atomic::Ordering::Relaxed) || matches!(r, Err(cl_export::ExportError::Cancelled)) {
                return TaskDone::Failed(String::new());
            }
            let r = r.map_err(|e| e.to_string());
            TaskDone::Run(Box::new(move |app: &mut App| app.compound_done(target, media, r)))
        });
        self.compounds.running = Some((key, path));
    }

    /// A render ended: show it (frames, thumbnails, sound) or say why it failed, once.
    fn compound_done(&mut self, path: PathBuf, media: MediaId, r: Result<(), String>) {
        match r {
            Ok(()) => {
                // the render this one replaces goes, unless the project still refers to it; the
                // shared folder stays below its cap (undo after that simply renders again)
                let keep = self.renders_in_use();
                if let Some(old) = self.compounds.shown.insert(media, path.clone()).filter(|o| *o != path && !keep.contains(o)) {
                    let _ = std::fs::remove_file(old);
                }
                evict(cl_core::compound_dir(), CACHE_CAP, &keep);
                // its thumbnails and waveform showed the old render until now
                for m in self.project.media.iter().filter(|m| m.path == path) {
                    self.thumbs.remove(&m.id);
                    // also when this render was found done (a stale file check asked again)
                    self.thumb_requested.retain(|r| r.0 != m.id);
                    self.waves.retain(|k, _| k.0 != m.id);
                }
                self.presence.set(path, true);
                self.request_media_previews();
                self.invalidate_preview();
                if self.playing {
                    // its sound joins the running mix
                    self.core.edit(true, self.core_now());
                }
            }
            // once per file name: not tried again until the content changes (a full disk, a
            // missing file inside); the export tries again and says why
            Err(e) => {
                self.compounds.failed.insert(path);
                self.toast_err(format!("Compound clip could not be rendered: {e}"));
            }
        }
    }

    /// Timeline: a compound whose render is not there yet is hatched, with the progress line of
    /// its render at the bottom edge.
    pub fn compound_line(&self, p: &egui::Painter, c: &Clip, r: egui::Rect) {
        let ClipContent::Media { media, .. } = c.content else { return };
        let Some(m) = self.project.media(media).filter(|m| self.project.compound_of(m.id).is_some()) else { return };
        if self.presence.get(&m.path) {
            return;
        }
        let body = r.shrink2(egui::vec2(0.0, 1.0));
        let hatch = p.with_clip_rect(body.intersect(p.clip_rect()));
        let mut x = body.left() - body.height();
        while x < body.right() {
            hatch.line_segment([egui::pos2(x, body.bottom()), egui::pos2(x + body.height(), body.top())], egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(28)));
            x += 7.0;
        }
        let progress = self.compounds.running.as_ref().filter(|(_, p)| *p == m.path).and_then(|(k, _)| self.tasks.running(k)).map_or(0.0, |t| t.progress());
        let line = egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - 2.0), r.max);
        p.rect_filled(line, 0.0, theme::ACCENT().gamma_multiply(0.25));
        p.rect_filled(egui::Rect::from_min_max(line.min, egui::pos2(line.left() + line.width() * progress, line.bottom())), 0.0, theme::ACCENT());
    }
}

#[cfg(test)]
mod tests {
    use cl_core::*;
    use std::collections::HashMap;

    fn s(x: f64) -> Time {
        Time::from_secs_f64(x)
    }

    /// 320×180: texts on two tracks (0–1 s and 0.5–1.5 s)
    fn project() -> Project {
        let mut p = Project::new("C");
        (p.settings.width, p.settings.height) = (320, 180);
        for (at, txt) in [(0.0, "A"), (0.5, "B")] {
            let mut t = Track::new(TrackKind::Text);
            t.clips.push(Clip::new(ClipContent::Text(TextStyle { text: txt.into(), size: 30.0, ..Default::default() }), s(at), s(1.0)));
            p.timeline.tracks.push(t);
        }
        p
    }

    fn ids(p: &Project) -> Vec<ClipId> {
        p.timeline.tracks.iter().flat_map(|t| &t.clips).map(|c| c.id).collect()
    }

    fn steps(app: &crate::app::App) -> usize {
        app.doc.lock().unwrap().undo_entries().len()
    }

    #[test]
    fn menu_creates_and_dissolves_in_one_step_each() {
        let mut app = crate::saving::tests::test_app();
        assert_eq!(app.key_of("compound"), "Alt+G");
        app.set_doc(project());
        let clips = ids(&app.project);
        app.select_only(Some(clips[0]));
        app.toggle_select(clips[1]);
        app.create_compound();
        assert_eq!(steps(&app), 1);
        let id = app.selected.unwrap();
        assert_eq!(app.project.find_clip(id).unwrap().1.label(&app.project), "Compound 1");
        assert!(crate::contents::clip_title(app.project.find_clip(id).unwrap().1, &app.project).ends_with("Compound 1"));
        // the next one gets the next number
        app.select_only(Some(id));
        app.create_compound();
        let outer = app.selected.unwrap();
        assert_eq!(app.project.find_clip(outer).unwrap().1.label(&app.project), "Compound 2");
        app.undo();
        app.sync_project();
        // dissolving a compound with its own look: one step and a message
        app.apply(EditOp::SetOpacity { clip: id, opacity: 0.5 });
        let before = steps(&app);
        app.select_only(Some(id));
        app.dissolve_compounds();
        assert_eq!(steps(&app), before + 1);
        assert!(app.project.sequences.is_empty());
        assert_eq!(ids(&app.project).len(), 2);
        assert!(app.toasts.iter().any(|t| t.0.contains("own speed, effects and look")));
    }

    /// A render not made yet (new machine, cleared cache) is neither "missing media" nor asked for.
    #[test]
    fn missing_render_is_not_missing_media() {
        let mut app = crate::saving::tests::test_app();
        let mut d = Document::new(project());
        let clips = ids(d.project());
        d.apply(EditOp::CreateCompound { clips, name: "C".into() }, OpSource::Ui).unwrap();
        let p = d.project().clone();
        let path = p.media[0].path.clone();
        assert!(is_compound_path(&path));
        assert!(!crate::loading::Presence::default().get(&path), "unknown render counts as absent");
        let done = crate::loading::Loaded { project: p, present: HashMap::from([(path.clone(), false)]), fonts: Default::default(), gone: Vec::new() };
        let file = app.dir().join("c.cutline");
        app.apply_loaded(&file, done, None);
        assert!(!app.missing_open, "no relink dialog for a render");
        assert!(!app.presence.get(&path));
    }

    /// The background renders a missing compound, marks it present, and stops a render whose
    /// content is no longer wanted.
    #[test]
    fn background_renders_and_stops_unwanted() {
        if !cl_media::test_tools() {
            return;
        }
        let ctx = eframe::egui::Context::default();
        let mut app = crate::saving::tests::test_app_with(ctx.clone());
        app.set_doc(project());
        app.screen = crate::app::Screen::Editor;
        let clips = ids(&app.project);
        app.select_only(Some(clips[0]));
        app.toggle_select(clips[1]);
        app.create_compound();
        let path = app.project.media[0].path.clone();
        let _ = std::fs::remove_file(&path);
        app.tick_compounds(&ctx);
        assert!(app.tasks.running(&format!("compound:{}", path.display())).is_some());
        let t0 = std::time::Instant::now();
        while !app.presence.get(&path) {
            assert!(t0.elapsed().as_secs() < 60, "render did not finish");
            for (_, d) in app.tasks.poll() {
                if let crate::tasks::TaskDone::Run(f) = d {
                    f(&mut app);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(path.is_file());
        // a cleared cache renders again; undoing the compound stops that render
        // Windows: the thumbnail/waveform FFmpeg started by `compound_done` may still hold the file
        let t0 = std::time::Instant::now();
        while let Err(e) = std::fs::remove_file(&path) {
            assert!(t0.elapsed().as_secs() < 10, "cache file stays locked: {e}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        app.presence.set(path.clone(), false);
        app.tick_compounds(&ctx);
        let key = format!("compound:{}", path.display());
        assert!(app.tasks.running(&key).is_some());
        app.undo();
        app.sync_project();
        app.tick_compounds(&ctx);
        assert!(app.tasks.running(&key).is_none(), "cancelled");
        assert!(app.tasks.list.iter().filter(|t| t.key.starts_with("compound:")).all(|t| t.key.ends_with(":canceled")));
    }

    /// Open, edit with a Quick Action and captions inside, leave by the crumb's way: only the
    /// sequence changed, the view of the project comes back; export, save and backup see the whole.
    #[test]
    fn inside_edits_change_only_the_sequence_and_saving_sees_all() {
        let mut app = crate::saving::tests::test_app();
        let mut p = project();
        // a clip at the root that is not part of the compound
        let mut t = Track::new(TrackKind::Text);
        t.clips.push(Clip::new(ClipContent::Text(TextStyle::default()), s(5.0), s(1.0)));
        p.timeline.tracks.push(t);
        app.set_doc(p);
        let clips = ids(&app.project);
        app.select_only(Some(clips[0]));
        app.toggle_select(clips[1]);
        app.create_compound();
        let id = app.selected.unwrap();
        app.playhead = s(5.5);
        let root = app.project.timeline.clone();
        let render = app.project.media[0].path.clone();
        app.open_compound(id);
        assert_eq!(app.compound_names(), ["Compound 1"]);
        assert_eq!((app.playhead, app.selected), (Time::ZERO, None));
        assert_eq!(steps(&app), 1, "opening is no step");
        // Quick Action (punch-in) on an inner clip
        let inner = app.project.timeline.tracks[0].clips[0].id;
        app.select_only(Some(inner));
        app.tool_punch_in(1.3, 1.0);
        assert!(!app.project.find_clip(inner).unwrap().1.keyframes.0.is_empty());
        // captions inside go on a caption track of the sequence
        let seg = cl_analyze::asr::Segment { start: 0.1, end: 0.6, text: "hi".into(), words: Vec::new() };
        assert_eq!(app.add_caption_segments(&[seg], Time::ZERO), 1);
        // export, save and backup take the whole project
        let whole = app.project.closed();
        assert!(whole.open.is_empty() && whole.duration() == s(6.0), "{:?}", whole.duration());
        let file = app.dir().join("inside.cutline");
        app.project_path = Some(file.clone());
        assert!(app.write_project(&file));
        app.backup_now(&file);
        assert!(app.flush_before_leaving());
        let t0 = std::time::Instant::now();
        while (!file.is_file() || crate::project_tools::list_backups(&file).is_empty()) && t0.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let closed = app.project.closed().into_owned();
        for f in [file.clone(), crate::project_tools::list_backups(&file)[0].0.clone()] {
            assert_eq!(Project::from_json(&std::fs::read_to_string(&f).unwrap()).unwrap(), closed, "{}", f.display());
        }
        app.leave_compound_to(0);
        assert!(app.project.open.is_empty());
        assert_eq!(app.playhead, s(5.5), "the project's view is back");
        // the root kept its clips; the compound's render name changed with the edits inside
        assert_eq!(app.project.timeline, root);
        assert_ne!(app.project.media[0].path, render);
        let seq = &app.project.sequences[0];
        assert!(seq.timeline.tracks.iter().any(|t| t.name.is_some()), "caption track inside");
        assert!(!app.project.timeline.tracks.iter().any(|t| t.name.is_some()), "none outside");
    }

    #[test]
    fn archive_leaves_renders_behind() {
        let mut d = Document::new(project());
        let clips = ids(d.project());
        d.apply(EditOp::CreateCompound { clips, name: "C".into() }, OpSource::Ui).unwrap();
        let p = d.project().clone();
        let path = p.media[0].path.clone();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"render").unwrap();
        let dest = tempfile::tempdir().unwrap();
        let dir = crate::project_tools::archive(&p, &[], dest.path()).unwrap();
        assert_eq!(std::fs::read_dir(dir.join("Media")).unwrap().count(), 0);
        let back = Project::from_json(&std::fs::read_to_string(dir.join("C.cutline")).unwrap()).unwrap();
        assert_eq!(back.media[0].path, path, "named by its content where it is opened");
    }

    fn poll(app: &mut crate::app::App) {
        for (_, d) in app.tasks.poll() {
            match d {
                crate::tasks::TaskDone::Run(f) => f(app),
                crate::tasks::TaskDone::Failed(e) => app.toast_err(e),
                _ => {}
            }
        }
    }

    /// Bugs (review of 0.27.0): a closed project (start page) kept rendering, and a render stopped
    /// because another project opened showed the error "Result discarded …".
    #[test]
    fn renders_stop_on_the_start_page_and_quietly_for_another_project() {
        if !cl_media::test_tools() {
            return;
        }
        let ctx = eframe::egui::Context::default();
        let mut app = crate::saving::tests::test_app_with(ctx.clone());
        let mut p = project();
        // long enough to still run when it is stopped
        p.timeline.tracks[0].clips[0].duration = s(600.0);
        app.set_doc(p);
        app.screen = crate::app::Screen::Editor;
        let clips = ids(&app.project);
        app.select_only(Some(clips[0]));
        app.create_compound();
        let path = app.project.media[0].path.clone();
        let _ = std::fs::remove_file(&path);
        let key = format!("compound:{}", path.display());
        app.screen = crate::app::Screen::Home;
        app.tick_compounds(&ctx);
        assert!(app.tasks.running(&key).is_none(), "nothing renders for a closed project");
        app.screen = crate::app::Screen::Editor;
        app.tick_compounds(&ctx);
        assert!(app.tasks.running(&key).is_some());
        app.screen = crate::app::Screen::Home;
        app.tick_compounds(&ctx);
        assert!(app.tasks.running(&key).is_none(), "leaving the editor stops it");
        // a render running while another project opens
        app.screen = crate::app::Screen::Editor;
        app.tick_compounds(&ctx);
        assert!(app.tasks.running(&key).is_some());
        app.set_doc(Project::new("Other"));
        app.tick_compounds(&ctx);
        let t0 = std::time::Instant::now();
        while app.tasks.list.iter().any(|t| t.key.starts_with("compound:")) {
            assert!(t0.elapsed().as_secs() < 60, "render did not stop");
            poll(&mut app);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        poll(&mut app);
        assert!(app.toasts.iter().all(|t| !t.0.contains("discarded")), "{:?}", app.toasts.iter().map(|t| &t.0).collect::<Vec<_>>());
        assert!(!path.is_file());
    }

    /// Review of 0.27.0 (cache growth): once a newer render of a compound is done, the one it
    /// replaces goes, unless the project still refers to it.
    #[test]
    fn a_replaced_render_is_removed() {
        let mut app = crate::saving::tests::test_app();
        app.set_doc(project());
        let clips = ids(&app.project);
        app.select_only(Some(clips[0]));
        app.create_compound();
        let id = app.selected.unwrap();
        let media = app.project.media[0].id;
        let old = app.project.media[0].path.clone();
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, b"old").unwrap();
        app.compound_done(old.clone(), media, Ok(()));
        // an edit inside: a new name, rendered
        app.open_compound(id);
        let inner = app.project.timeline.tracks[0].clips[0].id;
        app.apply(EditOp::SetOpacity { clip: inner, opacity: 0.4 });
        app.leave_compound_to(0);
        let new = app.project.media[0].path.clone();
        assert_ne!(new, old);
        std::fs::write(&new, b"new").unwrap();
        app.compound_done(new.clone(), media, Ok(()));
        assert!(!old.is_file() && new.is_file());
        // a render the project still uses stays (after undo the old name is back)
        app.undo();
        app.sync_project();
        app.leave_compound_to(0);
        assert_eq!(app.project.media[0].path, old);
        std::fs::write(&old, b"old").unwrap();
        app.compound_done(old.clone(), media, Ok(()));
        assert!(old.is_file() && !new.is_file(), "the newer one is the replaced one now");
        let _ = std::fs::remove_file(&old);
    }

    /// The shared renders folder: above the cap the oldest unused files go; renders the open
    /// project uses and part files being written stay.
    #[test]
    fn eviction_keeps_what_is_used_and_removes_the_oldest_first() {
        let d = tempfile::tempdir().unwrap();
        let f = |n: &str, age: u64| {
            let p = d.path().join(n);
            std::fs::write(&p, vec![0u8; 100]).unwrap();
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
            p
        };
        let (oldest, used, writing, newer, newest) = (f("a.mov", 500), f("b.mov", 400), f("c.7.part.mov", 300), f("d.mov", 200), f("e.mov", 100));
        let keep = std::collections::HashSet::from([used.clone()]);
        assert_eq!(super::evict(d.path(), 300, &keep), 200);
        assert!(!oldest.is_file() && !newer.is_file(), "the two oldest unused ones");
        assert!(used.is_file() && writing.is_file() && newest.is_file());
        // cap 0 ("Remove unused" in Settings): all but the used one and the one being written
        assert_eq!(super::evict(d.path(), 0, &keep), 100);
        assert!(used.is_file() && writing.is_file() && !newest.is_file());
    }

    /// Bug (review of 0.27.0): "Recap" copied compound clips without their content.
    #[test]
    fn recap_takes_compound_content_along() {
        let mut app = crate::saving::tests::test_app();
        app.set_doc(project());
        let clips = ids(&app.project);
        app.select_only(Some(clips[0]));
        app.create_compound();
        let m = cl_core::Marker { id: 1, at: s(0.5), duration: Time::ZERO, name: String::new(), note: String::new(), color: 0 };
        app.apply(EditOp::SetMarkers { markers: vec![m] });
        app.tool_recap();
        let p = &app.project;
        let c = p.timeline.tracks.iter().flat_map(|t| &t.clips).find(|c| matches!(c.content, ClipContent::Media { .. })).expect("the compound in the recap");
        let ClipContent::Media { media, .. } = c.content else { panic!() };
        assert!(p.compound_of(media).is_some());
    }
}
