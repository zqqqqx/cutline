use crate::fx::*;
use crate::time::{Rational, Time};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

macro_rules! id_type {
    ($name:ident) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub uuid::Uuid);
        impl $name {
            pub fn new() -> Self {
                Self(uuid::Uuid::new_v4())
            }
        }
        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
        impl std::str::FromStr for $name {
            type Err = uuid::Error;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Ok(Self(s.parse()?))
            }
        }
    };
}
id_type!(ClipId);

impl ClipId {
    /// Derived, stable ID (e.g. for a second preview version of the same clip).
    pub fn derived(&self, salt: u128) -> Self {
        Self(uuid::Uuid::from_u128(self.0.as_u128() ^ salt))
    }
}
id_type!(TrackId);
id_type!(MediaId);
id_type!(SequenceId);

/// Raise this whenever a field is added whose loss would change the user's edit: older versions
/// then refuse the file instead of loading it and saving it back without that field.
pub const PROJECT_SCHEMA_VERSION: u32 = 11;

/// Compound clips inside compound clips: at most this many levels.
pub const MAX_NESTING: usize = 8;

static COMPOUND_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Folder of the compound renders; set once at startup, before a project loads.
pub fn set_compound_dir(dir: PathBuf) {
    let _ = COMPOUND_DIR.set(dir);
}

pub fn compound_dir() -> &'static Path {
    COMPOUND_DIR.get_or_init(|| std::env::temp_dir().join("cutline-compounds"))
}

/// A render of a compound clip (never relinked, archived or given a proxy).
pub fn is_compound_path(p: &Path) -> bool {
    p.parent() == Some(compound_dir())
}

/// FNV-1a: stable across runs and Rust versions (unlike `DefaultHasher`), so a render keeps its name.
fn fnv(h: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(h, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

const FNV_START: u64 = 0xcbf29ce484222325;

#[cfg(test)]
thread_local!(pub(crate) static KEY_HASHES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });

/// Content of a compound clip: its own timeline, shown outside as a pre-rendered media file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sequence {
    pub id: SequenceId,
    pub name: String,
    /// The compound's MediaRef in `Project::media` (path = render cache, set by `refresh_compounds`)
    pub media: MediaId,
    pub timeline: Timeline,
    /// Hash of `timeline` as last computed (never saved, never compared)
    #[serde(skip)]
    pub key: KeyCache,
}

/// The render-relevant hash of a sequence's timeline together with the timeline it was made from:
/// a refresh hashes again only when that timeline changed. Shared by clones (undo snapshots).
#[derive(Debug, Clone, Default)]
pub struct KeyCache(std::sync::Arc<std::sync::Mutex<Option<(Timeline, u64)>>>);

impl PartialEq for KeyCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Sequence {
    /// Hash of what the render depends on in the timeline: not names, locks, track heights, markers,
    /// beats, cut-out marks, labels or groups (changing those must not start a new render).
    fn timeline_key(&self) -> u64 {
        let mut g = self.key.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((tl, k)) = &*g {
            if *tl == self.timeline {
                return *k;
            }
        }
        #[cfg(test)]
        KEY_HASHES.with(|n| n.set(n.get() + 1));
        let mut t = self.timeline.clone();
        t.markers.clear();
        for tr in &mut t.tracks {
            (tr.name, tr.locked, tr.collapsed, tr.height) = (None, false, false, 1.0);
            for c in &mut tr.clips {
                c.beats.clear();
                (c.roto, c.label, c.group) = (None, None, None);
            }
        }
        let k = fnv(FNV_START, serde_json::to_string(&t).unwrap_or_default().as_bytes());
        *g = Some((self.timeline.clone(), k));
        k
    }
}

/// Up to this version bundled content had its old (German) ids and file names: such a project is
/// converted when it is opened (see [`crate::legacy`]) and saved in the current version from then on.
pub const LAST_GERMAN_ID_VERSION: u32 = 6;

/// Load error for a project saved by a newer Cutline (the UI translates it as a whole).
pub const NEWER_PROJECT: &str = "This project was saved with a newer version of Cutline. Please update Cutline.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub schema_version: u32,
    pub name: String,
    pub settings: ProjectSettings,
    pub media: Vec<MediaRef>,
    pub timeline: Timeline,
    /// Fonts that apply only to this project (copied along when archiving).
    pub project_fonts: Vec<PathBuf>,
    /// Contents of the compound clips
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sequences: Vec<Sequence>,
    /// Open compounds, innermost last: the sequence and the timeline of the level around it. While
    /// one is open its content is `timeline` (its entry in `sequences` is stale). Never saved: see
    /// [`Project::closed`].
    #[serde(skip)]
    pub open: Vec<(SequenceId, Timeline)>,
}

impl Project {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            schema_version: PROJECT_SCHEMA_VERSION,
            name: name.into(),
            settings: ProjectSettings::default(),
            media: Vec::new(),
            timeline: Timeline::default(),
            project_fonts: Vec::new(),
            sequences: Vec::new(),
            open: Vec::new(),
        }
    }

    /// The whole project with every open level put back (saving, export, archive): as a file has it.
    pub fn closed(&self) -> std::borrow::Cow<'_, Project> {
        if self.open.is_empty() {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut p = self.clone();
        while p.leave_level() {}
        p.refresh_compounds();
        // as leaving does: clips of a now shorter (or empty) content end with it
        crate::ops::clamp_to_compounds(&mut p);
        std::borrow::Cow::Owned(p)
    }

    /// Show the content of compound `id` as `timeline` (one level deeper). `false`: no such
    /// sequence, or it is open already.
    pub fn enter_level(&mut self, id: SequenceId) -> bool {
        if self.open.iter().any(|o| o.0 == id) {
            return false;
        }
        let Some(s) = self.sequences.iter().find(|s| s.id == id) else { return false };
        let parent = std::mem::replace(&mut self.timeline, s.timeline.clone());
        self.open.push((id, parent));
        true
    }

    /// One level out: the open content back into its sequence. `false` at the root.
    pub fn leave_level(&mut self) -> bool {
        let Some((id, parent)) = self.open.pop() else { return false };
        let inner = std::mem::replace(&mut self.timeline, parent);
        if let Some(s) = self.sequences.iter_mut().find(|s| s.id == id) {
            s.timeline = inner;
        }
        true
    }

    /// Does the content of compound media `m` contain (at any depth) one of `targets`?
    pub fn reaches(&self, m: MediaId, targets: &[SequenceId]) -> bool {
        let idx = self.seq_index();
        let Some(&start) = idx.get(&m) else { return false };
        // each sequence once (shared ones and loops cost nothing extra)
        let mut seen = vec![false; self.sequences.len()];
        let mut todo = vec![start];
        while let Some(i) = todo.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            if targets.contains(&self.sequences[i].id) {
                return true;
            }
            todo.extend(self.nested_in(&self.sequences[i].timeline, &idx));
        }
        false
    }

    /// Sequence index of every compound media.
    fn seq_index(&self) -> std::collections::HashMap<MediaId, usize> {
        self.sequences.iter().enumerate().map(|(i, s)| (s.media, i)).collect()
    }

    /// Compounds used inside `tl` (their sequence indices).
    fn nested_in(&self, tl: &Timeline, idx: &std::collections::HashMap<MediaId, usize>) -> Vec<usize> {
        tl.tracks
            .iter()
            .flat_map(|t| &t.clips)
            .filter_map(|c| match &c.content {
                ClipContent::Media { media, .. } if visit() => idx.get(media).copied(),
                _ => None,
            })
            .collect()
    }

    /// Compounds a clip of the project shows, at any depth (their media): from the main timeline
    /// and the levels around an open compound; `range`: only root clips that overlap it.
    pub fn used_compounds(&self, range: Option<(Time, Time)>) -> Vec<MediaId> {
        let idx = self.seq_index();
        let overlaps = |c: &Clip| range.is_none_or(|(a, b)| c.start < b && c.end() > a);
        let mut todo: Vec<usize> = std::iter::once(&self.timeline)
            .chain(self.open.iter().map(|o| &o.1))
            .flat_map(|tl| tl.tracks.iter().flat_map(|t| &t.clips))
            .filter(|c| overlaps(c))
            .filter_map(|c| match &c.content {
                ClipContent::Media { media, .. } => idx.get(media).copied(),
                _ => None,
            })
            .collect();
        let mut seen = vec![false; self.sequences.len()];
        let mut out = Vec::new();
        while let Some(i) = todo.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            out.push(self.sequences[i].media);
            todo.extend(self.nested_in(&self.sequences[i].timeline, &idx));
        }
        out
    }

    pub fn media(&self, id: MediaId) -> Option<&MediaRef> {
        self.media.iter().find(|m| m.id == id)
    }

    /// The content of a compound clip's media.
    pub fn compound_of(&self, media: MediaId) -> Option<&Sequence> {
        self.sequences.iter().find(|s| s.media == media)
    }

    /// The main timeline, those of all compound clips and, while one is open, the levels around it.
    pub fn timelines(&self) -> impl Iterator<Item = &Timeline> {
        std::iter::once(&self.timeline).chain(self.sequences.iter().map(|s| &s.timeline)).chain(self.open.iter().map(|o| &o.1))
    }

    /// Render name of a compound: hash over everything its picture and sound depend on (inner
    /// timeline, project size and rate, the media it uses including nested renders, project fonts).
    /// shortcut: fonts, LUTs and media changed on disk under the same name are not in the key, upgrade with "Render again"
    fn compound_key(&self, s: &Sequence) -> u64 {
        fn json<T: Serialize>(v: &T) -> String {
            serde_json::to_string(v).unwrap_or_default()
        }
        let st = &self.settings;
        let mut h = fnv(FNV_START, &s.timeline_key().to_le_bytes());
        h = fnv(h, format!("{}x{} {}/{} {}", st.width, st.height, st.fps.num, st.fps.den, json(&st.channels)).as_bytes());
        let mut seen = std::collections::HashSet::new();
        for c in s.timeline.tracks.iter().flat_map(|t| &t.clips) {
            if let Some(m) = match &c.content {
                ClipContent::Media { media, .. } if seen.insert(*media) => self.media(*media),
                _ => None,
            } {
                h = fnv(h, json(m).as_bytes());
            }
        }
        fnv(h, json(&self.project_fonts).as_bytes())
    }

    /// Does `tl` play sound (an unmuted media clip whose file has some)?
    fn audible(&self, tl: &Timeline) -> bool {
        tl.tracks.iter().filter(|t| !t.muted && matches!(t.kind, TrackKind::Video | TrackKind::Audio)).flat_map(|t| &t.clips).any(|c| match &c.content {
            ClipContent::Media { media, kind } if *kind != MediaKind::Image => {
                !c.disabled && self.media(*media).is_some_and(|m| m.has_audio && !c.stream_extracted(m))
            }
            _ => false,
        })
    }

    /// Bring the compounds' MediaRefs up to date: render path (content key), length, size, sound.
    /// A missing MediaRef is created (picture if a visual track has clips, otherwise sound only).
    pub fn refresh_compounds(&mut self) {
        // inner first: a nested render's new name reaches its parents' keys in the next round
        for _ in 0..=MAX_NESTING {
            let mut changed = false;
            for i in 0..self.sequences.len() {
                let s = &self.sequences[i];
                // open: its content is being edited (`timeline`), it renders after leaving
                if self.open.iter().any(|o| o.0 == s.id) {
                    continue;
                }
                let (key, dur, audio, id) = (self.compound_key(s), s.timeline.duration(), self.audible(&s.timeline), s.media);
                let visual = s.timeline.tracks.iter().any(|t| t.kind != TrackKind::Audio && !t.clips.is_empty());
                let (w, h, fps) = (self.settings.width, self.settings.height, self.settings.fps);
                let m = match self.media.iter().position(|m| m.id == id) {
                    Some(k) => &mut self.media[k],
                    None => {
                        let kind = if visual { MediaKind::Video } else { MediaKind::Audio };
                        self.media.push(MediaRef {
                            id,
                            path: PathBuf::new(),
                            kind,
                            duration: Time::ZERO,
                            width: 0,
                            height: 0,
                            fps: None,
                            has_audio: false,
                            audio_streams: 0,
                            video_codec: None,
                            audio_codec: None,
                            has_alpha: false,
                        });
                        self.media.last_mut().expect("pushed")
                    }
                };
                let video = m.kind != MediaKind::Audio;
                let want = MediaRef {
                    id,
                    path: compound_dir().join(format!("{key:016x}.{}", if video { "mov" } else { "wav" })),
                    kind: m.kind,
                    duration: dur,
                    width: if video { w } else { 0 },
                    height: if video { h } else { 0 },
                    fps: video.then_some(fps),
                    has_audio: audio,
                    audio_streams: audio as u32,
                    video_codec: video.then(|| "prores".into()),
                    audio_codec: audio.then(|| "pcm_s16le".into()),
                    has_alpha: video,
                };
                if *m != want {
                    *m = want;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    pub fn find_clip(&self, id: ClipId) -> Option<(&Track, &Clip)> {
        self.timeline
            .tracks
            .iter()
            .find_map(|t| t.clips.iter().find(|c| visit() && c.id == id).map(|c| (t, c)))
    }

    pub fn duration(&self) -> Time {
        self.timeline.duration()
    }

    /// The whole project, also while a compound is open (see [`Project::closed`]).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&*self.closed()).expect("a project can always be serialized")
    }

    /// Version a project file was saved with (`None`: not a project file)
    pub fn file_version(s: &str) -> Option<u32> {
        #[derive(Deserialize)]
        struct Version {
            schema_version: u32,
        }
        serde_json::from_str::<Version>(s).ok().map(|v| v.schema_version)
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        #[derive(Deserialize)]
        struct Version {
            schema_version: u32,
        }
        let newer = || <serde_json::Error as serde::de::Error>::custom(NEWER_PROJECT);
        let version = serde_json::from_str::<Version>(s).map(|v| v.schema_version);
        // a project of a version with the old ids: convert them before the fields are read
        let old = match version {
            Ok(v) if v <= LAST_GERMAN_ID_VERSION => {
                let mut v: serde_json::Value = serde_json::from_str(s)?;
                crate::legacy::upgrade(&mut v, &|_| None);
                Some(v)
            }
            _ => None,
        };
        let was_old = old.is_some();
        let parsed = match old {
            Some(v) => serde_json::from_value(v),
            None => serde_json::from_str(s),
        };
        // a newer file may also fail to parse here: then the version is the better message
        let mut p: Self = parsed.map_err(|e| match version {
            Ok(v) if v > PROJECT_SCHEMA_VERSION => newer(),
            _ => e,
        })?;
        if p.schema_version > PROJECT_SCHEMA_VERSION {
            return Err(newer());
        }
        if was_old {
            // the caption track is recognized by its name, which those versions saved in German
            for t in p.timeline.tracks.iter_mut().filter(|t| t.kind == TrackKind::Text) {
                if t.name.as_deref() == Some(crate::legacy::old("caption_track")) {
                    t.name = Some(crate::legacy::CAPTION_TRACK.into());
                }
            }
        }
        // saved again by this version, the file may get fields an older one would drop
        p.schema_version = PROJECT_SCHEMA_VERSION;
        p.sanitize();
        Ok(p)
    }

    /// Brings broken values (hand edits, foreign tools, imports) to valid ones; valid ones stay.
    pub fn sanitize(&mut self) {
        let p = self;
        let mut seen = std::collections::HashSet::new();
        p.sequences.retain(|s| seen.insert(s.media));
        let tracks = p.timeline.tracks.iter_mut().chain(p.sequences.iter_mut().flat_map(|s| s.timeline.tracks.iter_mut()));
        for t in tracks {
            // hand edits: into the range of `EditOp::SetTrackVolume` (+1000 dB crashed the AAC encoder)
            t.volume_db = t.volume_db.clamp(*Track::VOLUME_DB.start(), *Track::VOLUME_DB.end());
            t.clips.retain_mut(Clip::sanitize_times);
            // the ops rely on clips sorted by start (binary search for free room)
            t.clips.sort_by_key(|c| c.start);
        }
        // compounds that contain themselves or nest deeper than MAX_NESTING: the clip that closes the
        // loop or goes too deep leaves its sequence
        let cut = p.nesting().1;
        for s in &mut p.sequences {
            for t in &mut s.timeline.tracks {
                t.clips.retain(|c| !cut.contains(&c.id));
            }
        }
        if !p.settings.valid() {
            let s = &mut p.settings;
            s.width = s.width.clamp(16, 16384);
            s.height = s.height.clamp(16, 16384);
            if !(s.fps.as_f64() > 0.0 && s.fps.as_f64() <= 240.0) {
                s.fps = Rational::new(30, 1);
            }
        }
        // after the size: a hand-edited render path is replaced by the real one
        p.refresh_compounds();
    }

    /// Levels of every sequence (1 = no compound inside) and the clips that close a loop or nest
    /// deeper than MAX_NESTING (`sanitize` removes them). Each sequence is walked once, so shared
    /// content (or a crafted file) costs as many steps as it has clips.
    fn nesting(&self) -> (Vec<usize>, std::collections::HashSet<ClipId>) {
        struct Walk<'a> {
            p: &'a Project,
            idx: std::collections::HashMap<MediaId, usize>,
            /// 0: not walked yet
            height: Vec<usize>,
            on_path: Vec<bool>,
            cut: std::collections::HashSet<ClipId>,
        }
        impl Walk<'_> {
            fn walk(&mut self, i: usize, depth: usize) -> usize {
                self.on_path[i] = true;
                let mut h = 1;
                for c in self.p.sequences[i].timeline.tracks.iter().flat_map(|t| &t.clips) {
                    let ClipContent::Media { media, .. } = &c.content else { continue };
                    let Some(&j) = self.idx.get(media).filter(|_| visit()) else { continue };
                    // a loop, or a path already longer than any valid one (keeps the stack small)
                    if self.on_path[j] || (self.height[j] == 0 && depth >= MAX_NESTING) {
                        self.cut.insert(c.id);
                        continue;
                    }
                    let hj = if self.height[j] == 0 { self.walk(j, depth + 1) } else { self.height[j] };
                    if hj + 1 > MAX_NESTING {
                        self.cut.insert(c.id);
                    } else {
                        h = h.max(hj + 1);
                    }
                }
                self.on_path[i] = false;
                self.height[i] = h;
                h
            }
        }
        let n = self.sequences.len();
        let mut w = Walk { p: self, idx: self.seq_index(), height: vec![0; n], on_path: vec![false; n], cut: Default::default() };
        for i in 0..n {
            if w.height[i] == 0 {
                w.walk(i, 1);
            }
        }
        (w.height, w.cut)
    }

    /// Nesting levels below the sequence of compound media `m` (1 = no compound inside, 0 = no compound).
    pub fn compound_depth(&self, m: MediaId) -> usize {
        self.seq_index().get(&m).map_or(0, |&i| self.nesting().0[i])
    }

    /// [`Self::compound_depth`] of several media at once (one walk): the deepest.
    pub fn deepest_compound(&self, media: impl IntoIterator<Item = MediaId>) -> usize {
        let (idx, h) = (self.seq_index(), self.nesting().0);
        media.into_iter().filter_map(|m| idx.get(&m).map(|&i| h[i])).max().unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorSpace {
    Rec709Sdr,
    Rec2020Sdr,
    Rec2100Hlg,
    Rec2100Pq,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AspectPreset {
    /// Takes the format of the first clip on the main track.
    Original,
    Ratio(u32, u32),
    Custom,
}

impl AspectPreset {
    pub const PRESETS: [(&'static str, AspectPreset); 10] = [
        ("Original", AspectPreset::Original),
        ("16:9", AspectPreset::Ratio(16, 9)),
        ("9:16", AspectPreset::Ratio(9, 16)),
        ("1:1", AspectPreset::Ratio(1, 1)),
        ("4:3", AspectPreset::Ratio(4, 3)),
        ("3:4", AspectPreset::Ratio(3, 4)),
        ("4:5", AspectPreset::Ratio(4, 5)),
        ("2.35:1", AspectPreset::Ratio(235, 100)),
        ("2:1", AspectPreset::Ratio(2, 1)),
        ("1.85:1", AspectPreset::Ratio(185, 100)),
    ];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectSettings {
    pub width: u32,
    pub height: u32,
    pub fps: Rational,
    pub aspect: AspectPreset,
    /// Not evaluated (choice removed from the UI); kept with `float_pipeline`
    /// so project files load and save unchanged.
    pub color_space: ColorSpace,
    pub float_pipeline: bool,
    /// Main track magnet: main track clips join without gaps.
    pub main_track_magnet: bool,
    pub snapping: bool,
    /// "Move everything": ripple edits act on all unlocked tracks.
    #[serde(default = "yes")]
    pub ripple_all_tracks: bool,
    /// Chosen target platform (format and export preset), e.g. "shorts"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// Default for the audio channels of all clips (can be overridden per clip)
    #[serde(default)]
    pub channels: crate::fx::Channels,
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: Rational::new(30, 1),
            aspect: AspectPreset::Original,
            color_space: ColorSpace::Rec709Sdr,
            float_pipeline: false,
            main_track_magnet: true,
            snapping: true,
            ripple_all_tracks: true,
            platform: None,
            channels: Default::default(),
        }
    }
}

impl ProjectSettings {
    /// Values preview and export can work with: size 16…16384, frame rate above 0 up to 240.
    pub fn valid(&self) -> bool {
        let f = self.fps.as_f64();
        (16..=16384).contains(&self.width) && (16..=16384).contains(&self.height) && f > 0.0 && f <= 240.0
    }

    /// Sets an aspect ratio and keeps the shorter edge (1080 stays 1080).
    pub fn apply_aspect(&mut self, aspect: AspectPreset) {
        self.aspect = aspect;
        if let AspectPreset::Ratio(w, h) = aspect {
            let short = self.width.min(self.height).max(2);
            let (nw, nh) = if w >= h {
                ((short as u64 * w as u64 / h as u64) as u32, short)
            } else {
                (short, (short as u64 * h as u64 / w as u64) as u32)
            };
            self.width = nw & !1;
            self.height = nh & !1;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaRef {
    pub id: MediaId,
    pub path: PathBuf,
    pub kind: MediaKind,
    pub duration: Time,
    pub width: u32,
    pub height: u32,
    pub fps: Option<Rational>,
    pub has_audio: bool,
    /// Number of audio streams in the file (0 = unknown, older projects; then treated as one)
    #[serde(default)]
    pub audio_streams: u32,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    /// The video carries transparency (cached probe result; older projects lack it and get it
    /// re-probed on load, so no schema raise: an older version only drops this cache)
    #[serde(default)]
    pub has_alpha: bool,
}

impl MediaRef {
    /// Is the file local? Only then may it go to FFmpeg (preview and export) – a path
    /// like `http://…` from the project file would otherwise make FFmpeg go online. Otherwise it counts
    /// as missing (relink).
    pub fn is_local(&self) -> bool {
        self.path.is_file()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    Video,
    Audio,
    Image,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    /// Index 0 is the bottom track. The first video track with `main = true` is the main track.
    pub tracks: Vec<Track>,
    /// Markers (notes, chapters), sorted by time
    #[serde(default)]
    pub markers: Vec<Marker>,
}

impl Timeline {
    pub fn duration(&self) -> Time {
        self.tracks.iter().flat_map(|t| t.clips.iter()).map(|c| c.end()).max().unwrap_or(Time::ZERO)
    }
}

/// Marker on the timeline: point in time (optionally with duration), color and note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub id: u64,
    pub at: Time,
    #[serde(default)]
    pub duration: Time,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub note: String,
    /// Index into `MARKER_COLORS`
    #[serde(default)]
    pub color: u8,
}

/// Color palette for markers and clip labels (name, RGB)
pub const MARKER_COLORS: [(&str, [u8; 3]); 8] = [
    ("Blue", [70, 140, 255]),
    ("Green", [70, 200, 120]),
    ("Yellow", [240, 200, 60]),
    ("Orange", [250, 140, 60]),
    ("Red", [235, 80, 80]),
    ("Pink", [240, 110, 190]),
    ("Purple", [160, 110, 240]),
    ("Gray", [150, 150, 160]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
    Text,
    Sticker,
    Effect,
    Filter,
}

impl TrackKind {
    /// May a clip of kind `clip` (see [`Clip::kind`]) go on a track of this kind? Image clips
    /// (media with picture, stickers) count as `Video`; sticker tracks (e.g. from plugins or
    /// generated projects) take them too.
    pub fn accepts(self, clip: TrackKind) -> bool {
        self == clip || (self == TrackKind::Sticker && clip == TrackKind::Video)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: TrackId,
    pub kind: TrackKind,
    pub main: bool,
    pub locked: bool,
    pub hidden: bool,
    pub muted: bool,
    pub clips: Vec<Clip>,
    /// Custom track name (otherwise kind + number)
    #[serde(default)]
    pub name: Option<String>,
    /// Collapsed in the timeline (narrow, stays visible)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
    /// Height factor in the timeline (1 = normal)
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub height: f32,
    /// Volume of the whole track in dB (−60…+12), added to each clip's volume
    #[serde(default, skip_serializing_if = "is_zero")]
    pub volume_db: f32,
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

#[cfg(test)]
thread_local!(pub(crate) static CLIP_VISITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });

/// Counts one clip visit in tests (work measure for timeline ops); always true.
#[inline]
pub(crate) fn visit() -> bool {
    #[cfg(test)]
    CLIP_VISITS.with(|v| v.set(v.get() + 1));
    true
}

impl Track {
    /// Range of [`Track::volume_db`]; at the lower end the track is silent (like a clip at −60 dB)
    pub const VOLUME_DB: std::ops::RangeInclusive<f32> = -60.0..=12.0;

    pub fn new(kind: TrackKind) -> Self {
        Self {
            id: TrackId::new(),
            kind,
            main: false,
            locked: false,
            hidden: false,
            muted: false,
            clips: Vec::new(),
            name: None,
            collapsed: false,
            height: 1.0,
            volume_db: 0.0,
        }
    }
    pub fn end(&self) -> Time {
        self.clips
            .iter()
            .map(|c| c.end())
            .max()
            .unwrap_or(Time::ZERO)
    }
    pub(crate) fn sort(&mut self) {
        self.clips.sort_by_key(|c| {
            visit();
            c.start
        });
    }
    /// Free range without overlap?
    pub fn is_free(&self, start: Time, dur: Time, ignore: Option<ClipId>) -> bool {
        let end = start + dur;
        self.clips
            .iter()
            .filter(|c| visit() && Some(c.id) != ignore)
            .all(|c| end <= c.start || start >= c.end())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: ClipId,
    /// Position on the timeline.
    pub start: Time,
    pub duration: Time,
    /// Start point within the source (for media clips).
    pub source_in: Time,
    pub content: ClipContent,
    pub transform: Transform,
    pub opacity: f32,
    pub volume_db: f32,
    /// Playback speed (1 = normal)
    #[serde(default = "one")]
    pub speed: f32,
    /// Disabled (V): stays in the timeline but is not shown/heard
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub fx: ClipFx,
    #[serde(default)]
    pub keyframes: Keyframes,
    #[serde(default)]
    pub anim: Animations,
    /// Transition to the next clip on the same track
    #[serde(default)]
    pub transition_out: Option<TransitionRef>,
    /// Audio fade in/out
    #[serde(default)]
    pub fade_in: Time,
    #[serde(default)]
    pub fade_out: Time,
    #[serde(default)]
    pub audio: AudioFx,
    /// Audio stream of the file (0 = first); `None` = first
    #[serde(default)]
    pub audio_stream: Option<u32>,
    /// Audio streams of the file moved to their own clip („Extract audio“): silent in this clip,
    /// the other streams keep `volume_db`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extracted_streams: Vec<u32>,
    /// Detected beats (source time), for marks and snapping
    #[serde(default)]
    pub beats: Vec<Time>,
    /// Object cut-out marks (the mask itself is `fx.cutout`); missing in the file when unused
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roto: Option<Roto>,
    /// Color label (index into `MARKER_COLORS`)
    #[serde(default)]
    pub label: Option<u8>,
    /// Group: clips with the same id are selected and moved together
    #[serde(default)]
    pub group: Option<u64>,
    /// Crop of the source image (without keyframes); empty = field missing in the file
    #[serde(default, skip_serializing_if = "Crop::is_none")]
    pub crop: Crop,
}

/// Crop: edges as a fraction of source width/height (0…1). Applies before scaling, rotation
/// and position; the rest stays in its place in the image.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Crop {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

impl Crop {
    /// At least this much remains in each direction.
    pub const MIN_REST: f32 = 0.02;

    pub fn is_none(&self) -> bool {
        *self == Crop::default()
    }

    /// Clamp edges to 0…1; if the rest is too small, both sides are shortened proportionally.
    pub fn clamped(self) -> Self {
        fn pair(a: f32, b: f32) -> (f32, f32) {
            let (a, b) = (a.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
            let max = 1.0 - Crop::MIN_REST;
            if a + b <= max {
                (a, b)
            } else {
                (a * max / (a + b), b * max / (a + b))
            }
        }
        let (left, right) = pair(self.left, self.right);
        let (top, bottom) = pair(self.top, self.bottom);
        Self { left, right, top, bottom }
    }
}

fn one() -> f32 {
    1.0
}
fn yes() -> bool {
    true
}

/// Speed limits of a clip (editor and imports)
pub const MIN_SPEED: f32 = 0.1;
pub const MAX_SPEED: f32 = 100.0;

impl Clip {
    /// Audio stream of `m` this clip plays (a stream the file lacks falls back to the first).
    pub fn played_stream(&self, m: &MediaRef) -> u32 {
        self.audio_stream.filter(|&n| n < m.audio_streams).unwrap_or(0)
    }

    /// The stream it plays was extracted into its own clip: this clip stays silent.
    pub fn stream_extracted(&self, m: &MediaRef) -> bool {
        self.extracted_streams.contains(&self.played_stream(m))
    }

    /// Fades at most half the clip length each (when set and when the clip gets shorter).
    pub fn clamp_fades(&mut self) {
        let half = self.duration.0 / 2;
        self.fade_in = Time(self.fade_in.0.clamp(0, half));
        self.fade_out = Time(self.fade_out.0.clamp(0, half));
    }

    /// Times from outside (files, MCP, plugins): nothing before 0. `false` if the clip cannot
    /// exist (duration not above 0). `Time::LIMIT` is only checked for new clips (`AddClip`):
    /// edits can push later clips past it, and loading must not change such a timeline.
    pub fn sanitize_times(&mut self) -> bool {
        self.start = Time(self.start.0.max(0));
        self.source_in = Time(self.source_in.0.max(0));
        self.duration > Time::ZERO
    }

    pub fn new(content: ClipContent, start: Time, duration: Time) -> Self {
        Self {
            id: ClipId::new(),
            start,
            duration,
            source_in: Time::ZERO,
            content,
            transform: Transform::default(),
            opacity: 1.0,
            volume_db: 0.0,
            speed: 1.0,
            disabled: false,
            fx: ClipFx::default(),
            keyframes: Keyframes::default(),
            anim: Animations::default(),
            transition_out: None,
            fade_in: Time::ZERO,
            fade_out: Time::ZERO,
            audio: AudioFx::default(),
            audio_stream: None,
            extracted_streams: Vec::new(),
            beats: Vec::new(),
            roto: None,
            label: None,
            group: None,
            crop: Crop::default(),
        }
    }

    /// Beats in timeline time (only those in the visible range of the clip).
    pub fn beat_times(&self) -> Vec<Time> {
        let span = self.source_span();
        self.beats
            .iter()
            .filter(|b| **b >= self.source_in && **b <= self.source_in + span)
            .map(|b| {
                self.start
                    + Time(
                        ((b.0 - self.source_in.0) as f64 / self.speed.max(0.01) as f64).round()
                            as i64,
                    )
            })
            .collect()
    }
    pub fn end(&self) -> Time {
        self.start + self.duration
    }
    pub fn contains(&self, t: Time) -> bool {
        t >= self.start && t < self.end()
    }
    /// Change karaoke word times like keyframes (`f` per time). Call before changing the duration:
    /// evenly spread words are pinned with the previous duration.
    pub fn retime_words(&mut self, f: impl Fn(Time) -> Time) {
        let dur = self.duration;
        if let ClipContent::Text(TextStyle { text, karaoke: Some(k), .. }) = &mut self.content {
            k.words = k.starts(text, dur).into_iter().map(f).collect();
        }
    }
    /// Timeline time → source time (accounts for speed and reverse).
    pub fn source_time(&self, t: Time) -> Time {
        let mut rel = (t - self.start).0 as f64 * self.speed.max(0.01) as f64;
        if let Some(c) = &self.fx.speed_curve {
            let u = ((t - self.start).0 as f64 / self.duration.0.max(1) as f64) as f32;
            rel = curve_progress(c, u) as f64 * self.source_span().0 as f64;
        }
        if self.fx.reverse {
            Time(self.source_in.0 + self.source_span().0 - rel.round() as i64)
        } else {
            Time(self.source_in.0 + rel.round() as i64)
        }
    }
    /// Censor areas with the path in clip time (from clip start) instead of source time, as the
    /// filter chain needs them. `at`: only the position at this clip time (single frame).
    pub fn censor_in_clip_time(&self, at: Option<Time>) -> Vec<Censor> {
        let dur = self.duration;
        let mut ts = vec![Time::ZERO, dur];
        if let Some(a) = at {
            ts = vec![a];
        } else if self.fx.speed_curve.is_some() {
            // curve: mapping not linear, sample in frame steps
            let step = Time::from_secs_f64(1.0 / 30.0);
            ts.extend((1..dur.0 / step.0.max(1)).map(|i| Time(i * step.0)));
        }
        let sp = self.speed.max(0.01) as f64;
        self.fx
            .censor
            .iter()
            .map(|cs| {
                let mut ts = ts.clone();
                if at.is_none() && self.fx.speed_curve.is_none() {
                    ts.extend(
                        cs.path
                            .iter()
                            .map(|k| {
                                let rel = (k.t - self.source_in).0 as f64;
                                let rel = if self.fx.reverse { self.source_span().0 as f64 - rel } else { rel };
                                Time((rel / sp).round() as i64)
                            })
                            .filter(|t| *t > Time::ZERO && *t < dur),
                    );
                }
                ts.sort();
                ts.dedup();
                let path = ts
                    .into_iter()
                    .map(|t| CensorKey { t, ..cs.at(self.source_time(self.start + t)) })
                    .collect();
                Censor { path, ..cs.clone() }
            })
            .collect()
    }
    /// Length of the used source range.
    pub fn source_span(&self) -> Time {
        Time((self.duration.0 as f64 * self.speed.max(0.01) as f64).round() as i64)
    }
    /// Appearance at time `t_rel` (relative to the clip start): keyframes,
    /// then in/out/combo animation.
    pub fn eval_at(&self, t_rel: Time, canvas_w: f32, canvas_h: f32) -> Evaluated {
        let k = &self.keyframes;
        let mut e = Evaluated {
            x: k.eval(Prop::X, t_rel).unwrap_or(self.transform.x),
            y: k.eval(Prop::Y, t_rel).unwrap_or(self.transform.y),
            scale: k.eval(Prop::Scale, t_rel).unwrap_or(self.transform.scale),
            rotation_deg: k
                .eval(Prop::Rotation, t_rel)
                .unwrap_or(self.transform.rotation_deg),
            opacity: k.eval(Prop::Opacity, t_rel).unwrap_or(self.opacity),
            volume_db: k.eval(Prop::Volume, t_rel).unwrap_or(self.volume_db),
            crop: self.crop,
        };
        let mut apply = |d: AnimDelta| {
            e.x += d.dx * canvas_w;
            e.y += d.dy * canvas_h;
            e.scale *= d.scale_mul;
            e.rotation_deg += d.rot_add;
            e.opacity *= d.opacity_mul;
        };
        if let Some(a) = &self.anim.intro {
            if t_rel < a.duration && a.duration.0 > 0 {
                apply(anim_delta(&a.id, t_rel.0 as f32 / a.duration.0 as f32));
            }
        }
        if let Some(a) = &self.anim.outro {
            let left = self.duration - t_rel;
            if left < a.duration && a.duration.0 > 0 {
                apply(anim_delta(
                    &a.id,
                    left.0.max(0) as f32 / a.duration.0 as f32,
                ));
            }
        }
        if let Some(a) = &self.anim.combo {
            apply(combo_delta(
                &a.id,
                t_rel.as_secs_f64() as f32,
                a.duration.as_secs_f64() as f32,
            ));
        }
        e.opacity = e.opacity.clamp(0.0, 1.0);
        e
    }
    /// Strength of an effect/filter element at time `t_rel` (keyframes or fixed value).
    pub fn strength_at(&self, t_rel: Time) -> f32 {
        let base = match &self.content {
            ClipContent::Effect(r) | ClipContent::Filter(r) => r.intensity,
            _ => 1.0,
        };
        self.keyframes
            .eval(Prop::Strength, t_rel)
            .unwrap_or(base)
            .clamp(0.0, 1.0)
    }
    pub fn kind(&self) -> TrackKind {
        match &self.content {
            ClipContent::Media {
                kind: MediaKind::Audio,
                ..
            } => TrackKind::Audio,
            ClipContent::Media { .. } => TrackKind::Video,
            ClipContent::Text(_) => TrackKind::Text,
            ClipContent::Effect(_) => TrackKind::Effect,
            ClipContent::Filter(_) => TrackKind::Filter,
        }
    }
    pub fn label(&self, project: &Project) -> String {
        match &self.content {
            ClipContent::Media { media, .. } => match project.compound_of(*media) {
                Some(s) => s.name.clone(),
                None => project
                    .media(*media)
                    .and_then(|m| m.path.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Media missing".into()),
            },
            ClipContent::Text(t) => t.text.clone(),
            ClipContent::Effect(f) | ClipContent::Filter(f) => f.id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClipContent {
    Media {
        media: MediaId,
        kind: MediaKind,
    },
    Text(TextStyle),
    /// Effect as its own element on an effect track: acts on everything below
    Effect(FxRef),
    /// Filter as its own element on a filter track: acts on everything below
    Filter(FxRef),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    pub text: String,
    /// Family name; `None` = system default.
    pub font_family: Option<String>,
    pub size: f32,
    pub color: [u8; 4],
    pub bold: bool,
    pub italic: bool,
    pub uppercase: bool,
    /// Line wrap within the image width.
    pub auto_wrap: bool,
    /// Outline (width in px, color)
    #[serde(default)]
    pub outline: Option<(f32, [u8; 4])>,
    /// Background box behind the text
    #[serde(default)]
    pub background: Option<[u8; 4]>,
    #[serde(default = "yes")]
    pub shadow: bool,
    /// Look of the shadow while `shadow` is on; `None` = the fixed default (`Shadow::default()`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow_style: Option<Shadow>,
    #[serde(default = "one")]
    pub line_spacing: f32,
    /// Alignment: -1 left, 0 center, 1 right
    #[serde(default)]
    pub align: i8,
    /// Karaoke: the word currently spoken in its own color
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub karaoke: Option<Karaoke>,
    /// Parts of `text` in their own color. They belong to this text: change it on an existing clip
    /// with [`TextStyle::set_text`], and keep them out of looks carried to another text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colors: Vec<ColorRange>,
}

/// Characters `start..end` of `TextStyle::text` (as typed, before uppercase and wrapping) in `color`
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColorRange {
    pub start: usize,
    pub end: usize,
    pub color: [u8; 4],
}

/// Text shadow: colour (alpha = opacity), offset and softness in project pixels (y down).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Shadow {
    pub color: [u8; 4],
    pub dx: f32,
    pub dy: f32,
    /// Softness: how far the edge fades out (0 = hard); see `sigma`
    #[serde(default, skip_serializing_if = "is_zero")]
    pub blur: f32,
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

impl Default for Shadow {
    /// The look of the shadow switch before it was adjustable: black 60 %, 3/3 px
    fn default() -> Self {
        Self { color: [0, 0, 0, 153], dx: 3.0, dy: 3.0, blur: 0.0 }
    }
}

impl Shadow {
    /// Offset as drawn in preview and export: whole pixels (FFmpeg's `drawtext` only takes
    /// integers; rounded half away from zero), at most ±100 px; NaN counts as 0.
    pub fn offset(&self) -> (i32, i32) {
        let r = |v: f32| v.clamp(-100.0, 100.0).round() as i32;
        (r(self.dx), r(self.dy))
    }

    /// Gaussian sigma of the softness, 0–20 px: the edge fades over about ±2 sigma, so the
    /// softness value (0–40 px) is about the visible width of the fade on each side. NaN counts as 0.
    pub fn sigma(&self) -> f32 {
        self.blur.clamp(0.0, 40.0).max(0.0) / 2.0
    }

    /// Distance and angle (0–360°) as the inspector shows them. The angle points to the light, as in
    /// image editors (counter-clockwise from the right), so 135° = light top left = shadow down right.
    pub fn polar(&self) -> (f32, f32) {
        (self.dx.hypot(self.dy), self.dy.atan2(-self.dx).to_degrees().rem_euclid(360.0))
    }

    pub fn set_polar(&mut self, dist: f32, deg: f32) {
        let (s, c) = deg.to_radians().sin_cos();
        (self.dx, self.dy) = (-dist * c, dist * s);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Karaoke {
    /// Highlight color
    pub color: [u8; 4],
    /// „Fill“: words already spoken keep the highlight
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fill: bool,
    /// Start of each word relative to the clip start (speech recognition); if the word count does not
    /// match the text, the words are spread evenly by character count
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Time>,
}

/// Byte ranges of the words (split at whitespace).
pub fn word_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut v = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                v.push(s..i);
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    v
}

impl Karaoke {
    /// Start of the words of `text` at clip duration `dur`: the stored ones if the word count
    /// matches, otherwise evenly by character count (like `resegment` in speech recognition).
    pub fn starts(&self, text: &str, dur: Time) -> Vec<Time> {
        let words = text.split_whitespace().map(|w| w.chars().count() + 1).collect::<Vec<_>>();
        if self.words.len() == words.len() {
            return self.words.clone();
        }
        let total = words.iter().sum::<usize>().max(1) as f64;
        let mut acc = 0;
        words
            .iter()
            .map(|n| {
                let t = Time((dur.0 as f64 * acc as f64 / total).round() as i64);
                acc += n;
                t
            })
            .collect()
    }
}

/// Word highlighted at time `t` (relative to the clip start): the last one started, also in
/// speech pauses until the next; none before the first word.
pub fn karaoke_word(starts: &[Time], t: Time) -> Option<usize> {
    starts.partition_point(|s| *s <= t).checked_sub(1)
}

impl TextStyle {
    /// Highlighted words (indices) at time `t` of a clip of duration `dur`.
    pub fn karaoke_lit(&self, dur: Time, t: Time) -> Option<std::ops::Range<usize>> {
        let k = self.karaoke.as_ref()?;
        let i = karaoke_word(&k.starts(&self.text, dur), t)?;
        Some(if k.fill { 0..i + 1 } else { i..i + 1 })
    }

    /// Own color of each character of `text` (`None` = `color`); ranges outside the text are cut.
    pub fn char_colors(&self) -> Vec<Option<[u8; 4]>> {
        let mut v = vec![None; self.text.chars().count()];
        for r in &self.colors {
            let end = r.end.min(v.len());
            v[r.start.min(end)..end].fill(Some(r.color));
        }
        v
    }

    /// Set the own colors, one entry per character of `text`.
    pub fn set_char_colors(&mut self, v: &[Option<[u8; 4]>]) {
        let mut start = 0;
        self.colors.clear();
        for run in v.chunk_by(|a, b| a == b) {
            let end = start + run.len();
            self.colors.extend(run[0].map(|color| ColorRange { start, end, color }));
            start = end;
        }
    }

    /// Color the characters `sel` (`None` takes their own color away).
    pub fn color_chars(&mut self, sel: std::ops::Range<usize>, color: Option<[u8; 4]>) {
        let mut v = self.char_colors();
        let end = sel.end.min(v.len());
        v[sel.start.min(end)..end].fill(color);
        self.set_char_colors(&v);
    }

    /// Replace the text and move the color ranges along: what stays keeps its color, what comes in
    /// takes over the color it replaces or is typed into (after a colored part: unless it starts with
    /// a space). `cursor`: cursor position after the edit, it settles where a repeated letter came in.
    pub fn set_text(&mut self, text: String, cursor: Option<usize>) {
        if self.colors.is_empty() || text == self.text {
            self.text = text;
            return;
        }
        let mut colors = self.char_colors();
        let (old, new): (Vec<char>, Vec<char>) = (self.text.chars().collect(), text.chars().collect());
        let max = old.len().min(new.len());
        let same = |(a, b): &(&char, &char)| a == b;
        let tail = cursor.map_or(max, |c| new.len().saturating_sub(c).min(max));
        let tail = old.iter().rev().zip(new.iter().rev()).take(tail).take_while(same).count();
        let head = old.iter().zip(&new).take(max - tail).take_while(same).count();
        let (gone, added) = (head..old.len() - tail, &new[head..new.len() - tail]);
        let color = match colors[gone.clone()] {
            // typed over text of one color; over several colors there is none to take over
            [first, ref rest @ ..] => first.filter(|_| rest.iter().all(|c| *c == first)),
            [] => {
                let before = head.checked_sub(1).and_then(|i| colors[i]);
                let inside = colors.get(head) == Some(&before);
                before.filter(|_| inside || added.first().is_some_and(|c| !c.is_whitespace()))
            }
        };
        colors.splice(gone, std::iter::repeat_n(color, added.len()));
        self.text = text;
        self.set_char_colors(&colors);
    }

    /// The text as it is drawn (uppercase applied, not wrapped) with the own color of each character
    pub fn shown(&self) -> (String, Vec<Option<[u8; 4]>>) {
        let colors = self.char_colors();
        if !self.uppercase {
            return (self.text.clone(), colors);
        }
        // uppercase can be longer (ß → SS)
        let long = self.text.chars().zip(colors).flat_map(|(c, col)| std::iter::repeat_n(col, c.to_uppercase().count())).collect();
        (self.text.to_uppercase(), long)
    }
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            text: "Default text".into(),
            font_family: None,
            size: 64.0,
            color: [255, 255, 255, 255],
            bold: false,
            italic: false,
            uppercase: false,
            auto_wrap: true,
            outline: None,
            background: None,
            shadow: true,
            shadow_style: None,
            line_spacing: 1.0,
            align: 0,
            karaoke: None,
            colors: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    /// Position relative to the image center in project pixels.
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub rotation_deg: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            scale: 1.0,
            rotation_deg: 0.0,
        }
    }
}
