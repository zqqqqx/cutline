//! Project tools: automatic backups with restore, relinking missing media
//! (search a folder) and archiving a project (project + media + fonts).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use cl_core::{EditOp, Project};
use eframe::egui::{self, RichText};

use crate::app::App;
use crate::paths;
use crate::theme::{self, icon};

/// Interval of the automatic backups
/// This many backups are kept per project
#[cfg(test)]
const BACKUP_KEEP: usize = 30;

/// Old folder `Backups/<file name>`: shared by same-named projects. Only read now.
fn legacy_backup_dir(project: &Path) -> PathBuf {
    let stem = project
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Project".into());
    paths::data_dir().join("Backups").join(stem)
}

/// `Backups/<file name>-<hash of the full path>`: same-named projects stay separate.
pub fn backup_dir(project: &Path) -> PathBuf {
    // FNV-1a: stable across program versions (unlike `DefaultHasher`)
    let key = project.to_string_lossy().replace('\\', "/").to_lowercase();
    let h = key.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let mut d = legacy_backup_dir(project).into_os_string();
    d.push(format!("-{:08x}", h as u32));
    d.into()
}

fn backups_in(dir: &Path) -> Vec<(PathBuf, SystemTime)> {
    let mut v: Vec<(PathBuf, SystemTime)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "cutline"))
        .filter_map(|p| p.metadata().and_then(|m| m.modified()).ok().map(|t| (p, t)))
        .collect();
    v.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
    v
}

/// Backups of a project (also from the old folder), newest first.
pub fn list_backups(project: &Path) -> Vec<(PathBuf, SystemTime)> {
    let mut v = backups_in(&backup_dir(project));
    v.extend(backups_in(&legacy_backup_dir(project)));
    v.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
    v
}

/// Project file renamed or moved: take the backups along.
pub fn move_backups(old: &Path, new: &Path) {
    let (a, b) = (backup_dir(old), backup_dir(new));
    if a.is_dir() && !b.exists() {
        let _ = std::fs::rename(a, b);
    }
}

/// Write a backup and remove old ones.
pub fn write_backup(project: &Path, json: &str, keep: usize) -> std::io::Result<PathBuf> {
    let dir = backup_dir(project);
    std::fs::create_dir_all(&dir)?;
    // milliseconds (older backups: seconds), and never over an existing one: two restores in one
    // second must not overwrite the backup of the state before the first
    let mut stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    while dir.join(format!("{stamp}.cutline")).exists() {
        stamp += 1;
    }
    let p = dir.join(format!("{stamp}.cutline"));
    paths::write_atomic(&p, json)?;
    // only rotate in our own folder: the old one can contain other projects' backups.
    // Only plain backups (digits only): rescued `unsaved-…`/`exit-…` states are never removed.
    let plain = |p: &Path| p.file_stem().is_some_and(|s| s.to_string_lossy().bytes().all(|b| b.is_ascii_digit()));
    for (old, _) in backups_in(&dir).into_iter().filter(|(p, _)| plain(p)).skip(keep.max(1)) {
        let _ = std::fs::remove_file(old);
    }
    Ok(p)
}

/// Search files recursively by name (for missing media).
pub fn find_by_name(root: &Path, names: &[String], depth: usize) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let Ok(rd) = std::fs::read_dir(root) else {
        return found;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                found.extend(find_by_name(&p, names, depth - 1));
            }
        } else if let Some(n) = p.file_name().map(|s| s.to_string_lossy().to_lowercase()) {
            if let Some(want) = names.iter().find(|w| w.to_lowercase() == n) {
                found.push((want.clone(), p));
            }
        }
    }
    found
}

/// Relink only unambiguous hits: the file name occurs once among the missing files and once in
/// the searched folder. Everything else stays missing rather than pointing at the wrong footage.
pub fn unique_relinks(missing: &[(cl_core::MediaId, PathBuf)], found: &[(String, PathBuf)]) -> Vec<(cl_core::MediaId, PathBuf)> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    missing
        .iter()
        .filter_map(|(id, p)| {
            let n = name(p)?;
            let mut hits = found.iter().filter(|(_, f)| name(f).as_ref() == Some(&n));
            let hit = hits.next()?;
            // several media on the same path are one file and may share the hit
            let twin = missing.iter().any(|(_, q)| q != p && name(q).as_ref() == Some(&n));
            (hits.next().is_none() && !twin).then(|| (*id, hit.1.clone()))
        })
        .collect()
}

/// Archive a project: `<target>/<name>/` with `Media/`, `Fonts/` and the adjusted project.
pub fn archive(p: &Project, fonts: &[PathBuf], dest_root: &Path) -> Result<PathBuf, String> {
    // also from inside a compound: the whole project
    let p = &*p.closed();
    let safe = paths::safe_name(&p.name);
    let dir = (1..)
        .map(|i| {
            if i == 1 {
                dest_root.join(&safe)
            } else {
                dest_root.join(format!("{safe} ({i})"))
            }
        })
        .find(|d| !d.exists())
        .unwrap();
    // the folder is always new: a failed archive takes its half-copied media away again
    archive_into(p, fonts, &dir, &safe).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&dir);
    })
}

/// Only files of these types are taken along: a project (or an MCP client) can name any file as
/// font, LUT or mask, and the archive must not carry private files out.
fn has_ext(p: &Path, exts: &[&str]) -> bool {
    p.extension().is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn archive_into(p: &Project, fonts: &[PathBuf], dir: &Path, safe: &str) -> Result<PathBuf, String> {
    let media_dir = dir.join("Media");
    std::fs::create_dir_all(&media_dir).map_err(|e| e.to_string())?;
    let mut out = p.clone();
    let mut used = std::collections::HashSet::new();
    let mut copy = |src: &Path| -> Result<PathBuf, String> {
        let name = src.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        // do not overwrite identical file names from different folders
        let mut target = media_dir.join(&name);
        let mut i = 2;
        while used.contains(&target) {
            target = media_dir.join(format!("{i}_{name}"));
            i += 1;
        }
        used.insert(target.clone());
        std::fs::copy(src, &target).map_err(|e| format!("{}: {e}", src.display()))?;
        Ok(target)
    };
    // compound renders stay behind: the archive renders them again where it is opened
    for m in out.media.iter_mut().filter(|m| !cl_core::is_compound_path(&m.path)) {
        if m.path.is_file() {
            m.path = copy(&m.path)?;
        }
    }
    // files the clips point to (cutout mask under Generated/, LUT), each copied once
    let mut copied = std::collections::HashMap::<String, String>::new();
    let timelines = std::iter::once(&mut out.timeline).chain(out.sequences.iter_mut().map(|s| &mut s.timeline));
    for c in timelines.flat_map(|tl| tl.tracks.iter_mut()).flat_map(|t| &mut t.clips) {
        for (f, exts) in [(&mut c.fx.cutout, &["mkv"][..]), (&mut c.fx.lut, &["cube", "3dl"][..])] {
            let Some(f) = f else { continue };
            if !copied.contains_key(f.as_str()) && Path::new(f.as_str()).is_file() && has_ext(Path::new(f.as_str()), exts) {
                copied.insert(f.clone(), copy(Path::new(f.as_str()))?.to_string_lossy().into_owned());
            }
            if let Some(t) = copied.get(f.as_str()) {
                *f = t.clone();
            }
        }
    }
    if !fonts.is_empty() {
        let fd = dir.join("Fonts");
        std::fs::create_dir_all(&fd).map_err(|e| e.to_string())?;
        out.project_fonts.clear();
        for f in fonts.iter().filter(|f| f.is_file() && has_ext(f, &["ttf", "otf", "ttc", "woff2"])) {
            let t = fd.join(f.file_name().unwrap_or_default());
            std::fs::copy(f, &t).map_err(|e| e.to_string())?;
            out.project_fonts.push(t);
        }
    }
    paths::write_atomic(&dir.join(format!("{safe}.cutline")), out.to_json())
        .map_err(|e| e.to_string())?;
    Ok(dir.to_path_buf())
}

impl App {
    /// Every frame: backup due? Draw dialogs.
    pub fn project_tools(&mut self, ctx: &egui::Context) {
        let _s = crate::app::section("Project-Tools");
        // Automatic backup (only for saved projects with changes since the last one)
        if let Some(path) = self.project_path.clone() {
            let every = Duration::from_secs(self.settings.backup_minutes.max(1) as u64 * 60);
            let due = self.last_backup.is_none_or(|t| t.elapsed() >= every);
            if due && self.revision != self.backup_revision {
                self.backup_now(&path);
            }
        }
        if let Some(rx) = &self.archive {
            if let Ok(r) = rx.try_recv() {
                self.archive = None;
                match r {
                    Ok(d) => {
                        self.toast(format!("Archive created: {}", d.display()));
                        crate::home::reveal(&d);
                    }
                    Err(e) => self.toast_err(format!("Archiving failed: {e}")),
                }
            }
        }
        self.backups_window(ctx);
        self.missing_window(ctx);
        self.props_window(ctx);
        self.exports_window(ctx);
        self.shorts_window(ctx);
        self.thumb_window(ctx);
        self.aspect_fit_dialog(ctx);
    }

    pub fn start_archive(&mut self, ctx: &egui::Context) {
        let Some(dest) = crate::dialog()
            .set_title(crate::tr("Destination folder for the archive"))
            .pick_folder()
        else {
            return;
        };
        self.commit_live();
        let p = self.project.clone();
        let fonts: Vec<PathBuf> = p.project_fonts.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(archive(&p, &fonts, &dest));
            c.request_repaint();
        });
        self.archive = Some(rx);
        self.toast("Archiving project …");
    }

    fn backups_window(&mut self, ctx: &egui::Context) {
        if !self.backups_open {
            return;
        }
        let mut open = true;
        let mut restore: Option<PathBuf> = None;
        crate::dialog::window(ctx, crate::tr("Backups"), "backups").default_width(380.0).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
            if crate::dialog::title(ui, "Backups") {
                open = false;
            }
            ui.add_space(6.0);
            let Some(path) = self.project_path.clone() else {
                ui.label(crate::tr("The project hasn't been saved yet."));
                return;
            };
            if ui.add(theme::secondary(format!("{}  Back up now", icon::FLOPPY_DISK))).clicked() {
                self.backup_now(&path);
            }
            ui.add_space(4.0);
            let list = list_backups(&path);
            if list.is_empty() {
                theme::empty_state(ui, icon::CLOCK_COUNTER_CLOCKWISE, "No backups yet", "");
            }
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for (p, t) in list {
                    ui.horizontal(|ui| {
                        let local = chrono_like(t);
                        ui.label(RichText::new(local).monospace());
                        ui.label(RichText::new(crate::tr(crate::home::ago(t))).small().color(theme::TEXT_DIM()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(theme::ghost("Restore")).clicked() {
                                restore = Some(p.clone());
                            }
                        });
                    });
                }
            });
        });
        if !open {
            self.backups_open = false;
        }
        // Read in the background; taken over (with a backup of the current state) in `poll_load`
        if let Some(p) = restore {
            self.start_load(&p, crate::loading::LoadMode::Restore, ctx);
        }
    }

    fn missing_window(&mut self, ctx: &egui::Context) {
        if !self.missing_open {
            return;
        }
        let missing: Vec<(cl_core::MediaId, PathBuf)> = self
            .project
            .media
            .iter()
            .filter(|m| !self.presence.get(&m.path) && !cl_core::is_compound_path(&m.path))
            .map(|m| (m.id, m.path.clone()))
            .collect();
        let mut open = true;
        let mut search = false;
        let mut pick: Option<cl_core::MediaId> = None;
        crate::dialog::window(ctx, crate::tr("Relink media"), "relink").default_width(460.0).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
            if crate::dialog::title(ui, "Relink media") {
                open = false;
            }
            if missing.is_empty() {
                ui.label(RichText::new(crate::tr(format!("{}  All media are available", icon::CHECK_CIRCLE))).color(theme::TEXT_DIM()));
                return;
            }
            ui.label(crate::tr(theme::count_text(missing.len(), "{} media file was not found (moved or renamed).", "{} media files were not found (moved or renamed).")));
            ui.add_space(4.0);
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for (id, p) in &missing {
                    // Button first (right), fixed row height; file name in full, folder shortened in the middle
                    let row = egui::vec2(ui.available_width(), 24.0);
                    ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(theme::ghost("Choose file …")).clicked() {
                            pick = Some(*id);
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.label(RichText::new(icon::WARNING).color(theme::DANGER_TEXT()));
                            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            ui.add(egui::Label::new(RichText::new(&name).strong()).truncate()).on_hover_text(crate::paths::shown(p));
                            let dir = p.parent().map(crate::paths::shown).unwrap_or_default();
                            let font = egui::TextStyle::Small.resolve(ui.style());
                            let ctx = ui.ctx().clone();
                            let dir = theme::elide_middle(&dir, ui.available_width() - 4.0, |s| theme::text_width(&ctx, s, font.clone()));
                            ui.label(RichText::new(dir).small().color(theme::TEXT_DIM())).on_hover_text(crate::paths::shown(p));
                        });
                    });
                }
            });
            crate::dialog::footer(ui, |ui| {
                if ui.add(theme::primary(format!("{}  Search folder …", icon::MAGNIFYING_GLASS))).on_hover_text(crate::tr("Looks for all missing files by name in a folder and its subfolders")).clicked() {
                    search = true;
                }
                if ui.add(theme::secondary("Cancel")).clicked() {
                    open = false;
                }
            });
        });
        if !open {
            self.missing_open = false;
        }
        if let Some(id) = pick {
            if let Some(f) = crate::dialog().pick_file() {
                self.apply(EditOp::RelinkMedia { media: id, path: f });
                self.invalidate_preview();
            }
        }
        if search {
            if let Some(dir) = crate::dialog().pick_folder() {
                let names: Vec<String> = missing
                    .iter()
                    .filter_map(|(_, p)| p.file_name().map(|s| s.to_string_lossy().into_owned()))
                    .collect();
                let found = find_by_name(&dir, &names, 6);
                let ops: Vec<EditOp> = unique_relinks(&missing, &found)
                    .into_iter()
                    .map(|(media, path)| EditOp::RelinkMedia { media, path })
                    .collect();
                let n = ops.len();
                if n > 0 {
                    self.apply_batch(ops);
                    self.invalidate_preview();
                }
                self.toast(format!("Found {n} of {} files", missing.len()));
            }
        }
    }
}

/// Date/time in local time without an extra dependency (Windows: not exact via the system
/// time zone; we show the system time free of UTC offset via `ago` next to it).
fn chrono_like(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let off = local_offset_secs();
    let s = secs + off;
    let days = s.div_euclid(86400);
    let rem = s.rem_euclid(86400);
    // Days → date (proleptic Gregorian calendar)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{d:02}.{m:02}.{y} {:02}:{:02}", rem / 3600, rem / 60 % 60)
}

/// Offset of local time from UTC in seconds (from the environment; default Central Europe).
pub(crate) fn local_offset_secs() -> i64 {
    static OFF: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| {
        // PowerShell/`date` would be expensive; we read the offset once via the Windows-API-free
        // variant: comparing file timestamps is not possible, hence the TZ variable or +1 h.
        if let Ok(tz) = std::env::var("CUTLINE_TZ_OFFSET") {
            return tz.parse::<i64>().unwrap_or(0) * 60;
        }
        if cfg!(windows) {
            local_offset_windows()
        } else {
            0
        }
    })
}

#[cfg(windows)]
fn local_offset_windows() -> i64 {
    #[repr(C)]
    struct SystemTimeW([u16; 8]);
    #[repr(C)]
    struct TzInfo {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: SystemTimeW,
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: SystemTimeW,
        daylight_bias: i32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTimeZoneInformation(tz: *mut TzInfo) -> u32;
    }
    let mut tz: TzInfo = unsafe { std::mem::zeroed() };
    let r = unsafe { GetTimeZoneInformation(&mut tz) };
    // 2 = daylight saving time active
    let bias = tz.bias
        + if r == 2 {
            tz.daylight_bias
        } else {
            tz.standard_bias
        };
    -(bias as i64) * 60
}

#[cfg(not(windows))]
fn local_offset_windows() -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_named_projects_keep_separate_backups() {
        let home = crate::paths::TestHome::new();
        let a = home.path().join("x/Film.cutline");
        let b = home.path().join("y/Film.cutline");
        // An old-style backup stays visible
        let legacy = legacy_backup_dir(&a);
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("1.cutline"), "{}").unwrap();
        write_backup(&a, "{}", 1).unwrap();
        write_backup(&b, "{}", 1).unwrap();
        assert!(legacy.join("1.cutline").is_file(), "rotation leaves other backups in place");
        assert_eq!(list_backups(&a).len(), 2);
        assert_ne!(backup_dir(&a), backup_dir(&b));
        // Renaming takes the backups along
        let c = home.path().join("x/Neu.cutline");
        move_backups(&a, &c);
        assert_eq!(backups_in(&backup_dir(&c)).len(), 1);
    }

    /// Bug: the rotation counted rescued states (`unsaved-…`, `exit-…`) as backups and deleted
    /// them after 30 backups; and two backups in one second (two quick restores) shared a name,
    /// so the second overwrote the state before the first.
    #[test]
    fn rotation_keeps_rescued_states_and_names_never_collide() {
        let home = crate::paths::TestHome::new();
        let proj = home.path().join("Film.cutline");
        let dir = backup_dir(&proj);
        std::fs::create_dir_all(&dir).unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        // oldest of all: a rescued state, and a backup named in seconds (before 0.22.1)
        for (n, age) in [("exit-1", 2), ("unsaved-2", 2), ("1700000000", 1)] {
            let p = dir.join(format!("{n}.cutline"));
            std::fs::write(&p, "{}").unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(old - Duration::from_secs(age)).unwrap();
        }
        assert_eq!(list_backups(&proj)[0].0, dir.join("1700000000.cutline"), "old names stay readable");
        let a = write_backup(&proj, "{\"a\":1}", 2).unwrap();
        let b = write_backup(&proj, "{\"b\":1}", 2).unwrap();
        assert_ne!(a, b, "two backups at once keep both");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "{\"a\":1}");
        // keep 2: the two new ones stay, the old plain one goes, the rescued states stay
        assert!(!dir.join("1700000000.cutline").exists());
        assert!(dir.join("exit-1.cutline").is_file() && dir.join("unsaved-2.cutline").is_file());
        assert_eq!(list_backups(&proj).len(), 4);
    }

    #[test]
    fn backups_rotate_and_archive_copies() {
        let home = crate::paths::TestHome::new();
        let proj = home.path().join("Film.cutline");
        for i in 0..(BACKUP_KEEP + 3) {
            let p = write_backup(&proj, &format!("{{\"n\":{i}}}"), BACKUP_KEEP).unwrap();
            // force unique timestamps
            let _ = std::fs::rename(&p, p.with_file_name(format!("{}.cutline", 1000 + i)));
        }
        let _ = write_backup(&proj, "{}", BACKUP_KEEP);
        assert!(list_backups(&proj).len() <= BACKUP_KEEP + 1);
        // Archive
        let media = home.path().join("src");
        std::fs::create_dir_all(media.join("a")).unwrap();
        std::fs::create_dir_all(media.join("b")).unwrap();
        std::fs::write(media.join("a/clip.mp4"), b"1").unwrap();
        std::fs::write(media.join("b/clip.mp4"), b"2").unwrap();
        let mut p = Project::new("Film");
        for (i, sub) in ["a", "b"].iter().enumerate() {
            let mut m: cl_core::MediaRef = serde_json::from_value(serde_json::json!({
                "id": cl_core::MediaId::new(), "path": media.join(sub).join("clip.mp4"), "kind": "Video", "duration": 1000000,
                "width": 2, "height": 2, "fps": null, "has_audio": false, "video_codec": null, "audio_codec": null
            })).unwrap();
            m.width = 2 + i as u32;
            p.media.push(m);
        }
        let out = archive(&p, &[], &home.path().join("out")).unwrap();
        let back = Project::from_json(&std::fs::read_to_string(out.join("Film.cutline")).unwrap())
            .unwrap();
        assert!(back
            .media
            .iter()
            .all(|m| m.path.starts_with(out.join("Media")) && m.path.is_file()));
        assert_ne!(
            back.media[0].path, back.media[1].path,
            "same names stay separate"
        );
        // Search by name
        let f = find_by_name(&media, &["CLIP.mp4".into()], 3);
        assert_eq!(f.len(), 2);
    }

    /// Bug: the archive copied the media but not the cutout masks (under Generated/) and LUT
    /// files the clips point to, so the archived project lost its cut-outs and looks.
    #[test]
    fn archive_takes_cutout_masks_and_luts_along() {
        let home = crate::paths::TestHome::new();
        let src = home.path().join("src");
        let gen = home.path().join("Generated").join("matte");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&gen).unwrap();
        std::fs::write(src.join("clip.mp4"), b"1").unwrap();
        std::fs::write(gen.join("person.mkv"), b"mask").unwrap();
        std::fs::write(src.join("look.cube"), b"lut").unwrap();
        let m: cl_core::MediaRef = serde_json::from_value(serde_json::json!({
            "id": cl_core::MediaId::new(), "path": src.join("clip.mp4"), "kind": "Video", "duration": 1000000,
            "width": 2, "height": 2, "fps": null, "has_audio": false, "video_codec": null, "audio_codec": null
        }))
        .unwrap();
        let mut p = Project::new("Mask");
        let mut t = cl_core::Track::new(cl_core::TrackKind::Video);
        for i in 0..2 {
            // a split clip: both halves share one mask
            let mut c = cl_core::Clip::new(
                cl_core::ClipContent::Media { media: m.id, kind: cl_core::MediaKind::Video },
                cl_core::Time::from_secs_f64(i as f64),
                cl_core::Time::from_secs_f64(1.0),
            );
            c.fx.cutout = Some(gen.join("person.mkv").to_string_lossy().into_owned());
            c.fx.lut = Some(src.join("look.cube").to_string_lossy().into_owned());
            t.clips.push(c);
        }
        p.media.push(m);
        p.timeline.tracks.push(t);
        let out = archive(&p, &[], &home.path().join("out")).unwrap();
        let back = Project::from_json(&std::fs::read_to_string(out.join("Mask.cutline")).unwrap()).unwrap();
        let clips = &back.timeline.tracks[0].clips;
        for c in clips {
            for f in [&c.fx.cutout, &c.fx.lut] {
                let f = PathBuf::from(f.as_deref().unwrap());
                assert!(f.starts_with(out.join("Media")) && f.is_file(), "points into the archive: {}", f.display());
            }
        }
        assert_eq!(std::fs::read(clips[0].fx.cutout.as_deref().unwrap()).unwrap(), b"mask");
        assert_eq!(clips[0].fx.cutout, clips[1].fx.cutout, "a shared mask is copied once");
        assert_eq!(std::fs::read_dir(out.join("Media")).unwrap().count(), 3, "clip, mask, LUT");
    }

    fn video(path: PathBuf) -> cl_core::MediaRef {
        serde_json::from_value(serde_json::json!({
            "id": cl_core::MediaId::new(), "path": path, "kind": "Video", "duration": 1000000,
            "width": 2, "height": 2, "fps": null, "has_audio": false, "video_codec": null, "audio_codec": null
        }))
        .unwrap()
    }

    /// Bug: a failed archive (disk full, unreadable source) left its half-copied folder behind.
    #[test]
    fn failed_archive_leaves_no_folder() {
        let home = crate::paths::TestHome::new();
        let src = home.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.mp4"), b"1").unwrap();
        std::fs::write(src.join("b.mp4"), b"2").unwrap();
        let mut p = Project::new("Film");
        p.media = vec![video(src.join("a.mp4")), video(src.join("b.mp4"))];
        // the second medium cannot be read
        #[cfg(windows)]
        let _hold = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::File::options().read(true).share_mode(0).open(src.join("b.mp4")).unwrap()
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(src.join("b.mp4"), std::fs::Permissions::from_mode(0)).unwrap();
        }
        let out = home.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        assert!(archive(&p, &[], &out).is_err());
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0, "no half-copied folder");
    }

    /// Bug: the archive copied any file the project named as font, LUT or mask (an MCP client or
    /// a received project could name a private key), so it left the machine with the archive.
    #[test]
    fn archive_copies_only_fonts_luts_and_masks() {
        let home = crate::paths::TestHome::new();
        let src = home.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("clip.mp4"), b"1").unwrap();
        std::fs::write(src.join("secret.txt"), b"key").unwrap();
        let m = video(src.join("clip.mp4"));
        let mut c = cl_core::Clip::new(
            cl_core::ClipContent::Media { media: m.id, kind: cl_core::MediaKind::Video },
            cl_core::Time::from_secs_f64(0.0),
            cl_core::Time::from_secs_f64(1.0),
        );
        let secret = src.join("secret.txt").to_string_lossy().into_owned();
        (c.fx.cutout, c.fx.lut) = (Some(secret.clone()), Some(secret.clone()));
        let mut t = cl_core::Track::new(cl_core::TrackKind::Video);
        t.clips.push(c);
        let mut p = Project::new("Film");
        p.media.push(m);
        p.timeline.tracks.push(t);
        let out = archive(&p, &[src.join("secret.txt")], &home.path().join("out")).unwrap();
        assert_eq!(std::fs::read_dir(out.join("Media")).unwrap().count(), 1, "only the clip");
        assert_eq!(std::fs::read_dir(out.join("Fonts")).unwrap().count(), 0);
    }

    #[test]
    fn relink_by_folder_skips_ambiguous_names() {
        let id = |_| cl_core::MediaId::new();
        let (a, b, c, d) = (id(0), id(1), id(2), id(3));
        let missing = vec![
            (a, PathBuf::from("/old/1/GX010001.MP4")),
            (b, PathBuf::from("/old/1/solo.mp4")),
            (c, PathBuf::from("/old/1/twin.mp4")),
            (d, PathBuf::from("/old/2/twin.mp4")),
        ];
        let found: Vec<(String, PathBuf)> = vec![
            ("GX010001.MP4".into(), "/new/a/GX010001.MP4".into()),
            ("GX010001.MP4".into(), "/new/b/GX010001.MP4".into()),
            ("solo.mp4".into(), "/new/SOLO.mp4".into()),
            ("twin.mp4".into(), "/new/twin.mp4".into()),
        ];
        // two files with one name in the folder, or two missing media with one name: stays missing
        assert_eq!(unique_relinks(&missing, &found), vec![(b, PathBuf::from("/new/SOLO.mp4"))]);
        // the same path used by two media is one file
        let same = vec![(a, PathBuf::from("/old/x.mp4")), (b, PathBuf::from("/old/x.mp4"))];
        let hit = vec![("x.mp4".to_string(), PathBuf::from("/new/x.mp4"))];
        assert_eq!(unique_relinks(&same, &hit).len(), 2);
    }
}
