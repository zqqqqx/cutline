//! Export (phase 1): the timeline is translated into an FFmpeg filter graph.
//!
//! - Video: black base at project resolution, on it all visible video/image clips
//!   (track order, transform, opacity) and text clips (drawtext with imported font,
//!   line wrap as in the preview, centered, shadow).
//! - Audio: all audible clips (volume, track mute) are mixed.
//! - All helper files live in a work folder so no Windows paths need escaping
//!   in the graph.
//!
//! The same graph generation also delivers the audio for preview playback.
//! Phase 2: effects, filters, masks, keyframes, animations, transitions and speed
//! come from `graph.rs` (sprite per clip, xfade chains).

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cl_core::*;

mod graph;
pub use graph::audible_clips;
mod sections;
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("The project is empty")]
    Empty,
    /// File names of the missing media in the export range
    #[error("{}", missing_text(.0))]
    MissingMedia(Vec<String>),
    #[error("FFmpeg: {0}")]
    Ffmpeg(String),
    #[error("Canceled")]
    Cancelled,
    #[error("Could not measure loudness")]
    Loudness,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Media(#[from] cl_media::MediaError),
    /// Error in a section of a large export (timeline times; `args`: the
    /// failed FFmpeg call, empty for other errors)
    #[error("Section {from}–{to}: {err}")]
    Section { from: String, to: String, err: Box<ExportError>, args: Vec<String> },
    /// So many clips at once that even a single frame overwhelms FFmpeg
    #[error("Too many simultaneous clips at {0} – FFmpeg cannot open them all at once")]
    TooManyClips(String),
    #[error("Not enough disk space for the intermediate files: {need} needed, {free} free")]
    NoSpace { need: String, free: String },
}

impl ExportError {
    /// Arguments of the failed FFmpeg run if it was not the final run (`Job::args`).
    pub fn failed_args(&self) -> Option<&[String]> {
        match self {
            ExportError::Section { args, .. } => Some(args),
            _ => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, ExportError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Mp4,
    Mov,
    Mkv,
    WebM,
    Gif,
    /// Audio only
    Wav,
    Mp3,
    M4a,
    Flac,
}

impl Format {
    pub const ALL: [Format; 9] = [
        Format::Mp4,
        Format::Mov,
        Format::Mkv,
        Format::WebM,
        Format::Gif,
        Format::Wav,
        Format::Mp3,
        Format::M4a,
        Format::Flac,
    ];
    pub fn extension(self) -> &'static str {
        match self {
            Format::Mp4 => "mp4",
            Format::Mov => "mov",
            Format::Mkv => "mkv",
            Format::WebM => "webm",
            Format::Gif => "gif",
            Format::Wav => "wav",
            Format::Mp3 => "mp3",
            Format::M4a => "m4a",
            Format::Flac => "flac",
        }
    }
    pub fn audio_only(self) -> bool {
        matches!(self, Format::Wav | Format::Mp3 | Format::M4a | Format::Flac)
    }
    pub fn label(self) -> &'static str {
        match self {
            Format::Mp4 => "MP4",
            Format::Mov => "MOV",
            Format::Mkv => "MKV",
            Format::WebM => "WebM",
            Format::Gif => "GIF",
            Format::Wav => "WAV (audio only)",
            Format::Mp3 => "MP3 (audio only)",
            Format::M4a => "AAC/M4A (audio only)",
            Format::Flac => "FLAC (audio only)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
    ProRes,
    Vp9,
}

impl Codec {
    pub fn label(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC (H.265)",
            Codec::Av1 => "AV1",
            Codec::ProRes => "ProRes 422 HQ",
            Codec::Vp9 => "VP9",
        }
    }
    /// Which codecs make sense in which container.
    pub fn for_format(f: Format) -> &'static [Codec] {
        match f {
            Format::Mp4 => &[Codec::H264, Codec::Hevc, Codec::Av1],
            Format::Mov => &[Codec::H264, Codec::Hevc, Codec::ProRes],
            Format::Mkv => &[Codec::H264, Codec::Hevc, Codec::Av1, Codec::Vp9],
            Format::WebM => &[Codec::Vp9, Codec::Av1],
            _ => &[],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Lower,
    Recommended,
    Higher,
    /// kbit/s
    Bitrate(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoder {
    /// Software (x264/x265/SVT-AV1/libvpx)
    Software,
    Nvenc,
    Qsv,
    Amf,
    /// Windows (Media Foundation): `h264_mf`/`hevc_mf`, hardware only
    Mf,
    /// macOS: `h264_videotoolbox`/`hevc_videotoolbox`
    VideoToolbox,
}

impl Encoder {
    /// Order of the automatic choice
    pub const AUTO: [Encoder; 6] = [Encoder::Nvenc, Encoder::Qsv, Encoder::Amf, Encoder::Mf, Encoder::VideoToolbox, Encoder::Software];

    /// Id in the settings („Hardware encoding“)
    pub fn id(self) -> &'static str {
        match self {
            Encoder::Software => "software",
            Encoder::Nvenc => "nvenc",
            Encoder::Qsv => "qsv",
            Encoder::Amf => "amf",
            Encoder::Mf => "mf",
            Encoder::VideoToolbox => "videotoolbox",
        }
    }
}

/// Encoders in the order of attempts: the chosen one (`pref` = [`Encoder::id`]) and then
/// software; otherwise, or if the chosen one is missing here (other computer, driver gone), automatically
/// NVENC → QSV → AMF → Media Foundation → VideoToolbox → software, as far as `found`. Software is always last.
pub fn encoder_chain(found: &[Encoder], pref: &str) -> Vec<Encoder> {
    let have = |e: &Encoder| *e == Encoder::Software || found.contains(e);
    match Encoder::AUTO.into_iter().find(|e| have(e) && e.id() == pref) {
        Some(Encoder::Software) => vec![Encoder::Software],
        Some(e) => vec![e, Encoder::Software],
        None => Encoder::AUTO.into_iter().filter(have).collect(),
    }
}

/// Preselection in the export dialog: software – the smaller file at equal quality –, unless the
/// settings explicitly choose a path that exists here. („Automatisch" applies to proxies.)
pub fn export_default(found: &[Encoder], pref: &str) -> Encoder {
    Encoder::AUTO.into_iter().find(|e| e.id() == pref && found.contains(e)).unwrap_or(Encoder::Software)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportSettings {
    pub width: u32,
    pub height: u32,
    pub fps: Rational,
    pub format: Format,
    pub codec: Codec,
    pub quality: Quality,
    pub encoder: Encoder,
    pub include_audio: bool,
    /// Export only a range
    pub range: Option<(Time, Time)>,
    /// Transparent background (only ProRes 4444 in MOV and VP9 in WebM)
    #[serde(default)]
    pub transparent: bool,
    /// Normalize loudness to this target (LUFS), two-pass with `loudnorm`, peak −1 dBTP
    #[serde(default)]
    pub loudness: Option<f32>,
    /// AAC audio bitrate in kbit/s (`None` = 256)
    #[serde(default)]
    pub audio_kbps: Option<u32>,
    /// Write markers as chapters into the file
    #[serde(default)]
    pub chapters: bool,
    /// Chapter name for markers without a name (UI language)
    #[serde(default = "default_chapter_name")]
    pub chapter_name: String,
    /// Target file size in MB (10⁶ bytes): bitrate from size and duration, software encoder in
    /// two passes (see [`ExportSettings::for_target`]); only H.264, HEVC, AV1 and VP9
    #[serde(default)]
    pub target_mb: Option<u32>,
}

/// Bits per pixel and frame below which the target size scales down. Measured (x264, two
/// passes, SSIM against the original, three real recordings 1080p30): at 0.015 720p is better
/// than 1080p, at 0.03 about equal, from 0.05 1080p is better.
pub const TARGET_MIN_BPP: f64 = 0.03;
/// Standard resolutions (shorter edge) to scale down to when the bitrate is too low
pub const TARGET_EDGES: [u32; 5] = [1440, 1080, 720, 540, 360];
/// Share of the target size used by picture and audio; the rest absorbs the container and the encoders'
/// spread (x264 two passes: measured up to 3.5 % above the bitrate)
const TARGET_SHARE: f64 = 0.95;

/// Total bitrate (kbit/s) at which `mb` MB fit in `secs` seconds
fn total_kbps(mb: u32, secs: f64) -> f64 {
    mb as f64 * 8000.0 / secs.max(0.1)
}

/// Video bitrate (kbit/s) for a file of at most `mb` MB at `secs` seconds and
/// `audio` kbit/s audio (at least 50 kbit/s).
pub fn target_kbps(mb: u32, secs: f64, audio: u32) -> u32 {
    (total_kbps(mb, secs) * TARGET_SHARE - audio as f64).max(50.0) as u32
}

/// Too little bitrate for `w`×`h` (below [`TARGET_MIN_BPP`]): largest standard resolution (shorter
/// edge) at which it suffices, otherwise 360p – never larger than now. `None`: suffices as is;
/// otherwise (edge, suffices there).
pub fn target_edge(kbps: u32, (w, h): (u32, u32), fps: f64) -> Option<(u32, bool)> {
    let short = w.min(h).max(1);
    let enough = |e: u32| {
        let f = e as f64 / short as f64;
        kbps as f64 * 1000.0 / (w as f64 * f * h as f64 * f * fps.max(1.0)) >= TARGET_MIN_BPP
    };
    if enough(short) {
        return None;
    }
    let e = TARGET_EDGES.into_iter().filter(|e| *e < short).find(|e| enough(*e)).unwrap_or(short.min(360));
    Some((e, enough(e)))
}

fn default_chapter_name() -> String {
    "Chapter".into()
}

impl ExportSettings {
    pub fn from_project(p: &Project) -> Self {
        Self {
            width: p.settings.width,
            height: p.settings.height,
            fps: p.settings.fps,
            format: Format::Mp4,
            codec: Codec::H264,
            quality: Quality::Recommended,
            encoder: Encoder::Software,
            include_audio: true,
            range: None,
            transparent: false,
            loudness: None,
            audio_kbps: None,
            chapters: true,
            chapter_name: default_chapter_name(),
            target_mb: None,
        }
    }

    /// Can it be exported with a target size? (picture with H.264, HEVC, AV1 or VP9)
    pub fn target_possible(&self) -> bool {
        !self.format.audio_only() && self.format != Format::Gif && matches!(video_codec(self), Codec::H264 | Codec::Hevc | Codec::Av1 | Codec::Vp9)
    }

    /// Settings with which a file of `secs` seconds meets the target size: software
    /// encoder, video bitrate from size minus audio (with a tight size at most a quarter, at least
    /// 64 kbit/s), with too few bits per pixel a smaller standard resolution. Unchanged without a target size.
    /// `audible`: the range has audible sound (otherwise only a silent track of a few kbit/s remains,
    /// for which nothing is deducted; see [`audible_clips`]).
    pub fn for_target(&self, secs: f64, audible: bool) -> ExportSettings {
        let mut s = self.clone();
        let Some(mb) = self.target_mb.filter(|_| self.target_possible()) else {
            return s;
        };
        s.encoder = Encoder::Software;
        let audio = s.include_audio && audible;
        if audio {
            s.audio_kbps = Some(s.audio_bitrate().min((total_kbps(mb, secs) / 4.0).max(64.0) as u32));
        }
        let k = target_kbps(mb, secs, if audio { s.audio_bitrate() } else { 0 });
        s.quality = Quality::Bitrate(k);
        if let Some((e, _)) = target_edge(k, (s.width, s.height), s.fps.as_f64()) {
            let f = e as f64 / s.width.min(s.height).max(1) as f64;
            s.width = ((s.width as f64 * f).round() as u32).max(2) & !1;
            s.height = ((s.height as f64 * f).round() as u32).max(2) & !1;
        }
        s
    }

    /// Actual audio bitrate in the video (kbit/s, 0 = without audio), as in `codec_args`.
    pub fn audio_bitrate(&self) -> u32 {
        match (self.format, self.codec) {
            _ if !self.include_audio || self.format == Format::Gif => 0,
            (Format::WebM, _) => self.audio_kbps.unwrap_or(192).min(192),
            (_, Codec::ProRes) => 1536,
            _ => self.audio_kbps.unwrap_or(256),
        }
    }

    /// Size of the written file (even dimensions); GIF at most [`GIF_MAX_W`] wide.
    pub fn output_size(&self) -> (u32, u32) {
        let (w, h) = (self.width.max(2) & !1, self.height.max(2) & !1);
        if self.format == Format::Gif && w > GIF_MAX_W {
            let gh = (h as f64 * GIF_MAX_W as f64 / w as f64).round() as u32;
            return (GIF_MAX_W, gh.max(2) & !1);
        }
        (w, h)
    }

    /// Do container and codec support an alpha channel?
    pub fn alpha_possible(&self) -> bool {
        matches!(
            (self.format, self.codec),
            (Format::Mov, Codec::ProRes) | (Format::WebM, Codec::Vp9)
        )
    }

    /// Is it actually exported with an alpha channel?
    pub fn alpha(&self) -> bool {
        self.transparent && self.alpha_possible()
    }
}

/// GIF: at most this wide and this many frames per second (file size).
pub const GIF_MAX_W: u32 = 720;
pub const GIF_FPS: u32 = 15;

/// Font resolution for text clips: family → (file, face index).
pub type FontResolver<'a> = &'a dyn Fn(Option<&str>) -> Option<(PathBuf, u32)>;

/// System default font (when a text clip has no font set).
pub fn default_font() -> Option<PathBuf> {
    [
        "C:/Windows/Fonts/segoeui.ttf",
        "C:/Windows/Fonts/arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.is_file())
}

/// A prepared FFmpeg call with its work folder (deleted on drop).
pub struct Job {
    pub args: Vec<String>,
    pub workdir: tempfile::TempDir,
    pub duration: Time,
    /// Target; FFmpeg writes to `part`, renamed only on success
    pub out: PathBuf,
    pub part: PathBuf,
    /// Loudness: first measure the audio, then normalize `[aout]` linearly (see [`run`])
    measure: Option<Measure>,
    /// Live preview (JPEG, overwritten continuously during the export); only with picture
    preview: Option<PathBuf>,
    /// Pre-passes of the shader transitions (before the actual export, see [`run`])
    passes: Vec<graph::ShaderPass>,
    /// Frames of the export (weighting of progress against the pre-passes)
    frames: f64,
    /// Large project: sections that run before `args`; `args` then only joins them
    /// (picture without re-encoding, audio limited/normalized/encoded once)
    sections: Vec<Section>,
    /// Target size: picture in two passes (see [`run_encode`])
    two_pass: bool,
    /// Background work (compound renders): FFmpeg below normal priority, paused while this says so
    /// (argument: paused now)
    pub pause: Option<fn(bool) -> bool>,
}

/// A section of a large export (see `sections.rs`).
struct Section {
    from: Time,
    to: Time,
    /// Audio samples (48 kHz) from export start: first sample and count
    samples: (u64, u64),
    /// FFmpeg calls: picture (with preview), then audio
    runs: Vec<Vec<String>>,
    /// Graph of the picture (shader fallbacks are inserted there)
    graph: String,
    passes: Vec<graph::ShaderPass>,
    /// Picture (target codec, or FFV1 for GIF) and audio (f32le, without limiter)
    video: Option<String>,
    audio: Option<String>,
}

/// Share of the sections in the progress (rest: joining, loudness if any)
const SECTIONS_SHARE: f32 = 0.96;
/// Audio of all sections in a row (f32le, stereo, 48 kHz)
const MIX_FILE: &str = "mix.f32";
/// Characters of the command line without inputs (program path, fixed arguments, preview)
const BASE_CHARS: usize = 900;

/// Width of the live preview image in pixels.
pub const PREVIEW_W: u32 = 480;

struct Measure {
    args: Vec<String>,
    target: f32,
    /// Graph of the export without the normalization
    graph: String,
}

impl Job {
    fn frames_per_sec(&self) -> f64 {
        self.frames / self.duration.as_secs_f64().max(1e-6)
    }

    /// Does a measuring run for "Normalize loudness" run before the export? (In sections it runs
    /// only at the end over the finished audio, short and without its own display.)
    pub fn measures_loudness(&self) -> bool {
        self.measure.is_some() && self.sections.is_empty()
    }

    /// Command lines of the sections (measurements).
    #[doc(hidden)]
    pub fn section_args(&self) -> Vec<Vec<String>> {
        self.sections.iter().flat_map(|s| s.runs.clone()).collect()
    }

    /// Number of sections (0 = single pass).
    pub fn sections(&self) -> usize {
        self.sections.len()
    }

    /// Preview image of the running export (exists only after the first frames).
    pub fn preview_path(&self) -> Option<&Path> {
        self.preview.as_deref()
    }
}

/// Share of the measuring run in the reported progress (with "Normalize loudness").
pub const MEASURE_SHARE: f32 = 0.1;

fn loudnorm(target: f32) -> String {
    format!("loudnorm=I={target:.1}:TP=-1:LRA=50")
}

/// Second pass from the JSON of the measuring run; silence (−inf) stays unchanged.
/// `None`: measurement result missing although there is audio.
fn second_pass(log: &str, target: f32) -> Option<String> {
    let raw = |k: &str| {
        let key = format!("\"{k}\" : \"");
        let i = log.rfind(&key)? + key.len();
        log[i..].split('"').next()
    };
    let get = |k: &str| raw(k)?.parse::<f64>().ok().filter(|v| v.is_finite());
    raw("input_i")?;
    match get("input_i") {
        Some(i) if i > -70.0 => {}
        _ => return Some("anull".into()),
    }
    let (i, tp, lra, th, off) = (get("input_i")?, get("input_tp")?, get("input_lra")?, get("input_thresh")?, get("target_offset")?);
    // loudnorm takes measured_I/measured_thresh only up to 0: lower linearly first, shift the measured values along
    let n = (i.max(th) + 2.0).ceil().max(0.0);
    let pre = if n > 0.0 { format!("volume=-{n}dB,") } else { String::new() };
    let (i, tp, th) = (i - n, tp - n, th - n);
    Some(format!(
        "{pre}{}:measured_I={i}:measured_TP={tp}:measured_LRA={lra}:measured_thresh={th}:offset={off}:linear=true:print_format=none,aresample=48000",
        loudnorm(target)
    ))
}

/// `<stem>.part.<ext>` next to the target (extension stays, FFmpeg picks the muxer by it).
fn part_path(out: &Path) -> PathBuf {
    let stem = out.file_stem().unwrap_or_default().to_string_lossy();
    match out.extension() {
        Some(e) => out.with_file_name(format!("{stem}.part.{}", e.to_string_lossy())),
        None => out.with_file_name(format!("{stem}.part")),
    }
}

pub(crate) fn f(x: f64) -> String {
    format!("{x:.6}")
}

/// Creates the complete export call. Large projects (command line too long, too many
/// inputs) are computed in sections, see `sections.rs`.
pub fn build(p: &Project, s: &ExportSettings, fonts: FontResolver, out: &Path) -> Result<Job> {
    build_with(p, s, fonts, out, sections::SINGLE_INPUTS, sections::MAX_INPUTS)
}

/// Like [`build`] with its own maximum of inputs per FFmpeg (tests and measurements use it
/// to compute small projects in sections too).
#[doc(hidden)]
pub fn build_limited(p: &Project, s: &ExportSettings, fonts: FontResolver, out: &Path, max_inputs: usize) -> Result<Job> {
    build_with(p, s, fonts, out, max_inputs, max_inputs)
}

/// `single`: at most this many inputs in the single pass; `section`: per FFmpeg of a section.
fn build_with(p: &Project, s: &ExportSettings, fonts: FontResolver, out: &Path, single: usize, section: usize) -> Result<Job> {
    let p = &in_edit_ranges(p);
    let total = p.duration();
    if total <= Time::ZERO {
        return Err(ExportError::Empty);
    }
    let (start, end) = s.range.unwrap_or((Time::ZERO, total));
    let missing = missing_media(p, start, end);
    if !missing.is_empty() {
        return Err(ExportError::MissingMedia(missing));
    }
    // empty or reversed range (in = out): FFmpeg would get `-t 0` or a negative length
    if end <= start {
        return Err(ExportError::Empty);
    }
    // target size: bitrate (and size if needed) from the length of this export
    let s = &s.for_target((end - start).as_secs_f64(), graph::audible_clips(p, start, end).next().is_some());
    let units = sections::units(p, start, end, !s.format.audio_only(), wants_audio(s));
    let base = BASE_CHARS + out.as_os_str().len();
    let one = sections::Limits { inputs: single.max(1), ..sections::Limits::DEFAULT };
    let lim = sections::Limits { inputs: section.max(1), ..sections::Limits::DEFAULT };
    if sections::single_pass(&units, start, end, base, one) {
        let job = build_single(p, s, fonts, out, start, end)?;
        let inputs = job.args.iter().filter(|a| *a == "-i").count();
        if sections::cmd_len(&job.args) + 300 <= one.chars && inputs <= one.inputs + 1 {
            return Ok(job);
        }
    }
    match build_sections(p, s, fonts, out, (start, end), &units, base, lim) {
        // transition chain with more inputs than a section may hold (slideshow): one
        // pass as before, as long as the command line fits
        Err(ExportError::TooManyClips(t)) => {
            let job = build_single(p, s, fonts, out, start, end)?;
            if sections::cmd_len(&job.args) + 300 <= sections::HARD_CMD {
                Ok(job)
            } else {
                Err(ExportError::TooManyClips(t))
            }
        }
        r => r,
    }
}

/// With audio? (audio-only formats always, GIF never)
fn wants_audio(s: &ExportSettings) -> bool {
    s.format.audio_only() || (s.include_audio && s.format != Format::Gif)
}

/// Work folder `cutline-export-<pid>-…`: the process id lets the next start remove the
/// folder of a crashed export at once (it can hold GBs), see `update::cleanup_temp` in the app.
fn export_workdir() -> std::io::Result<tempfile::TempDir> {
    tempfile::Builder::new().prefix(&format!("cutline-export-{}-", std::process::id())).tempdir()
}

/// A single pass (small and medium projects).
fn build_single(p: &Project, s: &ExportSettings, fonts: FontResolver, out: &Path, start: Time, end: Time) -> Result<Job> {
    let dur = end - start;
    let workdir = export_workdir()?;
    let (w, h) = (s.width & !1, s.height & !1);
    let mut ctx = graph::Ctx {
        w,
        h,
        fps: format!("{}/{}", s.fps.num, s.fps.den),
        start,
        workdir: workdir.path(),
        fonts,
        inputs: Vec::new(),
        n_input: 0,
        alpha: s.alpha(),
        graph: Vec::new(),
        uniq: 0,
        shader: true,
        passes: Vec::new(),
        pass_base: 0,
        lead: false,
    };
    let mut vlabel = None;
    if !s.format.audio_only() {
        let full = graph::video_part(&mut ctx, p, end, dur)?;
        // live preview for the export dialog: second branch, 2 frames/s, small
        ctx.graph.push(format!("[{full}]split[vmain][pv0]"));
        ctx.graph.push(format!("[pv0]fps=2:eof_action=pass,scale={PREVIEW_W}:-2[pv]"));
        let cur = "vmain";
        if s.format == Format::Gif {
            let (gw, gh) = s.output_size();
            ctx.graph.push(format!(
                "[{cur}]fps=min({GIF_FPS}\\,{}),scale={gw}:{gh}:flags=lanczos,split[g0][g1]",
                ctx.fps
            ));
            ctx.graph.push("[g0]palettegen=stats_mode=diff[pal]".into());
            ctx.graph
                .push("[g1][pal]paletteuse=dither=sierra2_4a[vout]".into());
        } else {
            ctx.graph.push(format!("[{cur}]{}[vout]", to_yuv(s)));
        }
        vlabel = Some("vout");
    }
    let mut alabel = wants_audio(s).then(|| {
        graph::audio_part(
            p,
            start,
            end,
            &mut ctx.inputs,
            &mut ctx.n_input,
            &mut ctx.graph,
            EXPORT_AUDIO,
        )
    });

    std::fs::write(workdir.path().join("graph.txt"), graph_text(&ctx.graph))?;
    // measuring run over the audio only (same graph as the preview), not over the whole video
    let measure = match (s.loudness, &alabel) {
        (Some(target), Some(_)) => {
            let (mut inputs, mut graph, mut n) = (Vec::new(), Vec::new(), 0);
            let l = graph::audio_part(p, start, end, &mut inputs, &mut n, &mut graph, EXPORT_AUDIO);
            graph.push(format!("[{l}]{}:print_format=json[m]", loudnorm(target)));
            std::fs::write(workdir.path().join("measure.txt"), graph.join(";\n"))?;
            let mut args: Vec<String> = ["-hide_banner", "-nostdin", "-progress", "pipe:1", "-nostats"]
                .map(String::from)
                .into();
            args.extend(inputs);
            args.extend(
                ["-/filter_complex", "measure.txt", "-map", "[m]", "-t", &f(dur.as_secs_f64()), "-f", "null", "-"]
                    .map(String::from),
            );
            alabel = Some("anorm".into());
            Some(Measure { args, target, graph: graph_text(&ctx.graph) })
        }
        _ => None,
    };
    let mut args = head();
    args.extend(std::mem::take(&mut ctx.inputs));
    let chapters = chapters_input(p, s, (start, end), workdir.path())?;
    args.extend(chapters.iter().cloned());
    args.extend(["-/filter_complex".into(), "graph.txt".into()]);
    if let Some(v) = vlabel {
        args.extend(["-map".into(), format!("[{v}]")]);
    }
    if let Some(a) = &alabel {
        args.extend(["-map".into(), format!("[{a}]")]);
    }
    if !chapters.is_empty() {
        args.extend(["-map_chapters".into(), ctx.n_input.to_string()]);
    }
    args.extend(codec_args_for(s, dur));
    args.extend(["-t".into(), f(dur.as_secs_f64())]);
    let part = part_path(out);
    args.push(part.to_string_lossy().into_owned());
    // second output: a JPEG in the work folder that is overwritten again and again
    let preview = vlabel.map(|_| {
        args.extend(
            ["-map", "[pv]", "-an", "-f", "image2", "-update", "1", "-q:v", "6", "-t", &f(dur.as_secs_f64()), PREVIEW_FILE]
                .map(String::from),
        );
        workdir.path().join(PREVIEW_FILE)
    });
    let passes = std::mem::take(&mut ctx.passes);
    Ok(Job {
        args,
        workdir,
        duration: dur,
        out: out.to_path_buf(),
        part,
        measure,
        preview,
        passes,
        frames: dur.as_secs_f64() * s.fps.num as f64 / s.fps.den.max(1) as f64,
        sections: Vec::new(),
        two_pass: s.target_mb.is_some() && s.target_possible(),
        pause: None,
    })
}

/// Audio mix of the export (single pass): with limiter, waits for the channel check.
const EXPORT_AUDIO: graph::AudioOpts = graph::AudioOpts { wait_probe: true, limiter: true, lead: false, settle: false, shared: false, skip_bad: false };

/// Pixel format of the picture before the encoder.
fn pix_fmt(s: &ExportSettings) -> &'static str {
    match (s.alpha(), s.codec) {
        (true, Codec::ProRes) => "yuva444p10le",
        (true, _) => "yuva420p",
        _ => "yuv420p",
    }
}

/// Frame tags of the delivered picture: Rec.709 SDR, limited range (the only colour space the
/// export renders; `settings.color_space` has no other implementation).
const BT709_FRAMES: &str = "setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709";

/// Last step of the graph: the RGB(A) composite to the encoder's YUV with an explicit BT.709
/// limited matrix, frames tagged to match. Without it FFmpeg took matrix and range from
/// whichever tagged input a run had (none: BT.601, untagged), so the sections of one export
/// differed in pixels and tags.
fn to_yuv(s: &ExportSettings) -> String {
    format!("scale=out_color_matrix=bt709:out_range=tv,format={},{BT709_FRAMES}", pix_fmt(s))
}

/// Colour tags for the encoder, the same as [`to_yuv`] gives the frames (older FFmpeg takes them
/// only from here). Hardware H.264/HEVC via QSV, AMF and Media Foundation additionally get them
/// written into the bitstream (Media Foundation measured: writes none or only the range).
fn color_args(s: &ExportSettings) -> Vec<String> {
    let mut a: Vec<String> = ["-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"].map(String::from).into();
    let bsf = match video_codec(s) {
        Codec::H264 => "h264_metadata",
        Codec::Hevc => "hevc_metadata",
        _ => return a,
    };
    // hevc_amf: hevc_metadata cannot read its extradata (no VPS, FFmpeg 8.1 and 9.1), the encoder
    // never opens; it writes the tags from the arguments above itself (measured)
    let amf_hevc = s.encoder == Encoder::Amf && bsf == "hevc_metadata";
    if matches!(s.encoder, Encoder::Qsv | Encoder::Amf | Encoder::Mf | Encoder::VideoToolbox) && !amf_hevc {
        a.extend(["-bsf:v".into(), format!("{bsf}=video_full_range_flag=0:colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1")]);
    }
    a
}

/// An FFmpeg call of a section: graph into the file `gfile`, inputs, outputs.
fn section_run(dir: &Path, gfile: &str, inputs: Vec<String>, graph: &[String], outs: Vec<String>) -> Result<Vec<String>> {
    std::fs::write(dir.join(gfile), graph_text(graph))?;
    let mut args = head();
    args.extend(inputs);
    args.extend(["-/filter_complex".into(), gfile.into()]);
    args.extend(outs);
    Ok(args)
}

/// Scaler flags for the conversions FFmpeg inserts itself (YUV ↔ RGB between filters): without
/// `full_chroma_int` they lose 2–3 levels.
const SWS_FLAGS: &str = "sws_flags=bicubic+full_chroma_int";

/// Text of a graph file: the scaler flags first, then the chains.
pub(crate) fn graph_text(lines: &[String]) -> String {
    format!("{SWS_FLAGS};\n{}", lines.join(";\n"))
}

/// Fixed head arguments of every export run (progress via stdout).
fn head() -> Vec<String> {
    ["-y", "-v", "error", "-nostdin", "-progress", "pipe:1", "-nostats"].map(String::from).into()
}

/// Markers as chapters into the file (players show them; same list as the YouTube chapters):
/// writes `chapters.txt` in `dir` and returns the input for it (empty without chapters).
fn chapters_input(p: &Project, s: &ExportSettings, (start, end): (Time, Time), dir: &Path) -> Result<Vec<String>> {
    let fits = matches!(s.format, Format::Mp4 | Format::Mov | Format::Mkv | Format::WebM | Format::M4a);
    let Some(meta) = (s.chapters && fits).then(|| ffmetadata(&p.timeline.markers, start, end, &s.chapter_name)).flatten() else {
        return Ok(Vec::new());
    };
    std::fs::write(dir.join("chapters.txt"), meta)?;
    Ok(["-f", "ffmetadata", "-i", "chapters.txt"].map(String::from).into())
}

/// First sample (48 kHz) at time `t` from `start` (integral on the section grid).
fn sample_at(t: Time, start: Time) -> u64 {
    ((t.0 - start.0).max(0) as u128 * 48_000 / 1_000_000) as u64
}

/// Estimated space of the intermediate files (bytes): picture generously per codec, audio as f32.
fn scratch_bytes(s: &ExportSettings, dur: f64) -> u64 {
    let (w, h) = s.output_size();
    let px = w as f64 * h as f64 * s.fps.as_f64();
    let video_bits = if s.format.audio_only() {
        0.0
    } else if s.format == Format::Gif || copy_unproven(s) {
        px * 8.0 // FFV1, lossless
    } else if let Quality::Bitrate(k) = s.quality {
        k as f64 * 1100.0
    } else if s.codec == Codec::ProRes && Codec::for_format(s.format).contains(&Codec::ProRes) {
        px * if s.alpha() { 5.5 } else { 3.6 }
    } else {
        px * 0.15
    };
    let audio = if wants_audio(s) { 48_000.0 * 8.0 } else { 0.0 };
    ((video_bits / 8.0 + audio) * dur) as u64 + (64 << 20)
}

/// Hardware encoders whose sections are not verified when joining with `-c:v copy`
/// (QSV, AMF, AV1 via NVENC: not startable on the test machine): sections then lossless
/// (FFV1) and encoded once over the whole with the chosen encoder, as with GIF.
/// Media Foundation is verified (test `sections_hardware_encoders_concat`, NVIDIA MFT); VideoToolbox
/// is not (no Mac).
fn copy_unproven(s: &ExportSettings) -> bool {
    matches!(
        (video_codec(s), s.encoder),
        (Codec::H264 | Codec::Hevc, Encoder::Qsv | Encoder::Amf | Encoder::VideoToolbox) | (Codec::Av1, Encoder::Nvenc)
    )
}

/// Space needed per drive (folder, bytes): the sections (`scratch`) stay until the
/// finished file (about the same size) is written; if it is on the same drive, everything
/// counts double.
fn space_needs(scratch: u64, work: &Path, out: &Path) -> Vec<(PathBuf, u64)> {
    let dir = out.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let root = |p: &Path| std::path::absolute(p).ok().and_then(|a| a.components().next().map(|c| c.as_os_str().to_string_lossy().to_uppercase()));
    if root(work) == root(dir) {
        vec![(work.to_path_buf(), 2 * scratch)]
    } else {
        vec![(work.to_path_buf(), scratch), (dir.to_path_buf(), scratch)]
    }
}

/// Large project: plan sections and build the range export per section, plus the
/// final run that joins everything.
#[allow(clippy::too_many_arguments)]
fn build_sections(
    p: &Project,
    s: &ExportSettings,
    fonts: FontResolver,
    out: &Path,
    (start, end): (Time, Time),
    units: &[sections::Unit],
    base: usize,
    lim: sections::Limits,
) -> Result<Job> {
    let step = sections::grid_step(s.fps);
    let plan = sections::plan(units, start, end, step, base, lim)
        .map_err(|t| ExportError::TooManyClips(sections::clock(t)))?;
    let workdir = export_workdir()?;
    let dur = end - start;
    for (dir, need) in space_needs(scratch_bytes(s, dur.as_secs_f64()), workdir.path(), out) {
        if let Some(free) = sections::free_space(&dir) {
            if free < need {
                return Err(ExportError::NoSpace { need: sections::size_text(need), free: sections::size_text(free) });
            }
        }
    }
    let (video, audio, gif) = (!s.format.audio_only(), wants_audio(s), s.format == Format::Gif);
    let (w, h) = (s.width & !1, s.height & !1);
    let fps = format!("{}/{}", s.fps.num, s.fps.den);
    let lossless = video && copy_unproven(s);
    let ext = if gif || lossless { "nut" } else { s.format.extension() };
    let (mut uniq, mut pass_base) = (0, 0);
    let mut secs = Vec::new();
    for (k, &(a, b)) in plan.iter().enumerate() {
        // effects with memory across frames get the frames before the section (rendered, then dropped)
        // shortcut: clips that end inside the lead-in are not in the section's planned input count; count them if a section overflows
        let lead = if video { graph::memory_lead(p, a, start, step) } else { Time::ZERO };
        let mut ctx = graph::Ctx {
            w,
            h,
            fps: fps.clone(),
            start: a - lead,
            workdir: workdir.path(),
            fonts,
            inputs: Vec::new(),
            n_input: 0,
            alpha: s.alpha(),
            graph: Vec::new(),
            uniq,
            shader: true,
            passes: Vec::new(),
            pass_base,
            lead: true,
        };
        let len = f((b - a).as_secs_f64());
        let (vname, aname) = (format!("sec_{k}.{ext}"), format!("sec_{k}.f32"));
        let gfile = format!("graph_{k}.txt");
        // picture and audio each in their own FFmpeg: in a shared graph with many inputs
        // the branches wait for each other (measured: a multiple of the sum of both runs)
        let mut runs = Vec::new();
        if video {
            let mut full = graph::video_part(&mut ctx, p, b, b - a + lead)?;
            if lead > Time::ZERO {
                let n = (lead.as_secs_f64() * s.fps.as_f64()).round();
                ctx.graph.push(format!("[{full}]trim=start_frame={n},setpts=PTS-STARTPTS[lead]"));
                full = "lead".into();
            }
            ctx.graph.push(format!("[{full}]split[vmain][pv0]"));
            ctx.graph.push(format!("[pv0]fps=2:eof_action=pass,scale={PREVIEW_W}:-2[pv]"));
            let mut outs: Vec<String> = Vec::new();
            if gif {
                // GIF: only the size here (per frame); frame rate and palette once over the whole
                let (gw, gh) = s.output_size();
                ctx.graph.push(format!("[vmain]scale={gw}:{gh}:flags=lanczos[vout]"));
                outs.extend(["-map", "[vout]", "-c:v", "ffv1", "-level", "3"].map(String::from));
            } else {
                ctx.graph.push(format!("[vmain]{}[vout]", to_yuv(s)));
                outs.extend(["-map".into(), "[vout]".into()]);
                outs.extend(if lossless { ["-c:v", "ffv1", "-level", "3"].map(String::from).into() } else { video_args(s) });
            }
            outs.extend(["-t".into(), len.clone(), vname.clone()]);
            outs.extend(["-map", "[pv]", "-an", "-f", "image2", "-update", "1", "-q:v", "6", "-t", &len, PREVIEW_FILE].map(String::from));
            runs.push(section_run(workdir.path(), &gfile, std::mem::take(&mut ctx.inputs), &ctx.graph, outs)?);
        }
        if audio {
            let o = graph::AudioOpts { wait_probe: true, limiter: false, lead: true, settle: false, shared: false, skip_bad: false };
            let (mut inputs, mut graph, mut n) = (Vec::new(), Vec::new(), 0);
            let l = graph::audio_part(p, a, b, &mut inputs, &mut n, &mut graph, o);
            let mut outs = vec!["-map".into(), format!("[{l}]"), "-c:a".into(), "pcm_f32le".into(), "-t".into(), len.clone()];
            outs.extend(["-f".into(), "f32le".into(), aname.clone()]);
            runs.push(section_run(workdir.path(), &format!("graph_{k}_a.txt"), inputs, &graph, outs)?);
        }
        if runs.iter().any(|r| sections::cmd_len(r) > sections::HARD_CMD) {
            return Err(ExportError::TooManyClips(sections::clock(a)));
        }
        uniq = ctx.uniq;
        pass_base += ctx.passes.len();
        let samples = (sample_at(a, start), sample_at(b, start) - sample_at(a, start));
        secs.push(Section {
            from: a,
            to: b,
            samples,
            runs,
            graph: gfile,
            passes: std::mem::take(&mut ctx.passes),
            video: video.then_some(vname),
            audio: audio.then_some(aname),
        });
    }
    // final run: concatenate the picture (list of sections, without re-encoding; GIF: palette over
    // the whole), limit the audio once, normalize if needed and encode
    let d = f(dur.as_secs_f64());
    let mut args = head();
    let (mut n, mut graph) = (0usize, Vec::<String>::new());
    let mut vmap = None;
    if video {
        args.extend(["-f", "concat", "-safe", "0", "-i", "video.txt"].map(String::from));
        n += 1;
        if gif {
            graph.push(format!("[0:v]fps=min({GIF_FPS}\\,{fps}),split[g0][g1]"));
            graph.push("[g0]palettegen=stats_mode=diff[pal]".into());
            graph.push("[g1][pal]paletteuse=dither=sierra2_4a[vout]".into());
            vmap = Some("[vout]".to_string());
        } else if lossless {
            // FFV1 in NUT keeps no colour tags: put them back before the encoder
            graph.push(format!("[0:v]{BT709_FRAMES}[vout]"));
            vmap = Some("[vout]".to_string());
        } else {
            vmap = Some("0:v".to_string());
        }
    }
    let raw_in = ["-f", "f32le", "-ar", "48000", "-ch_layout", "stereo", "-i", MIX_FILE].map(String::from);
    let tail = format!("{},apad=whole_dur={d},atrim=0:{d},aformat=sample_fmts=fltp:channel_layouts=stereo[aout]", graph::limiter());
    let mut alabel = None;
    if audio {
        args.extend(raw_in.clone());
        graph.push(format!("[{n}:a]{tail}"));
        n += 1;
        alabel = Some("aout");
    }
    let measure = match (s.loudness, audio) {
        (Some(target), true) => {
            let mg = format!("[0:a]{tail};\n[aout]{}:print_format=json[m]", loudnorm(target));
            std::fs::write(workdir.path().join("measure.txt"), mg)?;
            let mut margs: Vec<String> = ["-hide_banner", "-nostdin", "-progress", "pipe:1", "-nostats"].map(String::from).into();
            margs.extend(raw_in);
            margs.extend(["-/filter_complex", "measure.txt", "-map", "[m]", "-t", &d, "-f", "null", "-"].map(String::from));
            alabel = Some("anorm");
            Some(Measure { args: margs, target, graph: graph_text(&graph) })
        }
        _ => None,
    };
    let chapters = chapters_input(p, s, (start, end), workdir.path())?;
    args.extend(chapters.iter().cloned());
    if !graph.is_empty() {
        std::fs::write(workdir.path().join("graph.txt"), graph_text(&graph))?;
        args.extend(["-/filter_complex".into(), "graph.txt".into()]);
    }
    if let Some(v) = &vmap {
        args.extend(["-map".into(), v.clone()]);
    }
    if let Some(a) = alabel {
        args.extend(["-map".into(), format!("[{a}]")]);
    }
    if !chapters.is_empty() {
        args.extend(["-map_chapters".into(), n.to_string()]);
    }
    if gif || lossless {
        args.extend(codec_args_for(s, dur));
    } else {
        if video {
            args.extend(["-c:v".into(), "copy".into()]);
            if video_args(s).iter().any(|a| a == "hvc1") {
                args.extend(["-tag:v".into(), "hvc1".into()]);
            }
        }
        args.extend(if video { audio_args(s) } else { codec_args(s) });
        if matches!(s.format, Format::Mp4 | Format::Mov) && faststart(s, dur) {
            args.extend(["-movflags".into(), "+faststart".into()]);
        }
    }
    args.extend(["-t".into(), d.clone()]);
    let part = part_path(out);
    args.push(part.to_string_lossy().into_owned());
    let preview = video.then(|| workdir.path().join(PREVIEW_FILE));
    Ok(Job {
        args,
        workdir,
        duration: dur,
        out: out.to_path_buf(),
        part,
        measure,
        preview,
        passes: Vec::new(),
        frames: dur.as_secs_f64() * s.fps.as_f64(),
        sections: secs,
        two_pass: s.target_mb.is_some() && s.target_possible(),
        pause: None,
    })
}

/// File names of missing media used by an active clip in the range `start..end` (including the
/// neighbours joined via transitions, which the export also reads); unused ones may be missing.
fn missing_media(p: &Project, start: Time, end: Time) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for g in p.timeline.tracks.iter().flat_map(graph::transition_groups) {
        if g.last().is_none_or(|c| c.end() <= start) || g[0].start >= end {
            continue;
        }
        for c in g {
            let ClipContent::Media { media, .. } = &c.content else { continue };
            let name = match p.media(*media) {
                Some(m) if m.is_local() => continue,
                Some(m) => m.path.file_name().map_or_else(|| m.path.display().to_string(), |n| n.to_string_lossy().into_owned()),
                None => media.to_string(),
            };
            if !v.contains(&name) {
                v.push(name);
            }
        }
    }
    v
}

/// What a compound renders: the project with the sequence's timeline at the size and rate its
/// render name was made for (a reframed export copy must not render another size under that name).
pub fn compound_project(p: &Project, seq: &Sequence, m: &MediaRef) -> Project {
    let mut inner = Project { timeline: seq.timeline.clone(), ..p.clone() };
    if m.kind != MediaKind::Audio {
        (inner.settings.width, inner.settings.height) = (m.width, m.height);
        inner.settings.fps = m.fps.unwrap_or(p.settings.fps);
    }
    inner
}

/// Settings of a compound render (of [`compound_project`]): picture as ProRes 4444 with alpha in MOV
/// (its sound as PCM in the same file, none without audible clips), sound-only compounds as WAV.
pub fn compound_settings(inner: &Project, m: &MediaRef) -> ExportSettings {
    ExportSettings {
        format: if m.kind == MediaKind::Audio { Format::Wav } else { Format::Mov },
        codec: Codec::ProRes,
        transparent: true,
        include_audio: m.has_audio,
        chapters: false,
        ..ExportSettings::from_project(inner)
    }
}

/// One compound render at a time in the process (background and export share the work)
static RENDERING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Render the compound of `media` to its path (the project with the sequence's timeline). A second
/// caller waits for a running render (`cancel` ends the wait) and finds the file done. `pause`:
/// background render, see [`Job::pause`].
pub fn render_compound(p: &Project, media: MediaId, fonts: FontResolver, cancel: &AtomicBool, progress: impl FnMut(f32), pause: Option<fn(bool) -> bool>) -> Result<()> {
    let (Some(seq), Some(m)) = (p.compound_of(media), p.media(media)) else {
        return Err(ExportError::MissingMedia(vec![media.to_string()]));
    };
    let _one = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ExportError::Cancelled);
        }
        match RENDERING.try_lock() {
            Ok(g) => break g,
            Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    if m.path.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(compound_dir())?;
    // about what ProRes 4444 with sound takes (measured: 5 GB per minute at 1080p30)
    let need = (83e6 * (m.width.max(1) as f64 * m.height.max(1) as f64 / (1920.0 * 1080.0)) * m.fps.map_or(1.0, |f| f.as_f64() / 30.0) * m.duration.as_secs_f64()) as u64;
    let no_space = |free: u64| ExportError::NoSpace { need: sections::size_text(need), free: sections::size_text(free) };
    let free = sections::free_space(compound_dir());
    if let Some(free) = free.filter(|f| *f < need) {
        return Err(no_space(free));
    }
    // a file of its own per process: two windows rendering the same compound do not write into
    // one file; the finished one takes the render's name
    let stem = m.path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = m.path.extension().unwrap_or_default().to_string_lossy();
    let mine = m.path.with_file_name(format!("{stem}.{}.{ext}", std::process::id()));
    let inner = compound_project(p, seq, m);
    let mut job = build(&inner, &compound_settings(&inner, m), fonts, &mine)?;
    job.pause = pause;
    match run_with(&job, cancel, progress) {
        Err(e) if disk_full(&e) => Err(no_space(sections::free_space(compound_dir()).unwrap_or(0))),
        Err(e) => Err(e),
        Ok(()) => match std::fs::rename(&mine, &m.path) {
            Ok(()) => Ok(()),
            // the other window was faster and its file is in use
            Err(_) if m.path.is_file() => {
                let _ = std::fs::remove_file(&mine);
                Ok(())
            }
            Err(e) => {
                let _ = std::fs::remove_file(&mine);
                Err(e.into())
            }
        },
    }
}

/// The disk ran full while writing (FFmpeg's message, or the system's)
fn disk_full(e: &ExportError) -> bool {
    match e {
        ExportError::Ffmpeg(s) => s.contains("No space left on device") || s.contains("There is not enough space on the disk"),
        ExportError::Io(e) => e.kind() == std::io::ErrorKind::StorageFull,
        ExportError::Section { err, .. } => disk_full(err),
        _ => false,
    }
}

/// Compounds a clip uses (in `range`, see [`Project::used_compounds`]) whose render is missing
/// (`present` says which files exist), those without a missing compound inside first. Empty ones
/// render nothing (leaving removes their clips).
pub fn missing_compounds(p: &Project, present: &dyn Fn(&Path) -> bool, range: Option<(Time, Time)>) -> Vec<MediaId> {
    // an open compound is being edited: it renders once it is left
    let open = |m: MediaId| p.compound_of(m).is_some_and(|s| p.open.iter().any(|o| o.0 == s.id));
    let mut todo: Vec<MediaId> = p.used_compounds(range).into_iter().filter(|&m| !open(m)).filter(|m| p.media(*m).is_some_and(|m| m.duration > Time::ZERO && !present(&m.path))).collect();
    let inside = |outer: MediaId, m: MediaId| {
        p.compound_of(outer).is_some_and(|s| s.timeline.tracks.iter().flat_map(|t| &t.clips).any(|c| matches!(c.content, ClipContent::Media { media, .. } if media == m)))
    };
    let mut out = Vec::new();
    while let Some(i) = todo.iter().position(|&s| !todo.iter().any(|&o| o != s && inside(s, o))) {
        out.push(todo.remove(i));
    }
    out
}

/// Render every missing compound, inner ones first (the export: what the background has not
/// finished yet). Waits for a running background render instead of doing it twice.
pub fn render_missing_compounds(p: &Project, fonts: FontResolver, cancel: &AtomicBool, range: Option<(Time, Time)>) -> Result<()> {
    for m in missing_compounds(p, &|f| f.is_file(), range) {
        render_compound(p, m, fonts, cancel, |_| {}, None)?;
    }
    Ok(())
}

/// "File missing: a.mp4" or "4 files are missing: a.mp4, b.wav, c.png …"
pub fn missing_text(names: &[String]) -> String {
    match names {
        [one] => format!("File missing: {one}"),
        _ => format!(
            "{} files are missing: {}{}",
            names.len(),
            names.iter().take(3).cloned().collect::<Vec<_>>().join(", "),
            if names.len() > 3 { " …" } else { "" }
        ),
    }
}

/// Volume and speed into the ranges of editing (like `EditOp::SetVolume`/`SetSpeed`/`SetTrackVolume`):
/// project files and MCP can contain more, +1000 dB or speed 0.001 crashed the
/// AAC encoder.
/// If everything is already within the ranges, no copy (audio start of the preview on every edit).
fn in_edit_ranges(p: &Project) -> std::borrow::Cow<'_, Project> {
    let db = |v: f32| (-60.0..=20.0).contains(&v);
    let ok = p.timeline.tracks.iter().all(|t| Track::VOLUME_DB.contains(&t.volume_db))
        && p.timeline.tracks.iter().flat_map(|t| t.clips.iter()).all(|c| {
            db(c.volume_db) && (0.1..=100.0).contains(&c.speed) && c.keyframes.0.get(&Prop::Volume).is_none_or(|v| v.iter().all(|k| db(k.v)))
        });
    if ok {
        return std::borrow::Cow::Borrowed(p);
    }
    let mut p = p.clone();
    for t in &mut p.timeline.tracks {
        t.volume_db = t.volume_db.clamp(*Track::VOLUME_DB.start(), *Track::VOLUME_DB.end());
    }
    for c in p.timeline.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()) {
        c.volume_db = c.volume_db.clamp(-60.0, 20.0);
        c.speed = c.speed.clamp(0.1, 100.0);
        if let Some(v) = c.keyframes.0.get_mut(&Prop::Volume) {
            for k in v {
                k.v = k.v.clamp(-60.0, 20.0);
            }
        }
    }
    std::borrow::Cow::Owned(p)
}

/// Chapters (start relative to `start`, title) from the markers in the range `start..end`.
/// YouTube requires a chapter at 0:00: a marker in the first second is pulled there,
/// otherwise the chapter running at the range start (last marker before it) comes first,
/// without such a marker „Intro“. Markers without a name are called `unnamed`.
pub fn chapter_list(markers: &[cl_core::Marker], start: Time, end: Time, unnamed: &str) -> Vec<(Time, String)> {
    let name = |m: &cl_core::Marker| if m.name.is_empty() { unnamed.to_string() } else { m.name.clone() };
    let mut v: Vec<(Time, String)> = markers
        .iter()
        .filter(|m| m.at >= start && m.at < end)
        .map(|m| (m.at - start, name(m)))
        .collect();
    v.sort_by_key(|m| m.0);
    match v.first_mut() {
        Some(f) if f.0 < Time::from_secs_f64(1.0) => f.0 = Time::ZERO,
        _ => {
            let running = markers.iter().filter(|m| m.at < start).max_by_key(|m| m.at);
            v.insert(0, (Time::ZERO, running.map_or_else(|| "Intro".into(), name)));
        }
    }
    // two markers in the same second would give the same time twice: the first one wins
    v.dedup_by(|b, a| (b.0 - a.0) < Time::from_secs_f64(1.0));
    v
}

/// Chapters in FFmetadata format (see [`chapter_list`]); `None` without markers.
fn ffmetadata(markers: &[cl_core::Marker], start: Time, end: Time, unnamed: &str) -> Option<String> {
    let esc = |t: &str| {
        t.chars()
            .flat_map(|c| match c {
                '=' | ';' | '#' | '\\' => vec!['\\', c],
                '\n' => vec!['\\', '\n'],
                c => vec![c],
            })
            .collect::<String>()
    };
    if !markers.iter().any(|m| m.at >= start && m.at < end) {
        return None;
    }
    let v = chapter_list(markers, start, end, unnamed);
    let ms = |t: Time| (t.as_secs_f64() * 1000.0).round() as i64;
    let len = end - start;
    let mut out = String::from(";FFMETADATA1\n");
    for (i, (t, name)) in v.iter().enumerate() {
        let e = v.get(i + 1).map(|n| n.0).unwrap_or(len);
        out += &format!(
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n",
            ms(*t),
            ms(e),
            esc(name)
        );
    }
    Some(out)
}

/// AV1 in software: SVT-AV1 if the FFmpeg brings it, otherwise libaom (the bundled
/// Windows FFmpeg has no SVT-AV1). Ends on `-crf`, the value follows.
fn av1_software(svt: bool) -> &'static [&'static str] {
    if svt {
        &["-c:v", "libsvtav1", "-preset", "8", "-crf"]
    } else {
        &["-c:v", "libaom-av1", "-cpu-used", "6", "-row-mt", "1", "-b:v", "0", "-crf"]
    }
}

/// Does the FFmpeg used know the encoder libsvtav1? (checked once per program run)
fn has_svtav1() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        cl_media::ffmpeg_command()
            .ok()
            .and_then(|mut c| {
                c.args(["-hide_banner", "-encoders"])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                    .ok()
            })
            .is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains("libsvtav1"))
    })
}

fn codec_args(s: &ExportSettings) -> Vec<String> {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match s.format {
        Format::Wav => return v(&["-c:a", "pcm_s16le"]),
        Format::Mp3 => return v(&["-c:a", "libmp3lame", "-b:a", "320k"]),
        Format::M4a => return v(&["-c:a", "aac", "-b:a", "256k"]),
        Format::Flac => return v(&["-c:a", "flac"]),
        Format::Gif => return v(&["-loop", "0"]),
        _ => {}
    }
    let mut a = video_args(s);
    a.extend(audio_args(s));
    if matches!(s.format, Format::Mp4 | Format::Mov) {
        a.extend(v(&["-movflags", "+faststart"]));
    }
    a
}

/// Estimate the file size; `true` = from a fixed target bitrate (video + sound) × duration.
/// With constant quality (CRF) roughly from pixels × frame rate, calibrated to
/// 1080p30 „Recommended“ ≈ 23 Mbit/s (what libx264 actually delivers with CRF 20);
/// each +6 CRF about half the size (smaller = CRF 26, higher = CRF 16). Other codecs relative
/// to it (VP9/AV1 with their CRF values about 0.3, HEVC 0.5), ProRes fixed ≈ 220 Mbit/s (HQ),
/// GIF from area × frames (palette with dithering, for film material ≈ 0.6 bytes per pixel).
pub fn estimate_mb(s: &ExportSettings, d: Time) -> (f64, bool) {
    let secs = s.range.map_or(d.as_secs_f64(), |(a, b)| (b.as_secs_f64() - a.as_secs_f64()).max(0.0));
    let (w, h) = s.output_size();
    let px = (w * h) as f64 / (1920.0 * 1080.0);
    if s.format == Format::Gif {
        let frames = s.fps.as_f64().min(GIF_FPS as f64) * secs;
        return (px * 1920.0 * 1080.0 * frames * 0.6 / 1e6, false);
    }
    let fps = s.fps.as_f64() / 30.0;
    let kbps = match (s.codec, s.quality) {
        (Codec::ProRes, _) => px * fps * if s.alpha() { 330_000.0 } else { 220_000.0 },
        (_, Quality::Bitrate(k)) => k as f64,
        (c, q) => {
            let codec = match c {
                Codec::Vp9 | Codec::Av1 => 0.3,
                Codec::Hevc => 0.5,
                _ => 1.0,
            };
            px * 23_000.0 * fps * codec * match q {
                Quality::Lower => 0.5,
                Quality::Higher => 2f64.powf(4.0 / 6.0),
                _ => 1.0,
            }
        }
    };
    let exact = matches!(s.quality, Quality::Bitrate(_)) && s.codec != Codec::ProRes;
    ((kbps + s.audio_bitrate() as f64) * secs / 8.0 / 1000.0, exact)
}

/// Above this expected size (MB) MP4/MOV are written without `+faststart`: moving the index to the
/// front rewrites the whole file after encoding, without progress (measured on an SSD: about half a
/// minute for 12 GB, minutes on a hard disk). Large files are not streamed from a web page anyway.
const FASTSTART_MAX_MB: f64 = 4000.0;

/// Keep `+faststart` for an export of `dur` with the expected size from [`estimate_mb`].
fn faststart(s: &ExportSettings, dur: Time) -> bool {
    estimate_mb(s, dur).0 <= FASTSTART_MAX_MB
}

/// `codec_args` for an export of `dur`: without `+faststart` for large files (see [`faststart`]).
fn codec_args_for(s: &ExportSettings, dur: Time) -> Vec<String> {
    let mut a = codec_args(s);
    if !faststart(s, dur) {
        if let Some(i) = a.iter().position(|x| x == "-movflags") {
            a.drain(i..i + 2);
        }
    }
    a
}

/// Codec of the picture (matching the container).
fn video_codec(s: &ExportSettings) -> Codec {
    if Codec::for_format(s.format).contains(&s.codec) {
        s.codec
    } else {
        Codec::for_format(s.format).first().copied().unwrap_or(Codec::H264)
    }
}

/// Audio encoder in video formats (empty without audio).
fn audio_args(s: &ExportSettings) -> Vec<String> {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    if !s.include_audio {
        return Vec::new();
    }
    match (s.format, video_codec(s)) {
        (Format::WebM, _) => vec!["-c:a".into(), "libopus".into(), "-b:a".into(), format!("{}k", s.audio_bitrate())],
        (_, Codec::ProRes) => v(&["-c:a", "pcm_s16le"]),
        _ => vec!["-c:a".into(), "aac".into(), "-b:a".into(), format!("{}k", s.audio_bitrate())],
    }
}

/// Bitrate (kbit/s) for Media Foundation and VideoToolbox: a constant quality mode is not reliable on
/// every hardware MFT (an unknown one is silently skipped, then it encodes at < 1 Mbit/s) and only
/// exists on some Macs, hence bits per pixel: 1080p60 H.264 ≈ 6 / 10 / 15 Mbit/s, HEVC 70 %.
fn mf_kbps(s: &ExportSettings, c: Codec) -> u32 {
    let (w, h) = s.output_size();
    let bpp = match s.quality {
        Quality::Lower => 0.05,
        Quality::Higher => 0.12,
        _ => 0.08,
    } * if c == Codec::Hevc { 0.7 } else { 1.0 };
    (w as f64 * h as f64 * s.fps.as_f64() * bpp / 1000.0).round().max(500.0) as u32
}

/// Picture encoder with frame rate (video formats).
fn video_args(s: &ExportSettings) -> Vec<String> {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let mut a = Vec::new();
    let crf = |lo: u32, rec: u32, hi: u32| match s.quality {
        Quality::Lower => lo,
        Quality::Recommended => rec,
        Quality::Higher => hi,
        Quality::Bitrate(_) => rec,
    };
    match (video_codec(s), s.encoder) {
        (Codec::H264, Encoder::Nvenc) => a.extend(
            v(&["-c:v", "h264_nvenc", "-preset", "p5", "-cq"])
                .into_iter()
                .chain([crf(28, 21, 17).to_string()]),
        ),
        (Codec::Hevc, Encoder::Nvenc) => a.extend(
            v(&["-c:v", "hevc_nvenc", "-preset", "p5", "-cq"])
                .into_iter()
                .chain([crf(30, 24, 19).to_string()]),
        ),
        (Codec::Av1, Encoder::Nvenc) => a.extend(
            v(&["-c:v", "av1_nvenc", "-preset", "p5", "-cq"])
                .into_iter()
                .chain([crf(36, 30, 24).to_string()]),
        ),
        (Codec::H264, Encoder::Qsv) => a.extend(
            v(&["-c:v", "h264_qsv", "-global_quality"])
                .into_iter()
                .chain([crf(28, 21, 17).to_string()]),
        ),
        (Codec::Hevc, Encoder::Qsv) => a.extend(
            v(&["-c:v", "hevc_qsv", "-global_quality"])
                .into_iter()
                .chain([crf(30, 24, 19).to_string()]),
        ),
        (Codec::H264, Encoder::Amf) => a.extend(v(&["-c:v", "h264_amf", "-quality", "quality"])),
        (Codec::Hevc, Encoder::Amf) => a.extend(v(&["-c:v", "hevc_amf", "-quality", "quality"])),
        (c @ (Codec::H264 | Codec::Hevc), Encoder::Mf) => {
            let name = if c == Codec::H264 { "h264_mf" } else { "hevc_mf" };
            // `-hw_encoding 1`: without a hardware path the start fails (no software MFT);
            // `-g 250` like x264/NVENC (without it: a keyframe every 12 frames)
            a.extend(v(&["-c:v", name, "-pix_fmt", "nv12", "-hw_encoding", "1", "-g", "250"]));
            if !matches!(s.quality, Quality::Bitrate(_)) {
                a.extend(["-b:v".into(), format!("{}k", mf_kbps(s, c))]);
            }
        }
        (c @ (Codec::H264 | Codec::Hevc), Encoder::VideoToolbox) => {
            // `hvc1`: QuickTime and Apple devices play HEVC only with this tag
            a.extend(v(if c == Codec::H264 { &["-c:v", "h264_videotoolbox", "-g", "250"] } else { &["-c:v", "hevc_videotoolbox", "-tag:v", "hvc1", "-g", "250"] }));
            if !matches!(s.quality, Quality::Bitrate(_)) {
                a.extend(["-b:v".into(), format!("{}k", mf_kbps(s, c))]);
            }
        }
        (Codec::H264, _) => a.extend(
            v(&["-c:v", "libx264", "-preset", "medium", "-crf"])
                .into_iter()
                .chain([crf(26, 20, 16).to_string()]),
        ),
        (Codec::Hevc, _) => a.extend(
            v(&[
                "-c:v", "libx265", "-preset", "medium", "-tag:v", "hvc1", "-crf",
            ])
            .into_iter()
            .chain([crf(30, 24, 19).to_string()]),
        ),
        (Codec::Av1, _) => a.extend(
            v(av1_software(has_svtav1()))
                .into_iter()
                .chain([crf(38, 32, 26).to_string()]),
        ),
        (Codec::Vp9, _) => {
            a.extend(
                v(&["-c:v", "libvpx-vp9", "-b:v", "0", "-row-mt", "1", "-crf"])
                    .into_iter()
                    .chain([crf(38, 32, 26).to_string()]),
            );
            if s.alpha() {
                a.extend(v(&["-pix_fmt", "yuva420p", "-auto-alt-ref", "0"]));
            }
        }
        (Codec::ProRes, _) if s.alpha() => a.extend(v(&[
            "-c:v",
            "prores_ks",
            "-profile:v",
            "4",
            "-pix_fmt",
            "yuva444p10le",
            "-alpha_bits",
            "16",
            "-vendor",
            "apl0",
        ])),
        (Codec::ProRes, _) => a.extend(v(&[
            "-c:v",
            "prores_ks",
            "-profile:v",
            "3",
            "-pix_fmt",
            "yuv422p10le",
        ])),
    }
    if let Quality::Bitrate(k) = s.quality {
        // constant quality (-crf/-cq/-global_quality) would override the bitrate
        if let Some(i) = a.iter().position(|x| matches!(x.as_str(), "-crf" | "-cq" | "-global_quality")) {
            a.drain(i..i + 2);
        }
        a.extend(["-b:v".into(), format!("{k}k")]);
        // cap just above the target, otherwise hardware encoders in particular overshoot clearly;
        // libsvtav1 knows -maxrate only in CRF mode and aborts otherwise
        if !a.iter().any(|x| x == "libsvtav1") {
            a.extend(["-maxrate".into(), format!("{}k", k + k / 10), "-bufsize".into(), format!("{}k", k * 2)]);
        }
    }
    a.extend(["-r".into(), format!("{}/{}", s.fps.num, s.fps.den)]);
    a.extend(color_args(s));
    a
}

/// Runs a job and reports progress (0..1). `cancel` aborts.
/// An existing target file stays unchanged on abort or error.
/// With "Normalize loudness" the measuring run goes first (first [`MEASURE_SHARE`] of the progress).
pub fn run(job: &Job, cancel: Arc<AtomicBool>, progress: impl FnMut(f32)) -> Result<()> {
    run_with(job, &cancel, progress)
}

fn run_with(job: &Job, cancel: &AtomicBool, mut progress: impl FnMut(f32)) -> Result<()> {
    let r = run_job(job, cancel, &mut progress);
    if r.is_err() {
        let _ = std::fs::remove_file(&job.part);
    }
    r.and_then(|_| finish(&job.part, &job.out))
}

fn run_job(job: &Job, cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<()> {
    // large projects: first the sections, then `args` joins them
    let (lo, rest) = if job.sections.is_empty() {
        (0.0, 1.0)
    } else {
        run_sections(job, cancel, &mut |x| progress(x * SECTIONS_SHARE))?;
        (SECTIONS_SHARE, 1.0 - SECTIONS_SHARE)
    };
    let progress = &mut |x: f32| progress(lo + x * rest);
    let secs = job.duration.as_secs_f64();
    // pre-passes of the shader transitions: their share of progress by frames
    let pre: usize = job.passes.iter().map(|p| p.progress.len()).sum();
    let share = if pre == 0 { 0.0 } else { (pre as f64 / (pre as f64 + job.frames.max(1.0))).min(0.5) as f32 };
    let failed = run_passes(job, &job.passes, cancel, &mut |x| progress(x * share))?;
    let fallbacks = |g: &str| {
        failed
            .iter()
            .fold(g.to_string(), |g, p| g.replace(&p.block, &p.fallback))
    };
    if !failed.is_empty() {
        let file = job.workdir.path().join("graph.txt");
        std::fs::write(&file, fallbacks(&std::fs::read_to_string(&file)?))?;
    }
    let mut progress = |x: f32| progress(share + x * (1.0 - share));
    match &job.measure {
        Some(m) => run_ffmpeg(job, &m.args, secs, cancel, &mut |x| progress(x * MEASURE_SHARE)).and_then(|log| {
            let pass = second_pass(&log, m.target).ok_or(ExportError::Loudness)?;
            let g = format!("{};\n[aout]{pass}[anorm]", fallbacks(&m.graph));
            std::fs::write(job.workdir.path().join("graph.txt"), g)?;
            run_encode(job, &job.args, secs, cancel, &mut |x| progress(MEASURE_SHARE + x * (1.0 - MEASURE_SHARE)))
        }),
        None => run_encode(job, &job.args, secs, cancel, &mut progress),
    }
    .map(|_| ())
}

/// All sections one after another (progress 0..1 by length); appends the audio sample-exactly to
/// `mix.f32` and writes the picture list `video.txt` for the final run. An error names the
/// section's time range; intermediate files live in the work folder (go away with the job).
fn run_sections(job: &Job, cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<()> {
    let dir = job.workdir.path();
    let total: f64 = job.sections.iter().map(|s| (s.to - s.from).as_secs_f64()).sum::<f64>().max(1e-6);
    let mut done = 0.0;
    let mut mix = match job.sections.first().and_then(|s| s.audio.as_ref()) {
        Some(_) => Some(std::io::BufWriter::new(std::fs::File::create(dir.join(MIX_FILE))?)),
        None => None,
    };
    let mut list = String::new();
    for sec in &job.sections {
        let len = (sec.to - sec.from).as_secs_f64();
        let w = len / total;
        let r = run_section(job, sec, cancel, &mut |x| progress((done + x as f64 * w).min(1.0) as f32)).and_then(|_| {
            if let (Some(a), Some(mix)) = (&sec.audio, mix.as_mut()) {
                append_exact(&dir.join(a), mix, sec.samples.1 * 8)?;
                let _ = std::fs::remove_file(dir.join(a));
            }
            Ok(())
        });
        match r {
            Err(e @ (ExportError::Cancelled | ExportError::Section { .. })) => return Err(e),
            Err(e) => return Err(section_error(sec, e, Vec::new())),
            Ok(()) => {}
        }
        if let Some(v) = &sec.video {
            list += &format!("file '{v}'\nduration {}\n", f(len));
        }
        done += w;
    }
    if let Some(mut m) = mix {
        std::io::Write::flush(&mut m)?;
    }
    if !list.is_empty() {
        std::fs::write(dir.join("video.txt"), list)?;
    }
    progress(1.0);
    Ok(())
}

/// Append exactly `bytes` bytes from `src` (missing ones as silence, surplus dropped) so every
/// section lies sample-exactly in its place.
fn append_exact(src: &Path, dst: &mut impl std::io::Write, bytes: u64) -> Result<()> {
    let mut f = std::io::Read::take(std::fs::File::open(src)?, bytes);
    let n = std::io::copy(&mut f, dst)?;
    if n < bytes {
        std::io::copy(&mut std::io::Read::take(std::io::repeat(0), bytes - n), dst)?;
    }
    Ok(())
}

/// A section: its shader pre-passes, then FFmpeg (picture to `sec_k.*`, audio to `sec_k.f32`).
fn run_section(job: &Job, sec: &Section, cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<()> {
    let secs = (sec.to - sec.from).as_secs_f64();
    let pre: usize = sec.passes.iter().map(|p| p.progress.len()).sum();
    let frames = secs * job.frames_per_sec();
    let share = if pre == 0 { 0.0 } else { (pre as f64 / (pre as f64 + frames.max(1.0))).min(0.5) as f32 };
    let failed = run_passes(job, &sec.passes, cancel, &mut |x| progress(x * share))?;
    if !failed.is_empty() {
        let file = job.workdir.path().join(&sec.graph);
        let g = failed.iter().fold(std::fs::read_to_string(&file)?, |g, p| g.replace(&p.block, &p.fallback));
        std::fs::write(&file, g)?;
    }
    // audio is much faster than picture: small share of the progress
    let weights: Vec<f32> = match sec.runs.len() {
        2 => vec![0.9, 0.1],
        _ => vec![1.0],
    };
    let mut at = share;
    for (args, w) in sec.runs.iter().zip(weights) {
        let w = w * (1.0 - share);
        run_encode(job, args, secs, cancel, &mut |x| progress(at + x * w)).map_err(|e| match e {
            ExportError::Cancelled => e,
            e => section_error(sec, e, args.clone()),
        })?;
        at += w;
    }
    Ok(())
}

/// Error of a section with time range and the failed call (for the log).
fn section_error(sec: &Section, e: ExportError, args: Vec<String>) -> ExportError {
    ExportError::Section { from: sections::clock(sec.from), to: sections::clock(sec.to), err: Box::new(e), args }
}

/// `.part` to the target. If that fails (target e.g. open in the player), the finished file stays.
fn finish(part: &Path, out: &Path) -> Result<()> {
    std::fs::rename(part, out).map_err(|e| {
        std::io::Error::new(e.kind(), format!("{e} – the finished file is at {}", part.display())).into()
    })
}

/// Kills child processes when the pre-pass aborts or fails.
struct Children(Vec<Child>);

impl Drop for Children {
    fn drop(&mut self) {
        for c in &mut self.0 {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// All pre-passes one after another; returns the failed ones (they keep the `xfade` fallback).
/// Error only on abort.
fn run_passes<'a>(job: &Job, passes: &'a [graph::ShaderPass], cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<Vec<&'a graph::ShaderPass>> {
    let total = passes.iter().map(|p| p.progress.len()).sum::<usize>().max(1);
    let mut done = 0;
    let mut failed = Vec::new();
    for p in passes {
        match run_pass(job, p, cancel, &mut |k| progress((done + k) as f32 / total as f32)) {
            Ok(true) => {}
            Ok(false) => failed.push(p),
            Err(ExportError::Cancelled) => return Err(ExportError::Cancelled),
            // no shader error may cost the export
            Err(e) => {
                eprintln!("Shader transition: {e}");
                failed.push(p);
            }
        }
        done += p.progress.len();
    }
    Ok(failed)
}

/// A pre-pass: read frame pairs from FFmpeg, blend with cl-gpu, write losslessly.
/// `Ok(false)`: not possible (no GPU, FFmpeg or shader error).
fn run_pass(job: &Job, p: &graph::ShaderPass, cancel: &AtomicBool, progress: &mut dyn FnMut(usize)) -> Result<bool> {
    let Some(gpu) = cl_gpu::gpu() else {
        return Ok(false);
    };
    let dir = job.workdir.path();
    let log = |n: &str| std::fs::File::create(dir.join(n)).map(Stdio::from).unwrap_or_else(|_| Stdio::null());
    let n = p.progress.len();
    let mut kids = Children(Vec::new());
    let mut reader = cl_media::ffmpeg_command()?;
    reader
        .current_dir(dir)
        .args(["-v", "error", "-nostdin"])
        .args(&p.inputs)
        .args(["-/filter_complex", &p.graph_file, "-map", "[pout]", "-frames:v", &n.to_string()])
        // name the frame rate: FFmpeg 7 no longer knows it after `setpts` and would take 25
        .args(["-r", &p.fps, "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(log(&format!("{}.read.log", p.graph_file)));
    kids.0.push(reader.spawn()?);
    let mut writer = cl_media::ffmpeg_command()?;
    writer
        .current_dir(dir)
        .args(["-v", "error", "-nostdin", "-y", "-f", "rawvideo", "-pix_fmt", "rgba"])
        .args(["-s", &format!("{}x{}", p.w, p.h), "-framerate", &p.fps, "-i", "-"])
        .args(["-c:v", "ffv1", "-level", "3", "-slices", "4", "-pix_fmt", "bgra", &p.out_file])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(log(&format!("{}.write.log", p.graph_file)));
    kids.0.push(writer.spawn()?);
    let mut src = kids.0[0].stdout.take().expect("piped");
    let mut dst = kids.0[1].stdin.take().expect("piped");
    let prm = {
        let mut a = [0.0; cl_gpu::PARAMS];
        for (x, v) in a.iter_mut().zip(&p.params) {
            *x = *v;
        }
        a
    };
    let row = p.w as usize * 4;
    let mut pair = vec![0u8; row * 2 * p.h as usize];
    let (mut a, mut b) = (Vec::with_capacity(row * p.h as usize), Vec::with_capacity(row * p.h as usize));
    for (k, t) in p.progress.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ExportError::Cancelled);
        }
        if std::io::Read::read_exact(&mut src, &mut pair).is_err() {
            return Ok(false);
        }
        a.clear();
        b.clear();
        for line in pair.chunks_exact(row * 2) {
            a.extend_from_slice(&line[..row]);
            b.extend_from_slice(&line[row..]);
        }
        let fa = cl_gpu::Frame { rgba: &a, width: p.w, height: p.h };
        let fb = cl_gpu::Frame { rgba: &b, width: p.w, height: p.h };
        let img = match gpu.render(&p.shader, &prm, fa, fb, (p.w, p.h), *t) {
            Ok(i) => i,
            Err(e) => {
                eprintln!("Shader transition: {e}");
                return Ok(false);
            }
        };
        if std::io::Write::write_all(&mut dst, &img).is_err() {
            return Ok(false);
        }
        progress(k + 1);
    }
    drop(dst);
    Ok(kids.0[1].wait()?.success())
}

/// File name of the live preview image in the work folder
const PREVIEW_FILE: &str = "preview.jpg";
/// Log of the first pass (in the work folder, goes away with the job)
const PASSLOG: &str = "pass";

/// Arguments for pass `n` (1 or 2) with a target size. `None`: the call encodes no picture with
/// an encoder that can do two passes (audio, joining, SVT-AV1: there one pass with a
/// fixed bitrate).
fn with_pass(args: &[String], n: u8) -> Option<Vec<String>> {
    let i = args.iter().position(|a| a == "-c:v")? + 2;
    let extra: Vec<String> = match args.get(i - 1)?.as_str() {
        "libx264" | "libvpx-vp9" | "libaom-av1" => vec!["-pass".into(), n.to_string(), "-passlogfile".into(), PASSLOG.into()],
        // libx265 does not take `-pass`, only via its own parameters
        "libx265" => vec!["-x265-params".into(), format!("pass={n}:stats={PASSLOG}.x265")],
        _ => return None,
    };
    let mut a = args.to_vec();
    a.splice(i..i, extra);
    Some(a)
}

/// One run; with a target size two passes. The first writes the same outputs (including the
/// live preview) and counts as the first half of the progress, the second overwrites them.
fn run_encode(job: &Job, args: &[String], secs: f64, cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<String> {
    match (job.two_pass, with_pass(args, 1), with_pass(args, 2)) {
        (true, Some(first), Some(second)) => {
            run_ffmpeg(job, &first, secs, cancel, &mut |x| progress(x * 0.5))?;
            run_ffmpeg(job, &second, secs, cancel, &mut |x| progress(0.5 + x * 0.5))
        }
        _ => run_ffmpeg(job, args, secs, cancel, progress),
    }
}

/// Arguments without the preview output; also removes the preview branch from the graph.
/// `None` if `args` contains no preview (then there is nothing to repeat).
fn without_preview(job: &Job, args: &[String]) -> Option<Vec<String>> {
    // the preview is the last output: everything from its `-map [pv]` is dropped
    let i = args.iter().position(|a| a == "[pv]")?.checked_sub(1)?;
    let graph = args.iter().position(|a| a == "-/filter_complex").and_then(|k| args.get(k + 1))?;
    let file = job.workdir.path().join(graph);
    let g = std::fs::read_to_string(&file).ok()?;
    let g = g
        .replace("split[vmain][pv0]", "null[vmain]")
        .replace(&format!("[pv0]fps=2:eof_action=pass,scale={PREVIEW_W}:-2[pv]"), "")
        .replace(";\n;\n", ";\n");
    std::fs::write(&file, g).ok()?;
    Some(args[..i].to_vec())
}

/// Background job: pause FFmpeg while `pause` says so (its argument: paused now), until `done`.
/// A cancel resumes it, so the reader sees the next line and ends it.
fn hold_while(child: &Child, pause: fn(bool) -> bool, cancel: &AtomicBool, done: &AtomicBool) {
    let mut paused = false;
    while !done.load(Ordering::Relaxed) {
        let want = !cancel.load(Ordering::Relaxed) && pause(paused);
        if want != paused && cl_media::suspend(child, want) {
            paused = want;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    if paused {
        cl_media::suspend(child, false);
    }
}

/// Starts FFmpeg in the job's work folder; on success returns the error output (log).
/// `secs` = expected length (progress).
fn run_ffmpeg(job: &Job, args: &[String], secs: f64, cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<String> {
    let mut cmd = cl_media::ffmpeg_command()?;
    if job.pause.is_some() {
        cl_media::lower_priority(&mut cmd);
    }
    let mut child: Child = cmd
        .args(args)
        .current_dir(job.workdir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stderr = child.stderr.take().expect("piped");
    let err_thread = std::thread::spawn(move || {
        // metadata in the log may be encoded differently: read bytes, don't fail on UTF-8
        let mut b = Vec::new();
        let _ = std::io::Read::read_to_end(&mut BufReader::new(stderr), &mut b);
        String::from_utf8_lossy(&b).into_owned()
    });
    let total = secs.max(0.001);
    let stdout = child.stdout.take().expect("piped");
    let done = AtomicBool::new(false);
    let cancelled = std::thread::scope(|sc| {
        if let Some(pause) = job.pause {
            let (child, done) = (&child, &done);
            sc.spawn(move || hold_while(child, pause, cancel, done));
        }
        let mut cancelled = false;
        for line in BufReader::new(stdout).lines().map_while(|l| l.ok()) {
            if cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                progress((us / 1e6 / total).clamp(0.0, 1.0) as f32);
            }
        }
        done.store(true, Ordering::Relaxed);
        cancelled
    });
    if cancelled {
        let _ = child.kill();
        let _ = child.wait();
        return Err(ExportError::Cancelled);
    }
    let status = child.wait()?;
    let err = err_thread.join().unwrap_or_default();
    if !status.success() {
        // the preview image must never cost the export: if it cannot be written (e.g. locked by a
        // virus scanner), the same export runs again without preview.
        if err.contains(PREVIEW_FILE) {
            if let Some(plain) = without_preview(job, args) {
                return run_ffmpeg(job, &plain, secs, cancel, progress);
            }
        }
        return Err(ExportError::Ffmpeg(
            err.lines().rev().take(4).collect::<Vec<_>>().join(" | "),
        ));
    }
    progress(1.0);
    Ok(err)
}

/// The test run of a hardware encoder failed ONLY because of the driver: the graphics card can do it, the
/// driver is too old. So far only NVENC reports that unambiguously ("Driver does not support the
/// required nvenc API version … minimum required Nvidia driver …"); if the card is missing entirely, it says
/// "No capable devices found" or the library cannot be loaded – that does not count.
pub fn driver_too_old(stderr: &str) -> bool {
    let l = stderr.to_ascii_lowercase();
    l.contains("driver does not support the required nvenc api version") || l.contains("minimum required nvidia driver")
}

static OLD_DRIVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Hint "Graphics driver outdated" after the last detection (see [`driver_hint`])?
pub fn old_driver_found() -> bool {
    OLD_DRIVER.load(Ordering::Relaxed)
}

/// Hint "Graphics driver outdated": only if NVENC fails solely because of the driver AND no other
/// hardware path (QSV, AMF, Media Foundation) was found – otherwise the app does encode in hardware.
pub fn driver_hint(nvenc_driver_old: bool, found: &[Encoder]) -> bool {
    nvenc_driver_old && found.iter().all(|e| *e == Encoder::Software)
}

/// Test runs of the hardware encoders: encoder and arguments (Media Foundation only on Windows,
/// with `nv12` and forced hardware as in the export).
fn encoder_probes() -> Vec<(Encoder, &'static [&'static str])> {
    let mut v: Vec<(Encoder, &'static [&'static str])> = vec![
        (Encoder::Nvenc, &["h264_nvenc"]),
        (Encoder::Qsv, &["h264_qsv"]),
        (Encoder::Amf, &["h264_amf"]),
    ];
    if cfg!(windows) {
        v.push((Encoder::Mf, &["h264_mf", "-pix_fmt", "nv12", "-hw_encoding", "1"]));
    }
    if cfg!(target_os = "macos") {
        v.push((Encoder::VideoToolbox, &["h264_videotoolbox"]));
    }
    v
}

static ENCODERS: std::sync::OnceLock<Vec<Encoder>> = std::sync::OnceLock::new();

/// Hardware encoders that really work on this computer: probed once per session (short test
/// runs, 1–2 s), later calls return the cached list; a call during the probe waits for it.
pub fn available_encoders() -> &'static [Encoder] {
    ENCODERS.get_or_init(probe_encoders)
}

/// [`available_encoders`] without waiting: `None` until the probe has finished.
pub fn encoders_known() -> Option<&'static [Encoder]> {
    ENCODERS.get().map(Vec::as_slice)
}

fn probe_encoders() -> Vec<Encoder> {
    let mut v = vec![Encoder::Software];
    let mut old = false;
    for (enc, codec) in encoder_probes() {
        let ok = cl_media::ffmpeg_command()
            .ok()
            .and_then(|mut c| {
                c.args(["-v", "error", "-f", "lavfi", "-i", "color=black:s=256x256:d=0.1", "-c:v"])
                    .args(codec)
                    .args(["-f", "null", "-"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .output()
                    .ok()
            })
            .is_some_and(|o| {
                old |= enc == Encoder::Nvenc && !o.status.success() && driver_too_old(&String::from_utf8_lossy(&o.stderr));
                o.status.success()
            });
        if ok {
            v.push(enc);
        }
    }
    OLD_DRIVER.store(driver_hint(old, &v), Ordering::Relaxed);
    v
}

/// Timeline audio from `from` to the project end as f32le stereo at `rate` Hz on stdout.
pub fn spawn_audio_preview(
    p: &Project,
    from: Time,
    rate: u32,
) -> Result<(Child, tempfile::TempDir)> {
    spawn_audio_window(p, from, p.duration(), rate)
}

/// Timeline audio in the range `from..to` (at most up to the project end) as f32le stereo at
/// `rate` Hz on stdout (preview playback in windows). Only the clips touching the
/// range are mixed. A clip is read from close before the range (see [`graph::audio_skip`]), with
/// processed audio a longer lead-in, not from its start: deep in a long clip the first sound
/// otherwise waits for the whole file up to there. Clips with speed or filters whose state cannot
/// be bounded are still computed from their start.
pub fn spawn_audio_window(
    p: &Project,
    from: Time,
    to: Time,
    rate: u32,
) -> Result<(Child, tempfile::TempDir)> {
    spawn_audio_window_tempo(p, from, to, rate, 1.0)
}

/// `atempo` accepts 0.5–100 per instance: slower speeds chain several.
fn atempo_chain(mut tempo: f64) -> String {
    let mut parts = Vec::new();
    while tempo < 0.5 {
        parts.push("atempo=0.5".to_string());
        tempo /= 0.5;
    }
    parts.push(format!("atempo={}", f(tempo)));
    parts.join(",")
}

/// Like [`spawn_audio_window`], played `tempo` times as fast with the pitch kept (preview speed):
/// one timeline second becomes `rate / tempo` sample frames.
pub fn spawn_audio_window_tempo(
    p: &Project,
    from: Time,
    to: Time,
    rate: u32,
    tempo: f64,
) -> Result<(Child, tempfile::TempDir)> {
    let tempo = tempo.clamp(0.1, 8.0);
    let p = &in_edit_ranges(p);
    let end = p.duration().min(to);
    if end <= from {
        return Err(ExportError::Empty);
    }
    let workdir = tempfile::Builder::new()
        .prefix("cutline-audio-")
        .tempdir()?;
    let (inputs, mut graph, mut label) = audio_window_graph(p, from, end)?;
    if (tempo - 1.0).abs() > 1e-6 {
        graph.push(format!("[{label}]{}[tempo]", atempo_chain(tempo)));
        label = "tempo".into();
    }
    std::fs::write(workdir.path().join("graph.txt"), graph.join(";\n"))?;
    let child = cl_media::playback_command()?
        .args(["-v", "error", "-nostdin"])
        .args(&inputs)
        .args([
            "-/filter_complex",
            "graph.txt",
            "-map",
            &format!("[{label}]"),
        ])
        .args([
            "-t",
            &f((end - from).as_secs_f64() / tempo),
            "-f",
            "f32le",
            "-ar",
            &rate.to_string(),
            "-ac",
            "2",
            "-",
        ])
        .current_dir(workdir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    Ok((child, workdir))
}

/// Inputs, graph and output of the audio mix for a preview window. Unreadable files drop out
/// individually ([`audio_readable`]). With very many clips (dense cutting) clips of
/// the same file share one input so command line and startup stay small.
fn audio_window_graph(p: &Project, from: Time, end: Time) -> Result<(Vec<String>, Vec<String>, String)> {
    let mut o = graph::AudioOpts { wait_probe: false, limiter: true, lead: true, settle: true, shared: false, skip_bad: true };
    loop {
        let (mut inputs, mut graph, mut n) = (Vec::new(), Vec::new(), 0);
        let label = graph::audio_part(p, from, end, &mut inputs, &mut n, &mut graph, o);
        let len = sections::cmd_len(&inputs) + BASE_CHARS;
        if (n <= sections::MAX_INPUTS && len <= sections::MAX_CMD) || (o.shared && len <= sections::HARD_CMD) {
            return Ok((inputs, graph, label));
        }
        if o.shared {
            return Err(ExportError::TooManyClips(sections::clock(from)));
        }
        o.shared = true;
    }
}

/// Audio readability per file (size and modification time belong to the key: a replaced
/// file is checked again). `None` = check running.
type Readable = std::collections::HashMap<(PathBuf, u64, Option<std::time::SystemTime>), Option<bool>>;
static READABLE: std::sync::Mutex<Option<Readable>> = std::sync::Mutex::new(None);
static AUDIO_WARNINGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Can FFmpeg read the audio of this file? Checked once per file with ffprobe; without `wait`
/// in the background (until then the file counts as readable, playback never waits). An
/// unreadable file lands in [`take_audio_warnings`] once.
pub(crate) fn audio_readable(path: &Path, wait: bool) -> bool {
    let meta = std::fs::metadata(path).ok();
    let key = (path.to_path_buf(), meta.as_ref().map_or(0, |m| m.len()), meta.and_then(|m| m.modified().ok()));
    {
        let mut g = READABLE.lock().unwrap_or_else(|e| e.into_inner());
        match g.get_or_insert_with(Default::default).get(&key) {
            Some(Some(ok)) => return *ok,
            Some(None) if !wait => return true,
            Some(None) => {}
            None => {
                g.get_or_insert_with(Default::default).insert(key.clone(), None);
            }
        }
    }
    let check = move || {
        let ok = cl_media::probe(&key.0).is_ok_and(|m| m.has_audio);
        if !ok {
            let name = key.0.file_name().map_or_else(|| key.0.display().to_string(), |n| n.to_string_lossy().into_owned());
            AUDIO_WARNINGS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(format!("Cannot read the audio of “{name}” – playing without this file"));
        }
        READABLE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(key, Some(ok));
        ok
    };
    if wait {
        check()
    } else {
        std::thread::spawn(check);
        true
    }
}

/// Warnings of preview playback since the last call (once per unreadable file), for
/// a hint in the player.
pub fn take_audio_warnings() -> Vec<String> {
    std::mem::take(&mut *AUDIO_WARNINGS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Text clips as SRT (e.g. for subtitle export).
pub fn to_srt(p: &Project) -> String {
    to_srt_in(p, Time::ZERO, Time(i64::MAX))
}

/// Text clips as WebVTT.
pub fn to_vtt(p: &Project) -> String {
    to_vtt_in(p, Time::ZERO, Time(i64::MAX))
}

/// SRT only for the range `start..end` (times from `start`, shortened at the edge).
pub fn to_srt_in(p: &Project, start: Time, end: Time) -> String {
    subtitles(p, ',', start, end)
}

/// WebVTT only for the range `start..end`.
pub fn to_vtt_in(p: &Project, start: Time, end: Time) -> String {
    format!("WEBVTT\n\n{}", subtitles(p, '.', start, end))
}

/// SRT or VTT depending on the file extension.
pub fn subtitles_for(p: &Project, path: &Path) -> String {
    match path.extension().and_then(|e| e.to_str()) {
        Some(e) if e.eq_ignore_ascii_case("vtt") => to_vtt(p),
        _ => to_srt(p),
    }
}

fn subtitles(p: &Project, ms_sep: char, start: Time, end: Time) -> String {
    let vtt = ms_sep == '.';
    let ts = |t: Time| {
        let ms = t.as_millis().max(0);
        format!(
            "{:02}:{:02}:{:02}{ms_sep}{:03}",
            ms / 3_600_000,
            (ms / 60_000) % 60,
            (ms / 1000) % 60,
            ms % 1000
        )
    };
    let mut items: Vec<(Time, Time, String)> = p
        .timeline
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Text && !t.hidden)
        .flat_map(|t| t.clips.iter())
        .filter_map(|c| match &c.content {
            // disabled (V) clips are not burned in either
            ClipContent::Text(s) if !c.disabled && c.end() > start && c.start < end => {
                // blank lines end the cue; in VTT <, >, & are markup and "-->" separates times
                let mut t = s.text.lines().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n");
                if vtt {
                    t = t.replace("-->", "->").replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                }
                let t0 = c.start.max(start) - start;
                (!t.is_empty()).then(|| (t0, c.end().min(end) - start, t))
            }
            _ => None,
        })
        .collect();
    items.sort_by_key(|i| i.0);
    items
        .iter()
        .enumerate()
        .map(|(i, (a, b, t))| format!("{}\n{} --> {}\n{}\n", i + 1, ts(*a), ts(*b), t))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review of 0.27.0: a compound render that ran out of disk says so in one message (`NoSpace`),
    /// whether FFmpeg, the system or a section reported it.
    #[test]
    fn a_full_disk_is_recognized() {
        assert!(disk_full(&ExportError::Ffmpeg("av_interleaved_write_frame(): No space left on device".into())));
        assert!(disk_full(&ExportError::Io(std::io::Error::from(std::io::ErrorKind::StorageFull))));
        let sec = ExportError::Section { from: "0".into(), to: "1".into(), err: Box::new(ExportError::Ffmpeg("No space left on device".into())), args: Vec::new() };
        assert!(disk_full(&sec));
        assert!(!disk_full(&ExportError::Ffmpeg("Invalid argument".into())) && !disk_full(&ExportError::Cancelled));
    }

    #[test]
    fn range_chapters_start_with_the_running_marker() {
        let mk = |at: f64, name: &str| Marker { id: 0, at: Time::from_secs_f64(at), duration: Time::ZERO, name: name.into(), note: String::new(), color: 0 };
        let ms = [mk(0.0, "Intro"), mk(10.0, "Thema"), mk(24.93, "Highlights"), mk(35.13, "Interview"), mk(40.0, "End")];
        let s = |x: f64| Time::from_secs_f64(x);
        let v = chapter_list(&ms, s(34.13), s(36.13), "Chapter");
        assert_eq!(v, vec![(Time::ZERO, "Highlights".to_string()), (s(35.13) - s(34.13), "Interview".to_string())]);
        // whole file: as before
        assert_eq!(chapter_list(&ms[1..], Time::ZERO, s(50.0), "Chapter")[0].1, "Intro");
        // markers without a name in the UI language
        assert_eq!(chapter_list(&[mk(0.0, ""), mk(20.0, "B")], Time::ZERO, s(50.0), "Chapter")[0].1, "Chapter");
        // chapter file with the same names and times from the range start
        let meta = ffmetadata(&ms, s(34.13), s(36.13), "Chapter").unwrap();
        assert!(ffmetadata(&[mk(0.0, ""), mk(20.0, "B")], Time::ZERO, s(50.0), "Chapter").unwrap().contains("title=Chapter\n"));
        assert!(meta.contains("START=0\nEND=1000\ntitle=Highlights\n") && meta.contains("START=1000\nEND=2000\ntitle=Interview\n"), "{meta}");
    }

    #[test]
    fn audio_window_takes_only_audible_clips_touching_it() {
        let dir = tempfile::tempdir().unwrap();
        let media = |name: &str, audio: bool, kind: MediaKind| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"x").unwrap();
            MediaRef { id: MediaId::new(), path, kind, duration: Time::from_secs_f64(600.0), width: 0, height: 0, fps: None, has_audio: audio, audio_streams: audio as u32, video_codec: None, audio_codec: None, has_alpha: false }
        };
        let s = Time::from_secs_f64;
        let (snd, mute_vid, img) = (media("a.wav", true, MediaKind::Audio), media("v.mp4", false, MediaKind::Video), media("i.png", false, MediaKind::Image));
        let mut gone = media("gone.wav", true, MediaKind::Audio);
        gone.path = dir.path().join("missing.wav");
        let mut p = Project::new("T");
        p.media.extend([snd.clone(), mute_vid.clone(), img.clone(), gone.clone()]);
        let clip = |m: &MediaRef, a: f64, b: f64| Clip::new(ClipContent::Media { media: m.id, kind: m.kind }, s(a), s(b - a));
        let mut t = Track::new(TrackKind::Audio);
        let before = clip(&snd, 0.0, 10.0); // ends exactly at the window start: not included
        let across_start = clip(&snd, 5.0, 12.0);
        let inside = clip(&snd, 12.0, 14.0);
        let mut disabled = clip(&snd, 12.0, 14.0);
        disabled.disabled = true;
        let mut silent = clip(&snd, 14.0, 15.0);
        silent.volume_db = -60.0;
        let mut fading_in = clip(&snd, 15.0, 16.0);
        fading_in.volume_db = -60.0;
        fading_in.keyframes.set(Prop::Volume, Time::ZERO, -60.0);
        let across_end = clip(&snd, 25.0, 40.0);
        let after = clip(&snd, 30.0, 31.0); // starts exactly at the window end: not included
        let missing = clip(&gone, 12.0, 13.0);
        for c in [&before, &across_start, &inside, &disabled, &silent, &fading_in, &across_end, &after, &missing] {
            t.clips.push(c.clone());
        }
        let mut v = Track::new(TrackKind::Video);
        let no_audio = clip(&mute_vid, 10.0, 20.0);
        let image = clip(&img, 10.0, 20.0);
        v.clips.extend([no_audio, image]);
        let mut muted = Track::new(TrackKind::Audio);
        muted.muted = true;
        muted.clips.push(clip(&snd, 10.0, 20.0));
        // a track at −60 dB is silent like a clip at −60 dB
        let mut quiet = Track::new(TrackKind::Audio);
        quiet.volume_db = -60.0;
        quiet.clips.push(clip(&snd, 10.0, 20.0));
        p.timeline.tracks.extend([t, v, muted, quiet]);
        let ids = |a, b| audible_clips(&p, s(a), s(b)).map(|(c, _)| c.id).collect::<Vec<_>>();
        assert_eq!(ids(10.0, 30.0), vec![across_start.id, inside.id, fading_in.id, across_end.id]);
        assert_eq!(ids(0.0, 5.0), vec![before.id]);
        assert!(ids(41.0, 60.0).is_empty());
    }

    /// Clip gain = clip dB + track dB, also on every volume keyframe
    #[test]
    fn clip_gain_adds_the_track_volume() {
        let mut c = Clip::new(ClipContent::Media { media: MediaId::new(), kind: MediaKind::Audio }, Time::ZERO, Time::from_secs_f64(2.0));
        assert_eq!(graph::volume_step(&c, 0.0), None);
        assert_eq!(graph::volume_step(&c, -12.0).as_deref(), Some("volume=-12.00dB"));
        c.volume_db = -3.0;
        assert_eq!(graph::volume_step(&c, -12.0).as_deref(), Some("volume=-15.00dB"));
        assert_eq!(graph::volume_step(&c, 3.0), None, "−3 + 3 = 0 dB");
        c.keyframes.set(Prop::Volume, Time::ZERO, -6.0);
        c.keyframes.set(Prop::Volume, Time::from_secs_f64(1.0), 0.0);
        let mut moved = c.clone();
        moved.keyframes.set(Prop::Volume, Time::ZERO, -18.0);
        moved.keyframes.set(Prop::Volume, Time::from_secs_f64(1.0), -12.0);
        assert_eq!(graph::volume_step(&c, -12.0), graph::volume_step(&moved, 0.0));
        assert_ne!(graph::volume_step(&c, -12.0), graph::volume_step(&c, 0.0));
    }

    #[test]
    fn missing_media_only_blocks_clips_in_the_range() {
        let mut p = Project::new("T");
        let gone = |name: &str| MediaRef {
            id: MediaId::new(),
            path: PathBuf::from(format!("C:/gone/{name}")),
            kind: MediaKind::Video,
            duration: Time::from_secs_f64(60.0),
            width: 320,
            height: 180,
            fps: None,
            has_audio: false,
            audio_streams: 0,
            video_codec: None,
            audio_codec: None,
            has_alpha: false,
        };
        let mut t = Track::new(TrackKind::Video);
        for (i, n) in ["a.mp4", "b.mp4", "c.mp4"].iter().enumerate() {
            let m = gone(n);
            t.clips.push(Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::from_secs_f64(i as f64 * 10.0), Time::from_secs_f64(10.0)));
            p.media.push(m);
        }
        p.timeline.tracks.push(t);
        let dir = tempfile::tempdir().unwrap();
        let mut s = ExportSettings::from_project(&p);
        let none = |_: Option<&str>| None;
        // all three missing: all named
        match build(&p, &s, &none, &dir.path().join("o.mp4")) {
            Err(ExportError::MissingMedia(v)) => assert_eq!(v, ["a.mp4", "b.mp4", "c.mp4"]),
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("Export despite missing media"),
        }
        // range only in the second clip: only its file counts
        s.range = Some((Time::from_secs_f64(12.0), Time::from_secs_f64(15.0)));
        assert!(matches!(build(&p, &s, &none, &dir.path().join("o.mp4")), Err(ExportError::MissingMedia(v)) if v == ["b.mp4"]));
    }

    #[test]
    fn text_clips_share_one_font_copy() {
        let dir = tempfile::tempdir().unwrap();
        let font = dir.path().join("font.ttf");
        std::fs::write(&font, b"not a real font").unwrap();
        let mut p = Project::new("T");
        let mut t = Track::new(TrackKind::Text);
        for i in 0..50 {
            t.clips.push(Clip::new(
                ClipContent::Text(TextStyle { text: format!("line {i}"), ..Default::default() }),
                Time::from_secs_f64(i as f64),
                Time::from_secs_f64(1.0),
            ));
        }
        p.timeline.tracks.push(t);
        let f = font.clone();
        let resolver = move |_: Option<&str>| Some((f.clone(), 0));
        let job = build(&p, &ExportSettings::from_project(&p), &resolver, &dir.path().join("o.mp4")).unwrap();
        let copies = std::fs::read_dir(job.workdir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("font_"))
            .count();
        assert_eq!(copies, 1);
    }

    #[test]
    fn finished_part_survives_failed_rename() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("a.mp4.part");
        std::fs::write(&part, b"done").unwrap();
        // target is a folder: rename fails as with a locked file
        let out = dir.path().join("a.mp4");
        std::fs::create_dir(&out).unwrap();
        let e = finish(&part, &out).unwrap_err().to_string();
        assert!(part.is_file());
        assert!(e.contains("a.mp4.part"), "{e}");
    }

    fn make_media(dir: &Path) -> (MediaRef, MediaRef) {
        let v = dir.join("v.mp4");
        let img = dir.join("i.png");
        let st = cl_media::ffmpeg_command()
            .unwrap()
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=3",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=3",
            ])
            .args([
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&v)
            .status()
            .unwrap();
        assert!(st.success());
        let st = cl_media::ffmpeg_command()
            .unwrap()
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=orange:size=200x200",
                "-frames:v",
                "1",
            ])
            .arg(&img)
            .status()
            .unwrap();
        assert!(st.success());
        (cl_media::probe(&v).unwrap(), cl_media::probe(&img).unwrap())
    }

    fn project(dir: &Path) -> Project {
        let (v, i) = make_media(dir);
        let mut d = Document::new(Project::new("Export-Test"));
        let mut s = d.project().settings.clone();
        s.width = 320;
        s.height = 568; // 9:16
        d.apply(EditOp::SetSettings { settings: s }, OpSource::Ui)
            .unwrap();
        d.apply(EditOp::ImportMedia { media: v.clone() }, OpSource::Ui)
            .unwrap();
        d.apply(EditOp::ImportMedia { media: i.clone() }, OpSource::Ui)
            .unwrap();
        let vc = Clip::new(
            ClipContent::Media {
                media: v.id,
                kind: MediaKind::Video,
            },
            Time::ZERO,
            v.duration,
        );
        let OpOutput::Clip(vid) = d
            .apply(
                EditOp::AddClip {
                    track: None,
                    clip: vc,
                },
                OpSource::Ui,
            )
            .unwrap()
        else {
            panic!()
        };
        d.apply(
            EditOp::SplitClip {
                clip: vid,
                at: Time::from_secs_f64(1.0),
            },
            OpSource::Ui,
        )
        .unwrap();
        let ic = Clip::new(
            ClipContent::Media {
                media: i.id,
                kind: MediaKind::Image,
            },
            Time::from_secs_f64(3.0),
            Time::from_secs_f64(1.0),
        );
        d.apply(
            EditOp::AddClip {
                track: None,
                clip: ic,
            },
            OpSource::Ui,
        )
        .unwrap();
        let mut style = TextStyle {
            text: "Export with umlauts: ÄÖÜ and long text that has to wrap".into(),
            size: 40.0,
            ..Default::default()
        };
        style.uppercase = true;
        let tc = Clip::new(
            ClipContent::Text(style.clone()),
            Time::from_secs_f64(0.5),
            Time::from_secs_f64(2.0),
        );
        d.apply(
            EditOp::AddClip {
                track: None,
                clip: tc,
            },
            OpSource::Ui,
        )
        .unwrap();
        // rotated text + rotated video (player editing)
        let mut rc = Clip::new(
            ClipContent::Text(TextStyle {
                text: "Gedreht".into(),
                ..style
            }),
            Time::from_secs_f64(1.0),
            Time::from_secs_f64(1.0),
        );
        rc.transform = Transform {
            x: 40.0,
            y: -60.0,
            scale: 1.2,
            rotation_deg: -30.0,
        };
        d.apply(
            EditOp::AddClip {
                track: None,
                clip: rc,
            },
            OpSource::Ui,
        )
        .unwrap();
        let first = d
            .project()
            .timeline
            .tracks
            .iter()
            .find(|t| t.main)
            .unwrap()
            .clips[0]
            .id;
        d.apply(
            EditOp::SetTransform {
                clip: first,
                transform: Transform {
                    x: 0.0,
                    y: 0.0,
                    scale: 0.8,
                    rotation_deg: 15.0,
                },
            },
            OpSource::Ui,
        )
        .unwrap();
        d.project().clone()
    }

    fn no_fonts(_: Option<&str>) -> Option<(PathBuf, u32)> {
        None
    }

    #[test]
    fn effect_and_filter_elements_apply_to_layers_below() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = project(dir.path());
        let mut fx = Track::new(TrackKind::Effect);
        fx.clips.push(Clip::new(
            ClipContent::Effect(FxRef::new("shake")),
            Time::from_secs_f64(0.5),
            Time::from_secs_f64(1.0),
        ));
        p.timeline.tracks.push(fx);
        let mut fl = Track::new(TrackKind::Filter);
        fl.clips.push(Clip::new(
            ClipContent::Filter(FxRef::new("noir")),
            Time::from_secs_f64(1.0),
            Time::from_secs_f64(2.0),
        ));
        p.timeline.tracks.push(fl);
        let s = ExportSettings::from_project(&p);
        let out = dir.path().join("fx.mp4");
        let job = build(&p, &s, &no_fonts, &out).unwrap();
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let m = cl_media::probe(&out).unwrap();
        assert!((m.duration.as_secs_f64() - 4.0).abs() < 0.15);
        // filter element (black & white) acts only in its time range
        let gray = cl_media::decode_frame(&out, Time::from_secs_f64(2.0), 32, 18).unwrap();
        let color = cl_media::decode_frame(&out, Time::from_secs_f64(0.2), 32, 18).unwrap();
        let sat = |f: &cl_media::RgbaFrame| {
            f.data
                .chunks(4)
                .map(|px| (px[0] as i32 - px[1] as i32).abs() + (px[1] as i32 - px[2] as i32).abs())
                .sum::<i32>()
        };
        assert!(sat(&gray) < sat(&color), "Filter wirkt ab 1 s");
    }

    #[test]
    fn effect_element_mask_and_strength_keyframes() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = project(dir.path());
        // black & white only in the left half of the image
        let mut fl = Track::new(TrackKind::Filter);
        let mut c = Clip::new(
            ClipContent::Filter(FxRef::new("noir")),
            Time::ZERO,
            Time::from_secs_f64(2.0),
        );
        c.fx.mask = Some(Mask {
            cx: 0.25,
            cy: 0.5,
            w: 0.5,
            h: 1.2,
            feather: 0.0,
            ..Mask::new(MaskShape::Rect)
        });
        fl.clips.push(c);
        p.timeline.tracks.push(fl);
        // second element from 2 s: strength 0 → 1 over one second
        let mut fl2 = Track::new(TrackKind::Filter);
        let mut c2 = Clip::new(
            ClipContent::Filter(FxRef::new("noir")),
            Time::from_secs_f64(2.0),
            Time::from_secs_f64(2.0),
        );
        c2.keyframes.set(Prop::Strength, Time::ZERO, 0.0);
        c2.keyframes
            .set(Prop::Strength, Time::from_secs_f64(1.0), 1.0);
        fl2.clips.push(c2);
        p.timeline.tracks.push(fl2);
        let s = ExportSettings::from_project(&p);
        let out = dir.path().join("mask.mp4");
        run(
            &build(&p, &s, &no_fonts, &out).unwrap(),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        let sat = |f: &cl_media::RgbaFrame, x0: u32, x1: u32| {
            let mut sum = 0i64;
            for y in 0..f.height {
                for x in x0..x1 {
                    let i = ((y * f.width + x) * 4) as usize;
                    let px = &f.data[i..i + 4];
                    sum += ((px[0] as i32 - px[1] as i32).abs()
                        + (px[1] as i32 - px[2] as i32).abs()) as i64;
                }
            }
            sum
        };
        let f = cl_media::decode_frame(&out, Time::from_secs_f64(1.0), 32, 56).unwrap();
        assert!(
            sat(&f, 0, 12) * 3 < sat(&f, 20, 32),
            "left gray, right colored"
        );
        let early = cl_media::decode_frame(&out, Time::from_secs_f64(2.05), 32, 56).unwrap();
        let late = cl_media::decode_frame(&out, Time::from_secs_f64(3.5), 32, 56).unwrap();
        assert!(
            sat(&late, 0, 32) * 3 < sat(&early, 0, 32),
            "strength rises"
        );
    }

    /// Microphone recorded only on the left: on both channels in the export (default „Automatic“),
    /// with „Stereo“ the right channel stays silent.
    #[test]
    fn one_sided_audio_is_spread_to_both_channels() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("left.wav");
        assert!(cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=2", "-af", "pan=stereo|c0=c0|c1=0*c0"])
            .arg(&src)
            .status()
            .unwrap()
            .success());
        let m = cl_media::probe(&src).unwrap();
        let peaks = |p: &Project| -> Vec<f64> {
            let out = dir.path().join("out.wav");
            let mut s = ExportSettings::from_project(p);
            s.format = Format::Wav;
            run(&build(p, &s, &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
            let o = cl_media::ffmpeg_command()
                .unwrap()
                .args(["-v", "info", "-nostdin", "-i"])
                .arg(&out)
                .args(["-af", "astats=measure_overall=none:measure_perchannel=Peak_level", "-f", "null", "-"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&o.stderr)
                .lines()
                .filter_map(|l| l.split("Peak level dB:").nth(1))
                .map(|v| v.trim().parse::<f64>().unwrap_or(f64::NEG_INFINITY))
                .collect()
        };
        let mut p = Project::new("Channels");
        p.media.push(m.clone());
        let mut t = Track::new(TrackKind::Audio);
        t.clips.push(Clip::new(
            ClipContent::Media { media: m.id, kind: MediaKind::Audio },
            Time::ZERO,
            Time::from_secs_f64(2.0),
        ));
        p.timeline.tracks.push(t);
        let auto = peaks(&p);
        assert_eq!(auto.len(), 2, "{auto:?}");
        assert!(auto[0] > -20.0 && auto[1] > -20.0, "both channels audible: {auto:?}");
        p.settings.channels = Channels::Stereo;
        let stereo = peaks(&p);
        assert!(stereo[1] < -60.0, "right silent with stereo: {stereo:?}");
    }

    #[test]
    fn exports_mp4_gif_and_audio() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = project(dir.path());
        assert_eq!(p.duration(), Time::from_secs_f64(4.0)); // 3 s video + 1 s image (magnet)
        let mk = |id, at: f64, name: &str| cl_core::Marker {
            id,
            at: Time::from_secs_f64(at),
            duration: Time::ZERO,
            name: name.into(),
            note: String::new(),
            color: 0,
        };
        p.timeline.markers = vec![mk(1, 1.0, "Part = 1"), mk(2, 2.5, "End")];

        let mut s = ExportSettings::from_project(&p);
        let out = dir.path().join("out.mp4");
        let job = build(&p, &s, &no_fonts, &out).unwrap();
        let mut last = 0.0;
        run(&job, Arc::new(AtomicBool::new(false)), |x| last = x).unwrap();
        assert_eq!(last, 1.0);
        let m = cl_media::probe(&out).unwrap();
        assert_eq!((m.width, m.height), (320, 568));
        assert!(
            (m.duration.as_secs_f64() - 4.0).abs() < 0.15,
            "{}",
            m.duration
        );
        assert!(m.has_audio);
        // markers end up as chapters in the file (with „Intro“ from 0:00)
        let ch = cl_media::ffprobe_command()
            .unwrap()
            .args(["-v", "error", "-show_chapters", "-of", "csv=p=0"])
            .arg(&out)
            .output()
            .unwrap();
        let ch = String::from_utf8_lossy(&ch.stdout);
        let titles: Vec<&str> = ch.lines().filter_map(|l| l.rsplit(',').next()).collect();
        assert_eq!(titles, ["Intro", "Part = 1", "End"], "{ch}");
        // turned off: no chapters in the file
        let off = build(&p, &ExportSettings { chapters: false, ..s.clone() }, &no_fonts, &out).unwrap();
        assert!(!off.args.iter().any(|a| a == "chapters.txt"));

        s.format = Format::Gif;
        let gif = dir.path().join("out.gif");
        run(
            &build(&p, &s, &no_fonts, &gif).unwrap(),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        assert!(std::fs::metadata(&gif).unwrap().len() > 1000);

        s.format = Format::Wav;
        let wav = dir.path().join("out.wav");
        run(
            &build(&p, &s, &no_fonts, &wav).unwrap(),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        let w = cl_media::probe(&wav).unwrap();
        assert_eq!(w.kind, MediaKind::Audio);
        assert!((w.duration.as_secs_f64() - 4.0).abs() < 0.1);

        // range export
        s.format = Format::Mp4;
        s.range = Some((Time::from_secs_f64(1.0), Time::from_secs_f64(2.5)));
        let part = dir.path().join("part.mp4");
        run(
            &build(&p, &s, &no_fonts, &part).unwrap(),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        assert!((cl_media::probe(&part).unwrap().duration.as_secs_f64() - 1.5).abs() < 0.15);
    }

    /// Live preview: a second output writes a small JPEG, the main file stays as before.
    #[test]
    fn export_writes_live_preview_without_changing_output() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = project(dir.path());
        let mut s = ExportSettings::from_project(&p);
        s.range = Some((Time::ZERO, Time::from_secs_f64(2.0)));
        let out = dir.path().join("live.mp4");
        let job = build(&p, &s, &no_fonts, &out).unwrap();
        let pv = job.preview_path().unwrap().to_path_buf();
        let mut seen = Vec::new();
        run(&job, Arc::new(AtomicBool::new(false)), |x| seen.push(x)).unwrap();
        assert!(seen.windows(2).all(|w| w[0] <= w[1]) && seen.last() == Some(&1.0), "{seen:?}");
        let m = cl_media::probe(&out).unwrap();
        assert!((m.duration.as_secs_f64() - 2.0).abs() < 0.15, "{}", m.duration);
        assert_eq!((m.width, m.height), (320, 568));
        let streams = cl_media::ffprobe_command()
            .unwrap()
            .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
            .arg(&out)
            .output()
            .unwrap();
        let mut kinds: Vec<String> = String::from_utf8_lossy(&streams.stdout).lines().map(|l| l.trim().to_string()).collect();
        kinds.sort();
        assert_eq!(kinds, ["audio", "video"]);
        let img = cl_media::probe(&pv).unwrap();
        assert_eq!(img.width, PREVIEW_W);
        // with loudness measuring run: the second pass rewrites the graph including the preview branch
        s.loudness = Some(-14.0);
        let job = build(&p, &s, &no_fonts, &out).unwrap();
        let mut seen = Vec::new();
        run(&job, Arc::new(AtomicBool::new(false)), |x| seen.push(x)).unwrap();
        assert!(seen.windows(2).all(|w| w[0] <= w[1]) && seen.last() == Some(&1.0), "{seen:?}");
        assert!(job.preview_path().unwrap().is_file());
        assert!((cl_media::probe(&out).unwrap().duration.as_secs_f64() - 2.0).abs() < 0.15);
        // audio export: no preview
        s.format = Format::Wav;
        let wav = build(&p, &s, &no_fonts, &dir.path().join("live.wav")).unwrap();
        assert!(wav.preview_path().is_none() && !wav.args.iter().any(|a| a == "preview.jpg"));
        run(&wav, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        assert!(!wav.workdir.path().join("preview.jpg").exists());
    }

    /// If the preview image cannot be written, the export runs through without preview.
    #[test]
    fn blocked_preview_does_not_fail_export() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = project(dir.path());
        let mut s = ExportSettings::from_project(&p);
        s.range = Some((Time::ZERO, Time::from_secs_f64(2.0)));
        // with a target size: if the first pass falls back to "without preview", the second must run without preview too
        for (loudness, target) in [(None, None), (Some(-14.0), None), (None, Some(1))] {
            (s.loudness, s.target_mb) = (loudness, target);
            let out = dir.path().join("blocked.mp4");
            let job = build(&p, &s, &no_fonts, &out).unwrap();
            assert_eq!(job.two_pass, target.is_some());
            // a folder with the name of the preview: FFmpeg cannot create the file
            std::fs::create_dir(job.preview_path().unwrap()).unwrap();
            let mut seen = Vec::new();
            run(&job, Arc::new(AtomicBool::new(false)), |x| seen.push(x)).unwrap();
            assert_eq!(seen.last(), Some(&1.0));
            assert!((cl_media::probe(&out).unwrap().duration.as_secs_f64() - 2.0).abs() < 0.15);
            assert!(job.preview_path().unwrap().is_dir(), "preview was not written");
            std::fs::remove_file(&out).unwrap();
        }
        // without preview in the arguments there is nothing to repeat
        let job = build(&p, &s, &no_fonts, &dir.path().join("x.mp4")).unwrap();
        let plain = without_preview(&job, &job.args).unwrap();
        assert!(!plain.iter().any(|a| a == PREVIEW_FILE) && without_preview(&job, &plain).is_none());
    }

    /// Measurement (manual, needs FFmpeg): export time with/without preview image.
    /// `cargo test --release -p cl-export preview_overhead -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn preview_overhead() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.mp4");
        assert!(cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=30:duration=10", "-f", "lavfi", "-i", "sine=d=10"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
            .arg(&src)
            .status()
            .unwrap()
            .success());
        let m = cl_media::probe(&src).unwrap();
        let mut p = Project::new("Messung");
        p.settings.width = 1920;
        p.settings.height = 1080;
        p.media.push(m.clone());
        let mut t = Track::new(TrackKind::Video);
        t.main = true;
        t.clips.push(Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, m.duration));
        p.timeline.tracks.push(t);
        let s = ExportSettings::from_project(&p);
        for round in 0..2 {
            for with in [true, false] {
                let job = build(&p, &s, &no_fonts, &dir.path().join("o.mp4")).unwrap();
                let mut job = job;
                if !with {
                    job.args = without_preview(&job, &job.args).unwrap();
                }
                let t0 = std::time::Instant::now();
                run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
                eprintln!("round {round}, preview {with}: {:.2} s", t0.elapsed().as_secs_f64());
            }
        }
    }

    #[test]
    fn exports_phase2_features() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (v, img) = make_media(dir.path());
        // audio file (1 s) extended to 2.5 s
        let wav = dir.path().join("a.wav");
        assert!(cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=300:d=1"])
            .arg(&wav)
            .status()
            .unwrap()
            .success());
        let a = cl_media::probe(&wav).unwrap();
        let mut d = Document::new(Project::new("Phase2"));
        let mut s = d.project().settings.clone();
        s.width = 320;
        s.height = 180;
        d.apply(EditOp::SetSettings { settings: s }, OpSource::Ui)
            .unwrap();
        for m in [&v, &img, &a] {
            d.apply(EditOp::ImportMedia { media: m.clone() }, OpSource::Ui)
                .unwrap();
        }
        let OpOutput::Clip(c1) = d
            .apply(
                EditOp::AddClip {
                    track: None,
                    clip: Clip::new(
                        ClipContent::Media {
                            media: v.id,
                            kind: MediaKind::Video,
                        },
                        Time::ZERO,
                        v.duration,
                    ),
                },
                OpSource::Ui,
            )
            .unwrap()
        else {
            panic!()
        };
        let OpOutput::Clip(c2) = d
            .apply(
                EditOp::SplitClip {
                    clip: c1,
                    at: Time::from_secs_f64(1.5),
                },
                OpSource::Ui,
            )
            .unwrap()
        else {
            panic!()
        };
        // transition, effects, filters, mask, speed, reverse
        d.apply(
            EditOp::SetTransition {
                clip: c1,
                transition: Some(TransitionRef {
                    id: "circleopen".into(),
                    duration: Time::from_secs_f64(0.5),
                }),
            },
            OpSource::Ui,
        )
        .unwrap();
        let mut fx = ClipFx::default();
        fx.effects.push(FxRef::new("vhs"));
        fx.filter = Some(FxRef {
            id: "teal-orange".into(),
            intensity: 0.7,
            params: Default::default(),
        });
        fx.adjust.brightness = 0.2;
        d.apply(EditOp::SetFx { clip: c1, fx }, OpSource::Ui)
            .unwrap();
        let mut fx2 = ClipFx::default();
        fx2.mask = Some(Mask::new(MaskShape::Circle));
        fx2.reverse = true;
        d.apply(EditOp::SetFx { clip: c2, fx: fx2 }, OpSource::Ui)
            .unwrap();
        d.apply(
            EditOp::SetSpeed {
                clip: c2,
                speed: 1.5,
            },
            OpSource::Ui,
        )
        .unwrap();
        // image with keyframes and animation
        let OpOutput::Clip(ic) = d
            .apply(
                EditOp::AddClip {
                    track: None,
                    clip: Clip::new(
                        ClipContent::Media {
                            media: img.id,
                            kind: MediaKind::Image,
                        },
                        Time::from_secs_f64(0.2),
                        Time::from_secs_f64(1.5),
                    ),
                },
                OpSource::Ui,
            )
            .unwrap()
        else {
            panic!()
        };
        let tid = d.project().find_clip(ic).map(|(t, _)| t.id).unwrap();
        let mut k = Keyframes::default();
        k.set(Prop::X, Time::ZERO, -80.0);
        k.set(Prop::X, Time::from_secs_f64(1.0), 80.0);
        k.set(Prop::Opacity, Time::ZERO, 0.2);
        k.set(Prop::Opacity, Time::from_secs_f64(1.0), 1.0);
        k.set(Prop::Scale, Time::ZERO, 0.3);
        k.set(Prop::Scale, Time::from_secs_f64(1.2), 0.6);
        k.set(Prop::Rotation, Time::ZERO, 0.0);
        k.set(Prop::Rotation, Time::from_secs_f64(1.2), 90.0);
        d.apply(
            EditOp::SetKeyframes {
                clip: ic,
                keyframes: k,
            },
            OpSource::Ui,
        )
        .unwrap();
        let _ = tid;
        // text with outline, box, in animation
        let st = TextStyle {
            text: "Hello".into(),
            size: 40.0,
            outline: Some((3.0, [0, 0, 0, 255])),
            background: Some([200, 0, 0, 180]),
            align: -1,
            ..Default::default()
        };
        let OpOutput::Clip(tc) = d
            .apply(
                EditOp::AddClip {
                    track: None,
                    clip: Clip::new(
                        ClipContent::Text(st),
                        Time::from_secs_f64(0.5),
                        Time::from_secs_f64(1.5),
                    ),
                },
                OpSource::Ui,
            )
            .unwrap()
        else {
            panic!()
        };
        d.apply(
            EditOp::SetAnimations {
                clip: tc,
                anim: Animations {
                    intro: Some(AnimRef {
                        id: "slide-left".into(),
                        duration: Time::from_secs_f64(0.5),
                    }),
                    outro: Some(AnimRef {
                        id: "fade".into(),
                        duration: Time::from_secs_f64(0.3),
                    }),
                    combo: None,
                },
            },
            OpSource::Ui,
        )
        .unwrap();
        // audio extended + volume keyframes + fades
        let OpOutput::Clip(ac) = d
            .apply(
                EditOp::AddClip {
                    track: None,
                    clip: Clip::new(
                        ClipContent::Media {
                            media: a.id,
                            kind: MediaKind::Audio,
                        },
                        Time::from_secs_f64(0.3),
                        a.duration,
                    ),
                },
                OpSource::Ui,
            )
            .unwrap()
        else {
            panic!()
        };
        d.apply(
            EditOp::TrimClip {
                clip: ac,
                edge: Edge::End,
                to: Time::from_secs_f64(2.8),
            },
            OpSource::Ui,
        )
        .unwrap();
        d.apply(
            EditOp::SetFades {
                clip: ac,
                fade_in: Time::from_secs_f64(0.2),
                fade_out: Time::from_secs_f64(0.2),
            },
            OpSource::Ui,
        )
        .unwrap();
        let mut kv = Keyframes::default();
        kv.set(Prop::Volume, Time::ZERO, -20.0);
        kv.set(Prop::Volume, Time::from_secs_f64(1.0), 0.0);
        d.apply(
            EditOp::SetKeyframes {
                clip: ac,
                keyframes: kv,
            },
            OpSource::Ui,
        )
        .unwrap();
        let p = d.project().clone();
        let total = p.duration().as_secs_f64();

        let s = ExportSettings::from_project(&p);
        let out = dir.path().join("p2.mp4");
        let job = build(&p, &s, &no_fonts, &out).unwrap();
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap_or_else(|e| {
            panic!(
                "{e}\n{}",
                std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap()
            )
        });
        let m = cl_media::probe(&out).unwrap();
        assert!(
            (m.duration.as_secs_f64() - total).abs() < 0.15,
            "{} vs {total}",
            m.duration
        );
        // frame in the middle of the transition is not black
        let f = cl_media::decode_frame(&out, Time::from_secs_f64(1.5), 64, 36).unwrap();
        assert!(f
            .data
            .chunks(4)
            .any(|px| px[0] > 30 || px[1] > 30 || px[2] > 30));

        // partial range with animations
        let mut s2 = s.clone();
        s2.range = Some((Time::from_secs_f64(0.7), Time::from_secs_f64(2.0)));
        let part = dir.path().join("p2part.mp4");
        run(
            &build(&p, &s2, &no_fonts, &part).unwrap(),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        assert!((cl_media::probe(&part).unwrap().duration.as_secs_f64() - 1.3).abs() < 0.15);
    }

    #[test]
    fn exports_phase3_features() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (v, _) = make_media(dir.path());
        // green screen clip and a mask video (left half visible)
        let green = dir.path().join("green.mp4");
        assert!(cl_media::ffmpeg_command()
            .unwrap()
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=0x00b140:s=320x180:r=30:d=3",
                "-vf",
                "drawbox=x=100:y=40:w=120:h=100:color=red:t=fill",
                "-pix_fmt",
                "yuv420p"
            ])
            .arg(&green)
            .status()
            .unwrap()
            .success());
        let matte = dir.path().join("matte.mkv");
        assert!(cl_media::ffmpeg_command()
            .unwrap()
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=black:s=320x180:r=30:d=3",
                "-vf",
                "drawbox=x=0:y=0:w=160:h=180:color=white:t=fill,format=gray",
                "-c:v",
                "ffv1"
            ])
            .arg(&matte)
            .status()
            .unwrap()
            .success());
        let g = cl_media::probe(&green).unwrap();
        let mut d = Document::new(Project::new("Phase3"));
        let mut s = d.project().settings.clone();
        s.width = 320;
        s.height = 180;
        d.apply(EditOp::SetSettings { settings: s }, OpSource::Ui)
            .unwrap();
        d.apply(EditOp::ImportMedia { media: v.clone() }, OpSource::Ui)
            .unwrap();
        d.apply(EditOp::ImportMedia { media: g.clone() }, OpSource::Ui)
            .unwrap();
        let OpOutput::Clip(base) = d
            .apply(
                EditOp::AddClip {
                    track: None,
                    clip: Clip::new(
                        ClipContent::Media {
                            media: v.id,
                            kind: MediaKind::Video,
                        },
                        Time::ZERO,
                        v.duration,
                    ),
                },
                OpSource::Ui,
            )
            .unwrap()
        else {
            panic!()
        };
        let mut over = Clip::new(
            ClipContent::Media {
                media: g.id,
                kind: MediaKind::Video,
            },
            Time::ZERO,
            g.duration,
        );
        over.fx.chroma = Some(ChromaKey::default());
        over.fx.stabilize = 0.5;
        // overlay lands on its own track above the main track
        let main = d.project().timeline.tracks[0].id;
        d.apply(
            EditOp::InsertTrack {
                index: 1,
                kind: TrackKind::Video,
            },
            OpSource::Ui,
        )
        .unwrap();
        let t2 = d
            .project()
            .timeline
            .tracks
            .iter()
            .find(|t| t.id != main)
            .unwrap()
            .id;
        d.apply(
            EditOp::AddClip {
                track: Some(t2),
                clip: over,
            },
            OpSource::Ui,
        )
        .unwrap();
        // main clip: mask, audio tools, voice filter
        let mut c = d.project().find_clip(base).unwrap().1.clone();
        c.fx.cutout = Some(matte.to_string_lossy().into_owned());
        c.audio = AudioFx {
            denoise: 0.5,
            voice_isolate: true,
            normalize: true,
            voice: Some("robot".into()),
            bass: 3.0,
            treble: 2.0,
            hum: true,
            compress: 0.4,
            filter: Some("warm".into()),
            ..Default::default()
        };
        d.apply(EditOp::ReplaceClip { clip: c }, OpSource::Ui)
            .unwrap();
        let p = d.project().clone();
        let out = dir.path().join("p3.mp4");
        let job = build(&p, &ExportSettings::from_project(&p), &no_fonts, &out).unwrap();
        // chroma is checked on the pixels below; stabilizing has no clear pixel signature
        let g = std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap();
        assert!(g.contains("deshake="), "stabilize in the graph: {g}");
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap_or_else(|e| panic!("{e}\n{g}"));
        let m = cl_media::probe(&out).unwrap();
        assert!(m.has_audio);
        let f = cl_media::decode_frame(&out, Time::from_secs_f64(1.0), 320, 180).unwrap();
        let px = |x: usize, y: usize| &f.data[(y * 320 + x) * 4..(y * 320 + x) * 4 + 3];
        // right half: mask black → main clip gone → black ground; green is keyed out
        let r = px(300, 10);
        assert!(
            r[0] < 40 && r[1] < 40 && r[2] < 40,
            "top right should be black: {r:?}"
        );
        // red rectangle of the green screen clip stays visible
        let c = px(160, 90);
        assert!(c[0] > 150 && c[1] < 90, "middle should be red: {c:?}");
        // left: main clip (test image) visible, no green
        let l = px(20, 160);
        assert!(
            !(l[1] > 150 && l[0] < 60 && l[2] < 100),
            "bottom left no green screen green: {l:?}"
        );
    }

    /// Edge values and green screen through the mask path in a real export: white source,
    /// mask white on the left half (x < 160), black canvas below.
    #[test]
    fn exports_matte_edge_and_green_screen_background() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, src: &str, args: &[&str]| {
            let path = dir.path().join(name);
            let st = cl_media::ffmpeg_command().unwrap().args(["-v", "error", "-y", "-f", "lavfi", "-i", src]).args(args).arg(&path).status().unwrap();
            assert!(st.success(), "{name}");
            path
        };
        let white = cl_media::probe(&make("white.mp4", "color=white:s=320x180:r=30:d=2", &["-pix_fmt", "yuv420p"])).unwrap();
        let green = cl_media::probe(&make(
            "green.mp4",
            "color=0x00b140:s=320x180:r=30:d=2,drawbox=x=120:y=60:w=80:h=60:color=red:t=fill",
            &["-pix_fmt", "yuv420p"],
        ))
        .unwrap();
        let matte = make("matte.mkv", "color=black:s=320x180:r=30:d=2,drawbox=x=0:y=0:w=160:h=180:color=white:t=fill,format=gray", &["-c:v", "ffv1"]);
        let frame = |m: &MediaRef, fx: ClipFx, name: &str| {
            let mut d = Document::new(Project::new("Edge"));
            let mut s = d.project().settings.clone();
            (s.width, s.height) = (320, 180);
            d.apply(EditOp::SetSettings { settings: s }, OpSource::Ui).unwrap();
            d.apply(EditOp::ImportMedia { media: m.clone() }, OpSource::Ui).unwrap();
            let mut c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::ZERO, m.duration);
            c.fx = fx;
            d.apply(EditOp::AddClip { track: None, clip: c }, OpSource::Ui).unwrap();
            let p = d.project().clone();
            let out = dir.path().join(name);
            let job = build(&p, &ExportSettings::from_project(&p), &no_fonts, &out).unwrap();
            let g = std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap();
            run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap_or_else(|e| panic!("{e}\n{g}"));
            cl_media::decode_frame(&out, Time::from_secs_f64(0.5), 320, 180).unwrap().data
        };
        let cut = |edge: MatteEdge| ClipFx { cutout: Some(matte.to_string_lossy().into_owned()), edge, ..Default::default() };
        // brightness (R) at x in the middle row
        let at = |f: &[u8], x: usize| f[(90 * 320 + x) * 4];
        let plain = frame(&white, cut(MatteEdge::default()), "plain.mp4");
        assert!(at(&plain, 100) > 230 && at(&plain, 220) < 25, "mask as is");
        assert!(at(&plain, 159) > 205 && at(&plain, 160) < 50, "hard edge: {} {}", at(&plain, 159), at(&plain, 160));
        let inv = frame(&white, cut(MatteEdge { invert: true, ..Default::default() }), "invert.mp4");
        assert!(at(&inv, 100) < 25 && at(&inv, 220) > 230, "invert swaps: {} {}", at(&inv, 100), at(&inv, 220));
        let soft = frame(&white, cut(MatteEdge { feather: 1.0, ..Default::default() }), "feather.mp4");
        for x in [159, 160] {
            assert!((50..=205).contains(&at(&soft, x)), "soft edge at {x}: {}", at(&soft, x));
        }
        let grow = frame(&white, cut(MatteEdge { shift: 1.0, ..Default::default() }), "grow.mp4");
        assert!(at(&grow, 161) > 205 && at(&grow, 220) < 25, "grown: {} {}", at(&grow, 161), at(&grow, 220));
        let shrink = frame(&white, cut(MatteEdge { shift: -1.0, ..Default::default() }), "shrink.mp4");
        assert!(at(&shrink, 158) < 50 && at(&shrink, 100) > 230, "shrunk: {} {}", at(&shrink, 158), at(&shrink, 100));
        // green screen + background color: blue where the green was, the red box stays
        let fx = ClipFx {
            chroma: Some(ChromaKey::default()),
            person: Some(PersonFx::ColorBackground { color: [0, 0, 255] }),
            ..Default::default()
        };
        let f = frame(&green, fx, "green.mp4");
        let px = |x: usize, y: usize| &f[(y * 320 + x) * 4..(y * 320 + x) * 4 + 3];
        assert!(px(20, 20)[2] > 180 && px(20, 20)[0] < 60 && px(20, 20)[1] < 60, "background blue: {:?}", px(20, 20));
        assert!(px(160, 90)[0] > 150 && px(160, 90)[1] < 90, "red box stays: {:?}", px(160, 90));
    }

    /// Bug (window test): the preview applied the mask at about twice the clip time – the mask
    /// stream started at 0 while the picture carried the clip time, and `alphamerge` pairs by time.
    /// A mask whose white bar moves 3 px per frame tells which mask frame was used: still frames,
    /// the playback stream from mid-clip and the export must all use the mask frame of the source
    /// frame shown – for an old whole-file mask and for a range not starting at 0, with `source_in` > 0.
    #[test]
    fn preview_and_export_use_the_mask_frame_of_the_source_frame() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, src: &str, args: &[&str]| {
            let path = dir.path().join(name);
            let st = cl_media::ffmpeg_command().unwrap().args(["-v", "error", "-y", "-f", "lavfi", "-i", src]).args(args).arg(&path).status().unwrap();
            assert!(st.success(), "{name}");
            path
        };
        let white = cl_media::probe(&make("white.mp4", "color=white:s=320x180:r=30:d=4", &["-pix_fmt", "yuv420p"])).unwrap();
        // mask frame k: white bar at x = 8 + 3k
        let matte = make("bar.mkv", "color=black:s=320x180:r=30:d=3[b];color=white:s=16x180:r=30:d=3[w];[b][w]overlay=x='8+t*90':y=0,format=gray", &["-c:v", "ffv1"]);
        let fps = Rational::new(30, 1);
        // first column with the mask white (alpha or brightness above half)
        let bar = |f: &cl_media::RgbaFrame, alpha: bool| (0..320usize).find(|x| f.data[(90 * 320 + x) * 4 + if alpha { 3 } else { 0 }] > 128);
        // (mask frame 0 in source time, span): an old whole-file person mask, a range from 0.5 s
        for (base, span) in [(0.0, None), (0.5, Some(MatteSpan { start: Time::from_secs_f64(0.5), end: Time::from_secs_f64(3.5) }))] {
            let mut c = Clip::new(ClipContent::Media { media: white.id, kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(1.5));
            c.source_in = Time::from_secs_f64(1.0);
            c.fx.cutout = Some(matte.to_string_lossy().into_owned());
            c.fx.cutout_span = span;
            let want = |t: f64| Some((8.0 + 3.0 * ((1.0 + t - base) * 30.0).round()) as usize);
            let near = |got: Option<usize>, t: f64| got.zip(want(t)).is_some_and(|(g, w)| g.abs_diff(w) <= 3);
            for t in [0.0, 0.5, 1.0, 1.4] {
                let g = cl_fx::preview_graph(&c, 320, 180, t, None, None).unwrap();
                let f = cl_media::decode_frame_fx(&white.path, c.source_time(c.start + Time::from_secs_f64(t)), 320, 180, Some(&g)).unwrap();
                assert!(near(bar(&f, true), t), "still at {t} (base {base}): bar at {:?}, want {:?}\n{g}", bar(&f, true), want(t));
            }
            let t0 = 0.5;
            let g = cl_fx::preview_graph(&c, 320, 180, t0, Some(fps), None).unwrap();
            let s = cl_media::FrameStream::open_fx(&white.path, c.source_time(c.start + Time::from_secs_f64(t0)), 320, 180, fps, Some(&g)).unwrap();
            for j in 0..20 {
                let f = s.next_blocking().expect("stream frame");
                let t = t0 + j as f64 / 30.0;
                assert!(near(bar(&f, true), t), "stream frame {j} (base {base}): bar at {:?}, want {:?}\n{g}", bar(&f, true), want(t));
            }
            let mut d = Document::new(Project::new("Balken"));
            let mut st = d.project().settings.clone();
            (st.width, st.height, st.fps) = (320, 180, fps);
            d.apply(EditOp::SetSettings { settings: st }, OpSource::Ui).unwrap();
            d.apply(EditOp::ImportMedia { media: white.clone() }, OpSource::Ui).unwrap();
            d.apply(EditOp::AddClip { track: None, clip: c.clone() }, OpSource::Ui).unwrap();
            let p = d.project().clone();
            let out = dir.path().join("bar.mp4");
            let job = build(&p, &ExportSettings::from_project(&p), &no_fonts, &out).unwrap();
            run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
            for t in [0.0, 0.5, 1.0, 1.4] {
                let f = cl_media::decode_frame(&out, Time::from_secs_f64(t), 320, 180).unwrap();
                assert!(near(bar(&f, false), t), "export at {t} (base {base}): bar at {:?}, want {:?}", bar(&f, false), want(t));
            }
        }
    }

    /// A mask covering only 0.5–1.0 s of the source (white source on the black canvas, mask
    /// black = cut out): cut out only there – forwards, reversed, a clip outside the range
    /// (no mask input at all) – and the preview agrees frame by frame. A still image uses its
    /// one-frame mask.
    #[test]
    fn exports_a_mask_for_part_of_the_source_and_for_images() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, src: &str, args: &[&str]| {
            let path = dir.path().join(name);
            let st = cl_media::ffmpeg_command().unwrap().args(["-v", "error", "-y", "-f", "lavfi", "-i", src]).args(args).arg(&path).status().unwrap();
            assert!(st.success(), "{name}");
            path
        };
        let white = cl_media::probe(&make("white.mp4", "color=white:s=320x180:r=30:d=2", &["-pix_fmt", "yuv420p"])).unwrap();
        let matte = make("short.mkv", "color=black:s=320x180:r=30:d=0.5,format=gray", &["-c:v", "ffv1"]);
        let png = cl_media::probe(&make("still.png", "color=white:s=320x180:d=0.04", &["-frames:v", "1"])).unwrap();
        let half = make("half.mkv", "color=white:s=320x180:r=30:d=0.04,drawbox=x=0:y=0:w=160:h=180:color=black:t=fill,format=gray", &["-c:v", "ffv1"]);
        let span = Some(MatteSpan { start: Time::from_secs_f64(0.5), end: Time::from_secs_f64(1.0) });
        let export = |m: &MediaRef, c: Clip, name: &str| {
            let mut d = Document::new(Project::new("Range"));
            let mut s = d.project().settings.clone();
            (s.width, s.height) = (320, 180);
            d.apply(EditOp::SetSettings { settings: s }, OpSource::Ui).unwrap();
            d.apply(EditOp::ImportMedia { media: m.clone() }, OpSource::Ui).unwrap();
            d.apply(EditOp::AddClip { track: None, clip: c }, OpSource::Ui).unwrap();
            let p = d.project().clone();
            let out = dir.path().join(name);
            let job = build(&p, &ExportSettings::from_project(&p), &no_fonts, &out).unwrap();
            let g = std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap();
            run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap_or_else(|e| panic!("{e}\n{g}"));
            (out, g)
        };
        let clip = |m: &MediaRef, kind: MediaKind, mask: &std::path::Path| {
            let mut c = Clip::new(ClipContent::Media { media: m.id, kind }, Time::ZERO, Time::from_secs_f64(2.0));
            c.fx.cutout = Some(mask.to_string_lossy().into_owned());
            c
        };
        let r = |f: &cl_media::RgbaFrame, x: usize| f.data[(90 * 320 + x) * 4];
        // (reverse, times with the expected brightness: 255 = shown, 0 = cut out)
        for (reverse, want) in [(false, [(0.25, 255), (0.75, 0), (1.5, 255)]), (true, [(0.75, 255), (1.25, 0), (1.75, 255)])] {
            let mut c = clip(&white, MediaKind::Video, &matte);
            (c.fx.cutout_span, c.fx.reverse) = (span, reverse);
            let (out, g) = export(&white, c.clone(), "range.mp4");
            // every frame: the mask's 15 frames exactly at frames 15–29 (or mirrored), none lost at its end
            let s = cl_media::FrameStream::open_fx(&out, Time::ZERO, 320, 180, Rational::new(30, 1), None).unwrap();
            let mut got = vec![];
            while let Some(f) = s.next_blocking() {
                got.push(r(&f, 160) < 128);
            }
            let cut: Vec<usize> = (0..got.len()).filter(|&i| got[i]).collect();
            let first = if reverse { 30 } else { 15 };
            assert_eq!(cut, (first..first + 15).collect::<Vec<_>>(), "cut-out frames (reverse {reverse}) of {}\n{g}", got.len());
            for (t, v) in want {
                let at = Time::from_secs_f64(t);
                let f = cl_media::decode_frame(&out, at, 320, 180).unwrap();
                assert!(r(&f, 160).abs_diff(v) < 40, "export at {t} (reverse {reverse}): {}\n{g}", r(&f, 160));
                if !reverse {
                    // preview: alpha of the same frame (outside the range: no graph, opaque)
                    let pg = cl_fx::preview_graph(&c, 320, 180, t, None, None).unwrap_or_default();
                    let pf = cl_media::decode_frame_fx(&white.path, at, 320, 180, Some(pg.as_str()).filter(|g| !g.is_empty())).unwrap();
                    assert_eq!(pf.data[(90 * 320 + 160) * 4 + 3], v, "preview at {t}\n{pg}");
                }
            }
        }
        // a clip showing only source 1.2–2.0 s: no overlap, no mask input
        let mut c = clip(&white, MediaKind::Video, &matte);
        c.fx.cutout_span = span;
        (c.source_in, c.duration) = (Time::from_secs_f64(1.2), Time::from_secs_f64(0.8));
        let (out, g) = export(&white, c, "outside.mp4");
        assert!(!g.contains("short.mkv"), "{g}");
        assert!(r(&cl_media::decode_frame(&out, Time::from_secs_f64(0.4), 320, 180).unwrap(), 160) > 215);
        // still image with a one-frame mask (left half black): left cut out, right shown, all along
        let still = clip(&png, MediaKind::Image, &half);
        let (out, g) = export(&png, still.clone(), "still.mp4");
        for t in [0.1, 1.8] {
            let f = cl_media::decode_frame(&out, Time::from_secs_f64(t), 320, 180).unwrap();
            assert!(r(&f, 60) < 40 && r(&f, 260) > 215, "image at {t}: {} {}\n{g}", r(&f, 60), r(&f, 260));
            let pg = cl_fx::preview_graph(&still, 320, 180, t, None, None).unwrap();
            let pf = cl_media::decode_frame_fx(&png.path, Time::ZERO, 320, 180, Some(&pg)).unwrap();
            let a = |x: usize| pf.data[(90 * 320 + x) * 4 + 3];
            assert_eq!((a(60), a(260)), (0, 255), "image preview at {t}\n{pg}");
        }
    }

    #[test]
    fn exports_phase4_features() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (v, _) = make_media(dir.path());
        let matte = dir.path().join("matte.mkv");
        assert!(cl_media::ffmpeg_command()
            .unwrap()
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=black:s=320x180:r=30:d=3",
                "-vf",
                "drawbox=x=0:y=0:w=160:h=180:color=white:t=fill,format=gray",
                "-c:v",
                "ffv1"
            ])
            .arg(&matte)
            .status()
            .unwrap()
            .success());
        let mk = |person: Option<PersonFx>, speed: f64| {
            let mut d = Document::new(Project::new("Phase4"));
            let mut s = d.project().settings.clone();
            s.width = 320;
            s.height = 180;
            d.apply(EditOp::SetSettings { settings: s }, OpSource::Ui)
                .unwrap();
            d.apply(EditOp::ImportMedia { media: v.clone() }, OpSource::Ui)
                .unwrap();
            let mut c = Clip::new(
                ClipContent::Media {
                    media: v.id,
                    kind: MediaKind::Video,
                },
                Time::ZERO,
                v.duration,
            );
            c.fx.cutout = Some(matte.to_string_lossy().into_owned());
            c.fx.person = person;
            c.fx.denoise = 0.5;
            c.fx.deflicker = true;
            c.fx.smooth_slowmo = true;
            c.speed = speed as _;
            d.apply(
                EditOp::AddClip {
                    track: None,
                    clip: c,
                },
                OpSource::Ui,
            )
            .unwrap();
            d.project().clone()
        };
        let render = |p: &Project, s: &ExportSettings, name: &str| {
            let out = dir.path().join(name);
            let job = build(p, s, &no_fonts, &out).unwrap();
            run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap_or_else(|e| {
                panic!(
                    "{e}
{}",
                    std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap()
                )
            });
            out
        };
        // background color: right half (mask black) turns blue, the left keeps the image
        let p = mk(Some(PersonFx::ColorBackground { color: [0, 0, 255] }), 0.5);
        let out = render(&p, &ExportSettings::from_project(&p), "color.mp4");
        let f = cl_media::decode_frame(&out, Time::from_secs_f64(0.5), 320, 180).unwrap();
        let px = |x: usize, y: usize| f.data[(y * 320 + x) * 4..(y * 320 + x) * 4 + 3].to_vec();
        let r = px(300, 90);
        assert!(r[2] > 180 && r[0] < 60, "right should be blue: {r:?}");
        // blurred background: the right half (mask black) loses its edges, the left half keeps them
        let p = mk(Some(PersonFx::BlurBackground { amount: 0.7 }), 1.0);
        let out = render(&p, &ExportSettings::from_project(&p), "blur.mp4");
        let f = cl_media::decode_frame(&out, Time::from_secs_f64(0.5), 320, 180).unwrap();
        let src = cl_media::decode_frame(&v.path, Time::from_secs_f64(0.5), 320, 180).unwrap();
        // sum of differences between horizontal neighbours in columns x0..x0+140
        let edges = |d: &[u8], x0: usize| -> u64 {
            (0..180)
                .flat_map(|y| (x0..x0 + 140).map(move |x| (y * 320 + x) * 4))
                .map(|i| (0..3).map(|c| d[i + c].abs_diff(d[i + 4 + c]) as u64).sum::<u64>())
                .sum()
        };
        let (blur_r, src_r, blur_l, src_l) = (edges(&f.data, 170), edges(&src.data, 170), edges(&f.data, 5), edges(&src.data, 5));
        // measured: blurred 0.68 of the source, without blur 0.98 (testsrc2 has large flat areas)
        assert!(blur_r * 5 < src_r * 4, "right half blurred: {blur_r} vs source {src_r}");
        assert!(blur_l * 10 > src_l * 9, "left half sharp: {blur_l} vs source {src_l}");
        // outline with and without background: without it the canvas on the right (mask black) stays black
        let right = |transparent: bool| {
            let p = mk(Some(PersonFx::Outline { color: [255, 0, 0], width: 0.5, transparent }), 1.0);
            let out = render(&p, &ExportSettings::from_project(&p), "ring.mp4");
            let f = cl_media::decode_frame(&out, Time::from_secs_f64(0.5), 320, 180).unwrap();
            f.data[(90 * 320 + 300) * 4..(90 * 320 + 300) * 4 + 3].iter().map(|&v| v as u32).sum::<u32>()
        };
        assert!(right(false) > 60, "with background the right side is the image");
        assert!(right(true) < 30, "without background the right side is the black canvas");
        // transparent export: keyed out without person effect → alpha in MOV and WebM
        let p = mk(None, 1.0);
        for (fmt, codec, name) in [
            (Format::Mov, Codec::ProRes, "a.mov"),
            (Format::WebM, Codec::Vp9, "a.webm"),
        ] {
            let mut s = ExportSettings::from_project(&p);
            s.format = fmt;
            s.codec = codec;
            s.transparent = true;
            s.include_audio = false;
            let out = render(&p, &s, name);
            let pf = cl_media::ffprobe_command()
                .unwrap()
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=pix_fmt:stream_tags=alpha_mode",
                    "-of",
                    "default=nw=1",
                ])
                .arg(&out)
                .output()
                .unwrap();
            let txt = String::from_utf8_lossy(&pf.stdout).to_string();
            assert!(
                txt.contains("yuva") || txt.contains("alpha_mode=1"),
                "{name}: no alpha channel: {txt}"
            );
        }
    }

    #[test]
    fn audio_preview_streams_pcm() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = project(dir.path());
        let (mut child, _wd) = spawn_audio_preview(&p, Time::from_secs_f64(1.0), 48000).unwrap();
        let mut buf = Vec::new();
        std::io::Read::read_to_end(child.stdout.as_mut().unwrap(), &mut buf).unwrap();
        child.wait().unwrap();
        let secs = buf.len() as f64 / (48000.0 * 2.0 * 4.0);
        assert!((secs - 3.0).abs() < 0.1, "{secs}");
    }

    /// Peak level per channel (dB) of an audio file, only the section `ss`..`ss + t`.
    fn peaks_db(path: &Path, ss: f64, t: f64) -> Vec<f64> {
        let o = cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "info", "-nostdin", "-ss", &f(ss), "-t", &f(t), "-i"])
            .arg(path)
            .args(["-af", "astats=measure_overall=none:measure_perchannel=Peak_level", "-f", "null", "-"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stderr)
            .lines()
            .filter_map(|l| l.split("Peak level dB:").nth(1))
            .map(|v| v.trim().parse::<f64>().unwrap_or(f64::NEG_INFINITY))
            .collect()
    }

    /// Project with one audio track: sine (2 s) from `start`.
    fn sine_project(dir: &Path, start: f64) -> Project {
        let src = dir.join("sine.wav");
        assert!(cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=2", "-ac", "2"])
            .arg(&src)
            .status()
            .unwrap()
            .success());
        let m = cl_media::probe(&src).unwrap();
        let mut p = Project::new("Audio~sound");
        p.media.push(m.clone());
        let mut t = Track::new(TrackKind::Audio);
        t.clips.push(Clip::new(
            ClipContent::Media { media: m.id, kind: MediaKind::Audio },
            Time::from_secs_f64(start),
            Time::from_secs_f64(2.0),
        ));
        p.timeline.tracks.push(t);
        p
    }

    /// Bug: the reverb stopped dead at the clip end (the clip audio was trimmed to the clip length
    /// after the effect chain). Now the tail rings on over the silence that follows, the same in
    /// export and preview, also in a preview window that starts after the clip end.
    #[test]
    fn reverb_tail_rings_after_the_clip_end() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = sine_project(dir.path(), 0.0);
        // silence after the tone: a text clip makes the project 4 s long
        let mut t = Track::new(TrackKind::Text);
        t.clips.push(Clip::new(ClipContent::Text(TextStyle::default()), Time::from_secs_f64(2.0), Time::from_secs_f64(2.0)));
        p.timeline.tracks.push(t);
        let rms = |v: &[f32], from: f64, a: f64, b: f64| {
            let i = |x: f64| (((x - from) * 48000.0) as usize * 2).min(v.len());
            let s = &v[i(a)..i(b)];
            (s.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / s.len().max(1) as f64).sqrt()
        };
        let preview = |p: &Project, from: f64| {
            let (mut child, _wd) = spawn_audio_window(p, Time::from_secs_f64(from), p.duration(), 48000).unwrap();
            let mut raw = Vec::new();
            std::io::Read::read_to_end(child.stdout.as_mut().unwrap(), &mut raw).unwrap();
            child.wait().unwrap();
            raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect::<Vec<f32>>()
        };
        let export = |p: &Project, name: &str| {
            let out = dir.path().join(name);
            run(&build(p, &wav_settings(p), &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
            let o = cl_media::ffmpeg_command().unwrap().args(["-v", "error", "-i"]).arg(&out).args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-"]).output().unwrap();
            o.stdout.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect::<Vec<f32>>()
        };
        let dry = preview(&p, 0.0);
        assert!(rms(&dry, 0.0, 1.0, 1.9) > 0.05, "tone audible");
        assert!(rms(&dry, 0.0, 2.02, 3.9) < 1e-5, "no reverb: silence after the clip");
        p.timeline.tracks[0].clips[0].audio.reverb = 0.8;
        let tail = cl_fx::audio::reverb_tail(&p.timeline.tracks[0].clips[0].audio);
        assert!((tail - 1.039).abs() < 1e-9, "{tail}");
        let wet = preview(&p, 0.0);
        let (r1, r2, r3) = (rms(&wet, 0.0, 2.02, 2.4), rms(&wet, 0.0, 2.6, 3.0), rms(&wet, 0.0, 3.2, 3.9));
        eprintln!("reverb tail rms: {r1:.6} {r2:.6} {r3:.6}");
        assert!(r1 > 1e-3, "the tail rings after the clip end: {r1}");
        assert!(r2 > 1e-6 && r2 < r1 / 2.0, "the tail decays: {r1} → {r2}");
        assert!(r3 < 1e-5, "and ends after {tail} s: {r3}");
        // export sounds like the preview
        let ex = export(&p, "wet.wav");
        for k in 0..40 {
            let (a, b) = (k as f64 * 0.1, k as f64 * 0.1 + 0.1);
            let (x, y) = (rms(&ex, 0.0, a, b), rms(&wet, 0.0, a, b));
            assert!((x - y).abs() <= 1e-4 + 0.02 * y, "export {x} / preview {y} at {a} s");
        }
        // a preview window starting after the clip end still hears the tail
        let late = preview(&p, 2.2);
        let (x, y) = (rms(&late, 2.2, 2.2, 2.6), rms(&wet, 0.0, 2.2, 2.6));
        assert!(y > 1e-4 && (x - y).abs() <= 0.02 * y, "window from 2.2 s: {x} / whole: {y}");
    }

    fn wav_settings(p: &Project) -> ExportSettings {
        let mut s = ExportSettings::from_project(p);
        s.format = Format::Wav;
        s
    }

    #[test]
    fn overlapping_loud_clips_are_limited_quiet_stays() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = sine_project(dir.path(), 0.0);
        let quiet = dir.path().join("quiet.wav");
        run(&build(&p, &wav_settings(&p), &no_fonts, &quiet).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let src = peaks_db(&dir.path().join("sine.wav"), 0.0, 2.0);
        let q = peaks_db(&quiet, 0.0, 2.0);
        assert!(q.len() == src.len() && q.iter().zip(&src).all(|(a, b)| (a - b).abs() < 0.01), "quiet unchanged: {q:?} / {src:?}");
        // three in-phase sines at +15 dB each: without limiter about +6.5 dBFS
        let clip = p.timeline.tracks[0].clips[0].clone();
        for _ in 0..3 {
            let mut t = Track::new(TrackKind::Audio);
            let mut c = clip.clone();
            c.id = Default::default();
            c.volume_db = 15.0;
            t.clips.push(c);
            p.timeline.tracks.push(t);
        }
        let loud = dir.path().join("loud.wav");
        run(&build(&p, &wav_settings(&p), &no_fonts, &loud).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let l = peaks_db(&loud, 0.0, 2.0);
        assert!(!l.is_empty() && l.iter().all(|v| *v <= graph::LIMIT_DB + 0.1 && *v > -3.0), "begrenzt: {l:?}");
    }

    #[test]
    fn limited_aac_peak_stays_below_minus_one_db() {
        if !cl_media::test_tools() {
            return;
        }
        // as in the test report: loud sounds at the same time, +6 dB each
        let dir = tempfile::tempdir().unwrap();
        let mut p = Project::new("Loud");
        for id in ["whoosh", "impact", "boom", "airhorn"] {
            let path = dir.path().join(format!("{id}.wav"));
            cl_fx::sfx::render(cl_fx::sfx::sfx(id).unwrap(), &path).unwrap();
            let m = cl_media::probe(&path).unwrap();
            let mut t = Track::new(TrackKind::Audio);
            let mut c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Audio }, Time::ZERO, m.duration);
            c.volume_db = 6.0;
            t.clips.push(c);
            p.timeline.tracks.push(t);
            p.media.push(m);
        }
        let mut s = ExportSettings::from_project(&p);
        s.format = Format::M4a;
        let out = dir.path().join("loud.m4a");
        run(&build(&p, &s, &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let l = peaks_db(&out, 0.0, 3.0);
        assert!(!l.is_empty() && l.iter().all(|v| *v <= -1.0), "AAC-Spitze: {l:?}");
    }

    #[test]
    fn audio_clip_offset_leaves_leading_silence() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = sine_project(dir.path(), 1.0);
        let out = dir.path().join("off.wav");
        run(&build(&p, &wav_settings(&p), &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let gap = peaks_db(&out, 0.0, 0.9);
        let tone = peaks_db(&out, 1.2, 1.5);
        assert!(!gap.is_empty() && gap.iter().all(|v| *v < -60.0), "gap silent: {gap:?}");
        assert!(!tone.is_empty() && tone.iter().all(|v| *v > -30.0), "Audio from 1 s: {tone:?}");
    }

    #[test]
    fn fade_longer_than_clip_still_exports() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = sine_project(dir.path(), 0.0);
        // e.g. after a speed change: fades longer than the clip
        let c = &mut p.timeline.tracks[0].clips[0];
        c.fade_in = Time::from_secs_f64(5.0);
        c.fade_out = Time::from_secs_f64(5.0);
        let out = dir.path().join("fade.wav");
        run(&build(&p, &wav_settings(&p), &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        assert!((cl_media::probe(&out).unwrap().duration.as_secs_f64() - 2.0).abs() < 0.05);
        // both fades are cut to the clip: silent at the edges, audible in the middle
        let (start, mid, end) = (peaks_db(&out, 0.0, 0.02), peaks_db(&out, 0.9, 0.2), peaks_db(&out, 1.98, 0.02));
        assert!(!mid.is_empty() && mid.iter().all(|v| *v > -40.0), "middle audible: {mid:?}");
        assert!(start.iter().chain(&end).all(|v| *v < -55.0), "edges faded: {start:?} {end:?}");
    }

    /// Integrated loudness (LUFS) of a file according to `ebur128`.
    fn lufs(path: &Path) -> f64 {
        let o = cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "info", "-nostdin", "-i"])
            .arg(path)
            .args(["-af", "ebur128", "-f", "null", "-"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&o.stderr);
        let i = log.rfind("I:").expect("ebur128-Zusammenfassung");
        log[i + 2..].split_whitespace().next().unwrap().parse().unwrap()
    }

    #[test]
    fn loudness_is_normalized_in_two_passes() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = sine_project(dir.path(), 0.0);
        let mut s = wav_settings(&p);
        s.loudness = Some(-14.0);
        let out = dir.path().join("loud.wav");
        let mut seen = Vec::new();
        run(&build(&p, &s, &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |x| seen.push(x)).unwrap();
        let l = lufs(&out);
        assert!((l + 14.0).abs() <= 1.0, "{l} LUFS");
        // the measuring run reports in the first part of the progress
        assert!(seen.iter().any(|x| *x <= MEASURE_SHARE) && seen.last() == Some(&1.0), "{seen:?}");
        // project without audible sound: silence stays, no error
        p.timeline.tracks[0].muted = true;
        run(&build(&p, &s, &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        assert!(peaks_db(&out, 0.0, 2.0).iter().all(|v| *v < -60.0));
    }

    #[test]
    fn speed_curve_keeps_audio() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = sine_project(dir.path(), 0.0);
        p.timeline.tracks[0].clips[0].fx.speed_curve = Some("montage".into());
        let out = dir.path().join("curve.wav");
        run(&build(&p, &wav_settings(&p), &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let tone = peaks_db(&out, 0.05, 1.9);
        assert!(!tone.is_empty() && tone.iter().all(|v| *v > -30.0), "{tone:?}");
        let secs = cl_media::probe(&out).unwrap().duration.as_secs_f64();
        assert!((secs - 2.0).abs() < 0.05, "{secs}");
    }

    #[test]
    fn audio_bitrate_follows_settings() {
        let mut s = ExportSettings::from_project(&Project::new("a"));
        assert_eq!(s.audio_bitrate(), 256);
        s.audio_kbps = Some(384);
        assert!(codec_args(&s).contains(&"384k".to_string()));
        s.include_audio = false;
        assert_eq!(s.audio_bitrate(), 0);
    }

    #[test]
    fn cancelled_export_keeps_existing_file() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = sine_project(dir.path(), 0.0);
        let out = dir.path().join("target.wav");
        std::fs::write(&out, b"old file").unwrap();
        let job = build(&p, &wav_settings(&p), &no_fonts, &out).unwrap();
        assert!(matches!(run(&job, Arc::new(AtomicBool::new(true)), |_| {}), Err(ExportError::Cancelled)));
        assert_eq!(std::fs::read(&out).unwrap(), b"old file");
        assert!(!dir.path().join("target.part.wav").exists());
        // success: target replaced, no partial file left
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        assert!(cl_media::probe(&out).is_ok());
        assert!(!job.part.exists());
    }

    #[test]
    fn unused_or_remote_media_is_ignored() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = sine_project(dir.path(), 0.0);
        // an unused missing media item does not block the export
        let mut gone = p.media[0].clone();
        gone.id = MediaId::new();
        gone.path = dir.path().join("gone.wav");
        p.media.push(gone);
        assert!(build(&p, &wav_settings(&p), &no_fonts, &dir.path().join("o.wav")).is_ok());
        // preview loads no URL from the project file
        p.media[0].path = PathBuf::from("http://127.0.0.1:9/x.wav");
        let (mut child, wd) = spawn_audio_preview(&p, Time::ZERO, 48000).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        let g = std::fs::read_to_string(wd.path().join("graph.txt")).unwrap();
        assert!(!g.contains(":a]"), "{g}");
    }

    /// Hard wipe from the left: clearly different from the fallback `fade` at the middle.
    const WIPE: &str = "fn transition(uv: vec2f, progress: f32, ratio: f32) -> vec4f { return select(from_color(uv), to_color(uv), uv.x < progress); }";

    /// Test package with shader transitions (the catalog is global: the same in all tests, created
    /// once): `t.shader/wipe` and `t.shader/broken` (invalid shader), fallback `fade`.
    /// Only this helper loads packs in this binary; the tests calling it are the ones that use
    /// `t.shader/*` (shader transition export, tpad, layer above, cancel, timing, section boundary).
    fn shader_pack() {
        // own folder per test process, alive as long as the process (statics are not dropped, so it
        // stays in the temp folder afterwards; a fixed shared path could be changed by another run)
        static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        DIR.get_or_init(|| {
            use cl_fx::catalog::{Entry, Kind, Pack, PackInfo, Payload};
            let tmp = tempfile::Builder::new().prefix("cutline-shader-test").tempdir().unwrap();
            let dir = tmp.path();
            std::fs::write(dir.join("wipe.wgsl"), WIPE).unwrap();
            std::fs::write(dir.join("broken.wgsl"), "fn transition( broken").unwrap();
            let e = |id: &str| Entry {
                id: format!("t.shader/{id}"),
                kind: Kind::Transition,
                name: id.into(),
                categories: vec!["Effect".into()],
                pack: "t.shader".into(),
                license: "CC0-1.0".into(),
                author: "Test".into(),
                source: None,
                tags: Vec::new(),
                payload: Payload::Shader {
                    file: dir.join(format!("{id}.wgsl")),
                    fallback: "fade".into(),
                    params: Vec::new(),
                },
            };
            cl_fx::catalog::load_packs(vec![Pack {
                info: PackInfo {
                    id: "t.shader".into(),
                    name: "Test".into(),
                    version: "1.0.0".into(),
                    description: String::new(),
                    license: "CC0-1.0".into(),
                    author: "Test".into(),
                    source: None,
                },
                enabled: true,
                entries: vec![e("wipe"), e("broken")],
            }]);
            tmp
        });
    }

    /// Transparent overlay (64×36, opaque yellow box bottom right) over a blue clip, `tweak` applied
    /// to the overlay clips; `sections`: the overlay as two clips, exported in sections. Returns
    /// (corner, box) colour of frame 5.
    fn alpha_over_blue(dir: &Path, overlay: &Path, tweak: &dyn Fn(&mut Clip), sections: bool) -> ([u8; 3], [u8; 3]) {
        let blue = color_video(dir, "blau.mp4", "blue", 2.0, "64x36");
        let o = cl_media::probe(overlay).unwrap();
        let mut p = Project::new("Alpha");
        (p.settings.width, p.settings.height) = (64, 36);
        p.settings.fps = Rational { num: 25, den: 1 };
        let mut base = Track::new(TrackKind::Video);
        base.clips.push(Clip::new(ClipContent::Media { media: blue.id, kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(2.0)));
        let mut top = Track::new(TrackKind::Video);
        for i in 0..if sections { 2 } else { 1 } {
            let mut c = Clip::new(ClipContent::Media { media: o.id, kind: MediaKind::Video }, Time::from_secs_f64(i as f64), Time::from_secs_f64(1.0));
            tweak(&mut c);
            top.clips.push(c);
        }
        p.media = vec![blue, o];
        p.timeline.tracks = vec![base, top];
        let out = dir.join(format!("alpha-{}.mp4", overlay.file_stem().unwrap().to_string_lossy()));
        let s = ExportSettings::from_project(&p);
        let job = if sections { build_limited(&p, &s, &no_fonts, &out, 2).unwrap() } else { build(&p, &s, &no_fonts, &out).unwrap() };
        assert_eq!(!job.sections.is_empty(), sections, "sections mode");
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let f = frame_n(&out, 5);
        (rgb_at(&f, 4, 4), rgb_at(&f, 48, 27))
    }

    /// Transparent videos stay transparent over lower tracks: blue in the corner, yellow in the box.
    #[test]
    fn exports_transparent_video_over_lower_track() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let files = cl_media::write_alpha_samples(dir.path());
        let bright = |c: &mut Clip| c.fx.adjust.brightness = 0.2;
        let vivid = |c: &mut Clip| c.fx.filter = Some(FxRef::new("vivid"));
        // `format=gbrp` inside: without the alpha rescue around colour work the alpha is gone
        let heat = |c: &mut Clip| c.fx.effects.push(FxRef::new("heat"));
        let fast = |c: &mut Clip| {
            c.speed = 2.0;
            c.duration = Time::from_secs_f64(0.5);
        };
        let back = |c: &mut Clip| c.fx.reverse = true;
        let crop = |c: &mut Clip| c.crop.right = 0.1;
        let mut cases: Vec<(&Path, &str, &dyn Fn(&mut Clip), bool)> = Vec::new();
        for f in &files {
            cases.push((f, "plain", &|_| {}, false));
            cases.push((f, "brightness", &bright, false));
            cases.push((f, "filter", &vivid, false));
            cases.push((f, "heat effect", &heat, false));
        }
        cases.push((&files[0], "sections", &|_| {}, true));
        cases.push((&files[0], "speed 2x", &fast, false));
        cases.push((&files[0], "reversed", &back, false));
        cases.push((&files[0], "cropped", &crop, false));
        // all cases first, then one report: which formats and paths lose alpha
        let mut bad = Vec::new();
        for (f, what, tweak, sections) in cases {
            let name = f.file_name().unwrap().to_string_lossy();
            let (corner, bx) = alpha_over_blue(dir.path(), f, tweak, sections);
            if !(corner[2] > 180 && corner[0] < 70 && corner[1] < 70) {
                bad.push(format!("{name} {what}: lower track hidden in the corner, got {corner:?}"));
            }
            // the heat effect recolours the box: only the corner counts there
            if what != "heat effect" && !(bx[0] > 170 && bx[1] > 170 && bx[2] < 90) {
                bad.push(format!("{name} {what}: overlay colour lost in the box, got {bx:?}"));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("
"));
    }

    /// Solid-color video (30 frames/s)
    fn color_video(dir: &Path, name: &str, color: &str, secs: f64, size: &str) -> MediaRef {
        let path = dir.join(name);
        let st = cl_media::ffmpeg_command()
            .unwrap()
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("color={color}:size={size}:rate=30:duration={secs}"))
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(st.success());
        cl_media::probe(&path).unwrap()
    }

    /// 3 s, 320×180: red (0–1.5 s) → blue (1.5–3 s), transition `id` over 0.6 s (window 1.2–1.8 s),
    /// optionally a text with a green box on top.
    fn shader_project(dir: &Path, id: &str, text: bool) -> Project {
        let a = color_video(dir, "a.mp4", "red", 2.0, "320x180");
        let b = color_video(dir, "b.mp4", "blue", 2.0, "320x180");
        let mut p = Project::new("Shader");
        p.settings.width = 320;
        p.settings.height = 180;
        p.settings.fps = Rational { num: 30, den: 1 };
        let mut t = Track::new(TrackKind::Video);
        for (i, m) in [&a, &b].into_iter().enumerate() {
            let mut c = Clip::new(
                ClipContent::Media { media: m.id, kind: MediaKind::Video },
                Time::from_secs_f64(1.5 * i as f64),
                Time::from_secs_f64(1.5),
            );
            if i == 0 {
                c.transition_out = Some(TransitionRef { id: id.into(), duration: Time::from_secs_f64(0.6) });
            }
            t.clips.push(c);
        }
        p.media = vec![a, b];
        p.timeline.tracks.push(t);
        if text {
            let mut tt = Track::new(TrackKind::Text);
            tt.clips.push(Clip::new(
                ClipContent::Text(TextStyle {
                    text: "MM".into(),
                    size: 60.0,
                    color: [0, 255, 0, 255],
                    background: Some([0, 255, 0, 255]),
                    ..Default::default()
                }),
                Time::ZERO,
                Time::from_secs_f64(3.0),
            ));
            p.timeline.tracks.push(tt);
        }
        p
    }

    fn export(p: &Project, dir: &Path, name: &str) -> (PathBuf, Job) {
        let out = dir.join(name);
        let job = build(p, &ExportSettings::from_project(p), &no_fonts, &out).unwrap();
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        (out, job)
    }

    fn mean_diff(a: &[u8], b: &[u8]) -> f64 {
        let n = a.len().min(b.len()) / 4;
        let s: u64 = a
            .chunks_exact(4)
            .zip(b.chunks_exact(4))
            .map(|(x, y)| (0..3).map(|i| x[i].abs_diff(y[i]) as u64).sum::<u64>())
            .sum();
        s as f64 / (n * 3) as f64
    }

    /// Frame number `n` (frame-exact, `decode_frame` only seeks approximately)
    fn frame_n(f: &Path, n: usize) -> cl_media::RgbaFrame {
        let o = cl_media::ffmpeg_command()
            .unwrap()
            .arg("-i")
            .arg(f)
            .args(["-v", "error", "-vf", &format!("select=eq(n\\,{n})"), "-frames:v", "1"])
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .output()
            .unwrap();
        let p = cl_media::probe(f).unwrap();
        assert_eq!(o.stdout.len(), (p.width * p.height * 4) as usize, "Image {n}");
        cl_media::RgbaFrame { width: p.width, height: p.height, data: o.stdout }
    }

    fn rgb_at(f: &cl_media::RgbaFrame, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * f.width + x) * 4) as usize;
        [f.data[i], f.data[i + 1], f.data[i + 2]]
    }

    /// Horizontal extent (first, last column) of bright pixels per row band [y0, y1)
    fn ink_x(f: &cl_media::RgbaFrame, y0: u32, y1: u32) -> Option<(u32, u32)> {
        let cols: Vec<u32> = (0..f.width).filter(|&x| (y0..y1).any(|y| rgb_at(f, x, y).iter().all(|&v| v > 160))).collect();
        Some((*cols.first()?, *cols.last()?))
    }

    /// Multi-line text: FFmpeg 8.1 drew the line break as a box at the end of every
    /// line except the last and shifted the line by half its width. Two equal lines
    /// must be exactly as wide and placed as the same line alone – in every alignment.
    #[test]
    fn multiline_text_has_no_box_at_line_ends() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for align in [-1i8, 0, 1] {
            let frame = |text: &str, name: &str| {
                let mut p = Project::new("lines");
                (p.settings.width, p.settings.height) = (640, 360);
                p.settings.fps = Rational { num: 30, den: 1 };
                let mut tt = Track::new(TrackKind::Text);
                tt.clips.push(Clip::new(
                    ClipContent::Text(TextStyle { text: text.into(), size: 50.0, shadow: false, align, ..Default::default() }),
                    Time::ZERO,
                    Time::from_secs_f64(1.0),
                ));
                p.timeline.tracks.push(tt);
                let (out, _job) = export(&p, dir.path(), name);
                frame_n(&out, 5)
            };
            let one = ink_x(&frame("AAA BBB", "four.mp4"), 0, 360).unwrap();
            let two = frame("AAA BBB\nAAA BBB", "five.mp4");
            let (top, bottom) = (ink_x(&two, 0, 180).unwrap(), ink_x(&two, 180, 360).unwrap());
            for (name, l) in [("first line", top), ("second line", bottom)] {
                assert!(
                    l.0.abs_diff(one.0) <= 2 && l.1.abs_diff(one.1) <= 2,
                    "alignment {align}, {name}: {l:?} instead of {one:?} as single line"
                );
            }
        }
    }

    /// Karaoke over two lines with outline and bold: at any time exactly the spoken word
    /// is fully yellow (no white remnants in it, nothing yellow in the other words).
    #[test]
    fn karaoke_highlights_exactly_the_spoken_word() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = Project::new("Karaoke");
        (p.settings.width, p.settings.height) = (640, 360);
        p.settings.fps = Rational { num: 30, den: 1 };
        let mut tt = Track::new(TrackKind::Text);
        tt.clips.push(Clip::new(
            ClipContent::Text(TextStyle {
                text: "AAA BBB\nCCC DDD".into(),
                size: 60.0,
                bold: true,
                outline: Some((4.0, [0, 0, 0, 255])),
                karaoke: Some(Karaoke { color: [255, 221, 0, 255], fill: false, words: [0.0, 1.0, 2.0, 3.0].map(Time::from_secs_f64).to_vec() }),
                ..Default::default()
            }),
            Time::ZERO,
            Time::from_secs_f64(4.0),
        ));
        p.timeline.tracks.push(tt);
        let (out, _job) = export(&p, dir.path(), "k.mp4");
        for word in 0..4u32 {
            let f = frame_n(&out, (word * 30 + 15) as usize);
            // quarter of the image around the text center: line top/bottom, word left/right
            let (mut yellow, mut white_in, mut yellow_out) = (0, 0, 0);
            for y in 0..360 {
                for x in 0..640 {
                    let [r, g, b] = rgb_at(&f, x, y);
                    let inside = (y >= 180) == (word >= 2) && (x >= 320) == (word % 2 == 1);
                    let is_yellow = r > 170 && g > 140 && b < 100;
                    let is_white = r > 200 && g > 200 && b > 200;
                    match (inside, is_yellow, is_white) {
                        (true, true, _) => yellow += 1,
                        (true, _, true) => white_in += 1,
                        (false, true, _) => yellow_out += 1,
                        _ => {}
                    }
                }
            }
            assert!(yellow > 500 && white_in < 20 && yellow_out < 20, "word {word}: yellow {yellow}, white inside {white_in}, yellow outside {yellow_out}");
        }
    }

    #[test]
    fn window_frames_match_xfade() {
        // 30 frames/s, offset 1.2 s, 0.6 s: frames 36 to 54
        assert_eq!(graph::window_frames(1.2, 0.6, 30.0), (36, 19));
        // offset between two frames: first frame after it
        assert_eq!(graph::window_frames(1.21, 0.6, 30.0).0, 37);
        assert_eq!(graph::window_frames(0.0, 0.04, 25.0), (0, 2));
    }

    /// Crop: the cropped area is empty (black), the rest lies pixel by pixel
    /// in the same place as without crop – also scaled down, moved and rotated.
    #[test]
    fn crop_blanks_the_edges_and_keeps_the_rest_in_place() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (v, _) = make_media(dir.path());
        let crop = Crop { left: 0.25, right: 0.1, top: 0.2, bottom: 0.0 };
        for (n, tf) in [
            Transform { x: 20.0, y: 0.0, scale: 0.8, rotation_deg: 0.0 },
            Transform { x: 0.0, y: 10.0, scale: 1.0, rotation_deg: 180.0 },
        ]
        .into_iter()
        .enumerate()
        {
            let mut p = Project::new("Crop");
            (p.settings.width, p.settings.height) = (320, 180);
            p.settings.fps = Rational { num: 30, den: 1 };
            p.media = vec![v.clone()];
            let mut c = Clip::new(ClipContent::Media { media: v.id, kind: MediaKind::Video }, Time::ZERO, Time::from_secs_f64(1.0));
            c.transform = tf;
            let mut t = Track::new(TrackKind::Video);
            t.clips.push(c);
            p.timeline.tracks.push(t);
            let (plain, _) = export(&p, dir.path(), &format!("without{n}.mp4"));
            p.timeline.tracks[0].clips[0].crop = crop;
            let (cut, job) = export(&p, dir.path(), &format!("mit{n}.mp4"));
            let g = std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap();
            assert!(g.contains("crop=208:144:80:36,pad=320:180:80:36"), "{g}");
            let (a, b) = (frame_n(&plain, 15), frame_n(&cut, 15));
            // output pixel → source pixel (source 320×180 = clip size, rotation around the image center)
            let (rad, s) = (tf.rotation_deg.to_radians(), tf.scale);
            let (mut gone, mut kept, mut diff) = (0, 0, 0u32);
            for py in (2..178).step_by(4) {
                for px in (2..318).step_by(4) {
                    let dx = px as f32 + 0.5 - (160.0 + tf.x);
                    let dy = py as f32 + 0.5 - (90.0 + tf.y);
                    let sx = (dx * rad.cos() + dy * rad.sin()) / s + 160.0;
                    let sy = (-dx * rad.sin() + dy * rad.cos()) / s + 90.0;
                    let inside = |m: f32| sx > m && sx < 320.0 - m && sy > m && sy < 180.0 - m;
                    if !inside(6.0) {
                        continue;
                    }
                    let (l, r, top) = (80.0, 320.0 - 32.0, 36.0);
                    if sx < l - 6.0 || sx > r + 6.0 || sy < top - 6.0 {
                        let v = rgb_at(&b, px, py);
                        assert!(v.iter().all(|&c| c < 30), "#{n} ({px},{py}) should be empty: {v:?}");
                        gone += 1;
                    } else if sx > l + 6.0 && sx < r - 6.0 && sy > top + 6.0 {
                        let (x, y) = (rgb_at(&a, px, py), rgb_at(&b, px, py));
                        // single pixels deviate due to encoding (4:2:0 at color edges)
                        diff += (0..3).map(|i| x[i].abs_diff(y[i]) as u32).sum::<u32>();
                        kept += 1;
                    }
                }
            }
            assert!(gone > 100 && kept > 400, "#{n}: {gone} empty, {kept} equal");
            let mean = diff as f64 / (kept * 3) as f64;
            assert!(mean < 6.0, "#{n}: rest deviates on average by {mean:.1} (shifted?)");
        }
    }

    /// Shader transition in the export: same length and streams as with xfade, middle = cl-gpu image,
    /// before/after pure clips, layers above stay, broken shader → fallback.
    #[test]
    fn shader_transition_exports_like_gpu_render() {
        if !cl_media::test_tools() {
            return;
        }
        shader_pack();
        let dir = tempfile::tempdir().unwrap();
        let p = shader_project(dir.path(), "t.shader/wipe", false);
        // forced error in the pre-pass (invalid shader): export succeeds with the fallback
        let mut pb = p.clone();
        pb.timeline.tracks[0].clips[0].transition_out.as_mut().unwrap().id = "t.shader/broken".into();
        let (fall, job) = export(&pb, dir.path(), "fallback.mp4");
        assert_eq!(job.passes.len(), 1);
        let g = std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap();
        assert!(!g.contains("movie="), "{g}");
        let Some(gpu) = cl_gpu::gpu() else {
            eprintln!("no GPU: only the fallback checked");
            return;
        };
        let (out, job) = export(&p, dir.path(), "shader.mp4");
        let g = std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap();
        assert!(g.contains("movie=shader_0.nut") && g.contains("blend=all_expr=B"), "{g}");
        let (a, b) = (cl_media::probe(&out).unwrap(), cl_media::probe(&fall).unwrap());
        assert!((a.duration.as_secs_f64() - b.duration.as_secs_f64()).abs() < 0.05, "{a:?} {b:?}");
        assert_eq!((a.width, a.height, a.has_audio), (b.width, b.height, b.has_audio));
        // middle: frame 45 (1.5 s) = progress 0.5
        let mid = frame_n(&out, 45);
        let red = vec![255u8, 0, 0, 255].repeat(320 * 180);
        let blue = vec![0u8, 0, 255, 255].repeat(320 * 180);
        let fa = cl_gpu::Frame { rgba: &red, width: 320, height: 180 };
        let fb = cl_gpu::Frame { rgba: &blue, width: 320, height: 180 };
        let want = gpu.render(WIPE, &[0.0; cl_gpu::PARAMS], fa, fb, (320, 180), 0.5).unwrap();
        let d = mean_diff(&mid.data, &want);
        assert!(d < 8.0, "middle deviates from the cl-gpu image: {d}");
        let d_fall = mean_diff(&frame_n(&fall, 45).data, &want);
        assert!(d_fall > 40.0, "fallback should look different: {d_fall}");
        // left already blue, right still red
        assert!(rgb_at(&mid, 40, 90)[2] > 200 && rgb_at(&mid, 280, 90)[0] > 200, "{:?} {:?}", rgb_at(&mid, 40, 90), rgb_at(&mid, 280, 90));
        // shortly before and after the window (frames 36–54): pure clips
        let before = frame_n(&out, 35);
        let after = frame_n(&out, 55);
        assert!(mean_diff(&before.data, &red) < 8.0, "not red before");
        assert!(mean_diff(&after.data, &blue) < 8.0, "not blue after");
    }

    /// FFmpeg 7 forgets the frame rate after `setpts`; a `tpad` right after it then holds no frame
    /// (clip end, pre-pass of the shader transition). In no graph may `tpad` follow `setpts`.
    #[test]
    fn no_tpad_right_after_setpts() {
        if !cl_media::test_tools() {
            return;
        }
        shader_pack();
        let dir = tempfile::tempdir().unwrap();
        let p = shader_project(dir.path(), "t.shader/wipe", false);
        let job = build(&p, &ExportSettings::from_project(&p), &no_fonts, &dir.path().join("x.mp4")).unwrap();
        let mut graphs = 0;
        for e in std::fs::read_dir(job.workdir.path()).unwrap() {
            let g = std::fs::read_to_string(e.unwrap().path()).unwrap_or_default();
            graphs += usize::from(g.contains("tpad="));
            // filters without leading labels: "[a][b]xfade=…" → "xfade=…"
            let parts: Vec<&str> = g.split([',', ';', '\n']).map(|s| s.split(']').rfind(|x| !x.is_empty()).unwrap_or("")).collect();
            assert!(!parts.windows(2).any(|w| w[0].starts_with("setpts=") && w[1].starts_with("tpad=")), "{g}");
        }
        assert!(graphs >= 2, "main graph and pre-pass checked");
    }

    #[test]
    fn layer_above_shader_transition_stays_visible() {
        if !cl_media::test_tools() {
            return;
        }
        if default_font().is_none() || cl_gpu::gpu().is_none() {
            eprintln!("skipped (no default font or no GPU)");
            return;
        }
        shader_pack();
        let dir = tempfile::tempdir().unwrap();
        let p = shader_project(dir.path(), "t.shader/wipe", true);
        let (out, job) = export(&p, dir.path(), "text.mp4");
        assert_eq!(job.passes.len(), 1);
        let mid = frame_n(&out, 45);
        // green text box in the middle above the transition
        let c = rgb_at(&mid, 160, 90);
        assert!(c[1] > 180 && c[0] < 80 && c[2] < 80, "{c:?}");
    }

    #[test]
    fn cancel_during_shader_pass_stops() {
        if !cl_media::test_tools() {
            return;
        }
        if cl_gpu::gpu().is_none() {
            eprintln!("skipped (no GPU)");
            return;
        }
        shader_pack();
        let dir = tempfile::tempdir().unwrap();
        let p = shader_project(dir.path(), "t.shader/wipe", false);
        let out = dir.path().join("c.mp4");
        let job = build(&p, &ExportSettings::from_project(&p), &no_fonts, &out).unwrap();
        let cancel = Arc::new(AtomicBool::new(true));
        assert!(matches!(run(&job, cancel, |_| {}), Err(ExportError::Cancelled)));
        assert!(!out.exists());
    }

    /// Measurement (manual, needs FFmpeg; the shader path only with a GPU): 10 s project (1080p,
    /// 30 frames/s) with 3 transitions, with/without shader.
    /// `cargo test --release -p cl-export shader_export_timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn shader_export_timing() {
        shader_pack();
        let dir = tempfile::tempdir().unwrap();
        let cols = ["red", "blue", "green", "yellow"];
        let mut p = Project::new("Timing");
        p.settings.width = 1920;
        p.settings.height = 1080;
        p.settings.fps = Rational { num: 30, den: 1 };
        let mut t = Track::new(TrackKind::Video);
        for (i, c) in cols.iter().enumerate() {
            let m = color_video(dir.path(), &format!("{c}.mp4"), &format!("{c}"), 3.0, "1920x1080");
            let mut cl = Clip::new(
                ClipContent::Media { media: m.id, kind: MediaKind::Video },
                Time::from_secs_f64(2.5 * i as f64),
                Time::from_secs_f64(2.5),
            );
            if i < 3 {
                cl.transition_out = Some(TransitionRef { id: "t.shader/wipe".into(), duration: Time::from_secs_f64(0.6) });
            }
            p.media.push(m);
            t.clips.push(cl);
        }
        p.timeline.tracks.push(t);
        let time = |p: &Project, n: &str| {
            let s = std::time::Instant::now();
            let (_, job) = export(p, dir.path(), n);
            let g = std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap();
            println!("{n}: {} shader transitions in the graph", g.matches("blend=all_expr=B").count());
            s.elapsed().as_secs_f64()
        };
        let with = time(&p, "mit.mp4");
        for c in &mut p.timeline.tracks[0].clips {
            if let Some(t) = &mut c.transition_out {
                t.id = "fade".into();
            }
        }
        let without = time(&p, "without.mp4");
        println!("Export 10 s 1080p, 3 transitions: with shader {with:.2} s, without {without:.2} s");
    }

    #[test]
    fn transition_id_cannot_inject_filters() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = project(dir.path());
        let main = p.timeline.tracks.iter_mut().find(|t| t.main).unwrap();
        main.clips[0].transition_out = Some(TransitionRef {
            id: "fade[x];movie=geheim.mp4[y];[y]nullsink".into(),
            duration: Time::from_secs_f64(0.5),
        });
        let job = build(&p, &ExportSettings::from_project(&p), &no_fonts, &dir.path().join("x.mp4")).unwrap();
        let g = std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap();
        assert!(!g.contains("movie="), "{g}");
        assert!(g.contains("xfade=transition=fade:"), "{g}");
    }

    #[test]
    fn text_with_percent_and_backslash_is_literal() {
        if !cl_media::test_tools() {
            return;
        }
        if default_font().is_none() {
            eprintln!("skipped (no default font)");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = Project::new("Text");
        let mut t = Track::new(TrackKind::Text);
        t.clips.push(Clip::new(
            ClipContent::Text(TextStyle { text: "50% Rabatt \\o/".into(), ..Default::default() }),
            Time::ZERO,
            Time::from_secs_f64(0.5),
        ));
        p.timeline.tracks.push(t);
        let out = dir.path().join("t.mp4");
        let job = build(&p, &ExportSettings::from_project(&p), &no_fonts, &out).unwrap();
        let g = std::fs::read_to_string(job.workdir.path().join("graph.txt")).unwrap();
        assert!(g.contains("expansion=none"), "{g}");
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        // white text on the black canvas: enough bright pixels
        let m = cl_media::probe(&out).unwrap();
        let f = cl_media::decode_frame(&out, Time::from_secs_f64(0.25), m.width, m.height).unwrap();
        let bright = f.data.chunks(4).filter(|px| px[..3].iter().all(|v| *v > 200)).count();
        assert!(bright > 200, "text drawn: {bright} bright pixels");
    }

    #[test]
    fn bitrate_quality_drops_constant_quality_args() {
        let mut s = ExportSettings::from_project(&Project::new("q"));
        s.quality = Quality::Bitrate(5000);
        for (codec, enc) in [
            (Codec::H264, Encoder::Software),
            (Codec::Hevc, Encoder::Software),
            (Codec::H264, Encoder::Nvenc),
            (Codec::H264, Encoder::Qsv),
        ] {
            s.codec = codec;
            s.encoder = enc;
            let a = codec_args(&s);
            assert!(!a.iter().any(|x| matches!(x.as_str(), "-crf" | "-cq" | "-global_quality")), "{a:?}");
            assert_eq!(a.iter().filter(|x| *x == "-b:v").count(), 1, "{a:?}");
            assert!(a.contains(&"5000k".to_string()), "{a:?}");
        }
        s.quality = Quality::Recommended;
        assert!(codec_args(&s).contains(&"-global_quality".to_string()));
    }

    /// Every offered codec/container combination with a software encoder exports with a fixed-bitrate
    /// setting: a 1 s file of the set size. The bitrate itself is not measured (black frames stay far
    /// below any target; the arguments are checked in `bitrate_quality_drops_constant_quality_args`).
    #[test]
    fn bitrate_setting_exports_with_every_software_codec() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = sine_project(dir.path(), 0.0);
        let mut s = ExportSettings::from_project(&p);
        (s.width, s.height) = (128, 72);
        s.quality = Quality::Bitrate(800);
        s.include_audio = false;
        s.range = Some((Time::ZERO, Time::from_secs_f64(1.0)));
        for format in [Format::Mp4, Format::Mov, Format::Mkv, Format::WebM] {
            for codec in Codec::for_format(format) {
                (s.format, s.codec) = (format, *codec);
                let out = dir.path().join(format!("{codec:?}.{}", format.extension()));
                let job = build(&p, &s, &no_fonts, &out).unwrap();
                run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap_or_else(|e| panic!("{codec:?} in {format:?}: {e}"));
                let m = cl_media::probe(&out).unwrap();
                assert_eq!((m.kind, m.width, m.height, m.has_audio), (MediaKind::Video, 128, 72, false), "{codec:?} in {format:?}");
                assert!((m.duration.as_secs_f64() - 1.0).abs() < 0.1, "{codec:?} in {format:?}: {:?}", m.duration);
            }
        }
    }

    /// The bundled Windows FFmpeg has no SVT-AV1: the substitute (libaom) must run there,
    /// with quality and with a fixed bitrate including cap.
    #[test]
    fn av1_fallback_encoder_works() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for extra in [&["32"][..], &["32", "-b:v", "800k", "-maxrate", "880k", "-bufsize", "1600k"][..]] {
            let out = dir.path().join("a.mkv");
            let st = cl_media::ffmpeg_command()
                .unwrap()
                .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=128x72:rate=30:duration=0.5"])
                .args(av1_software(false))
                .args(extra)
                .arg(&out)
                .stdin(Stdio::null())
                .status()
                .unwrap();
            assert!(st.success(), "libaom-av1 with {extra:?}");
            let m = cl_media::probe(&out).unwrap();
            assert_eq!((m.video_codec.as_deref(), m.width), (Some("av1"), 128), "{extra:?}");
        }
    }

    #[test]
    fn second_pass_handles_silence_missing_and_loud_input() {
        let log = |i: &str, th: &str| {
            format!("{{\n\t\"input_i\" : \"{i}\",\n\t\"input_tp\" : \"{i}\",\n\t\"input_lra\" : \"3.0\",\n\t\"input_thresh\" : \"{th}\",\n\t\"target_offset\" : \"0.5\"\n}}")
        };
        let normal = second_pass(&log("-20.00", "-30.00"), -14.0).unwrap();
        assert!(normal.starts_with("loudnorm=") && normal.contains("measured_I=-20:"), "{normal}");
        assert_eq!(second_pass(&log("-inf", "-inf"), -14.0).as_deref(), Some("anull"));
        assert_eq!(second_pass("no JSON", -14.0), None);
        assert_eq!(second_pass(&log("-20.00", "-30.00").replace("input_lra", "x"), -14.0), None);
        // +4 LUFS: loudnorm takes measured_I only up to 0 → lower by 6 dB first
        let loud = second_pass(&log("4.00", "-6.00"), -14.0).unwrap();
        assert!(loud.starts_with("volume=-6dB,loudnorm=") && loud.contains("measured_I=-2:") && loud.contains("measured_thresh=-12:"), "{loud}");
    }

    #[test]
    fn very_loud_audio_is_normalized() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = sine_project(dir.path(), 0.0);
        p.timeline.tracks[0].clips[0].volume_db = 30.0;
        let mut s = wav_settings(&p);
        s.loudness = Some(-14.0);
        let out = dir.path().join("very-loud.wav");
        run(&build(&p, &s, &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let l = lufs(&out);
        assert!((l + 14.0).abs() <= 1.0, "{l} LUFS");
    }

    #[test]
    fn subtitles_escape_and_follow_range() {
        let mut p = Project::new("x");
        let mut t = Track::new(TrackKind::Text);
        let txt = |s: &str| ClipContent::Text(TextStyle { text: s.into(), ..Default::default() });
        t.clips.push(Clip::new(txt("<3 A --> B & C\n\ntwo"), Time::from_secs_f64(1.0), Time::from_secs_f64(2.0)));
        t.clips.push(Clip::new(txt("later"), Time::from_secs_f64(5.0), Time::from_secs_f64(1.0)));
        let mut off = Clip::new(txt("disabled"), Time::from_secs_f64(7.0), Time::from_secs_f64(1.0));
        off.disabled = true;
        t.clips.push(off);
        p.timeline.tracks.push(t);
        assert_eq!(
            to_vtt(&p),
            "WEBVTT\n\n1\n00:00:01.000 --> 00:00:03.000\n&lt;3 A -&gt; B &amp; C\ntwo\n\n2\n00:00:05.000 --> 00:00:06.000\nlater\n"
        );
        assert!(to_srt(&p).contains("\n<3 A --> B & C\ntwo\n"));
        // range 2–4 s: first text shortened and moved, second missing
        assert_eq!(
            to_srt_in(&p, Time::from_secs_f64(2.0), Time::from_secs_f64(4.0)),
            "1\n00:00:00,000 --> 00:00:01,000\n<3 A --> B & C\ntwo\n"
        );
    }

    #[test]
    fn srt_and_errors() {
        let mut p = Project::new("x");
        assert!(matches!(
            build(
                &p,
                &ExportSettings::from_project(&p),
                &no_fonts,
                Path::new("x.mp4")
            ),
            Err(ExportError::Empty)
        ));
        let mut t = Track::new(TrackKind::Text);
        t.clips.push(Clip::new(
            ClipContent::Text(TextStyle {
                text: "Hello".into(),
                ..Default::default()
            }),
            Time::from_millis(1500),
            Time::from_millis(2000),
        ));
        p.timeline.tracks.push(t);
        assert_eq!(to_srt(&p), "1\n00:00:01,500 --> 00:00:03,500\nHello\n");
        assert_eq!(to_vtt(&p), "WEBVTT\n\n1\n00:00:01.500 --> 00:00:03.500\nHello\n");
        assert!(subtitles_for(&p, Path::new("a.VTT")).starts_with("WEBVTT"));
    }
    /// Animated image (1 s, stripe runs to the right) as a 4 s image clip over blue video:
    /// once → stands on the last frame at 3.5 s; loop → keeps running. Transparency
    /// stays (background next to it). Previously the export aborted with "Option loop not found".
    #[test]
    fn animated_image_clips_hold_or_loop() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ff = |args: &[&str]| {
            let st = cl_media::ffmpeg_command()
                .unwrap()
                .args(["-v", "error", "-y"])
                .args(args)
                .status()
                .unwrap();
            assert!(st.success(), "{args:?}");
        };
        let p = |n: &str| dir.path().join(n).to_string_lossy().into_owned();
        ff(&["-f", "lavfi", "-i", "color=blue:size=320x320:rate=30:duration=4", "-pix_fmt", "yuv420p", &p("bg.mp4")]);
        let band = "color=red:size=64x64:rate=10:duration=1,format=rgba,geq=r=255:g=0:b=0:a='if(between(X-T*48,0,15),255,0)'";
        ff(&["-f", "lavfi", "-i", band, "-plays", "0", "-f", "apng", &p("loop.png")]);
        ff(&["-f", "lavfi", "-i", band, "-plays", "1", "-f", "apng", &p("once.png")]);
        let pal = "split[a][b];[a]palettegen=reserve_transparent=1[p];[b][p]paletteuse=alpha_threshold=128";
        ff(&["-f", "lavfi", "-i", band, "-vf", pal, "-loop", "-1", &p("once.gif")]);
        // column (0..64) with red element or blue background?
        let col = |f: &cl_media::RgbaFrame, x: u32| {
            let i = ((32 * f.width + x) * 4) as usize;
            let px = &f.data[i..i + 3];
            if px[0] > 180 && px[2] < 90 {
                'r'
            } else if px[2] > 180 && px[0] < 90 {
                'b'
            } else {
                '?'
            }
        };
        for (file, looping) in [("once.png", false), ("once.gif", false), ("loop.png", true)] {
            let bg = cl_media::probe(Path::new(&p("bg.mp4"))).unwrap();
            let el = cl_media::probe(Path::new(&p(file))).unwrap();
            assert_eq!(el.kind, MediaKind::Image, "{file}");
            let mut pr = Project::new("Moving picture");
            pr.settings.width = 320;
            pr.settings.height = 320;
            let mut v = Track::new(TrackKind::Video);
            v.clips.push(Clip::new(
                ClipContent::Media { media: bg.id, kind: MediaKind::Video },
                Time::ZERO,
                Time::from_secs_f64(4.0),
            ));
            let mut o = Track::new(TrackKind::Video);
            o.clips.push(Clip::new(
                ClipContent::Media { media: el.id, kind: MediaKind::Image },
                Time::ZERO,
                Time::from_secs_f64(4.0),
            ));
            pr.media = vec![bg, el];
            pr.timeline.tracks = vec![v, o];
            let out = dir.path().join(format!("{file}.mp4"));
            let s = ExportSettings::from_project(&pr);
            run(&build(&pr, &s, &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |_| {})
                .unwrap_or_else(|e| panic!("{file}: {e}"));
            assert!((cl_media::probe(&out).unwrap().duration.as_secs_f64() - 4.0).abs() < 0.15);
            let at = |t: f64| cl_media::decode_frame(&out, Time::from_secs_f64(t), 64, 64).unwrap();
            let (f30, f35) = (at(3.0), at(3.5));
            if looping {
                // 3.0 s = start of the third round (stripe left), 3.5 s = middle
                assert_eq!((col(&f30, 8), col(&f35, 8), col(&f35, 32), col(&f35, 55)), ('r', 'b', 'r', 'b'), "{file}");
            } else {
                // last frame (stripe at 43..58) stands, background on the left
                for f in [&f30, &f35] {
                    assert_eq!((col(f, 8), col(f, 32), col(f, 50)), ('b', 'b', 'r'), "{file}");
                }
            }
        }
    }

    /// Split of `codec_args` into picture/audio/container: arguments as before (including order).
    #[test]
    fn codec_args_unchanged_by_split() {
        let p = Project::new("C");
        let s = |f: Format, c: Codec, q: Quality, audio: bool, transparent: bool| {
            let mut s = ExportSettings::from_project(&p);
            (s.format, s.codec, s.quality, s.include_audio, s.transparent) = (f, c, q, audio, transparent);
            codec_args(&s).join(" ")
        };
        let r = "-r 30/1 -color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709";
        assert_eq!(s(Format::Mp4, Codec::H264, Quality::Recommended, true, false), format!("-c:v libx264 -preset medium -crf 20 {r} -c:a aac -b:a 256k -movflags +faststart"));
        assert_eq!(s(Format::Mov, Codec::Hevc, Quality::Higher, true, false), format!("-c:v libx265 -preset medium -tag:v hvc1 -crf 19 {r} -c:a aac -b:a 256k -movflags +faststart"));
        assert_eq!(s(Format::Mkv, Codec::H264, Quality::Bitrate(4000), false, false), format!("-c:v libx264 -preset medium -b:v 4000k -maxrate 4400k -bufsize 8000k {r}"));
        assert_eq!(s(Format::WebM, Codec::Vp9, Quality::Lower, true, true), format!("-c:v libvpx-vp9 -b:v 0 -row-mt 1 -crf 38 -pix_fmt yuva420p -auto-alt-ref 0 {r} -c:a libopus -b:a 192k"));
        assert_eq!(s(Format::Mov, Codec::ProRes, Quality::Recommended, true, false), format!("-c:v prores_ks -profile:v 3 -pix_fmt yuv422p10le {r} -c:a pcm_s16le -movflags +faststart"));
        assert_eq!(s(Format::Gif, Codec::H264, Quality::Recommended, true, false), "-loop 0");
        assert_eq!(s(Format::M4a, Codec::H264, Quality::Recommended, true, false), "-c:a aac -b:a 256k");
    }

    /// The reported export (26 min, 1440p60, 60 Mbit/s, about 11.7 GB) is written without
    /// `+faststart` (no rewrite of the whole file after the bar is full); small ones keep it.
    #[test]
    fn faststart_only_below_the_size_limit() {
        let mut s = ExportSettings::from_project(&Project::new("C"));
        (s.width, s.height, s.fps, s.quality) = (2560, 1440, Rational::new(60, 1), Quality::Bitrate(60_000));
        let has = |s: &ExportSettings, mins: f64| codec_args_for(s, Time::from_secs_f64(mins * 60.0)).iter().any(|a| a == "+faststart");
        assert!(!has(&s, 26.0));
        assert!(has(&s, 8.0), "about 3.6 GB keeps it");
        let a = codec_args_for(&s, Time::from_secs_f64(26.0 * 60.0)).join(" ");
        assert!(a.ends_with("-c:a aac -b:a 256k"), "{a}");
        // constant quality: by the estimate (1080p30 Recommended ≈ 23 Mbit/s)
        let mut c = ExportSettings::from_project(&Project::new("C"));
        (c.width, c.height, c.fps) = (1920, 1080, Rational::new(30, 1));
        assert!(has(&c, 10.0) && !has(&c, 30.0));
        // small exports: exactly the arguments as before
        assert_eq!(codec_args_for(&c, Time::from_secs_f64(60.0)), codec_args(&c));
    }

    /// Small project: one pass with exactly the call of `build_single` (no sections).
    #[test]
    fn small_project_builds_one_pass_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        std::fs::write(&path, b"x").unwrap();
        let m = MediaRef { id: MediaId::new(), path, kind: MediaKind::Audio, duration: Time::from_secs_f64(60.0), width: 0, height: 0, fps: None, has_audio: true, audio_streams: 1, video_codec: None, audio_codec: None, has_alpha: false };
        let mut p = Project::new("K");
        p.media.push(m.clone());
        let mut t = Track::new(TrackKind::Audio);
        for i in 0..20 {
            t.clips.push(Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Audio }, Time::from_secs_f64(i as f64), Time::from_secs_f64(1.0)));
        }
        p.timeline.tracks.push(t);
        let mut s = ExportSettings::from_project(&p);
        s.format = Format::Wav;
        let out = dir.path().join("o.wav");
        let job = build(&p, &s, &|_| None, &out).unwrap();
        assert_eq!(job.sections(), 0);
        let single = build_single(&in_edit_ranges(&p), &s, &|_| None, &out, Time::ZERO, p.duration()).unwrap();
        assert_eq!(job.args, single.args);
        let g = |j: &Job| std::fs::read_to_string(j.workdir.path().join("graph.txt")).unwrap();
        assert_eq!(g(&job), g(&single));
        assert!(g(&job).contains("alimiter"), "limiter in pass");
    }

    /// Dense cutting in the preview window (300 clips of 0.1 s in 20 s, long paths): clips of one
    /// file share inputs, the command line stays small; with 300 different files
    /// there is a clear message instead of a silent failed start.
    #[test]
    fn dense_preview_window_stays_below_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("x".repeat(120)).join("y".repeat(60));
        std::fs::create_dir_all(&deep).unwrap();
        let media = |n: usize| {
            let path = deep.join(format!("file_{n}.wav"));
            std::fs::write(&path, b"x").unwrap();
            // mark as readable: the background check would otherwise report the dummy as unreadable in the
            // middle of building and its clips would drop out from then on (test was flaky)
            let meta = std::fs::metadata(&path).unwrap();
            READABLE.lock().unwrap().get_or_insert_with(Default::default).insert((path.clone(), meta.len(), meta.modified().ok()), Some(true));
            MediaRef { id: MediaId::new(), path, kind: MediaKind::Audio, duration: Time::from_secs_f64(600.0), width: 0, height: 0, fps: None, has_audio: true, audio_streams: 2, video_codec: None, audio_codec: None, has_alpha: false }
        };
        let dense = |files: usize| {
            let ms: Vec<MediaRef> = (0..files).map(media).collect();
            let mut p = Project::new("Dicht");
            p.media.extend(ms.iter().cloned());
            let mut t = Track::new(TrackKind::Audio);
            for i in 0..300 {
                let m = &ms[i % files]; // 300 clips of 0.1 s, 200 of them in the 20 s window
                let mut c = Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Audio }, Time::from_secs_f64(i as f64 * 0.1), Time::from_secs_f64(0.1));
                c.source_in = Time::from_secs_f64(30.0 + i as f64 * 0.37);
                c.audio_stream = Some((i % 2) as u32);
                t.clips.push(c);
            }
            p.timeline.tracks.push(t);
            p
        };
        let p = dense(1);
        let (inputs, graph, _) = audio_window_graph(&p, Time::ZERO, Time::from_secs_f64(20.0)).unwrap();
        let n = inputs.iter().filter(|a| *a == "-i").count();
        assert!(n <= 4, "{n} inputs");
        assert!(sections::cmd_len(&inputs) < sections::MAX_CMD);
        let g = graph.join(";\n");
        assert!(g.contains(":a:1]asplit") && g.contains(":a]asplit"), "audio stream per clip also with shared inputs");
        assert_eq!(g.matches("atrim=start=").count(), 200, "200 clips in window");
        // many different files: understandable error with time
        let e = audio_window_graph(&dense(300), Time::ZERO, Time::from_secs_f64(20.0)).unwrap_err();
        assert!(matches!(e, ExportError::TooManyClips(_)), "{e}");
    }

    #[test]
    fn shared_inputs_group_nearby_ranges_of_one_file() {
        // file 0: 10–11, 12–13 (near), 100–101 (far); file 1: 10–11
        let r = [(0, 10.0, 11.0), (1, 10.0, 11.0), (0, 100.0, 101.0), (0, 12.0, 13.0)];
        let (of, groups) = graph::share_inputs(&r, 10.0);
        assert_eq!(groups.len(), 3);
        assert_eq!(of[0], of[3]);
        assert_ne!(of[0], of[2]);
        assert_eq!(groups[of[0]], (0, 10.0, 13.0));
    }

    /// Play deep in a long clip: the audio input jumps close to the window instead of reading the
    /// file from the clip start (first sound took 10 s and more, the picture started without it).
    #[test]
    fn audio_window_reads_a_long_clip_from_close_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.wav");
        // a readable WAV (0.1 s of silence): the preview's readability check in the background
        // would otherwise drop the clip from later windows
        let data = 48000 * 4 / 10u32;
        let mut wav = Vec::new();
        for part in [&b"RIFF"[..], &(36 + data).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes(), &2u16.to_le_bytes()] {
            wav.extend_from_slice(part);
        }
        for part in [&48000u32.to_le_bytes()[..], &(48000u32 * 4).to_le_bytes(), &4u16.to_le_bytes(), &16u16.to_le_bytes(), b"data", &data.to_le_bytes()] {
            wav.extend_from_slice(part);
        }
        wav.resize(wav.len() + data as usize, 0);
        std::fs::write(&path, wav).unwrap();
        let s = Time::from_secs_f64;
        let m = MediaRef { id: MediaId::new(), path, kind: MediaKind::Audio, duration: s(1200.0), width: 0, height: 0, fps: None, has_audio: true, audio_streams: 1, video_codec: None, audio_codec: None, has_alpha: false };
        let mut p = Project::new("T");
        let mut c = Clip::new(ClipContent::Media { media: m.id, kind: m.kind }, s(100.0), s(1000.0));
        c.source_in = s(50.0);
        let mut t = Track::new(TrackKind::Audio);
        t.clips.push(c);
        p.timeline.tracks.push(t);
        p.media.push(m);
        let ss = |p: &Project| {
            let (inputs, _, _) = audio_window_graph(p, s(900.5), s(906.5)).unwrap();
            inputs[inputs.iter().position(|a| a == "-ss").unwrap_or_else(|| panic!("{inputs:?}")) + 1].parse::<f64>().unwrap()
        };
        // 800.5 s into the clip: 799 s skipped, source 50 + 799
        assert_eq!(ss(&p), 849.0);
        // processing jumps too, with a lead-in in which its filters settle: compressor 8 s
        p.timeline.tracks[0].clips[0].audio.compress = 0.6;
        assert_eq!(ss(&p), 50.0 + 792.0);
        // reverb: at least its impulse response before the window
        p.timeline.tracks[0].clips[0].audio = AudioFx { reverb: 0.5, reverb_size: 1.0, reverb_predelay: 40.0, ..Default::default() };
        let tail = cl_fx::audio::reverb_tail(&p.timeline.tracks[0].clips[0].audio);
        assert!(tail > 2.0 && ss(&p) <= 50.0 + 800.5 - tail - 0.04 && ss(&p) > 50.0 + 800.5 - tail - 3.0, "{tail} {}", ss(&p));
        // a pitch shift cannot be bounded: still from the clip start, likewise a speed change
        p.timeline.tracks[0].clips[0].audio = AudioFx { voice: Some("deep".into()), ..Default::default() };
        assert_eq!(ss(&p), 50.0);
        p.timeline.tracks[0].clips[0].audio = AudioFx::default();
        p.timeline.tracks[0].clips[0].speed = 2.0;
        assert_eq!(ss(&p), 50.0);
    }

    /// A color change inside a ligature („fi“ as one glyph) starts no piece of its own: that piece
    /// would be drawn at the glyph's start, over the first letter. Changes at cluster starts stay.
    #[test]
    fn colored_pieces_start_only_at_glyph_clusters() {
        let (r, b) = (Some([255, 0, 0, 255]), Some([0, 0, 255, 255]));
        // "ofice": `fi` one cluster at byte 1
        let starts = [(0, 0.0), (1, 10.0), (3, 20.0), (4, 30.0), (5, 40.0)];
        let mut runs = vec![(0, None), (1, r), (2, None), (3, b)];
        graph::runs_on_clusters(&mut runs, &starts);
        assert_eq!(runs, [(0, None), (1, r), (3, b)]);
        // the change inside merges with the piece before it into one
        let mut runs = vec![(0, r), (2, None), (3, r)];
        graph::runs_on_clusters(&mut runs, &starts);
        assert_eq!(runs, [(0, r)]);
        // the first piece always stays, also after leading spaces
        let mut runs = vec![(2, r)];
        graph::runs_on_clusters(&mut runs, &starts);
        assert_eq!(runs, [(2, r)]);

        // a bundled font that shapes „fi“ as one glyph: the `i` has no place of its own
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../cl-app/assets/fonts");
        let lig = std::fs::read_dir(&dir).unwrap().flatten().find_map(|e| {
            let data = std::fs::read(e.path()).ok()?;
            let starts = cl_fonts::char_starts(&data, 0, 48.0, "fi")?;
            (!starts.iter().any(|s| s.0 == 1)).then_some(starts)
        });
        if let Some(starts) = lig {
            let mut runs = vec![(0, r), (1, None)];
            graph::runs_on_clusters(&mut runs, &starts);
            assert_eq!(runs, [(0, r)]);
        } else {
            eprintln!("no bundled font with an fi ligature");
        }
    }

    #[test]
    fn lead_skip_only_for_plain_long_clips() {
        let s = Time::from_secs_f64;
        let mut c = Clip::new(ClipContent::Text(TextStyle::default()), s(10.0), s(100.0));
        assert_eq!(graph::lead_skip(&c, s(11.5)), 0.0, "too close to the start");
        assert_eq!(graph::lead_skip(&c, s(40.7)), 29.0, "whole seconds, ≥ 1 s lead-in");
        c.speed = 2.0;
        assert_eq!(graph::lead_skip(&c, s(40.7)), 0.0, "Speed");
        c.speed = 1.0;
        c.fx.reverse = true;
        assert_eq!(graph::lead_skip(&c, s(40.7)), 0.0, "reversed");
    }

    /// Sound: lead-in per audio chain; picture-only effects don't stop the jump, speed does
    #[test]
    fn audio_skip_lead_follows_the_chain() {
        let s = Time::from_secs_f64;
        let lead = |a: AudioFx| graph::audio_lead(&a);
        assert_eq!(lead(AudioFx::default()), Some(1.0));
        assert_eq!(lead(AudioFx { bass: 6.0, treble: -3.0, rumble: true, hum: true, ..Default::default() }), Some(1.0), "filters without long memory");
        assert_eq!(lead(AudioFx { filter: Some("stadium".into()), ..Default::default() }), Some(1.0), "echo ≤ 0.3 s");
        for a in [
            AudioFx { compress: 0.5, ..Default::default() },
            AudioFx { denoise: 0.5, ..Default::default() },
            AudioFx { voice_isolate: true, ..Default::default() },
            AudioFx { declick: true, ..Default::default() },
            AudioFx { filter: Some("podcast".into()), ..Default::default() },
        ] {
            assert_eq!(lead(a.clone()), Some(8.0), "{a:?}");
        }
        // loudness normalization follows the whole clip before the window: no jump
        assert_eq!(lead(AudioFx { normalize: true, ..Default::default() }), None);
        let room = AudioFx { reverb: 0.5, reverb_size: 1.0, reverb_predelay: 40.0, ..Default::default() };
        let tail = cl_fx::audio::reverb_tail(&room);
        assert!((lead(room).unwrap() - (tail + 0.04 + 1.0)).abs() < 1e-9);
        for v in ["robot", "vibrato", "chipmunk"] {
            assert_eq!(lead(AudioFx { voice: Some(v.into()), ..Default::default() }), None, "{v}");
        }
        let mut c = Clip::new(ClipContent::Media { media: MediaId::new(), kind: MediaKind::Video }, s(10.0), s(100.0));
        c.audio.compress = 0.5;
        assert_eq!(graph::audio_skip(&c, s(40.7), true), 22.0, "8 s lead-in, whole seconds");
        assert_eq!(graph::audio_skip(&c, s(18.5), true), 0.0, "too close to the start");
        assert_eq!(graph::audio_skip(&c, s(40.7), false), 0.0, "export: processed clips from their start");
        c.audio = AudioFx::default();
        c.fx.person = Some(PersonFx::Outline { color: [255, 255, 255], width: 8.0, transparent: false });
        assert_eq!(graph::audio_skip(&c, s(40.7), false), 29.0, "picture-only effect");
        assert_eq!(graph::lead_skip(&c, s(40.7)), 0.0, "the picture keeps its rule");
        c.speed = 2.0;
        assert_eq!(graph::audio_skip(&c, s(40.7), true), 0.0, "speed");
    }

    /// Picture jump hits source and project frames and whole µs.
    #[test]
    fn video_skip_lands_on_source_and_project_frames() {
        let s = Time::from_secs_f64;
        let c = Clip::new(ClipContent::Text(TextStyle::default()), s(10.0), s(100.0));
        let r = Rational::new;
        let at = |src, prj, t| graph::video_skip(&c, src, prj, s(t));
        assert_eq!(at(Some(r(30, 1)), r(30, 1), 40.7), 29.0);
        assert_eq!(at(Some(r(60000, 2000)), r(30000, 1001), 40.7), 0.0, "Raster 50,05 s");
        assert_eq!(at(Some(r(60, 1)), r(30000, 1001), 71.0), 50.05);
        assert_eq!(at(Some(r(24000, 1001)), r(30000, 1001), 40.7), 28.5285, "57 × 0,5005 s");
        assert_eq!(at(None, r(30, 1), 40.7), 0.0, "Quellrate unbekannt");
    }

    /// Space check: the finished file needs as much again as the sections – on
    /// the same drive double (1 h ProRes 1080p30 ≈ 100 GB: 110 GB free is not enough).
    #[test]
    fn space_check_counts_the_finished_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = ExportSettings::from_project(&Project::new("p"));
        (s.width, s.height, s.fps, s.format, s.codec) = (1920, 1080, Rational::new(30, 1), Format::Mov, Codec::ProRes);
        let need = scratch_bytes(&s, 3600.0);
        assert!((95..115).contains(&(need >> 30)), "{} GB", need >> 30);
        let work = dir.path().join("work");
        assert_eq!(space_needs(need, &work, &dir.path().join("target.mov")), vec![(work.clone(), 2 * need)]);
        #[cfg(windows)]
        {
            let other = if dir.path().to_string_lossy().starts_with(['Z', 'z']) { "Y:/x/ziel.mov" } else { "Z:/x/ziel.mov" };
            assert_eq!(space_needs(need, &work, Path::new(other)), vec![(work, need), (PathBuf::from(&other[..4]), need)]);
        }
    }

    /// Effects that assign their own timestamps or count frames compute from the clip start;
    /// expressions with `t` (timestamps stay clip time) may jump.
    #[test]
    fn effects_with_own_time_start_at_the_clip() {
        let has = |id: &str| graph::fx_has_memory(&ClipFx { effects: vec![FxRef::new(id)], ..Default::default() });
        for id in ["motion-blur", "echo", "grain", "vhs", "glitch"] {
            assert!(has(id), "{id}");
        }
        for id in ["zoom-pulse", "shake", "rainbow", "strobe", "flash", "old-film", "sepia"] {
            assert_eq!(has(id), id == "old-film", "{id}");
        }
        assert!(graph::counts_frames("[a]hue=h='n*3'[b]") && graph::counts_frames("geq=lum='N+p(X,Y)'"));
        assert!(!graph::counts_frames("[u1n]eq=brightness='sin(t*3)':eval=frame,noise_x[o]"));
    }

    /// Broken file: the preview leaves it out and reports it once.
    #[test]
    fn unreadable_audio_is_left_out_and_reported_once() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("broken_c2.wav");
        std::fs::write(&bad, b"no sound").unwrap();
        assert!(!audio_readable(&bad, true));
        assert!(!audio_readable(&bad, false), "result remembered");
        let w: Vec<String> = take_audio_warnings().into_iter().filter(|w| w.contains("broken_c2.wav")).collect();
        assert_eq!(w.len(), 1, "{w:?}");
    }

    /// Shader transition crossed by a section boundary (boundary at 1.5 s, window
    /// 1.2–1.8 s): both sections compute their pre-pass, the result is frame-identical to the
    /// single pass (without GPU: the fallback, equally identical).
    #[test]
    fn shader_transition_across_section_boundary() {
        if !cl_media::test_tools() {
            return;
        }
        shader_pack();
        let dir = tempfile::tempdir().unwrap();
        let mut p = shader_project(dir.path(), "t.shader/wipe", false);
        // second track with short clips: forces section boundaries every 0.5 s
        let c = color_video(dir.path(), "c.mp4", "green", 1.0, "320x180");
        let mut t = Track::new(TrackKind::Video);
        for i in 0..6 {
            let mut k = Clip::new(ClipContent::Media { media: c.id, kind: MediaKind::Video }, Time::from_secs_f64(0.5 * i as f64), Time::from_secs_f64(0.5));
            k.transform.scale = 0.2;
            k.transform.x = -100.0;
            t.clips.push(k);
        }
        p.media.push(c);
        p.timeline.tracks.push(t);
        let mut s = ExportSettings::from_project(&p);
        (s.format, s.codec) = (Format::Mov, Codec::ProRes);
        let (one, cut) = (dir.path().join("four.mov"), dir.path().join("parts.mov"));
        let job = build(&p, &s, &no_fonts, &one).unwrap();
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let job = build_limited(&p, &s, &no_fonts, &cut, 3).unwrap();
        let bounds: Vec<f64> = job.sections.iter().map(|x| x.from.as_secs_f64()).collect();
        assert!(bounds.iter().any(|b| *b > 1.2 && *b < 1.8), "boundary in the transition: {bounds:?}");
        assert!(job.sections.iter().filter(|x| !x.passes.is_empty()).count() >= 2, "lead-in in both sections");
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        for n in 0..90 {
            let d = mean_diff(&frame_n(&one, n).data, &frame_n(&cut, n).data);
            assert!(d < 0.05, "frame {n}: deviation {d}");
        }
        if cl_gpu::gpu().is_none() {
            eprintln!("no GPU: shader use in sections not checked");
        } else {
            let used = job.sections.iter().filter(|x| std::fs::read_to_string(job.workdir.path().join(&x.graph)).unwrap().contains("movie=shader_")).count();
            assert!(used >= 2, "shader instead of fallback in both sections: {used}");
        }
    }

    /// Audio start of the preview: if everything is within the ranges, the project is not copied.
    #[test]
    fn edit_ranges_copy_only_when_needed() {
        let mut p = Project::new("x");
        let mut t = Track::new(TrackKind::Audio);
        let mut c = Clip::new(ClipContent::Text(Default::default()), Time::ZERO, Time::from_secs_f64(1.0));
        c.volume_db = 6.0;
        t.clips.push(c);
        p.timeline.tracks.push(t);
        assert!(matches!(in_edit_ranges(&p), std::borrow::Cow::Borrowed(_)));
        p.timeline.tracks[0].clips[0].volume_db = 1000.0;
        let q = in_edit_ranges(&p);
        assert!(matches!(q, std::borrow::Cow::Owned(_)));
        assert_eq!(q.timeline.tracks[0].clips[0].volume_db, 20.0);
        // likewise the track volume (review finding: only the edit op clamped it)
        p.timeline.tracks[0].clips[0].volume_db = 6.0;
        p.timeline.tracks[0].volume_db = 1000.0;
        let q = in_edit_ranges(&p);
        assert!(matches!(q, std::borrow::Cow::Owned(_)));
        assert_eq!(q.timeline.tracks[0].volume_db, 12.0);
    }

    /// Only "driver too old" counts – no card, missing library or other errors don't.
    #[test]
    fn only_an_outdated_driver_counts() {
        assert!(driver_too_old("[h264_nvenc @ 0x1] Driver does not support the required nvenc API version. Required: 13.0 Found: 12.1"));
        assert!(driver_too_old("[h264_nvenc @ 0x1] The minimum required Nvidia driver for nvenc is 570.0 or newer"));
        assert!(!driver_too_old("[h264_nvenc @ 0x1] No capable devices found"));
        assert!(!driver_too_old("[h264_nvenc @ 0x1] Cannot load nvEncodeAPI64.dll"));
        assert!(!driver_too_old("[h264_amf @ 0x1] DLL amfrt64.dll failed to open"));
        assert!(!driver_too_old("[h264_qsv @ 0x1] Error creating a MFX session: -9"));
        assert!(!driver_too_old(""));
    }

    /// Hint only if NVENC fails because of the driver and no other hardware path exists.
    #[test]
    fn driver_hint_only_without_other_hardware() {
        use Encoder::*;
        let cases: [(bool, &[Encoder], bool); 10] = [
            (true, &[Software], true),
            (true, &[], true),
            (true, &[Software, Qsv], false),
            (true, &[Software, Amf], false),
            (true, &[Software, Mf], false),
            (true, &[Software, Nvenc], false),
            (true, &[Software, Qsv, Amf, Mf], false),
            (false, &[Software], false),
            (false, &[], false),
            (false, &[Software, Qsv], false),
        ];
        for (old, found, want) in cases {
            assert_eq!(driver_hint(old, found), want, "{old} {found:?}");
        }
    }

    /// Automatically NVENC → QSV → AMF → Media Foundation → software; a chosen path first, if it is
    /// missing here, automatic applies.
    #[test]
    fn encoder_chain_follows_setting_and_falls_back_to_auto() {
        use Encoder::*;
        let all = [Software, Mf, Amf, Qsv, Nvenc, VideoToolbox];
        assert_eq!(encoder_chain(&all, "auto"), [Nvenc, Qsv, Amf, Mf, VideoToolbox, Software]);
        assert_eq!(encoder_chain(&[Software, VideoToolbox], "auto"), [VideoToolbox, Software]);
        assert_eq!(encoder_chain(&[Software, Mf], "auto"), [Mf, Software]);
        assert_eq!(encoder_chain(&[Software, Mf, Nvenc], ""), [Nvenc, Mf, Software]);
        assert_eq!(encoder_chain(&[], "auto"), [Software]);
        assert_eq!(encoder_chain(&all, "mf"), [Mf, Software]);
        assert_eq!(encoder_chain(&all, "software"), [Software]);
        assert_eq!(encoder_chain(&[], "software"), [Software]);
        // chosen path missing (other computer, driver gone) or unknown: automatic
        assert_eq!(encoder_chain(&[Software, Mf], "nvenc"), [Mf, Software]);
        assert_eq!(encoder_chain(&[Software, Qsv], "quatsch"), [Qsv, Software]);
        for e in Encoder::AUTO {
            assert_eq!(encoder_chain(&all, e.id())[0], e);
        }
    }

    /// Every encoder of a delivered picture gets the BT.709 limited tags (hardware that does not
    /// write them itself also the bitstream filter); the graph converts with the same matrix.
    #[test]
    fn color_args_everywhere() {
        let p = Project::new("c");
        let tags = ["-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"];
        let encs = [Encoder::Software, Encoder::Nvenc, Encoder::Qsv, Encoder::Amf, Encoder::Mf, Encoder::VideoToolbox];
        for format in [Format::Mp4, Format::Mov, Format::Mkv, Format::WebM] {
            for &codec in Codec::for_format(format) {
                for (encoder, transparent) in encs.iter().flat_map(|e| [(*e, false), (*e, true)]) {
                    let s = ExportSettings { format, codec, encoder, transparent, ..ExportSettings::from_project(&p) };
                    let a = video_args(&s);
                    assert!(a.windows(tags.len()).any(|w| w == tags), "{s:?}: {a:?}");
                    let bsf = a.iter().position(|x| x == "-bsf:v").map(|i| a[i + 1].clone());
                    let needs = matches!(codec, Codec::H264 | Codec::Hevc) && matches!(encoder, Encoder::Qsv | Encoder::Amf | Encoder::Mf | Encoder::VideoToolbox)
                        && !(encoder == Encoder::Amf && codec == Codec::Hevc);
                    assert_eq!(bsf.is_some(), needs, "{s:?}: {a:?}");
                    if let Some(b) = bsf {
                        assert!(b.starts_with(if codec == Codec::H264 { "h264_metadata=" } else { "hevc_metadata=" }) && b.ends_with(":matrix_coefficients=1"), "{b}");
                    }
                    assert!(to_yuv(&s).starts_with("scale=out_color_matrix=bt709:out_range=tv,format=") && to_yuv(&s).ends_with(BT709_FRAMES));
                }
            }
        }
        // GIF and audio-only: no colour tags
        for format in [Format::Gif, Format::Wav, Format::M4a] {
            let s = ExportSettings { format, ..ExportSettings::from_project(&p) };
            assert!(!codec_args(&s).iter().any(|x| x == "-colorspace"), "{format:?}");
        }
    }

    /// Media Foundation: nv12, forced hardware, GOP 250, bitrate by quality; a custom
    /// bitrate replaces it; other codecs not via this path.
    #[test]
    fn media_foundation_args() {
        let mut s = ExportSettings::from_project(&Project::new("mf"));
        (s.width, s.height, s.fps, s.format, s.encoder, s.include_audio) = (1920, 1080, Rational::new(60, 1), Format::Mp4, Encoder::Mf, false);
        let args = |s: &ExportSettings| codec_args(s).join(" ");
        s.codec = Codec::H264;
        s.quality = Quality::Recommended;
        assert_eq!(
            args(&s),
            "-c:v h264_mf -pix_fmt nv12 -hw_encoding 1 -g 250 -b:v 9953k -r 60/1 -color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709 -bsf:v h264_metadata=video_full_range_flag=0:colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1 -movflags +faststart"
        );
        s.quality = Quality::Lower;
        assert!(args(&s).contains("-b:v 6221k"), "{}", args(&s));
        s.quality = Quality::Higher;
        assert!(args(&s).contains("-b:v 14930k"), "{}", args(&s));
        s.codec = Codec::Hevc;
        s.quality = Quality::Recommended;
        assert!(args(&s).starts_with("-c:v hevc_mf -pix_fmt nv12 -hw_encoding 1 -g 250 -b:v 6967k "), "{}", args(&s));
        s.quality = Quality::Bitrate(8000);
        let a = codec_args(&s);
        assert_eq!(a.iter().filter(|x| *x == "-b:v").count(), 1, "{a:?}");
        assert!(args(&s).contains("-b:v 8000k -maxrate 8800k"), "{}", args(&s));
        // small output: never below 500 kbit/s
        (s.width, s.height, s.fps, s.quality) = (128, 72, Rational::new(30, 1), Quality::Lower);
        assert!(args(&s).contains("-b:v 500k"), "{}", args(&s));
        s.quality = Quality::Recommended;
        for (format, codec) in [(Format::Mp4, Codec::Av1), (Format::WebM, Codec::Vp9), (Format::Mov, Codec::ProRes)] {
            (s.format, s.codec) = (format, codec);
            assert!(!args(&s).contains("_mf"), "{codec:?}: {}", args(&s));
        }
        (s.format, s.codec) = (Format::Gif, Codec::H264);
        assert!(!args(&s).contains("_mf"));
    }

    /// VideoToolbox (macOS): bitrate by quality like Media Foundation, `hvc1` for HEVC, colour tags
    /// in the bitstream; a custom bitrate replaces it.
    #[test]
    fn videotoolbox_args() {
        let mut s = ExportSettings::from_project(&Project::new("vt"));
        (s.width, s.height, s.fps, s.format, s.encoder, s.include_audio) = (1920, 1080, Rational::new(60, 1), Format::Mp4, Encoder::VideoToolbox, false);
        let args = |s: &ExportSettings| codec_args(s).join(" ");
        (s.codec, s.quality) = (Codec::H264, Quality::Recommended);
        assert_eq!(
            args(&s),
            "-c:v h264_videotoolbox -g 250 -b:v 9953k -r 60/1 -color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709 -bsf:v h264_metadata=video_full_range_flag=0:colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1 -movflags +faststart"
        );
        s.codec = Codec::Hevc;
        assert!(args(&s).starts_with("-c:v hevc_videotoolbox -tag:v hvc1 -g 250 -b:v 6967k -r 60/1 "), "{}", args(&s));
        assert!(args(&s).contains("-bsf:v hevc_metadata=video_full_range_flag=0:"), "{}", args(&s));
        s.quality = Quality::Bitrate(8000);
        let a = codec_args(&s);
        assert_eq!(a.iter().filter(|x| *x == "-b:v").count(), 1, "{a:?}");
        assert!(args(&s).contains("-b:v 8000k -maxrate 8800k"), "{}", args(&s));
        // sections are not joined by copying (unverified), and other codecs stay in software
        assert!(copy_unproven(&s));
        (s.format, s.codec) = (Format::WebM, Codec::Vp9);
        assert!(!args(&s).contains("videotoolbox"), "{}", args(&s));
        assert_eq!(Encoder::VideoToolbox.id(), "videotoolbox");
    }

    #[test]
    fn export_preselects_software_unless_a_way_is_chosen() {
        let found = [Encoder::Software, Encoder::Nvenc, Encoder::Mf];
        assert_eq!(export_default(&found, "auto"), Encoder::Software);
        assert_eq!(export_default(&found, ""), Encoder::Software);
        assert_eq!(export_default(&found, Encoder::Nvenc.id()), Encoder::Nvenc);
        assert_eq!(export_default(&found, Encoder::Mf.id()), Encoder::Mf);
        assert_eq!(export_default(&found, Encoder::Qsv.id()), Encoder::Software, "chosen path missing here");
        assert_eq!(export_default(&found, Encoder::Software.id()), Encoder::Software);
    }

    #[test]
    fn target_bitrate_and_resolution() {
        // 10 MB in 60 s: 1333 kbit/s total, 95 % of it minus 256 kbit/s audio
        assert_eq!(target_kbps(10, 60.0, 256), 1010);
        // very tight: never below 50 kbit/s
        assert_eq!(target_kbps(1, 600.0, 64), 50);
        // 1080p30 needs 0.03 bits per pixel = 1866 kbit/s
        assert_eq!(target_edge(1900, (1920, 1080), 30.0), None);
        assert_eq!(target_edge(1800, (1920, 1080), 30.0), Some((720, true)));
        assert_eq!(target_edge(500, (1920, 1080), 30.0), Some((540, true)));
        assert_eq!(target_edge(250, (1920, 1080), 30.0), Some((360, true)));
        assert_eq!(target_edge(100, (1920, 1080), 30.0), Some((360, false)));
        // portrait: the shorter edge counts; 4K becomes 1440p (2560×1440×30 needs 3318), else 1080p
        assert_eq!(target_edge(1800, (1080, 1920), 30.0), Some((720, true)));
        assert_eq!(target_edge(3500, (3840, 2160), 30.0), Some((1440, true)));
        assert_eq!(target_edge(3500, (2160, 3840), 30.0), Some((1440, true)));
        assert_eq!(target_edge(3000, (3840, 2160), 30.0), Some((1080, true)));
        // 1440p itself steps to 1080p
        assert_eq!(target_edge(3000, (2560, 1440), 30.0), Some((1080, true)));
        // already small: never larger, at most 360p
        assert_eq!(target_edge(10, (320, 180), 30.0), Some((180, false)));
        assert_eq!(target_edge(10, (640, 480), 30.0), Some((360, false)));

        let mut s = ExportSettings::from_project(&Project::new("z"));
        (s.width, s.height, s.fps, s.encoder) = (1920, 1080, Rational::new(30, 1), Encoder::Nvenc);
        // without target size unchanged
        assert_eq!(s.for_target(60.0, true), s);
        s.target_mb = Some(25);
        let t = s.for_target(60.0, true);
        // 25 MB / 60 s: 3333 kbit/s, audio 256 → picture 2910 kbit/s, enough for 1080p, software
        assert_eq!((t.quality, t.width, t.height, t.encoder), (Quality::Bitrate(2910), 1920, 1080, Encoder::Software));
        // 25 MB / 150 s: picture 1010 kbit/s → 720p (1280×720 needs 829)
        let t = s.for_target(150.0, true);
        assert_eq!((t.width, t.height), (1280, 720), "{:?}", t.quality);
        // audio at most a quarter of the total rate, at least 64 kbit/s; WebM (Opus) likewise
        s.target_mb = Some(10);
        let t = s.for_target(600.0, true);
        assert_eq!((t.audio_bitrate(), t.width), (64, 640), "{:?}", t.quality);
        s.format = Format::WebM;
        s.codec = Codec::Vp9;
        assert_eq!(s.for_target(600.0, true).audio_bitrate(), 64);
        assert_eq!(s.for_target(10.0, true).audio_bitrate(), 192);
        // without audible sound (or "Export audio" off): deduct nothing for audio
        (s.format, s.codec, s.target_mb) = (Format::Mp4, Codec::H264, Some(25));
        assert_eq!(s.for_target(60.0, false).quality, Quality::Bitrate(3166));
        s.include_audio = false;
        assert_eq!(s.for_target(60.0, true).quality, Quality::Bitrate(3166));
        s.include_audio = true;
        // ProRes, GIF, audio: target size does not apply
        for (f, c) in [(Format::Mov, Codec::ProRes), (Format::Gif, Codec::H264), (Format::Mp3, Codec::H264)] {
            (s.format, s.codec) = (f, c);
            assert!(!s.target_possible());
            assert_eq!(s.for_target(600.0, true), s);
        }
    }

    #[test]
    fn two_pass_args_per_software_encoder() {
        let mut s = ExportSettings::from_project(&Project::new("z"));
        s.quality = Quality::Bitrate(1000);
        let pass = |s: &ExportSettings, n| with_pass(&codec_args(s), n).map(|a| a.join(" "));
        assert!(pass(&s, 1).unwrap().starts_with("-c:v libx264 -pass 1 -passlogfile pass -preset"), "{:?}", pass(&s, 1));
        s.codec = Codec::Hevc;
        assert!(pass(&s, 2).unwrap().starts_with("-c:v libx265 -x265-params pass=2:stats=pass.x265 -preset"));
        (s.format, s.codec) = (Format::WebM, Codec::Vp9);
        assert!(pass(&s, 2).unwrap().starts_with("-c:v libvpx-vp9 -pass 2 -passlogfile pass "));
        (s.format, s.codec) = (Format::Mp4, Codec::Av1);
        // SVT-AV1 cannot do two passes in FFmpeg: one pass with a fixed bitrate
        assert_eq!(pass(&s, 1).is_some(), !has_svtav1());
        // audio, joining without re-encoding, hardware: one pass
        assert!(with_pass(&["-c:a".into(), "aac".into()], 1).is_none());
        assert!(with_pass(&["-c:v".into(), "copy".into()], 1).is_none());
        s.codec = Codec::H264;
        s.encoder = Encoder::Nvenc;
        assert!(pass(&s, 1).is_none());
    }

    /// 480×270, 30 frames/s, strong noise (otherwise the encoder undercuts any bitrate) and audio
    fn noise_video(dir: &Path, secs: f64) -> MediaRef {
        noise_video_with(dir, secs, true)
    }

    fn noise_video_with(dir: &Path, secs: f64, sound: bool) -> MediaRef {
        let path = dir.join(if sound { "noise.mp4" } else { "noise_muted.mp4" });
        let mut c = cl_media::ffmpeg_command().unwrap();
        c.args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("testsrc2=size=480x270:rate=30:duration={secs},noise=alls=40:allf=t"));
        if sound {
            c.args(["-f", "lavfi", "-i"]).arg(format!("sine=f=440:d={secs}")).args(["-c:a", "aac", "-shortest"]);
        }
        let st = c
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "8", "-pix_fmt", "yuv420p"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(st.success());
        cl_media::probe(&path).unwrap()
    }

    /// Project of `n` equally long clips of the noise video (several: sections possible)
    fn noise_project(dir: &Path, secs: f64, n: usize) -> Project {
        let m = noise_video(dir, secs);
        let mut p = Project::new("Noise");
        (p.settings.width, p.settings.height, p.settings.fps) = (480, 270, Rational::new(30, 1));
        let mut t = Track::new(TrackKind::Video);
        let len = secs / n as f64;
        for i in 0..n {
            t.clips.push(Clip::new(ClipContent::Media { media: m.id, kind: MediaKind::Video }, Time::from_secs_f64(len * i as f64), Time::from_secs_f64(len)));
        }
        p.media.push(m);
        p.timeline.tracks.push(t);
        p
    }

    /// Target size: two passes hit 85–100 % of the size; the log lives in the job's work folder
    /// (goes with it), the first pass is the first half of the progress.
    /// Measured sizes: `cargo test --release -p cl-export target_size -- --nocapture`
    #[test]
    fn target_size_is_kept_in_two_passes() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = noise_project(dir.path(), 6.0, 1);
        let mut s = ExportSettings::from_project(&p);
        s.target_mb = Some(1);
        for (format, codec, log) in [(Format::Mp4, Codec::H264, "pass-0.log"), (Format::Mp4, Codec::Hevc, "pass.x265"), (Format::WebM, Codec::Vp9, "pass-0.log"), (Format::Mp4, Codec::Av1, "")] {
            (s.format, s.codec) = (format, codec);
            let out = dir.path().join(format!("{codec:?}.{}", format.extension()));
            let job = build(&p, &s, &no_fonts, &out).unwrap();
            assert!(job.two_pass);
            let mut seen = Vec::new();
            run(&job, Arc::new(AtomicBool::new(false)), |x| seen.push(x)).unwrap();
            // SVT-AV1 (one pass, fixed bitrate): only the upper bound
            let two = !log.is_empty() || !has_svtav1();
            assert!(seen.windows(2).all(|w| w[0] <= w[1]) && (!two || seen.contains(&0.5)) && seen.last() == Some(&1.0), "{seen:?}");
            let size = std::fs::metadata(&out).unwrap().len();
            eprintln!("target size 1 MB, {codec:?}: {size} bytes ({:.1} %)", size as f64 / 1e4);
            assert!(size <= 1_000_000 && (!two || size >= 850_000), "{codec:?}: {size}");
            let work = job.workdir.path().to_path_buf();
            if !log.is_empty() {
                assert!(work.join(log).is_file(), "{codec:?}: Protokoll im Arbeitsordner");
            }
            drop(job);
            assert!(!work.exists());
        }
    }

    /// Without audible sound nothing is planned for audio: 90–100 % of the target size (before ≈85 %).
    #[test]
    fn target_size_without_sound_uses_the_budget() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let m = noise_video_with(dir.path(), 6.0, false);
        let mut p = noise_project(dir.path(), 6.0, 1);
        p.media = vec![m.clone()];
        if let ClipContent::Media { media, .. } = &mut p.timeline.tracks[0].clips[0].content {
            *media = m.id;
        }
        let mut s = ExportSettings::from_project(&p);
        s.target_mb = Some(1);
        // silent source (track is mixed silent) and "Export audio" off
        for include_audio in [true, false] {
            s.include_audio = include_audio;
            let out = dir.path().join(format!("stumm_{include_audio}.mp4"));
            run(&build(&p, &s, &no_fonts, &out).unwrap(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
            let size = std::fs::metadata(&out).unwrap().len();
            eprintln!("target size 1 MB without audio (track {include_audio}): {size} bytes");
            assert!((900_000..=1_000_000).contains(&size), "{include_audio}: {size}");
        }
    }

    /// Cancel in the first and in the second pass: no half file, log gone with the
    /// work folder.
    #[test]
    fn target_size_cancel_cleans_up() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = noise_project(dir.path(), 6.0, 1);
        let mut s = ExportSettings::from_project(&p);
        s.target_mb = Some(1);
        for stop in [0.1, 0.6] {
            let out = dir.path().join("cancel.mp4");
            let job = build(&p, &s, &no_fonts, &out).unwrap();
            let cancel = Arc::new(AtomicBool::new(false));
            let c = cancel.clone();
            // deterministic: progress only comes from an `out_time_us=` line, FFmpeg always writes more
            // lines of that block, and `run_ffmpeg` checks the flag before each line (0.6: second pass)
            let r = run(&job, cancel, |x| {
                if x >= stop {
                    c.store(true, Ordering::Relaxed);
                }
            });
            assert!(matches!(r, Err(ExportError::Cancelled)), "{stop}: {:?}", r.err());
            assert!(!out.exists() && !job.part.exists());
            let work = job.workdir.path().to_path_buf();
            drop(job);
            assert!(!work.exists());
        }
    }

    /// Large project in sections: every section in two passes with the same bitrate,
    /// the whole keeps the target size.
    #[test]
    fn target_size_in_sections() {
        if !cl_media::test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = noise_project(dir.path(), 6.0, 6);
        let mut s = ExportSettings::from_project(&p);
        s.target_mb = Some(1);
        let out = dir.path().join("abschnitte.mp4");
        let job = build_limited(&p, &s, &no_fonts, &out, 3).unwrap();
        assert!(job.sections() >= 2, "{}", job.sections());
        run(&job, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let size = std::fs::metadata(&out).unwrap().len();
        eprintln!("target size 1 MB in {} sections: {size} bytes", job.sections());
        assert!((850_000..=1_000_000).contains(&size), "{size}");
        assert!((cl_media::probe(&out).unwrap().duration.as_secs_f64() - 6.0).abs() < 0.1);
    }
}
