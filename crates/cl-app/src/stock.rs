//! Plugins „Freesound“ (sound effects, CC licenses) and „Pexels“ (stock videos and photos).
//! Both built in and off by default; they need their own API key.
//! Freesound appears in the Audio tab, Pexels in the Media tab. Downloaded files go to the
//! own library (sounds) or the project's media folder.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::theme::{self, icon};
use crate::widgets;

pub const FREESOUND: &str = "freesound";
pub const PEXELS: &str = "pexels";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Keys {
    pub freesound: String,
    pub pexels: String,
}

fn keys_path() -> PathBuf {
    crate::paths::data_dir()
        .join("Integrations")
        .join("stock.json")
}

pub fn load_keys() -> Keys {
    std::fs::read_to_string(keys_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_keys(k: &Keys) {
    let p = keys_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = crate::paths::write_private(&p, serde_json::to_string_pretty(k).unwrap_or_default());
}

/// A search hit (Freesound or Pexels)
#[derive(Debug, Clone)]
pub struct Hit {
    pub title: String,
    /// ID at the service: makes the file name unique (titles often repeat)
    pub id: String,
    pub info: String,
    /// File to download (MP3 preview or video/photo)
    pub url: String,
    pub ext: &'static str,
    pub license: String,
}

enum Msg {
    Results(&'static str, Result<Vec<Hit>, String>),
    Downloaded(&'static str, Result<(PathBuf, String), String>),
}

pub struct StockState {
    pub keys: Keys,
    pub query: [String; 2],
    pub results: [Vec<Hit>; 2],
    pub busy: bool,
    /// The running request started in a project that has since been left: insert nothing more
    pub stray: bool,
    pub photos: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

#[cfg(test)]
impl StockState {
    /// Test helper: a finished download arrives (the file does not exist – it must never be touched)
    pub fn test_downloaded(&self, title: &str) {
        let _ = self.tx.send(Msg::Downloaded(FREESOUND, Ok((std::path::PathBuf::from("does-not-exist.wav"), title.into()))));
    }
}

impl Default for StockState {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            keys: load_keys(),
            query: Default::default(),
            results: Default::default(),
            busy: false,
            stray: false,
            photos: false,
            tx,
            rx,
        }
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(8))
        .timeout_read(std::time::Duration::from_secs(60))
        .user_agent("Cutline")
        .build()
}

fn http_err(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(401 | 403, _) => "Key invalid or without access".into(),
        ureq::Error::Status(429, _) => "Too many requests, please wait a moment".into(),
        ureq::Error::Status(c, _) => format!("Service responded with {c}"),
        ureq::Error::Transport(t) => format!("No connection ({t})"),
    }
}

/// Freesound text search (APIv2, token auth; previews loadable without OAuth)
pub fn freesound_search(key: &str, q: &str) -> Result<Vec<Hit>, String> {
    let v: serde_json::Value = agent()
        .get("https://freesound.org/apiv2/search/text/")
        .query("query", q)
        .query("fields", "id,name,duration,username,license,previews")
        .query("page_size", "30")
        .set("Authorization", &format!("Token {key}"))
        .call()
        .map_err(http_err)?
        .into_json()
        .map_err(|e| e.to_string())?;
    Ok(v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let url = r["previews"]["preview-hq-mp3"].as_str()?.to_string();
            let lic = r["license"]
                .as_str()
                .unwrap_or("")
                .rsplit('/')
                .nth(1)
                .unwrap_or("CC")
                .to_uppercase();
            Some(Hit {
                title: r["name"].as_str().unwrap_or("?").to_string(),
                id: r["id"].to_string(),
                info: format!(
                    "{} · {}",
                    crate::theme::secs(r["duration"].as_f64().unwrap_or(0.0), 1),
                    r["username"].as_str().unwrap_or("")
                ),
                url,
                ext: "mp3",
                license: lic,
            })
        })
        .collect())
}

/// Pexels search for videos or photos
pub fn pexels_search(key: &str, q: &str, photos: bool) -> Result<Vec<Hit>, String> {
    let url = if photos {
        "https://api.pexels.com/v1/search"
    } else {
        "https://api.pexels.com/videos/search"
    };
    let v: serde_json::Value = agent()
        .get(url)
        .query("query", q)
        .query("per_page", "30")
        .set("Authorization", key)
        .call()
        .map_err(http_err)?
        .into_json()
        .map_err(|e| e.to_string())?;
    if photos {
        return Ok(v["photos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| {
                Some(Hit {
                    title: p["alt"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Photo")
                        .to_string(),
                    id: p["id"].to_string(),
                    info: format!(
                        "{}×{} · {}",
                        p["width"],
                        p["height"],
                        p["photographer"].as_str().unwrap_or("")
                    ),
                    url: p["src"]["large2x"].as_str()?.to_string(),
                    ext: "jpg",
                    license: "Pexels".into(),
                })
            })
            .collect());
    }
    Ok(v["videos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|vd| {
            // best file up to 1080p
            let files = vd["video_files"].as_array()?;
            let f = files
                .iter()
                .filter(|f| f["height"].as_u64().unwrap_or(0) <= 1080)
                .max_by_key(|f| f["height"].as_u64().unwrap_or(0))?;
            Some(Hit {
                title: vd["url"]
                    .as_str()
                    .and_then(|u| u.trim_end_matches('/').rsplit('/').next())
                    .map(|s| {
                        s.rsplit_once('-')
                            .map(|(a, _)| a.replace('-', " "))
                            .unwrap_or_else(|| s.to_string())
                    })
                    .unwrap_or_else(|| "Video".into()),
                id: vd["id"].to_string(),
                info: format!(
                    "{} s · {}×{} · {}",
                    vd["duration"],
                    f["width"],
                    f["height"],
                    vd["user"]["name"].as_str().unwrap_or("")
                ),
                url: f["link"].as_str()?.to_string(),
                ext: "mp4",
                license: "Pexels".into(),
            })
        })
        .collect())
}

/// Largest stock download: Pexels videos are taken up to 1080p, a few hundred MB for long ones
const MAX_DOWNLOAD: u64 = 2 << 30;

/// File name of a download, built only from our cleaned title and id (the server's answer never
/// names a file): no path separators, control characters or device names, title cut to 60
/// characters (as before, so earlier downloads are found again), id to 40; the extension is ours.
fn file_name(h: &Hit) -> String {
    let title: String = h.title.chars().take(60).collect();
    let id: String = crate::epidemic::store_name(&h.id).chars().take(40).collect();
    format!("{} {id}.{}", crate::export_ui::file_safe(&title), h.ext).trim_start().to_string()
}

impl App {
    pub fn stock_enabled(&self, which: &str) -> bool {
        self.plugins.integration_enabled(which)
    }

    pub fn poll_stock(&mut self) {
        while let Ok(m) = self.stock.rx.try_recv() {
            self.stock.busy = false;
            let stray = std::mem::take(&mut self.stock.stray);
            match m {
                Msg::Results(w, Ok(r)) => {
                    self.stock.results[if w == FREESOUND { 0 } else { 1 }] = r
                }
                Msg::Results(_, Err(e)) => self.toast_err(e),
                Msg::Downloaded(_, Ok((_, title))) if stray => self.toast(format!("“{title}” downloaded")),
                Msg::Downloaded(w, Ok((p, title))) => {
                    if w == FREESOUND {
                        self.library.invalidate();
                        self.add_file_at(p, self.playhead, None);
                    } else if let Some(m) = self.import_media(vec![p.clone()]).first().copied() {
                        if self.settings.lib_downloads {
                            self.library.import(crate::library::Kind::Media, "Pexels", &[p]);
                        }
                        self.add_media_at(m, self.playhead, None);
                    }
                    self.toast(format!("“{title}” added"));
                }
                Msg::Downloaded(_, Err(e)) => self.toast_err(e),
            }
        }
    }

    /// Search list (Freesound in the Audio tab, Pexels in the Media tab)
    pub fn stock_panel(&mut self, ui: &mut egui::Ui, which: &'static str) {
        let ctx = ui.ctx().clone();
        let i = if which == FREESOUND { 0 } else { 1 };
        let key = if i == 0 {
            self.stock.keys.freesound.clone()
        } else {
            self.stock.keys.pexels.clone()
        };
        if key.trim().is_empty() {
            theme::empty_state(
                ui,
                icon::KEY,
                "API key missing",
                "Enter it under Settings → Plugins and accounts",
            );
            ui.vertical_centered(|ui| {
                if ui.add(theme::primary("Set up …")).clicked() {
                    self.settings_section = crate::settings::Section::Integrations;
                    self.settings_open = true;
                }
            });
            return;
        }
        let mut go = false;
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 40.0).max(60.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.stock.query[i])
                    .hint_text(crate::tr(format!("{}  Search", icon::MAGNIFYING_GLASS)))
                    .desired_width(w),
            );
            go = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        widgets::busy_row(ui, egui::Id::new(("stock-busy", i)), self.stock.busy);
        if i == 1 {
            let mut sel = self.stock.photos as usize;
            if widgets::segmented(ui, &["Videos", "Photos"], &mut sel) {
                self.stock.photos = sel == 1;
                go = true;
            }
        }
        if go && !self.stock.query[i].trim().is_empty() {
            self.stock.busy = true;
            let (q, tx, photos, c) = (
                self.stock.query[i].clone(),
                self.stock.tx.clone(),
                self.stock.photos,
                ctx.clone(),
            );
            std::thread::spawn(move || {
                let r = if which == FREESOUND {
                    freesound_search(&key, &q)
                } else {
                    pexels_search(&key, &q, photos)
                };
                let _ = tx.send(Msg::Results(which, r));
                c.request_repaint();
            });
        }
        ui.add_space(4.0);
        let hits = self.stock.results[i].clone();
        if hits.is_empty() && !self.stock.busy {
            ui.label(
                RichText::new(crate::tr("Type a search term and press Enter"))
                    .small()
                    .color(theme::TEXT_DIM()),
            );
        }
        let mut get: Option<Hit> = None;
        egui::ScrollArea::vertical()
            .id_salt(("stock", which))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for h in &hits {
                    ui.horizontal(|ui| {
                        ui.set_min_height(32.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::icon_button(
                                ui,
                                icon::PLUS,
                                "Download and insert at the playhead",
                                !self.stock.busy,
                                false,
                            )
                            .clicked()
                            {
                                get = Some(h.clone());
                            }
                            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                                ui.add(
                                    egui::Label::new(RichText::new(&h.title).size(theme::FS_TEXT)).truncate(),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{} · {}", h.info, h.license))
                                            .size(theme::FS_HINT)
                                            .color(theme::TEXT_DIM()),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                    });
                }
            });
        if let Some(h) = get {
            self.stock.busy = true;
            let dest = if which == FREESOUND {
                crate::library::Kind::Sound
                    .dir()
                    .join("Freesound")
                    .join(file_name(&h))
            } else {
                let base = self
                    .project_path
                    .as_ref()
                    .and_then(|p| {
                        p.parent()
                            .map(|d| d.join(format!("{}-media", crate::paths::safe_name(&self.project.name))))
                    })
                    .unwrap_or_else(|| crate::paths::data_dir().join("Stock"));
                base.join("Pexels").join(file_name(&h))
            };
            let (tx, c) = (self.stock.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let r = if dest.is_file() {
                    Ok(())
                } else {
                    // writes *.part first: an aborted download is never reused
                    cl_update::download_to_max(&h.url, &dest, |_, _| {}, &Default::default(), MAX_DOWNLOAD)
                };
                let _ = tx.send(Msg::Downloaded(which, r.map(|_| (dest, h.title.clone()))));
                c.request_repaint();
            });
        }
    }

    /// Sections in Settings → Plugins and accounts
    pub fn stock_settings(&mut self, ui: &mut egui::Ui) {
        for (which, title, url) in [
            (FREESOUND, "Freesound", "https://freesound.org/apiv2/apply/"),
            (PEXELS, "Pexels", "https://www.pexels.com/api/"),
        ] {
            if self.stock_enabled(which) {
                theme::section(ui, title);
                let k = if which == FREESOUND { &mut self.stock.keys.freesound } else { &mut self.stock.keys.pexels };
                let mut changed = false;
                theme::row(ui, "API key", |ui| {
                    changed = ui.add(egui::TextEdit::singleline(k).password(true).desired_width(ui.available_width() - 12.0)).changed();
                });
                if changed {
                    save_keys(&self.stock.keys);
                }
                if ui.add(theme::ghost(format!("{}  Request a key", icon::ARROW_SQUARE_OUT))).clicked() {
                    crate::epidemic::open_url(url);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bug: a string id from the service went into the file name with its quotes and any `/` or `..`
    /// (climbed folders on macOS/Linux, failed every download on Windows); long or control-character
    /// titles failed too.
    #[test]
    fn stock_file_names_come_from_our_own_cleaned_name() {
        let hit = |title: &str, id: &str| Hit { title: title.into(), id: id.into(), info: String::new(), url: String::new(), ext: "mp4", license: String::new() };
        // earlier names stay the same (the file is found again instead of downloaded twice)
        assert_eq!(file_name(&hit(" Rain on a roof ", "123")), "Rain on a roof 123.mp4");
        assert_eq!(file_name(&hit("", "123")), "123.mp4");
        let d = tempfile::tempdir().unwrap();
        for (title, id) in [("x", "\"../../x\""), ("a/b\\c:d\u{7}\n", "1"), ("CON", "NUL"), (&"Ä".repeat(400), &"9".repeat(400)), ("..", ".."), ("x", "a/../../b")] {
            let n = file_name(&hit(title, id));
            assert!(!n.contains(['/', '\\']) && !n.chars().any(char::is_control) && n.ends_with(".mp4"), "{n:?}");
            assert!(n.chars().count() <= 60 + 1 + 40 + 4, "{n:?}");
            let p = d.path().join(&n);
            std::fs::write(&p, b"x").unwrap_or_else(|e| panic!("{n:?}: {e}"));
            assert_eq!(p.parent(), Some(d.path()));
        }
    }
}
