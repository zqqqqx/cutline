//! Start page: all projects as tiles or a list, create new, open, rename,
//! duplicate, show in Explorer and delete (into the Cutline trash).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cl_core::{Project, Time};
use eframe::egui::{self, pos2, vec2, Color32, Rect, RichText, Sense, Stroke};

use crate::app::App;
use crate::paths;
use crate::theme::{self, icon};

#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub duration: Time,
    pub clips: usize,
    pub size: (u32, u32),
    pub modified: SystemTime,
}

#[derive(Default)]
pub struct HomeState {
    pub entries: Vec<Entry>,
    scanned: bool,
    /// running re-read of the project list (background)
    scan_rx: Option<std::sync::mpsc::Receiver<Vec<Entry>>>,
    cache: ScanCache,
    pub search: String,
    pub list_view: bool,
    rename: Option<(PathBuf, String)>,
    confirm_delete: Option<PathBuf>,
    thumbs: HashMap<PathBuf, Option<egui::TextureHandle>>,
    dirty: HashSet<PathBuf>,
}

pub const THUMB_W: u32 = 384;
pub const THUMB_H: u32 = 216;

/// Cover image of a project (raw RGBA data 384×216 in the data folder).
pub fn thumb_path(project: &Path) -> PathBuf {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    project.hash(&mut h);
    paths::data_dir()
        .join("thumbs")
        .join(format!("{:016x}.rgba", h.finish()))
}

/// Free file name for a duplicated project: `<name> (Copy).cutline`, then `(Copy 2)` …, in the interface language
/// Special characters in the name (`/`, `:`, `?` …) are replaced.
fn copy_path(dir: &Path, name: &str) -> PathBuf {
    let base = paths::safe_name(name);
    let copy = crate::tr("Copy~noun");
    let mut out = dir.join(format!("{base} ({copy}).cutline"));
    let mut n = 2;
    while out.exists() {
        out = dir.join(format!("{base} ({copy} {n}).cutline"));
        n += 1;
    }
    out
}

#[cfg(test)]
#[test]
fn copy_name_survives_special_characters() {
    let dir = tempfile::tempdir().unwrap();
    let p = copy_path(dir.path(), "Urlaub: Tag 1/2?");
    assert_eq!(p.parent(), Some(dir.path()));
    std::fs::write(&p, "{}").unwrap();
    let q = copy_path(dir.path(), "Urlaub: Tag 1/2?");
    assert_ne!(p, q);
    std::fs::write(&q, "{}").unwrap();
}

/// Show a file/folder in Explorer (the file is selected).
///
/// Explorer only understands `/select,"C:\path with spaces\file"` in exactly this form:
/// with backslashes and quotes only around the path. The usual argument quoting
/// (`"/select,C:\…"`) makes it open „Dokumente“ instead.
pub fn reveal(p: &Path) {
    let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    // missing file: show the nearest existing folder
    let target = if p.exists() {
        p.clone()
    } else {
        p.ancestors()
            .find(|a| a.is_dir())
            .map(Path::to_path_buf)
            .unwrap_or(p.clone())
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let win = target.display().to_string().replace('/', "\\");
        let arg = if target.is_file() {
            format!("/select,\"{win}\"")
        } else {
            format!("\"{win}\"")
        };
        let _ = std::process::Command::new("explorer").raw_arg(arg).spawn();
    }
    #[cfg(not(windows))]
    {
        let dir = if target.is_file() {
            target.parent().unwrap_or(&target).to_path_buf()
        } else {
            target
        };
        let _ = std::process::Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        })
        .arg(dir)
        .spawn();
    }
}

/// Free name "Project N".
pub fn next_project_name() -> String {
    let dir = paths::projects_dir();
    (1..)
        .map(|n| crate::tr(format!("Project {n}")))
        .find(|n| !dir.join(format!("{n}.cutline")).exists())
        .unwrap_or_else(|| crate::tr("Project"))
}

pub fn ago(t: SystemTime) -> String {
    let s = SystemTime::now()
        .duration_since(t)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    match s {
        0..=59 => crate::tr("just now"),
        60..=3599 => crate::tr(format!("{} min ago", s / 60)),
        3600..=86399 => crate::tr(format!("{} h ago", s / 3600)),
        86400..=172799 => crate::tr("yesterday"),
        _ => crate::tr(format!("{} days ago", s / 86400)),
    }
}

impl HomeState {
    pub fn refresh(&mut self) {
        self.scanned = false;
        self.dirty.extend(self.thumbs.keys().cloned());
    }

    pub fn thumb_ready(&mut self, out: &Path) {
        if let Some(p) = self.thumbs.keys().find(|p| thumb_path(p) == out).cloned() {
            self.dirty.insert(p);
        }
    }

    /// Re-read the project list in the background (the start page stays usable; the old list stays
    /// until the new one is there). Unchanged files come from the cache.
    fn start_scan(&mut self, recent: Vec<PathBuf>, ctx: &egui::Context) {
        self.scanned = true;
        let (tx, rx) = std::sync::mpsc::channel();
        let (cache, c) = (self.cache.clone(), ctx.clone());
        std::thread::Builder::new()
            .name("cl-home-scan".into())
            .spawn(move || {
                let _ = tx.send(scan_projects(&paths::projects_dir(), &recent, &cache));
                c.request_repaint();
            })
            .expect("project list");
        self.scan_rx = Some(rx);
    }

    fn poll_scan(&mut self) {
        if let Some(Ok(e)) = self.scan_rx.as_ref().map(|r| r.try_recv()) {
            self.entries = e;
            self.scan_rx = None;
        }
    }

    fn thumb(&mut self, ctx: &egui::Context, p: &Path) -> Option<egui::TextureId> {
        let need = !self.thumbs.contains_key(p) || self.dirty.remove(p);
        if need {
            let tex = std::fs::read(thumb_path(p))
                .ok()
                .filter(|d| d.len() == (THUMB_W * THUMB_H * 4) as usize)
                .map(|d| {
                    let img = egui::ColorImage::from_rgba_unmultiplied(
                        [THUMB_W as usize, THUMB_H as usize],
                        &d,
                    );
                    ctx.load_texture(
                        format!("home-{}", p.display()),
                        img,
                        egui::TextureOptions::LINEAR,
                    )
                });
            self.thumbs.insert(p.to_path_buf(), tex);
        }
        self.thumbs.get(p).and_then(|t| t.as_ref().map(|t| t.id()))
    }
}

/// Cache of the project list: file → (modification time, size, entry)
type ScanCache = std::sync::Arc<std::sync::Mutex<HashMap<PathBuf, (SystemTime, u64, Entry)>>>;

/// Projects in the project folder and recently opened ones: name, length, clips, format. Only
/// what changed since last time is read (large projects otherwise cost seconds).
pub fn scan_projects(dir: &Path, recent: &[PathBuf], cache: &ScanCache) -> Vec<Entry> {
    let mut paths_: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "cutline"))
                .collect()
        })
        .unwrap_or_default();
    for r in recent {
        if r.is_file() && !paths_.contains(r) {
            paths_.push(r.clone());
        }
    }
    let mut entries: Vec<Entry> = paths_
        .into_iter()
        .filter_map(|p| {
            let meta = std::fs::metadata(&p).ok();
            let modified = meta.as_ref().and_then(|m| m.modified().ok()).unwrap_or(SystemTime::UNIX_EPOCH);
            let len = meta.map_or(0, |m| m.len());
            if let Some((t, l, e)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&p) {
                if *t == modified && *l == len {
                    return Some(e.clone());
                }
            }
            let proj = std::fs::read_to_string(&p)
                .ok()
                .and_then(|s| Project::from_json(&s).ok())?;
            let e = Entry {
                name: proj.name.clone(),
                duration: proj.duration(),
                clips: proj.timeline.tracks.iter().map(|t| t.clips.len()).sum(),
                size: (proj.settings.width, proj.settings.height),
                modified,
                path: p.clone(),
            };
            cache.lock().unwrap_or_else(|e| e.into_inner()).insert(p, (modified, len, e.clone()));
            Some(e)
        })
        .collect();
    entries.sort_by(|a, b| b.modified.cmp(&a.modified));
    entries
}

impl App {
    pub fn home_page(&mut self, ui: &mut egui::Ui) {
        if !self.home.scanned {
            let recent = self.settings.recent.clone();
            self.home.start_scan(recent, ui.ctx());
        }
        self.home.poll_scan();
        let full = ui.max_rect();
        let side = Rect::from_min_max(
            full.min + vec2(4.0, 4.0),
            pos2(full.left() + 220.0, full.bottom() - 4.0),
        );
        let main = Rect::from_min_max(
            pos2(side.right() + 4.0, full.top() + 4.0),
            full.max - vec2(4.0, 4.0),
        );
        ui.painter()
            .rect_filled(side, theme::RADIUS, theme::BG_CARD());
        ui.painter()
            .rect_filled(main, theme::RADIUS, theme::BG_CARD());

        // Sidebar
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(side.shrink(16.0)), |ui| {
            ui.horizontal(|ui| theme::wordmark(ui, 30.0));
            ui.add_space(22.0);
            if ui
                .add_sized(
                    [ui.available_width(), 34.0],
                    theme::primary(format!("{}  New project", icon::PLUS)),
                )
                .clicked()
            {
                self.new_project();
            }
            ui.add_space(6.0);
            if ui
                .add_sized(
                    [ui.available_width(), 30.0],
                    theme::secondary(format!("{}  Open project …", icon::FOLDER_OPEN)),
                )
                .clicked()
            {
                self.open_dialog();
            }
            self.home_templates(ui);
            if self.import_enabled() {
                ui.add_space(6.0);
                let r = ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    ui.add(theme::ghost(format!("{}  Import project …", icon::DOWNLOAD_SIMPLE)).min_size(vec2(0.0, 30.0)))
                });
                if r.inner
                    .on_hover_text(crate::tr("From CapCut, Final Cut Pro or DaVinci Resolve"))
                    .clicked()
                {
                    self.import.open = true;
                }
            }
            ui.add_space(18.0);
            let nav = |ui: &mut egui::Ui, g: &str, t: &str, active: bool| {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                if active {
                    ui.painter().rect_filled(r, theme::R_CARD, theme::BG_RAISED());
                } else if resp.hovered() {
                    ui.painter()
                        .rect_filled(r, theme::R_CARD, theme::overlay(10));
                }
                let col = if active {
                    theme::ACCENT()
                } else {
                    theme::TEXT_DIM()
                };
                ui.painter().text(
                    r.left_center() + vec2(10.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    crate::tr(g),
                    // icon glyph
                    egui::FontId::proportional(14.0),
                    col,
                );
                // accent only on the icon, the text stays neutral
                ui.painter().text(
                    r.left_center() + vec2(34.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    crate::tr(t),
                    egui::FontId::proportional(theme::FS_TEXT),
                    if active { theme::TEXT() } else { col },
                );
                resp.clicked()
            };
            nav(ui, icon::SQUARES_FOUR, "Projects", true);
            if nav(ui, icon::FOLDER_SIMPLE, "Project folder", false) {
                let d = paths::projects_dir();
                let _ = std::fs::create_dir_all(&d);
                reveal(&d);
            }
            if nav(ui, icon::GEAR_SIX, "Settings", false) {
                self.settings_open = true;
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.label(
                    RichText::new(crate::tr(format!(
                        "Cutline {} · Open source · MPL-2.0",
                        env!("CARGO_PKG_VERSION")
                    )))
                    .small()
                    .color(theme::TEXT_DIM()),
                );
            });
        });

        // Main area
        ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(main.shrink2(vec2(24.0, 18.0))),
            |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::tr("Projects")).size(theme::FS_PAGE).strong());
                    ui.label(
                        RichText::new(crate::tr(format!("{}", self.home.entries.len())))
                            .color(theme::TEXT_DIM()),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::icon_button(ui, icon::LIST, "List", true, self.home.list_view)
                            .clicked()
                        {
                            self.home.list_view = true;
                        }
                        if theme::icon_button(
                            ui,
                            icon::SQUARES_FOUR,
                            "Grid",
                            true,
                            !self.home.list_view,
                        )
                        .clicked()
                        {
                            self.home.list_view = false;
                        }
                        ui.add_space(8.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.home.search)
                                .hint_text(crate::tr(format!(
                                    "{}  Search projects",
                                    icon::MAGNIFYING_GLASS
                                )))
                                // text and placeholder the same size
                                .font(egui::FontId::proportional(theme::FS_TEXT))
                                .desired_width(220.0),
                        );
                    });
                });
                ui.add_space(14.0);
                let q = self.home.search.to_lowercase();
                let idx: Vec<usize> = (0..self.home.entries.len())
                    .filter(|i| {
                        q.is_empty() || self.home.entries[*i].name.to_lowercase().contains(&q)
                    })
                    .collect();
                let mut open: Option<PathBuf> = None;
                let mut action: Option<(&'static str, PathBuf)> = None;
                egui::ScrollArea::vertical()
                    .id_salt("home")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.home.list_view {
                            for i in idx {
                                let (path, name, dur, clips, size, modified) = {
                                    let e = &self.home.entries[i];
                                    (
                                        e.path.clone(),
                                        e.name.clone(),
                                        e.duration,
                                        e.clips,
                                        e.size,
                                        e.modified,
                                    )
                                };
                                let (r, resp) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 52.0),
                                    Sense::click(),
                                );
                                if resp.hovered() {
                                    ui.painter().rect_filled(r, theme::R_CARD, theme::BG_RAISED());
                                }
                                let tr =
                                    Rect::from_min_size(r.min + vec2(6.0, 6.0), vec2(71.0, 40.0));
                                let tex = self.home.thumb(ui.ctx(), &path);
                                self.paint_thumb(ui.painter(), tr, tex, &path);
                                ui.painter().text(
                                    pos2(tr.right() + 12.0, r.center().y - 8.0),
                                    egui::Align2::LEFT_CENTER,
                                    name.clone(),
                                    egui::FontId::proportional(theme::FS_TEXT),
                                    theme::TEXT(),
                                );
                                ui.painter().text(
                                    pos2(tr.right() + 12.0, r.center().y + 9.0),
                                    egui::Align2::LEFT_CENTER,
                                    format!(
                                        "{} · {} · {}×{}",
                                        fmt_dur(dur),
                                        crate::tr(crate::theme::count_text(clips, "{} clip", "{} clips")),
                                        size.0,
                                        size.1
                                    ),
                                    egui::FontId::proportional(theme::FS_HINT),
                                    theme::TEXT_DIM(),
                                );
                                ui.painter().text(
                                    r.right_center() - vec2(14.0, 0.0),
                                    egui::Align2::RIGHT_CENTER,
                                    crate::tr(ago(modified)),
                                    egui::FontId::proportional(theme::FS_HINT),
                                    theme::TEXT_DIM(),
                                );
                                if resp.clicked() {
                                    open = Some(path.clone());
                                }
                                resp.context_menu(|ui| project_menu(ui, &path, &mut action));
                            }
                        } else {
                            // „New project“ tile + projects
                            let n = idx.len() + 1;
                            let gap = 16.0;
                            let avail = ui.available_width();
                            let cols = ((avail + gap) / (210.0 + gap)).floor().max(1.0) as usize;
                            let w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor();
                            let th = (w * 9.0 / 16.0).round();
                            let h = th + 46.0;
                            for row in 0..n.div_ceil(cols) {
                                let (rr, _) =
                                    ui.allocate_exact_size(vec2(avail, h), Sense::hover());
                                for col in 0..cols {
                                    let k = row * cols + col;
                                    if k >= n {
                                        break;
                                    }
                                    let r = Rect::from_min_size(
                                        pos2(rr.left() + col as f32 * (w + gap), rr.top()),
                                        vec2(w, h),
                                    );
                                    let thumb_r = Rect::from_min_size(r.min, vec2(w, th));
                                    if k == 0 {
                                        let resp = ui.interact(
                                            thumb_r,
                                            ui.id().with("new-proj"),
                                            Sense::click(),
                                        );
                                        let hov = resp.hovered();
                                        ui.painter().rect_filled(
                                            thumb_r,
                                            theme::R_CARD,
                                            if hov {
                                                theme::BG_HOVER()
                                            } else {
                                                theme::BG_RAISED()
                                            },
                                        );
                                        ui.painter().rect_stroke(
                                            thumb_r,
                                            theme::R_CARD,
                                            Stroke::new(
                                                1.0_f32,
                                                // no idle frame (the area already stands out)
                                                if hov {
                                                    Color32::from_white_alpha(120)
                                                } else {
                                                    Color32::TRANSPARENT
                                                },
                                            ),
                                            egui::StrokeKind::Inside,
                                        );
                                        ui.painter().circle_filled(
                                            thumb_r.center() - vec2(0.0, 10.0),
                                            18.0,
                                            theme::ACCENT(),
                                        );
                                        ui.painter().text(
                                            thumb_r.center() - vec2(0.0, 10.0),
                                            egui::Align2::CENTER_CENTER,
                                            icon::PLUS,
                                            // icon glyph
                                            egui::FontId::proportional(18.0),
                                            theme::ACCENT_INK(),
                                        );
                                        ui.painter().text(
                                            thumb_r.center() + vec2(0.0, 24.0),
                                            egui::Align2::CENTER_CENTER,
                                            crate::tr("New project"),
                                            egui::FontId::proportional(theme::FS_TEXT),
                                            theme::TEXT(),
                                        );
                                        ui.painter().text(
                                            pos2(r.left() + 2.0, thumb_r.bottom() + 14.0),
                                            egui::Align2::LEFT_CENTER,
                                            crate::tr("Or drop files here"),
                                            egui::FontId::proportional(theme::FS_HINT),
                                            theme::TEXT_DIM(),
                                        );
                                        if resp.clicked() {
                                            self.new_project();
                                        }
                                        continue;
                                    }
                                    let i = idx[k - 1];
                                    let (path, name, dur, modified) = {
                                        let e = &self.home.entries[i];
                                        (e.path.clone(), e.name.clone(), e.duration, e.modified)
                                    };
                                    let resp = ui.interact(
                                        r,
                                        ui.id().with(("proj", &path)),
                                        Sense::click(),
                                    );
                                    let tex = self.home.thumb(ui.ctx(), &path);
                                    self.paint_thumb(ui.painter(), thumb_r, tex, &path);
                                    if resp.hovered() {
                                        ui.painter().rect_stroke(
                                            thumb_r,
                                            theme::R_CARD,
                                            Stroke::new(1.5_f32, theme::ACCENT()),
                                            egui::StrokeKind::Inside,
                                        );
                                    }
                                    let badge = ui.painter().layout_no_wrap(
                                        fmt_dur(dur),
                                        egui::FontId::proportional(theme::FS_HINT),
                                        Color32::WHITE,
                                    );
                                    let br = Rect::from_min_size(
                                        thumb_r.right_bottom() - badge.size() - vec2(12.0, 9.0),
                                        badge.size() + vec2(6.0, 2.0),
                                    );
                                    ui.painter().rect_filled(
                                        br,
                                        theme::R_CTRL,
                                        Color32::from_black_alpha(170),
                                    );
                                    ui.painter().galley(
                                        br.min + vec2(3.0, 1.0),
                                        badge,
                                        Color32::WHITE,
                                    );
                                    let np = ui.painter().with_clip_rect(Rect::from_min_max(
                                        pos2(r.left(), thumb_r.bottom()),
                                        pos2(r.right() - 26.0, r.bottom()),
                                    ));
                                    let font = egui::FontId::proportional(theme::FS_TEXT);
                                    np.text(
                                        pos2(r.left() + 2.0, thumb_r.bottom() + 14.0),
                                        egui::Align2::LEFT_CENTER,
                                        theme::elide(&name, r.width() - 30.0, |s| theme::text_width(ui.ctx(), s, font.clone())),
                                        font,
                                        theme::TEXT(),
                                    );
                                    np.text(
                                        pos2(r.left() + 2.0, thumb_r.bottom() + 31.0),
                                        egui::Align2::LEFT_CENTER,
                                        crate::tr(ago(modified)),
                                        egui::FontId::proportional(theme::FS_HINT),
                                        theme::TEXT_DIM(),
                                    );
                                    // ⋯ menu
                                    let mr = Rect::from_center_size(
                                        pos2(r.right() - 12.0, thumb_r.bottom() + 16.0),
                                        vec2(22.0, 22.0),
                                    );
                                    let mresp = ui.interact(
                                        mr,
                                        ui.id().with(("pmenu", &path)),
                                        Sense::click(),
                                    );
                                    if resp.hovered() || mresp.hovered() {
                                        ui.painter().text(
                                            mr.center(),
                                            egui::Align2::CENTER_CENTER,
                                            icon::DOTS_THREE,
                                            // icon glyph
                                            egui::FontId::proportional(16.0),
                                            theme::TEXT(),
                                        );
                                    }
                                    let pid = ui.make_persistent_id(("pmenu-pop", &path));
                                    if mresp.clicked() {
                                        ui.memory_mut(|m| m.toggle_popup(pid));
                                    } else if resp.clicked() {
                                        open = Some(path.clone());
                                    }
                                    egui::popup_below_widget(
                                        ui,
                                        pid,
                                        &mresp,
                                        egui::PopupCloseBehavior::CloseOnClick,
                                        |ui| {
                                            ui.set_min_width(180.0);
                                            project_menu(ui, &path, &mut action);
                                        },
                                    );
                                    resp.context_menu(|ui| project_menu(ui, &path, &mut action));
                                }
                                ui.add_space(gap);
                            }
                            if idx.is_empty() && !q.is_empty() {
                                theme::empty_state(ui, icon::MAGNIFYING_GLASS, "No projects found", "");
                            }
                        }
                    });
                if let Some(p) = open {
                    self.open_project(&p);
                }
                if let Some((a, p)) = action {
                    match a {
                        "open" => self.open_project(&p),
                        "rename" => {
                            let name = self
                                .home
                                .entries
                                .iter()
                                .find(|e| e.path == p)
                                .map(|e| e.name.clone())
                                .unwrap_or_default();
                            self.home.rename = Some((p, name));
                        }
                        "duplicate" => self.duplicate_project(&p),
                        "reveal" => reveal(&p),
                        "props" => self.props = Some(crate::props::Props::Project(p)),
                        "exports" => {
                            self.exports_for = self.home.entries.iter().find(|e| e.path == p).map(|e| crate::exports::ExportsList::new(&e.name, Some(&e.path)));
                        }
                        "delete" => self.home.confirm_delete = Some(p),
                        _ => {}
                    }
                }
            },
        );
        self.home_dialogs(ui.ctx());
    }

    /// Thumbnail of a project; one created later fades in.
    fn paint_thumb(&self, p: &egui::Painter, r: Rect, tex: Option<egui::TextureId>, path: &Path) {
        p.rect_filled(r, theme::R_CARD, theme::BG_RAISED());
        let k = crate::widgets::reveal(p.ctx(), egui::Id::new(("home-thumb", path)), tex.is_some());
        match tex {
            Some(t) => {
                p.add(
                    egui::epaint::RectShape::filled(r, theme::R_CARD, Color32::WHITE.gamma_multiply(k))
                        .with_texture(t, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))),
                );
            }
            None => {
                p.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    icon::FILM_SLATE,
                    egui::FontId::proportional(r.height() * 0.22),
                    theme::TEXT_FAINT(),
                );
            }
        }
    }

    fn duplicate_project(&mut self, p: &Path) {
        let r = std::fs::read_to_string(p)
            .map_err(|e| e.to_string())
            .and_then(|s| Project::from_json(&s).map_err(|e| e.to_string()))
            .and_then(|mut proj| {
                let dir = paths::projects_dir();
                let out = copy_path(&dir, &proj.name);
                proj.name = format!("{} ({})", proj.name, crate::tr("Copy~noun"));
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                paths::write_atomic(&out, proj.to_json()).map_err(|e| e.to_string())?;
                Ok(out)
            });
        match r {
            Ok(out) => {
                let _ = std::fs::copy(thumb_path(p), thumb_path(&out));
                self.toast("Project duplicated");
            }
            Err(e) => self.toast_err(format!("Duplicating failed: {e}")),
        }
        self.home.refresh();
    }

    fn home_dialogs(&mut self, ctx: &egui::Context) {
        if let Some((path, mut name)) = self.home.rename.take() {
            let mut keep = true;
            let mut save = false;
            let m = crate::dialog::modal(ctx, "rename").show(ctx, |ui| {
                ui.set_width(340.0);
                if crate::dialog::title(ui, "Rename project") {
                    keep = false;
                }
                let r = ui.add(
                    egui::TextEdit::singleline(&mut name)
                        .id_salt("rename-field")
                        .desired_width(f32::INFINITY),
                );
                if !r.has_focus() && !r.lost_focus() {
                    r.request_focus();
                }
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    save = true;
                }
                let (m, c) = crate::dialog::buttons(ui, theme::primary("Rename"), true);
                save |= m;
                keep &= !c;
            });
            if m.should_close() {
                keep = false;
            }
            if save && !name.trim().is_empty() {
                match rename_project(&path, name.trim()) {
                    Ok(Some(now)) if now != path => self.settings.recent.retain(|r| r != &path),
                    Ok(_) => {}
                    Err(e) => self.toast_err(e),
                }
                self.home.refresh();
            } else if keep && !save {
                self.home.rename = Some((path, name));
            }
        }
        if let Some(path) = self.home.confirm_delete.clone() {
            let mut close = false;
            let m = crate::dialog::modal(ctx, "delete").show(ctx, |ui| {
                ui.set_width(380.0);
                close |= crate::dialog::title(ui, "Delete project?");
                let name = self.home.entries.iter().find(|e| e.path == path).map(|e| e.name.clone()).unwrap_or_default();
                ui.label(crate::tr(format!("“{name}” will be moved to the Cutline trash. Your media files stay untouched.")));
                ui.label(RichText::new(paths::shown(&paths::data_dir().join(cl_core::legacy::TRASH_DIR))).small().color(theme::TEXT_DIM()));
                crate::dialog::footer(ui, |ui| {
                    if ui.add(theme::danger("Delete")).clicked() {
                        close = true;
                        // the other window would write the file again at once
                        if paths::lock_held_by_other(&paths::lock_path(&path), std::process::id()) {
                            self.toast_err(paths::OPEN_ELSEWHERE);
                            return;
                        }
                        let trash = paths::data_dir().join(cl_core::legacy::TRASH_DIR);
                        let _ = std::fs::create_dir_all(&trash);
                        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                        let fname = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                        let target = trash.join(format!("{stamp}-{fname}"));
                        if std::fs::rename(&path, &target).or_else(|_| std::fs::copy(&path, &target).and_then(|_| std::fs::remove_file(&path))).is_ok() {
                            let _ = std::fs::remove_file(thumb_path(&path));
                            self.settings.recent.retain(|r| r != &path);
                            self.settings.save();
                            self.toast("Project moved to trash");
                        }
                    }
                    if ui.add(theme::secondary("Cancel")).clicked() {
                        close = true;
                    }
                });
            });
            if close || m.should_close() {
                self.home.confirm_delete = None;
                self.home.refresh();
            }
        }
    }
}

/// Rename a project on disk: the name inside the file and, in the projects folder, the file
/// itself. `Ok(Some(path afterwards))`, `Ok(None)` for an unreadable file. Refused while
/// another window holds the lock (it would write the old file again).
fn rename_project(path: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    if paths::lock_held_by_other(&paths::lock_path(path), std::process::id()) {
        return Err(paths::OPEN_ELSEWHERE.into());
    }
    let Some(mut proj) = std::fs::read_to_string(path).ok().and_then(|s| Project::from_json(&s).ok()) else {
        return Ok(None);
    };
    let old = std::mem::replace(&mut proj.name, name.to_string());
    // an old project keeps the file as it was beside the converted one, as when it is opened
    crate::loading::convert_old_file(path, &proj)
        .and_then(|done| if done { Ok(()) } else { paths::write_atomic(path, proj.to_json()) })
        .map_err(|e| e.to_string())?;
    let mut now = path.to_path_buf();
    // rename the file in the project folder too
    if path.starts_with(paths::projects_dir()) {
        let np = path.with_file_name(format!("{}.cutline", paths::safe_name(&proj.name)));
        if !np.exists() && std::fs::rename(path, &np).is_ok() {
            let _ = std::fs::rename(thumb_path(path), thumb_path(&np));
            crate::project_tools::move_backups(path, &np);
            now = np;
        }
    }
    crate::exports::rename_project(path, &now, &old, &proj.name);
    Ok(Some(now))
}

fn project_menu(ui: &mut egui::Ui, path: &Path, action: &mut Option<(&'static str, PathBuf)>) {
    for (a, g, t) in [
        ("open", icon::FOLDER_OPEN, "Open"),
        ("rename", icon::PENCIL_SIMPLE, "Rename"),
        ("duplicate", icon::COPY_SIMPLE, "Duplicate"),
        ("reveal", icon::FOLDER_SIMPLE, "Show in Explorer"),
        ("exports", icon::EXPORT, "Exports"),
        ("props", icon::INFO, "Properties"),
        ("delete", icon::TRASH, "Delete"),
    ] {
        if ui
            .add(theme::menu_row(crate::tr(format!("{g}   {t}"))).min_width(170.0))
            .clicked()
        {
            *action = Some((a, path.to_path_buf()));
            ui.close_menu();
        }
    }
}

pub fn fmt_dur(t: Time) -> String {
    let s = t.as_secs_f64().round() as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod scan_tests {
    use super::*;

    #[test]
    fn unchanged_projects_are_not_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.cutline");
        std::fs::write(&f, Project::new("Erst").to_json()).unwrap();
        let cache = ScanCache::default();
        assert_eq!(scan_projects(dir.path(), &[], &cache)[0].name, "Erst");
        // Tamper with the cache entry: unchanged file → comes from there
        cache.lock().unwrap().get_mut(&f).unwrap().2.name = "Zwischenspeicher".into();
        assert_eq!(scan_projects(dir.path(), &[], &cache)[0].name, "Zwischenspeicher");
        // a changed file (different size) is re-read; a broken one is simply missing
        std::fs::write(&f, Project::new("Second version").to_json()).unwrap();
        std::fs::write(dir.path().join("b.cutline"), "{").unwrap();
        let e = scan_projects(dir.path(), &[], &cache);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].name, "Second version");
    }

    /// Bug: renaming on the start page ignored another window's lock (that window wrote the
    /// old file again: two projects) and rewrote an old project without its `.v6` copy.
    #[test]
    fn rename_respects_lock_and_keeps_old_version() {
        let home = crate::paths::TestHome::new();
        let f = home.path().join("x").join("Film.cutline");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        let v6 = Project::new("Film").to_json().replace(&format!("\"schema_version\": {}", cl_core::PROJECT_SCHEMA_VERSION), "\"schema_version\": 6");
        std::fs::write(&f, &v6).unwrap();
        let mut other = crate::paths::other_window_lock(&f);
        let r = rename_project(&f, "Film final");
        let _ = other.kill();
        let _ = other.wait();
        assert_eq!(r, Err(paths::OPEN_ELSEWHERE.to_string()));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), v6, "file untouched");
        // lock gone: renamed and converted, the old file stays beside it
        std::fs::remove_file(paths::lock_path(&f)).unwrap();
        assert_eq!(rename_project(&f, "Film final"), Ok(Some(f.clone())));
        assert_eq!(std::fs::read_to_string(f.with_extension("cutline.v6")).unwrap(), v6);
        let text = std::fs::read_to_string(&f).unwrap();
        assert_eq!(Project::file_version(&text), Some(cl_core::PROJECT_SCHEMA_VERSION));
        assert_eq!(Project::from_json(&text).unwrap().name, "Film final");
    }
}
