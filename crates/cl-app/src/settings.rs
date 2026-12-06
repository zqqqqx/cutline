//! App settings (persisted in `settings.json`) and the settings dialog.
//! The MCP server lives only here: enable, port, access, token, client configuration.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui::{self, vec2, RichText};
use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::paths;
use crate::theme::{self, icon};
use crate::widgets::{self, Slider};

/// Frame rates to choose from – the same list for new projects (settings) and the project tab.
pub const FPS_CHOICES: [&str; 9] = [
    "23.976", "24", "25", "29.97", "30", "50", "59.94", "60", "120",
];

/// Older settings store the frame rate as an integer (e.g. 30)
fn fps_compat<'de, D: serde::Deserializer<'de>>(d: D) -> Result<cl_core::Rational, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Fps {
        Whole(u32),
        Exact(cl_core::Rational),
    }
    Ok(match Fps::deserialize(d)? {
        Fps::Whole(n) => cl_core::Rational::new(n.clamp(1, 240), 1),
        Fps::Exact(r) => r,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub lang: String,
    pub ui_scale: f32,
    /// Show the start page at program start
    pub start_on_home: bool,
    /// Closing the window (X, Alt+F4) with a project open goes to the start page instead of quitting
    pub close_to_home: bool,
    /// Horizontal scrollbar under the timeline tracks
    pub timeline_scrollbar: bool,
    pub image_duration: f32,
    pub text_duration: f32,
    pub transition_duration: f32,
    pub anim_duration: f32,
    /// Preview resolution: 1 = full, 2 = half, 4 = quarter
    pub preview_div: u32,
    pub autosave: bool,
    /// Write markers as chapters on export (file and chapter list)
    pub export_chapters: bool,
    /// Hint about chapters under 10 s (can be dismissed)
    pub chapter_hint: bool,
    /// The „Grafiktreiber veraltet" hint was already shown (it appears only once)
    pub driver_hint_shown: bool,
    pub mcp_enabled: bool,
    pub mcp_port: u16,
    pub mcp_read_only: bool,
    /// Recently opened projects (also outside the project folder)
    pub recent: Vec<PathBuf>,
    /// Check GitHub for updates at startup
    pub auto_update: bool,
    /// Open the update window by itself when the start-up check finds a new version
    pub update_popup: bool,
    /// Version skipped by the user
    pub skipped_version: Option<String>,
    /// Last started version (for „What's new“ after an update)
    pub last_version: Option<String>,
    /// Plugin ID → active (overrides the manifest's `default_enabled`)
    pub plugin_states: std::collections::BTreeMap<String, bool>,
    /// Packs whose entries do not appear in the tabs (they stay switched on)
    pub hidden_packs: Vec<String>,
    /// Import from other editors
    pub import_capcut: bool,
    pub import_fcpxml: bool,
    /// Own shortcuts: action → combination (empty = none)
    pub shortcuts: std::collections::BTreeMap<String, String>,
    /// Proxies for large videos in the preview
    pub use_proxies: bool,
    /// Lower the preview quality automatically during playback if the frame rate is not enough
    pub auto_quality: bool,
    /// Introduction finished or skipped
    pub onboarding_done: bool,
    /// Answers to „What do you use Cutline for?“
    pub use_cases: Vec<String>,
    /// Design: „system“, „dark“, „darkgray“, „gray“, „light“
    pub theme: String,
    /// Accent color: „auto“ (neutral), preset id from `theme::ACCENTS` or „#RRGGBB“
    pub accent: String,
    /// Small animations (hover, fade-in, export)
    pub animations: bool,
    /// Own project folder (`None` = in the data folder)
    pub projects_dir: Option<PathBuf>,
    /// Automatic backup: every n minutes, at most m per project
    pub backup_minutes: u32,
    pub backup_keep: usize,
    /// New projects: frame rate and handling of audio channels
    /// Saved as `new_rate`: 0.7 expects `new_fps` as a number and otherwise set the whole file aside
    #[serde(rename = "new_rate", alias = "new_fps", deserialize_with = "fps_compat")]
    pub new_fps: cl_core::Rational,
    pub new_channels: cl_core::Channels,
    /// Height of the proxies (540, 720, 1080)
    pub proxy_h: u32,
    /// Hardware encoding for export and proxies: „auto“ or [`cl_export::Encoder::id`]
    pub hw_encoder: String,
    /// Speech recognition for captions: „auto“, „parakeet“ or „whisper“
    pub asr_engine: String,
    /// Also put downloads from plugins (Epidemic Sound, Pexels) into the library
    pub lib_downloads: bool,
    /// Chosen caption style (`captions::PRESETS`)
    pub caption_preset: String,
    /// Notification sound when an export is done
    pub export_sound: bool,
    /// Delete cache files older than this many days at startup (0 = never)
    pub cache_days: u32,
    /// Briefly play the audio at the spot while dragging the playhead
    pub scrub_audio: bool,
    /// Output device for playback (`None` = system default)
    pub audio_device: Option<String>,
    /// Current layout and own layout profiles
    pub layout: crate::layout::LayoutProfile,
    pub layouts: Vec<crate::layout::LayoutProfile>,
    /// Lock the layout: panels can no longer be resized with the mouse
    pub layout_locked: bool,
    /// Send panics and errors to the developer (only when the build has a DSN)
    pub send_reports: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            // Tests check the texts as written in the code (English): the system language must not
            // quietly switch the global language of `tr`
            lang: cl_i18n::Lang::from_locale(&if cfg!(test) {
                "en".into()
            } else {
                std::env::var("LANG").unwrap_or_else(|_| "de".into())
            })
            .code()
            .into(),
            ui_scale: 1.0,
            start_on_home: true,
            close_to_home: false,
            timeline_scrollbar: true,
            image_duration: 5.0,
            text_duration: 3.0,
            transition_duration: 0.5,
            anim_duration: 0.5,
            preview_div: 1,
            autosave: true,
            export_chapters: false,
            chapter_hint: true,
            driver_hint_shown: false,
            mcp_enabled: false,
            mcp_port: 7316,
            mcp_read_only: false,
            recent: Vec::new(),
            auto_update: true,
            update_popup: true,
            skipped_version: None,
            last_version: None,
            plugin_states: Default::default(),
            hidden_packs: Vec::new(),
            import_capcut: true,
            import_fcpxml: true,
            shortcuts: Default::default(),
            use_proxies: true,
            auto_quality: true,
            onboarding_done: false,
            use_cases: Vec::new(),
            theme: "dark".into(),
            accent: "auto".into(),
            animations: true,
            projects_dir: None,
            backup_minutes: 5,
            backup_keep: 30,
            new_fps: cl_core::Rational::new(30, 1),
            new_channels: Default::default(),
            proxy_h: 540,
            hw_encoder: "auto".into(),
            asr_engine: "auto".into(),
            lib_downloads: true,
            caption_preset: "classic".into(),
            export_sound: true,
            cache_days: 0,
            scrub_audio: false,
            audio_device: None,
            layout: Default::default(),
            layouts: Vec::new(),
            layout_locked: false,
            send_reports: false,
        }
    }
}

/// Settings file and its keys as this window last read or wrote them (see [`AppSettings::save`])
static BASE: std::sync::Mutex<Option<(PathBuf, serde_json::Value)>> = std::sync::Mutex::new(None);

fn base_lock() -> std::sync::MutexGuard<'static, Option<(PathBuf, serde_json::Value)>> {
    BASE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Keys to write: this window's (`mine`) where it changed them since `base`, otherwise what is on
/// `disk`. Recent projects the other window added stay behind this window's own.
fn merge_settings(mut mine: serde_json::Map<String, serde_json::Value>, base: Option<&serde_json::Value>, disk: Option<&serde_json::Value>) -> serde_json::Map<String, serde_json::Value> {
    for (k, v) in mine.iter_mut() {
        let (Some(b), Some(d)) = (base.and_then(|b| b.get(k)), disk.and_then(|d| d.get(k))) else {
            continue;
        };
        if v == b {
            *v = d.clone();
        } else if let (Some(m), Some(dl), Some(bl)) = (v.as_array_mut().filter(|_| k == "recent"), d.as_array(), b.as_array()) {
            for x in dl {
                if !bl.contains(x) && !m.contains(x) {
                    m.push(x.clone());
                }
            }
        }
    }
    mine
}

impl AppSettings {
    fn path() -> PathBuf {
        paths::data_dir().join("settings.json")
    }
    pub fn load() -> Self {
        let mut s: AppSettings = paths::read_json_or_quarantine(&Self::path());
        if let Some(name) = crate::legacy::layout_name(&s.layout.name) {
            s.layout.name = name.into();
        }
        // Migration from phase 1 (separate file for the UI scale)
        if !Self::path().is_file() {
            s.ui_scale = crate::chrome::load_ui_scale();
        }
        if let Some(v) = std::env::var("CUTLINE_UI_SCALE")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
        {
            s.ui_scale = v;
        }
        s.sanitize();
        paths::set_projects_dir(s.projects_dir.clone());
        crate::theme::set_animations(s.animations);
        crate::theme::set_accent(&s.accent);
        crate::audio::set_output_device(s.audio_device.clone());
        crate::proxy::set_encoder_pref(&s.hw_encoder);
        if s.cache_days > 0 {
            let days = s.cache_days;
            std::thread::spawn(move || {
                let age = std::time::Duration::from_secs(days as u64 * 86_400);
                paths::remove_older(&paths::cache_dir(), age, paths::CACHE_KEEP);
                paths::remove_older(&paths::data_dir().join("thumbs"), age, &[]);
            });
        }
        *base_lock() = serde_json::to_value(&s).ok().map(|v| (Self::path(), v));
        s
    }
    /// Bring values of hand-edited or foreign files into the ranges of the sliders
    /// (otherwise e.g. frame rate 0 in a new project or clips 10^30 s long).
    fn sanitize(&mut self) {
        let c = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        let d = Self::default();
        self.ui_scale = c(self.ui_scale, 0.6, 2.0, d.ui_scale);
        self.image_duration = c(self.image_duration, 0.5, 30.0, d.image_duration);
        self.text_duration = c(self.text_duration, 0.5, 30.0, d.text_duration);
        self.transition_duration = c(self.transition_duration, 0.1, 3.0, d.transition_duration);
        self.anim_duration = c(self.anim_duration, 0.1, 3.0, d.anim_duration);
        self.backup_minutes = self.backup_minutes.clamp(1, 120);
        self.backup_keep = self.backup_keep.clamp(1, 500);
        let f = self.new_fps.as_f64();
        if self.new_fps.den == 0 || !(f > 0.0 && f <= 240.0) {
            self.new_fps = d.new_fps;
        }
        // proxy height 0 would give proxies without a picture
        if !crate::proxy::PROXY_HEIGHTS.iter().any(|p| p.0 == self.proxy_h) {
            self.proxy_h = d.proxy_h;
        }
    }

    /// Writes only the keys this window changed since it last read or wrote the file; the others
    /// keep what is on disk, so a second window does not undo this one's changes (or the other way round).
    pub fn save(&self) {
        let _ = std::fs::create_dir_all(paths::data_dir());
        let p = Self::path();
        let Ok(serde_json::Value::Object(mine)) = serde_json::to_value(self) else {
            return;
        };
        let disk = match std::fs::read_to_string(&p) {
            Ok(t) => serde_json::from_str::<serde_json::Value>(&t).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            // locked or half there: never replace a file this window could not even read
            Err(e) => {
                log::warn!("{}: not saved, could not read it first: {e}", p.display());
                return;
            }
        };
        let mut base = base_lock();
        let known = base.as_ref().filter(|(at, _)| *at == p).map(|(_, v)| v);
        let out = merge_settings(mine.clone(), known, disk.as_ref());
        if paths::write_atomic(&p, serde_json::to_string_pretty(&out).unwrap_or_default()).is_ok() {
            *base = Some((p, serde_json::Value::Object(mine)));
        }
    }
    pub fn lang(&self) -> cl_i18n::Lang {
        cl_i18n::Lang::ALL
            .into_iter()
            .find(|l| l.code() == self.lang)
            .unwrap_or(cl_i18n::Lang::De)
    }
    /// Resets the settings of a section to the default. Language and project folder stay, because
    /// a click does not bring them back. `false`: the section has no reset (`Section::resettable`).
    pub fn reset(&mut self, s: Section) -> bool {
        let d = Self::default();
        match s {
            Section::General => {
                self.theme = d.theme;
                self.accent = d.accent;
                self.animations = d.animations;
                self.ui_scale = d.ui_scale;
                self.start_on_home = d.start_on_home;
                self.close_to_home = d.close_to_home;
                self.timeline_scrollbar = d.timeline_scrollbar;
                self.layout = d.layout;
                self.layout_locked = d.layout_locked;
            }
            Section::Projects => {
                self.autosave = d.autosave;
                self.backup_minutes = d.backup_minutes;
                self.backup_keep = d.backup_keep;
                self.new_fps = d.new_fps;
                self.export_chapters = d.export_chapters;
                self.chapter_hint = d.chapter_hint;
            }
            Section::Audio => {
                self.audio_device = d.audio_device;
                self.scrub_audio = d.scrub_audio;
                self.export_sound = d.export_sound;
                self.new_channels = d.new_channels;
            }
            Section::Editing => {
                self.image_duration = d.image_duration;
                self.text_duration = d.text_duration;
                self.transition_duration = d.transition_duration;
                self.anim_duration = d.anim_duration;
            }
            Section::Shortcuts => self.shortcuts.clear(),
            // own file (`brand.json`): cleared by `App::reset_settings_section`
            Section::Brand => {}
            _ => return false,
        }
        true
    }
    pub fn add_recent(&mut self, p: &std::path::Path) {
        self.recent.retain(|r| r != p);
        self.recent.insert(0, p.to_path_buf());
        self.recent.truncate(30);
    }
}

/// Running MCP server.
pub struct McpRunning {
    pub port: u16,
    pub token: String,
    pub read_only: bool,
    /// `true` while no project is open: the server refuses write tools then
    pub closed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for McpRunning {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // wait until the port is free – otherwise an immediate restart on the same port fails
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    General,
    Library,
    Contents,
    Brand,
    Projects,
    Audio,
    Editing,
    Performance,
    Mcp,
    Shortcuts,
    Models,
    Updates,
    Integrations,
    Import,
    About,
}

impl Section {
    /// Reset only exists where several values can be changed (not for two or three toggles)
    pub fn resettable(self) -> bool {
        matches!(self, Section::General | Section::Projects | Section::Audio | Section::Editing | Section::Shortcuts | Section::Brand)
    }
}

const SECTIONS: [(Section, &str, &str); 15] = [
    (Section::Library, icon::BOOKMARKS, "Library"),
    (Section::Contents, icon::PACKAGE, "Content~plural"),
    (Section::Brand, icon::PALETTE, "Brand Kit"),
    (Section::General, icon::GEAR_SIX, "General"),
    (Section::Projects, icon::FOLDERS, "Projects"),
    (Section::Editing, icon::SCISSORS, "Edit"),
    (Section::Audio, icon::SPEAKER_HIGH, "Audio"),
    (Section::Performance, icon::GAUGE, "Performance"),
    (Section::Mcp, icon::PLUGS_CONNECTED, "MCP interface"),
    (Section::Shortcuts, icon::KEYBOARD, "Keyboard shortcuts"),
    (Section::Models, icon::CPU, "Models (local AI)"),
    (Section::Updates, icon::ARROW_CIRCLE_UP, "Updates"),
    (Section::Integrations, icon::PUZZLE_PIECE, "Plugins and accounts"),
    (Section::Import, icon::DOWNLOAD_SIMPLE, "Import"),
    (Section::About, icon::INFO, "About Cutline"),
];

impl App {
    pub fn start_mcp(&mut self) {
        self.mcp = None;
        let token = cl_mcp::new_token();
        let mut srv = cl_mcp::McpServer::new(self.doc.clone(), Some(self.fonts.clone()));
        srv.read_only = self.settings.mcp_read_only;
        let closed = srv.closed.clone();
        closed.store(self.screen != crate::app::Screen::Editor, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        match srv.serve_http_until(self.settings.mcp_port, token.clone(), stop.clone()) {
            Ok((addr, thread)) => {
                let info = serde_json::json!({ "url": format!("http://127.0.0.1:{}/mcp", addr.port()), "token": token, "read_only": self.settings.mcp_read_only });
                let _ = std::fs::create_dir_all(paths::data_dir());
                let _ = std::fs::write(
                    paths::data_dir().join("mcp.json"),
                    serde_json::to_string_pretty(&info).unwrap_or_default(),
                );
                self.mcp = Some(McpRunning {
                    port: addr.port(),
                    token,
                    read_only: self.settings.mcp_read_only,
                    closed,
                    stop,
                    thread: Some(thread),
                });
            }
            Err(e) => {
                self.settings.mcp_enabled = false;
                self.settings_error = Some(format!("MCP: {e}"));
            }
        }
    }

    pub fn stop_mcp(&mut self) {
        self.mcp = None;
        let _ = std::fs::remove_file(paths::data_dir().join("mcp.json"));
    }

    pub fn settings_window(&mut self, ctx: &egui::Context) {
        self.poll_pack_downloads();
        if !self.settings_open {
            return;
        }
        // The sidebar reaches the edge: a shared frame without inner margin
        let modal = crate::dialog::modal(ctx, "settings")
            .frame(crate::dialog::frame(ctx).inner_margin(0))
            .show(ctx, |ui| {
                ui.set_width(700.0);
                ui.set_height(470.0);
                ui.horizontal_top(|ui| {
                    // Navigation
                    egui::Frame::default()
                        .fill(theme::BG_APP())
                        .corner_radius(egui::CornerRadius {
                            nw: theme::R_WIN as u8,
                            sw: theme::R_WIN as u8,
                            ne: 0,
                            se: 0,
                        })
                        .inner_margin(theme::PAD_CARD_L)
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(170.0);
                                ui.set_height(446.0);
                                ui.label(
                                    RichText::new(crate::tr("Settings"))
                                        .strong()
                                        .size(theme::FS_TITLE),
                                );
                                ui.add_space(12.0);
                                // all entries together as tall as 14 with 28 px used to be: the window keeps its size
                                let sp = ui.spacing().item_spacing.y;
                                let row_h = 14.0 * (28.0 + sp) / SECTIONS.len() as f32 - sp;
                                for (s, g, label) in SECTIONS {
                                    let active = self.settings_section == s;
                                    let (r, resp) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), row_h),
                                        egui::Sense::click(),
                                    );
                                    if active {
                                        ui.painter().rect_filled(r, theme::R_CARD, theme::BG_RAISED());
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(r, theme::R_CARD, theme::BG_CARD());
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
                                        egui::FontId::proportional(14.0), // icon glyph in the control
                                        col,
                                    );
                                    // accent only on the icon, the text stays neutral
                                    ui.painter().text(
                                        r.left_center() + vec2(32.0, 0.0),
                                        egui::Align2::LEFT_CENTER,
                                        crate::tr(label),
                                        egui::FontId::proportional(theme::FS_TEXT),
                                        if active { theme::TEXT() } else { col },
                                    );
                                    if resp.clicked() {
                                        self.settings_section = s;
                                    }
                                }
                            })
                        });
                    // Content
                    ui.vertical(|ui| {
                        // fixed width, otherwise the window jumps when switching sections
                        ui.set_width(514.0);
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            let title = SECTIONS
                                .iter()
                                .find(|s| s.0 == self.settings_section)
                                .map(|s| s.2)
                                .unwrap_or("");
                            ui.label(RichText::new(crate::tr(title)).strong().size(theme::FS_TITLE));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add_space(10.0);
                                    if theme::icon_button(
                                        ui,
                                        icon::X,
                                        "Close (Esc)",
                                        true,
                                        false,
                                    )
                                    .clicked()
                                    {
                                        self.settings_open = false;
                                    }
                                    if self.settings_section.resettable()
                                        && theme::icon_button(
                                            ui,
                                            icon::ARROW_COUNTER_CLOCKWISE,
                                            "Reset this section",
                                            true,
                                            false,
                                        )
                                        .clicked()
                                    {
                                        self.reset_settings_section(ui.ctx());
                                    }
                                },
                            );
                        });
                        ui.add_space(8.0);
                        // A fixed area in its own Ui: wide or short content no longer changes
                        // the window size
                        let area = egui::Rect::from_min_size(ui.cursor().min, vec2(514.0, 410.0));
                        ui.allocate_rect(area, egui::Sense::hover());
                        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(area));
                        body.set_clip_rect(area.intersect(ui.clip_rect()));
                        let ui = &mut body;
                        egui::ScrollArea::vertical()
                            .id_salt("settings-body")
                            .auto_shrink([false, false])
                            .max_height(410.0)
                            .show(ui, |ui| {
                                egui::Frame::default()
                                    .inner_margin(egui::Margin {
                                        left: 8,
                                        right: 16,
                                        top: 0,
                                        bottom: 8,
                                    })
                                    .show(ui, |ui| {
                                        ui.set_width(490.0);
                                        self.settings_body(ui);
                                    });
                            });
                    });
                });
            });
        self.contents_dialog(ctx);
        if modal.should_close() && self.contents_dialog.is_none() {
            self.settings_open = false;
        }
        if !self.settings_open {
            self.settings.save();
            self.brand_flush();
        }
    }

    /// Integrations with a toggle; switched-off ones are grayed out. Content packs are under „Content“.
    pub fn plugins_settings(&mut self, ui: &mut egui::Ui) {
        let lang = self.i18n.lang().code().to_string();
        let mut toggled = None;
        for p in self
            .plugins
            .plugins
            .iter()
            .filter(|p| p.manifest.plugin.kind == cl_plugin::PluginKind::Integration)
        {
            let m = &p.manifest.plugin;
            let mut on = p.enabled;
            egui::Frame::default()
                .fill(theme::BG_RAISED())
                .corner_radius(theme::R_CARD)
                .inner_margin(theme::PAD_CARD_L)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if !on {
                        ui.set_opacity(0.45);
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(cl_plugin::localized(&m.name, &lang)).strong());
                        ui.label(RichText::new(format!("v{} · {}", m.version, m.license)).small().color(theme::TEXT_DIM()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.set_opacity(1.0);
                            if widgets::toggle(ui, &mut on) {
                                toggled = Some((m.id.clone(), on));
                            }
                        });
                    });
                    ui.label(RichText::new(cl_plugin::localized(&m.description, &lang)).small().color(theme::TEXT_DIM()));
                });
            ui.add_space(6.0);
        }
        if let Some((id, on)) = toggled {
            self.set_plugin_enabled(&id, on);
        }
    }

    /// Reset the current section to the default and re-apply everything that otherwise only takes effect at startup.
    fn reset_settings_section(&mut self, ctx: &egui::Context) {
        let s = self.settings_section;
        if !self.settings.reset(s) {
            return;
        }
        match s {
            Section::General => {
                theme::set_animations(self.settings.animations);
                theme::set_accent(&self.settings.accent);
                theme::select(ctx, &self.settings.theme);
                theme::apply(ctx);
                self.ui_scale = self.settings.ui_scale;
                ctx.set_zoom_factor(self.ui_scale);
            }
            Section::Audio => {
                crate::audio::set_output_device(None);
                if self.playing {
                    self.restart_audio();
                }
            }
            Section::Shortcuts => self.capture_key = None,
            Section::Brand => self.set_brand(ctx, Default::default()),
            _ => {}
        }
        self.settings.save();
        self.toast("Section reset");
    }

    fn settings_body(&mut self, ui: &mut egui::Ui) {
        if let Some(e) = self.settings_error.clone() {
            egui::Frame::default()
                .fill(theme::DANGER.linear_multiply(0.15))
                .corner_radius(theme::R_CARD)
                .inner_margin(theme::PAD_CARD)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}  {e}", icon::WARNING_CIRCLE)).color(theme::DANGER_TEXT()));
                        if theme::icon_button(ui, icon::X, "", true, false).clicked() {
                            self.settings_error = None;
                        }
                    });
                });
            ui.add_space(6.0);
        }
        match self.settings_section {
            Section::General => {
                theme::row(ui, "Language", |ui| {
                    egui::ComboBox::from_id_salt("set-lang")
                        .selected_text(crate::tr(self.i18n.lang().native_name()))
                        .show_ui(ui, |ui| {
                            // pseudo-language only in developer builds (debug or CUTLINE_SHOTS)
                            let dev = cfg!(debug_assertions) || std::env::var_os("CUTLINE_SHOTS").is_some();
                            for l in cl_i18n::Lang::ALL.into_iter().filter(|l| dev || *l != cl_i18n::Lang::Pseudo) {
                                if ui
                                    .selectable_label(
                                        self.i18n.lang() == l,
                                        crate::tr(l.native_name()),
                                    )
                                    .clicked()
                                {
                                    self.i18n.set_lang(l);
                                    self.settings.lang = l.code().into();
                                    // pack names in the new language
                                    self.refresh_catalog();
                                }
                            }
                        });
                });
                theme::row(ui, "Theme", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let mut opts: Vec<(&str, &str, Option<&theme::Palette>)> =
                            vec![("system", "System", None)];
                        opts.extend(theme::PALETTES.iter().map(|p| (p.id, p.name, Some(p))));
                        for (id, name, pal) in opts {
                            let on = self.settings.theme == id;
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(66.0, 50.0), egui::Sense::click());
                            let pnt = ui.painter();
                            let sw = egui::Rect::from_min_size(r.min, egui::vec2(66.0, 34.0));
                            match pal {
                                Some(p) => {
                                    pnt.rect_filled(sw, theme::R_CARD, p.bg_app);
                                    pnt.rect_filled(sw.shrink2(egui::vec2(8.0, 7.0)), theme::R_CTRL, p.bg_card);
                                    pnt.rect_filled(egui::Rect::from_min_size(sw.min + egui::vec2(14.0, 12.0), egui::vec2(26.0, 4.0)), 2.0, theme::accent_for(p));
                                    pnt.rect_filled(egui::Rect::from_min_size(sw.min + egui::vec2(14.0, 19.0), egui::vec2(18.0, 3.0)), 1.5, p.text_dim);
                                }
                                None => {
                                    let (a, b) = (&theme::PALETTES[0], &theme::PALETTES[3]);
                                    pnt.rect_filled(sw, theme::R_CARD, b.bg_app);
                                    let left = egui::Rect::from_min_max(sw.min, egui::pos2(sw.center().x, sw.bottom()));
                                    pnt.with_clip_rect(left).rect_filled(sw, theme::R_CARD, a.bg_app);
                                    pnt.text(sw.center(), egui::Align2::CENTER_CENTER, icon::CIRCLE_HALF, egui::FontId::proportional(15.0), egui::Color32::from_gray(140)); // icon glyph in the mini preview
                                }
                            }
                            let stroke = if on {
                                egui::Stroke::new(2.0_f32, theme::ACCENT())
                            } else if resp.hovered() {
                                egui::Stroke::new(1.0_f32, theme::TEXT_DIM())
                            } else {
                                egui::Stroke::new(1.0_f32, theme::BORDER())
                            };
                            pnt.rect_stroke(sw, theme::R_CARD, stroke, egui::StrokeKind::Outside);
                            pnt.text(
                                egui::pos2(sw.center().x, r.bottom() - 6.0),
                                egui::Align2::CENTER_CENTER,
                                crate::tr(name),
                                egui::FontId::proportional(theme::FS_HINT),
                                if on { theme::TEXT() } else { theme::TEXT_DIM() },
                            );
                            if resp.clicked() {
                                self.settings.theme = id.to_string();
                                theme::select(ui.ctx(), id);
                                self.settings.save();
                            }
                        }
                    });
                });
                theme::row(ui, "Accent color", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let mut pick = None;
                        for (id, name, dark, light) in theme::ACCENTS {
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                            let c = match (id, theme::pal().dark) {
                                ("auto", _) => theme::pal().accent,
                                (_, true) => dark,
                                _ => light,
                            };
                            let on = self.settings.accent == id;
                            ui.painter().circle_filled(r.center(), 9.0, c);
                            if on || resp.hovered() {
                                let s = if on { egui::Stroke::new(2.0_f32, theme::TEXT()) } else { egui::Stroke::new(1.0_f32, theme::TEXT_DIM()) };
                                ui.painter().circle_stroke(r.center(), 11.5, s);
                            }
                            if resp.on_hover_text(crate::tr(name)).clicked() {
                                pick = Some(id.to_string());
                            }
                        }
                        // Own color: color picker, saved as „#RRGGBB“
                        let custom = self.settings.accent.starts_with('#');
                        let [r, g, b, _] = theme::ACCENT().to_array();
                        let mut rgb = egui::Color32::from_hex(&self.settings.accent).map_or([r, g, b], |c| [c.r(), c.g(), c.b()]);
                        ui.add_space(4.0);
                        if ui.color_edit_button_srgb(&mut rgb).on_hover_text(crate::tr("Custom color")).changed() {
                            pick = Some(format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]));
                        }
                        if custom {
                            ui.label(RichText::new(crate::tr("Custom color")).small().color(theme::TEXT_DIM()));
                        }
                        if let Some(spec) = pick {
                            theme::set_accent(&spec);
                            self.settings.accent = spec;
                            // shortcut: saves every frame while dragging in the color picker, possibly save only on close
                            self.settings.save();
                            theme::apply(ui.ctx());
                        }
                    });
                });
                // Arrangement of the large panels (tiles with a mini sketch), see layout.rs
                self.arrangement_settings(ui);
                if widgets::toggle_row(ui, "Animations", &mut self.settings.animations) {

                    theme::set_animations(self.settings.animations);
                    let ctx = ui.ctx().clone();
                    theme::apply(&ctx);
                }
                widgets::toggle_row(ui, "Scrollbar in the timeline", &mut self.settings.timeline_scrollbar);
                theme::row(ui, "Interface", |ui| {
                    let mut v = self.settings.ui_scale;
                    let e = Slider::new(&mut v, 0.6..=2.0)
                        .percent()
                        .default(1.0)
                        .show(ui);
                    if e.commit {
                        let ctx = ui.ctx().clone();
                        self.set_ui_scale(&ctx, v);
                    }
                });
                widgets::toggle_row(
                    ui,
                    "Show projects on startup",
                    &mut self.settings.start_on_home,
                );
                widgets::toggle_row(ui, "Go to projects when closing", &mut self.settings.close_to_home);
                // Tour and introduction are in the main menu
            }
            Section::Projects => {
                theme::row(ui, "Project folder", |ui| {
                    let d = paths::projects_dir();
                    let full = d.display().to_string();
                    let n = full.chars().count();
                    let short = if n > 40 {
                        format!("…{}", full.chars().skip(n - 38).collect::<String>())
                    } else {
                        full.clone()
                    };
                    if ui
                        .add(theme::ghost(format!("{}  {short}", icon::FOLDER_OPEN)))
                        .on_hover_text(format!("{}\n{full}", crate::tr("Open in Explorer")))
                        .clicked()
                    {
                        let _ = std::fs::create_dir_all(&d);
                        crate::home::reveal(&d);
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_space(theme::LABEL_W + 6.0);
                    if ui.add(theme::secondary(format!("{}  Change …", icon::FOLDER_SIMPLE_PLUS))).on_hover_text(crate::tr("Existing projects are moved along")).clicked() {
                        if let Some(new) = crate::dialog().set_title(crate::tr("New projects folder")).pick_folder() {
                            self.change_projects_dir(new);
                        }
                    }
                    if self.settings.projects_dir.is_some()
                        && ui.add(theme::ghost("Default")).on_hover_text(crate::tr("Back to the data folder")).clicked()
                    {
                        self.change_projects_dir(paths::data_dir().join("Projects"));
                    }
                });
                theme::section(ui, "Save");
                widgets::toggle_row(ui, "Auto save", &mut self.settings.autosave);
                theme::row(ui, "Backup every", |ui| {
                    let mut v = self.settings.backup_minutes as f32;
                    if Slider::new(&mut v, 1.0..=60.0).suffix(" min").decimals(0).default(5.0).show(ui).changed {
                        self.settings.backup_minutes = v.round() as u32;
                    }
                });
                theme::row(ui, "Keep", |ui| {
                    let mut v = self.settings.backup_keep as f32;
                    if Slider::new(&mut v, 3.0..=100.0).decimals(0).default(30.0).show(ui).changed {
                        self.settings.backup_keep = v.round() as usize;
                    }
                });
                theme::section(ui, "New projects");
                theme::row(ui, "Frame rate", |ui| {
                    egui::ComboBox::from_id_salt("set-new-fps")
                        .selected_text(crate::tr(format!("{} fps", theme::dec(self.settings.new_fps.as_f64(), 3))))
                        .show_ui(ui, |ui| {
                            for f in FPS_CHOICES {
                                let r = cl_core::Rational::parse(f).unwrap_or_default();
                                ui.selectable_value(&mut self.settings.new_fps, r, crate::tr(format!("{f} fps")));
                            }
                        });
                });
                theme::section(ui, "Export");
                widgets::toggle_row(ui, "Chapters from markers", &mut self.settings.export_chapters);
                ui.add_enabled_ui(self.settings.export_chapters, |ui| {
                    widgets::toggle_row(ui, "Hint for chapters under 10 s", &mut self.settings.chapter_hint);
                });
            }
            Section::Library => {
                for (k, name) in crate::library::Kind::ALL {
                    theme::section(ui, name);
                    for d in self.library.linked(k) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}  {}", icon::LINK_SIMPLE, crate::paths::shown(&d))).small());
                            if theme::icon_button(ui, icon::X, "Unlink", true, false).clicked() {
                                self.library.unlink_folder(k, &d);
                            }
                        });
                    }
                    if ui.add(theme::secondary(format!("{}  Link folder …", icon::FOLDER_SIMPLE_PLUS))).clicked() {
                        if let Some(d) = crate::dialog().pick_folder() {
                            self.library.link_folder(k, d);
                        }
                    }
                }
                theme::section(ui, "Plugins");
                widgets::toggle_row(ui, "Add downloads to the library", &mut self.settings.lib_downloads);
            }
            Section::Audio => {
                // Query the device list once per opening (the query is not cheap)
                let list_id = egui::Id::new("audio-devices");
                let devices: Vec<String> = ui.data(|d| d.get_temp(list_id)).unwrap_or_else(|| {
                    let v = crate::audio::output_devices();
                    ui.data_mut(|d| d.insert_temp(list_id, v.clone()));
                    v
                });
                let before = self.settings.audio_device.clone();
                theme::row(ui, "Output device", |ui| {
                    egui::ComboBox::from_id_salt("set-audio-out")
                        .width(300.0)
                        .selected_text(self.settings.audio_device.clone().unwrap_or_else(|| crate::tr("System default")))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.settings.audio_device, None, crate::tr("System default"));
                            for d in &devices {
                                ui.selectable_value(&mut self.settings.audio_device, Some(d.clone()), d);
                            }
                        });
                });
                if before != self.settings.audio_device {
                    crate::audio::set_output_device(self.settings.audio_device.clone());
                    if self.playing {
                        self.restart_audio();
                    }
                }
                widgets::toggle_row(ui, "Sound while dragging the playhead", &mut self.settings.scrub_audio);
                widgets::toggle_row(ui, "Play a sound when an export is finished", &mut self.settings.export_sound);
                theme::section(ui, "New projects");
                theme::row(ui, "Channels", |ui| {
                    egui::ComboBox::from_id_salt("set-channels")
                        .selected_text(crate::tr(self.settings.new_channels.name()))
                        .show_ui(ui, |ui| {
                            for (c, n) in cl_core::Channels::ALL {
                                ui.selectable_value(&mut self.settings.new_channels, c, crate::tr(n));
                            }
                        });
                });
                // Channels of the open project: project tab → format
            }
            Section::Editing => {
                theme::row(ui, "Image duration", |ui| {
                    Slider::new(&mut self.settings.image_duration, 0.5..=30.0)
                        .suffix(" s")
                        .decimals(1)
                        .default(5.0)
                        .show(ui)
                });
                theme::row(ui, "Text duration", |ui| {
                    Slider::new(&mut self.settings.text_duration, 0.5..=30.0)
                        .suffix(" s")
                        .decimals(1)
                        .default(3.0)
                        .show(ui)
                });
                theme::row(ui, "Transition", |ui| {
                    Slider::new(&mut self.settings.transition_duration, 0.1..=3.0)
                        .suffix(" s")
                        .decimals(1)
                        .default(0.5)
                        .show(ui)
                });
                theme::row(ui, "Animation", |ui| {
                    Slider::new(&mut self.settings.anim_duration, 0.1..=3.0)
                        .suffix(" s")
                        .decimals(1)
                        .default(0.5)
                        .show(ui)
                });
                // Magnet and snapping: timeline bar (P / N)
            }
            Section::Performance => {
                // the preview quality itself only on the player chip (one place)
                theme::section(ui, "Preview");
                if widgets::toggle_row(ui, "Adjust preview quality automatically during playback", &mut self.settings.auto_quality) {
                    self.settings.save();
                }
                ui.add_space(8.0);
                theme::section(ui, "Hardware encoding");
                theme::row(ui, "Encoder", |ui| {
                    use cl_export::Encoder;
                    // only the paths whose test run worked here (detection in the background)
                    let found = crate::proxy::found_encoders();
                    if found.is_none() {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
                    }
                    let found = found.unwrap_or(&[]);
                    let mut choices = vec![("auto", "Automatic")];
                    choices.extend(
                        Encoder::AUTO
                            .into_iter()
                            .filter(|e| *e == Encoder::Software || found.contains(e))
                            .map(|e| (e.id(), crate::export_ui::encoder_name(e))),
                    );
                    // chosen path not found here (anymore): counts as automatic
                    let cur = choices.iter().find(|c| c.0 == self.settings.hw_encoder).unwrap_or(&choices[0]).0;
                    let name = |id: &str| choices.iter().find(|c| c.0 == id).map_or("", |c| c.1);
                    egui::ComboBox::from_id_salt("set-hw-enc").selected_text(crate::tr(name(cur))).show_ui(ui, |ui| {
                        for (id, n) in &choices {
                            if ui.selectable_label(*id == cur, crate::tr(*n)).clicked() {
                                self.settings.hw_encoder = id.to_string();
                                crate::proxy::set_encoder_pref(id);
                                self.settings.save();
                            }
                        }
                    });
                });
                ui.add_space(8.0);
                self.proxy_settings(ui);
                ui.add_space(8.0);
                theme::section(ui, "Cache");
                // recount the size at most every 2 s
                if self.cache_size.is_none_or(|(t, _)| t.elapsed().as_secs_f32() > 2.0) {
                    let n = paths::dir_size(&paths::cache_dir())
                        + paths::dir_size(&paths::data_dir().join("thumbs"));
                    self.cache_size = Some((std::time::Instant::now(), n));
                }
                let bytes = self.cache_size.map(|c| c.1).unwrap_or(0);
                theme::row(ui, "Used~occupied", |ui| {
                    ui.label(RichText::new(crate::props::fmt_bytes(bytes)).strong());
                    if ui
                        .add(theme::secondary(format!("{}  Clear cache", icon::BROOM)))
                        .on_hover_text(crate::tr("Proxies, previews and project images. Created again when needed."))
                        .clicked()
                    {
                        // masks and SVG images of older projects are in the cache too: leave them
                        paths::clear_dir(&paths::cache_dir(), paths::CACHE_KEEP);
                        paths::clear_dir(&paths::data_dir().join("thumbs"), &[]);
                        self.fx_thumbs.clear();
                        self.fx_thumbs_requested.clear();
                        self.cache_size = None;
                        self.invalidate_preview();
                        self.toast(format!("{} {}", icon::CHECK, crate::tr("Cache cleared")));
                    }
                });
                // renders of compound clips (shared by all projects, inside the cache above; kept below
                // a cap): those the open project does not use can go, they render again when needed
                if self.compounds.size.is_none_or(|(t, _)| t.elapsed().as_secs_f32() > 2.0) {
                    self.compounds.size = Some((std::time::Instant::now(), paths::dir_size(cl_core::compound_dir())));
                }
                let renders = self.compounds.size.map(|c| c.1).unwrap_or(0);
                theme::row(ui, "Compounds", |ui| {
                    ui.label(RichText::new(crate::props::fmt_bytes(renders)).strong());
                    if ui.add(theme::secondary(format!("{}  Remove unused", icon::BROOM))).clicked() {
                        self.clear_unused_renders();
                        self.cache_size = None;
                        self.toast(format!("{} {}", icon::CHECK, crate::tr("Cache cleared")));
                    }
                });
                theme::row(ui, "Clean up", |ui| {
                    let name = |d: u32| match d {
                        0 => crate::tr("Never"),
                        d => crate::tr(format!("Older than {d} days")),
                    };
                    egui::ComboBox::from_id_salt("set-cache-days")
                        .selected_text(name(self.settings.cache_days))
                        .show_ui(ui, |ui| {
                            for d in [0, 7, 30, 90] {
                                ui.selectable_value(&mut self.settings.cache_days, d, name(d));
                            }
                        });
                });
            }
            Section::Mcp => {
                let mut on = self.settings.mcp_enabled;
                if widgets::toggle_row(ui, "Enable MCP server", &mut on) {
                    self.settings.mcp_enabled = on;
                    if on {
                        self.start_mcp();
                    } else {
                        self.stop_mcp();
                    }
                }
                let running = self
                    .mcp
                    .as_ref()
                    .map(|m| (m.port, m.token.clone(), m.read_only));
                ui.add_enabled_ui(running.is_none(), |ui| {
                    theme::row(ui, "Port", |ui| {
                        ui.add(
                            egui::DragValue::new(&mut self.settings.mcp_port).range(1024..=65535),
                        )
                    });
                    widgets::toggle_row(
                        ui,
                        "Read only (allow no changes)",
                        &mut self.settings.mcp_read_only,
                    );
                });
                if let Some((port, token, ro)) = running {
                    theme::section(ui, "Connection");
                    theme::row(ui, "Status", |ui| {
                        ui.label(
                            RichText::new(crate::tr(format!(
                                "{}  active on port {port}{}",
                                icon::CIRCLE,
                                if ro { " · read only" } else { "" }
                            )))
                            .color(theme::TEXT()),
                        )
                    });
                    theme::row(ui, "Address", |ui| {
                        ui.monospace(format!("http://127.0.0.1:{port}/mcp"))
                    });
                    theme::row(ui, "Token", |ui| {
                        ui.monospace(format!("{}…", &token[..10.min(token.len())]));
                        if theme::icon_button(
                            ui,
                            icon::ARROWS_CLOCKWISE,
                            "Generate new token (old clients lose access)",
                            true,
                            false,
                        )
                        .clicked()
                        {
                            self.start_mcp();
                        }
                    });
                    ui.add_space(6.0);
                    if ui
                        .add(theme::primary(format!(
                            "{}  Copy client configuration",
                            icon::COPY
                        )))
                        .clicked()
                    {
                        let cfg = serde_json::json!({ "mcpServers": { "cutline": {
                            "type": "http", "url": format!("http://127.0.0.1:{port}/mcp"),
                            "headers": { "Authorization": format!("Bearer {token}") } } } });
                        ui.ctx()
                            .copy_text(serde_json::to_string_pretty(&cfg).unwrap_or_default());
                        self.toast("MCP configuration copied");
                    }
                    ui.label(
                        RichText::new(crate::tr(format!(
                            "Also saved in {}",
                            paths::data_dir().join("mcp.json").display()
                        )))
                        .small()
                        .color(theme::TEXT_DIM()),
                    );
                } else if self.settings.mcp_enabled {
                    ui.label(
                        RichText::new(crate::tr("Server starting …"))
                            .small()
                            .color(theme::TEXT_DIM()),
                    );
                }
                theme::section(ui, "Without the running app (stdio)");
                ui.label(
                    RichText::new(crate::tr("cutline --mcp project.cutline"))
                        .monospace()
                        .color(theme::TEXT_DIM()),
                );
            }
            Section::Shortcuts => self.shortcuts_settings(ui),
            Section::Updates => self.updates_settings(ui),
            Section::Integrations => self.integrations_settings(ui),
            Section::Contents => self.contents_settings(ui),
            Section::Brand => self.brand_settings(ui),
            Section::Import => self.import_settings(ui),
            Section::Models => self.models_settings(ui),
            Section::About => {
                ui.horizontal(|ui| theme::wordmark(ui, 34.0));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(crate::tr(format!(
                        "Version {} · MPL-2.0",
                        env!("CARGO_PKG_VERSION")
                    )));
                    if ui.add(theme::ghost(format!("{}  What's new", icon::SPARKLE))).clicked() {
                        self.updater.view = Some(crate::update::View::News(crate::update::embedded_notes()));
                    }
                });
                ui.label(RichText::new(crate::tr("The open video editor for creators. Easy to use, fast, entirely on your computer.")).color(theme::TEXT_DIM()));
                ui.add_space(8.0);
                let (e, f, t) = (
                    cl_fx::EFFECTS.len(),
                    cl_fx::FILTERS.len(),
                    cl_fx::TRANSITIONS.len(),
                );
                ui.label(RichText::new(crate::tr(format!(
                    "{e} effects · {f} filters · {t} transitions · {} stickers · {} sound effects · {} text templates",
                    cl_fx::stickers::STICKERS.len(),
                    cl_fx::sfx::SFX.len(),
                    cl_fx::text::TEMPLATES.len()
                )))
                .small()
                .color(theme::TEXT_DIM()));
                ui.label(
                    RichText::new(crate::tr(format!(
                        "{} plugins loaded",
                        self.plugins.plugins.len()
                    )))
                    .small()
                    .color(theme::TEXT_DIM()),
                );
                ui.add_space(8.0);
                crate::applog::about_buttons(self, ui);
                if crate::report::available() {
                    widgets::toggle_row(ui, "Send error reports", &mut self.settings.send_reports);
                }
                crate::report::feedback_ui(ui, self);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apps_stay_english_under_a_german_system_language() {
        let _g = crate::paths::test_lock();
        let old = std::env::var_os("LANG");
        std::env::set_var("LANG", "de_DE.UTF-8");
        let lang = AppSettings::default().lang();
        match old {
            Some(v) => std::env::set_var("LANG", v),
            None => std::env::remove_var("LANG"),
        }
        assert_eq!(lang, cl_i18n::Lang::En);
    }

    /// Audit finding: with two windows open, one window's autosave wrote back its old copy of every
    /// setting, undoing the other window's theme, folder and recent projects.
    #[test]
    fn a_second_window_keeps_the_other_windows_settings() {
        let _home = crate::paths::TestHome::new();
        let mut a = AppSettings::load();
        a.save();
        // the other window (another process) changes the theme and opens a project
        let p = AppSettings::path();
        let mut other: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        other["theme"] = "light".into();
        other["recent"] = serde_json::json!(["other.cutline"]);
        crate::paths::write_atomic(&p, other.to_string()).unwrap();
        a.accent = "#FF0000".into();
        a.add_recent(std::path::Path::new("mine.cutline"));
        a.save();
        let back: AppSettings = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(back.theme, "light", "the other window's change stays");
        assert_eq!(back.accent, "#FF0000", "this window's change lands");
        assert_eq!(back.recent, [std::path::PathBuf::from("mine.cutline"), "other.cutline".into()]);
        // a file this window cannot read is not replaced
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        a.theme = "gray".into();
        a.save();
        assert!(p.is_dir());
    }

    #[test]
    fn mcp_restarts_at_once_on_the_same_port() {
        let start = |port| {
            let doc = Arc::new(std::sync::Mutex::new(cl_core::Document::new(cl_core::Project::new("t"))));
            let stop = Arc::new(AtomicBool::new(false));
            let (addr, t) = cl_mcp::McpServer::new(doc, None).serve_http_until(port, "x".into(), stop.clone())?;
            Ok::<_, std::io::Error>(McpRunning { port: addr.port(), token: "x".into(), read_only: false, closed: Default::default(), stop, thread: Some(t) })
        };
        // Restarting on the port just freed must work every time. Seen in CI on Linux: the bind
        // failed five times in a row with AddrInUse while other tests were starting FFmpeg – a
        // forked child still held the old socket. `serve_http_until` waits for that.
        for _ in 0..5 {
            let first = start(0).unwrap();
            let port = first.port;
            drop(first);
            let again = start(port).map(|a| a.port);
            assert_eq!(again.ok(), Some(port), "port free right after stopping");
        }
    }

    #[test]
    fn new_fps_reads_old_whole_numbers_and_exact_rates() {
        let old: AppSettings = serde_json::from_str(r#"{"new_fps":25}"#).unwrap();
        assert_eq!(old.new_fps, cl_core::Rational::new(25, 1));
        let mut s = AppSettings::default();
        s.new_fps = cl_core::Rational::parse("29.97").unwrap();
        let back: AppSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.new_fps, s.new_fps);
        // 0.8/0.9 wrote the fraction under the old name; only `new_rate` is written now
        let v089: AppSettings = serde_json::from_str(r#"{"new_fps":{"num":25,"den":1}}"#).unwrap();
        assert_eq!(v089.new_fps, cl_core::Rational::new(25, 1));
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"new_rate\"") && !json.contains("\"new_fps\""));
        assert!(FPS_CHOICES.iter().all(|f| cl_core::Rational::parse(f).is_some()));
    }

    /// Error reports are opt-in: files from before the setting existed load as off
    #[test]
    fn error_reports_are_off_for_old_and_new_settings() {
        let old: AppSettings = serde_json::from_str(r#"{"onboarding_done":true,"auto_update":true}"#).unwrap();
        assert!(!old.send_reports && old.onboarding_done);
        assert!(!AppSettings::default().send_reports);
        let on: AppSettings = serde_json::from_str(r#"{"send_reports":true}"#).unwrap();
        assert!(on.send_reports);
    }

    /// The update popup is on for old files and new settings; switched off it stays off
    #[test]
    fn update_popup_loads_on_and_round_trips() {
        let old: AppSettings = serde_json::from_str(r#"{"auto_update":true}"#).unwrap();
        assert!(old.update_popup && AppSettings::default().update_popup);
        let mut s = AppSettings::default();
        s.update_popup = false;
        let back: AppSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(!back.update_popup);
    }

    #[test]
    fn hidden_packs_load_from_old_files_and_round_trip() {
        let old: AppSettings = serde_json::from_str(r#"{"plugin_states":{"p":true}}"#).unwrap();
        assert!(old.hidden_packs.is_empty());
        let mut s = AppSettings::default();
        s.hidden_packs = vec![cl_fx::catalog::STANDARD.into()];
        let back: AppSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.hidden_packs, s.hidden_packs);
    }

    /// Hand-edited, foreign or old files: foreign fields do no harm, missing ones come
    /// from the default, nonsense values land in the allowed range.
    #[test]
    fn odd_settings_files_are_sanitized() {
        let mut s: AppSettings = serde_json::from_str(
            r#"{"lang":"en","unbekannt":{"x":[1,2]},"ui_scale":99,"image_duration":-3,"text_duration":1e30,
                "transition_duration":0,"anim_duration":1e-9,"backup_minutes":0,"backup_keep":999999,
                "new_rate":{"num":30,"den":0},"proxy_h":0}"#,
        )
        .unwrap();
        assert_eq!(s.lang, "en");
        s.sanitize();
        assert_eq!((s.ui_scale, s.image_duration, s.text_duration), (2.0, 0.5, 30.0));
        assert_eq!((s.transition_duration, s.anim_duration), (0.1, 0.1));
        assert_eq!((s.backup_minutes, s.backup_keep), (1, 500));
        assert_eq!(s.new_fps, cl_core::Rational::new(30, 1), "frame rate with denominator 0");
        assert_eq!(s.proxy_h, 540);
        // the saved choice stays, new settings start with 540p
        let kept: AppSettings = serde_json::from_str(r#"{"proxy_h":720}"#).unwrap();
        assert_eq!((kept.proxy_h, AppSettings::default().proxy_h), (720, 540));
        for bad in [r#"{"num":0,"den":1}"#, r#"{"num":100000,"den":1}"#, "0", "100000"] {
            let mut s: AppSettings = serde_json::from_str(&format!(r#"{{"new_rate":{bad}}}"#)).unwrap();
            s.sanitize();
            let f = s.new_fps.as_f64();
            assert!(f > 0.0 && f <= 240.0, "{bad}: {f}");
        }
        let mut ok: AppSettings = serde_json::from_str(r#"{"new_rate":{"num":24000,"den":1001}}"#).unwrap();
        ok.sanitize();
        assert_eq!(ok.new_fps, cl_core::Rational::new(24000, 1001));
        assert!(serde_json::from_str::<AppSettings>("{}").is_ok());
        // wrong type: error here; paths::read_json_or_quarantine then drops only that key
        assert!(serde_json::from_str::<AppSettings>(r#"{"ui_scale":"large"}"#).is_err());
    }

    /// Each section resets exactly its own values; history, language, project folder and sections with
    /// only two or three toggles stay untouched.
    #[test]
    fn reset_restores_only_its_section() {
        let changed = || {
            let mut s = AppSettings::default();
            s.lang = "en".into();
            s.recent = vec!["a.cutline".into()];
            s.projects_dir = Some("D:/p".into());
            s.onboarding_done = true;
            s.theme = "light".into();
            s.accent = "#FF0000".into();
            s.ui_scale = 1.4;
            s.layout.assets_right = true;
            s.layout_locked = true;
            s.backup_keep = 7;
            s.lib_downloads = false;
            s.scrub_audio = true;
            s.audio_device = Some("x".into());
            s.image_duration = 9.0;
            s.proxy_h = 1080;
            s.mcp_enabled = true;
            s.mcp_port = 9000;
            s.shortcuts.insert("undo".into(), "Q".into());
            s.auto_update = false;
            s.update_popup = false;
            s.plugin_states.insert("p".into(), true);
            s.import_capcut = false;
            s
        };
        let json = |s: &AppSettings| serde_json::to_value(s).unwrap();
        let (base, def) = (json(&changed()), json(&AppSettings::default()));
        let mut seen = std::collections::BTreeSet::new();
        for (sec, ..) in SECTIONS {
            let mut s = changed();
            let did = s.reset(sec);
            assert_eq!(did, sec.resettable(), "{sec:?}");
            let now = json(&s);
            for (k, v) in now.as_object().unwrap() {
                if *v != base[k] {
                    assert_eq!(*v, def[k], "{sec:?} does not reset {k} to the default");
                    assert!(seen.insert(k.clone()), "{k} belongs to two sections");
                }
            }
        }
        // everything changed can be reset via some section – except what stays on purpose
        let keep = [
            "lang", "recent", "projects_dir", "onboarding_done", "lib_downloads", "proxy_h", "mcp_enabled",
            "mcp_port", "auto_update", "update_popup", "plugin_states", "import_capcut",
        ];
        for (k, v) in base.as_object().unwrap() {
            if *v != def[k] {
                assert_eq!(seen.contains(k), !keep.contains(&k.as_str()), "{k}");
            }
        }
    }

    /// Reset in the „Brand Kit“ section clears the kit including `brand.json`, the settings
    /// stay (the logo copy stays, projects may point to it)
    #[test]
    fn brand_reset_empties_the_kit() {
        let mut app = crate::saving::tests::test_app();
        let mut kit = crate::brand::BrandKit::default();
        kit.colors.push(crate::brand::BrandColor { name: "Red".into(), rgb: [255, 0, 0] });
        kit.fonts[1] = Some("Poppins".into());
        let ctx = egui::Context::default();
        app.set_brand(&ctx, kit);
        assert_eq!(crate::brand::BrandKit::load(), app.brand);
        let before = serde_json::to_value(&app.settings).unwrap();
        app.settings_section = Section::Brand;
        app.reset_settings_section(&ctx);
        assert_eq!(app.brand, crate::brand::BrandKit::default());
        assert_eq!(crate::brand::BrandKit::load(), crate::brand::BrandKit::default());
        assert!(crate::brand::colors(&ctx).is_empty());
        assert_eq!(serde_json::to_value(&app.settings).unwrap(), before);
    }
}
