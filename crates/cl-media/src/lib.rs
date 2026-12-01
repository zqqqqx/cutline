//! Media access for Cutline.
//!
//! Phase 0 uses the FFmpeg/FFprobe programs as subprocesses. That is robust,
//! supports all FFmpeg formats at once and needs no C headers to build.
//! Phase 1 replaces it with libav bindings with hardware decode and zero-copy to wgpu.
//! The public API (probe / decode_frame / FrameStream) stays the same.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use cl_core::{MediaId, MediaKind, MediaRef, Rational, Time};
use serde::Deserialize;

mod anim;
mod proc;
pub use anim::{animation, decode_all as decode_animation, frame_index as animation_frame, Animation};
pub use proc::{cpu_time, limit_threads, lower_priority, raise_priority, suspend};

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("FFmpeg/FFprobe not found. Please install it or set CUTLINE_FFMPEG_DIR.")]
    FfmpegMissing,
    #[error("Cannot read file: {0}")]
    Unreadable(String),
    #[error("No video or audio stream found")]
    NoStreams,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Unexpected FFprobe output: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("Canceled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, MediaError>;

/// File extensions for the import dialog. Detection later is by content (FFprobe) though,
/// not by extension. So misnamed files work too.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "qt", "mkv", "webm", "avi", "mxf", "mts", "m2ts", "m2t", "ts", "mpg",
    "mpeg", "mpe", "m2v", "vob", "flv", "f4v", "wmv", "asf", "3gp", "3g2", "ogv", "rm", "rmvb",
    "dv", "y4m", "nut", "ivf", "mpeg4", "hevc", "h264", "264", "265", "av1", "obu", "braw", "r3d",
];
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "wav", "bwf", "aif", "aiff", "aifc", "mp3", "aac", "m4a", "m4b", "flac", "alac", "opus", "ogg",
    "oga", "spx", "wma", "ac3", "eac3", "dts", "caf", "w64", "amr", "ape", "wv", "mka", "mp2",
];
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jfif", "png", "apng", "webp", "avif", "heic", "heif", "jxl", "tif", "tiff",
    "bmp", "gif", "tga", "psd", "exr", "hdr", "dpx", "svg", "ico", "qoi", "dng", "cr2", "cr3",
    "nef", "arw", "raf", "orf", "rw2",
];

pub fn all_media_extensions() -> Vec<&'static str> {
    VIDEO_EXTENSIONS
        .iter()
        .chain(AUDIO_EXTENSIONS)
        .chain(IMAGE_EXTENSIONS)
        .copied()
        .collect()
}

fn tool(name: &str) -> Result<PathBuf> {
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    if let Some(dir) = std::env::var_os("CUTLINE_FFMPEG_DIR") {
        let p = PathBuf::from(dir).join(&exe);
        if p.is_file() {
            return Ok(p);
        }
    }
    // bundled FFmpeg in the release package: <exe folder>/ffmpeg/
    if let Some(p) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("ffmpeg").join(&exe)))
        .filter(|p| p.is_file())
    {
        return Ok(p);
    }
    let path = std::env::var_os("PATH").ok_or(MediaError::FfmpegMissing)?;
    std::env::split_paths(&path)
        .map(|d| d.join(&exe))
        .find(|p| p.is_file())
        .ok_or(MediaError::FfmpegMissing)
}

/// FFmpeg command (without console window) for other crates, e.g. the export. The started
/// process ends with the app, even if it is killed (Windows: job object; Linux: ends
/// with the starting thread, see `proc::prepare`).
pub fn ffmpeg_command() -> Result<Command> {
    command("ffmpeg")
}

/// FFmpeg command of a playback process without hardware decoding (audio window): threads
/// limited. Be sure to call [`raise_priority`] after the start: only that assigns it to the job.
pub fn playback_command() -> Result<Command> {
    let mut cmd = command_with("ffmpeg", false)?;
    limit_threads(&mut cmd, false);
    Ok(cmd)
}

/// FFprobe command (without console window).
pub fn ffprobe_command() -> Result<Command> {
    command("ffprobe")
}

pub fn ffmpeg_available() -> bool {
    tool("ffmpeg").is_ok() && tool("ffprobe").is_ok()
}

/// For tests: `true` if FFmpeg/ffprobe can be used. Without them the test should return early;
/// that skip is printed to stderr (visible with `--nocapture`). With `CUTLINE_REQUIRE_TOOLS=1`
/// a missing FFmpeg panics instead, so CI cannot pass by skipping.
pub fn test_tools() -> bool {
    let require = std::env::var("CUTLINE_REQUIRE_TOOLS").is_ok_and(|v| v == "1");
    tools_decision(ffmpeg_available(), require)
}

/// Pure part of [`test_tools`]: panics if tools are required but missing.
fn tools_decision(available: bool, require: bool) -> bool {
    if !available {
        assert!(!require, "FFmpeg/ffprobe not found but CUTLINE_REQUIRE_TOOLS=1");
        eprintln!("skipped (no FFmpeg): {}", std::thread::current().name().unwrap_or("?"));
    }
    available
}

fn command(name: &str) -> Result<Command> {
    command_with(name, true)
}

/// `adopt`: the watcher looks for the started child and assigns it to the job (Windows); `false` only
/// if [`raise_priority`] assigns it directly afterwards (playback: no process search per start).
fn command_with(name: &str, adopt: bool) -> Result<Command> {
    let mut cmd = Command::new(tool(name)?);
    proc::prepare(&mut cmd, adopt);
    Ok(cmd)
}

#[derive(Deserialize)]
struct ProbeOut {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}
#[derive(Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    pix_fmt: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    nb_frames: Option<String>,
    color_transfer: Option<String>,
    #[serde(default)]
    disposition: Disposition,
    #[serde(default)]
    side_data_list: Vec<SideData>,
    tags: Option<StreamTags>,
}
#[derive(Deserialize)]
struct SideData {
    rotation: Option<f64>,
}
#[derive(Deserialize)]
struct StreamTags {
    rotate: Option<String>,
    /// WebM: VP8/VP9 with a separately coded alpha channel (the pix_fmt says yuv420p)
    alpha_mode: Option<String>,
}
#[derive(Deserialize, Default)]
struct Disposition {
    #[serde(default)]
    attached_pic: u8,
}
#[derive(Deserialize)]
struct ProbeFormat {
    format_name: Option<String>,
    duration: Option<String>,
}

const IMAGE_CODECS: &[&str] = &[
    "png", "mjpeg", "jpegls", "webp", "bmp", "tiff", "gif", "targa", "psd", "exr", "dpx",
    "jpeg2000", "qoi", "hdr", "jpegxl", "svg",
];

/// Reads metadata of a media file.
pub fn probe(path: &Path) -> Result<MediaRef> {
    let out = command("ffprobe")?
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(MediaError::Unreadable(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    let p: ProbeOut = serde_json::from_slice(&out.stdout)?;
    let video = p
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video") && s.disposition.attached_pic == 0);
    let audio = p
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"));
    if video.is_none() && audio.is_none() {
        return Err(MediaError::NoStreams);
    }
    let fmt_name = p
        .format
        .as_ref()
        .and_then(|f| f.format_name.clone())
        .unwrap_or_default();
    if fmt_name == "svg_pipe" || fmt_name == "svg" {
        // FFprobe names the format, but FFmpeg has no decoder for it: the clip would stay black
        return Err(MediaError::Unreadable("SVG".into()));
    }
    let duration = p
        .format
        .as_ref()
        .and_then(|f| f.duration.as_deref())
        .or_else(|| video.and_then(|v| v.duration.as_deref()))
        .and_then(|d| d.parse::<f64>().ok())
        .map(Time::from_secs_f64)
        .unwrap_or(Time::ZERO);

    let is_image = video.is_some_and(|v| {
        let codec = v.codec_name.as_deref().unwrap_or("");
        let single = v
            .nb_frames
            .as_deref()
            .map_or(true, |n| n == "1" || n == "0");
        (fmt_name.contains("image2") || fmt_name.ends_with("_pipe") || fmt_name == "svg")
            || (IMAGE_CODECS.contains(&codec)
                && single
                && duration <= Time::from_millis(100)
                && audio.is_none())
    }) || fmt_name.contains("gif")
        // animated images run as an image clip (see [`animation`]), not as video
        || fmt_name == "apng";

    let kind = match (video, is_image) {
        (Some(_), true) => MediaKind::Image,
        (Some(_), false) => MediaKind::Video,
        (None, _) => MediaKind::Audio,
    };
    let fps = video.and_then(|v| {
        [v.avg_frame_rate.as_deref(), v.r_frame_rate.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(Rational::parse)
            .find(|r| r.num > 0)
    });

    // portrait phone videos: stored landscape with ±90° rotation, FFmpeg rotates when decoding
    let rotation = video
        .and_then(|v| {
            v.side_data_list
                .iter()
                .find_map(|d| d.rotation)
                .or_else(|| v.tags.as_ref()?.rotate.as_deref()?.trim().parse().ok())
        })
        .unwrap_or(0.0);
    let (mut width, mut height) = (
        video.and_then(|v| v.width).unwrap_or(0),
        video.and_then(|v| v.height).unwrap_or(0),
    );
    if (rotation.round() as i64).rem_euclid(180) == 90 {
        std::mem::swap(&mut width, &mut height);
    }
    if kind == MediaKind::Video {
        hdr_cache().insert(file_key(path), hdr_of(video.and_then(|v| v.color_transfer.as_deref())));
    }

    Ok(MediaRef {
        id: MediaId::new(),
        path: path.to_path_buf(),
        kind,
        duration: if kind == MediaKind::Image {
            Time::ZERO
        } else {
            duration
        },
        width,
        height,
        fps: if kind == MediaKind::Video { fps } else { None },
        has_audio: audio.is_some(),
        audio_streams: p.streams.iter().filter(|s| s.codec_type.as_deref() == Some("audio")).count() as u32,
        video_codec: video.and_then(|v| v.codec_name.clone()),
        audio_codec: audio.and_then(|a| a.codec_name.clone()),
        has_alpha: kind == MediaKind::Video && video.is_some_and(|v| remember_alpha(path, v)),
    })
}

/// High dynamic range of a video (phone footage in BT.2020): HLG or PQ transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hdr {
    Hlg,
    Pq,
}

fn hdr_of(transfer: Option<&str>) -> Option<Hdr> {
    match transfer?.trim() {
        "arib-std-b67" => Some(Hdr::Hlg),
        "smpte2084" => Some(Hdr::Pq),
        _ => None,
    }
}

/// A file in one version: path, size, change time (a replaced file is probed again).
type FileKey = (PathBuf, u64, Option<std::time::SystemTime>);

fn file_key(path: &Path) -> FileKey {
    let m = std::fs::metadata(path).ok();
    (path.to_path_buf(), m.as_ref().map_or(0, |m| m.len()), m.and_then(|m| m.modified().ok()))
}

fn hdr_cache() -> std::sync::MutexGuard<'static, std::collections::HashMap<FileKey, Option<Hdr>>> {
    static C: OnceLock<Mutex<std::collections::HashMap<FileKey, Option<Hdr>>>> = OnceLock::new();
    C.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// HDR transfer of the first video stream of `path`: filled by [`probe`], otherwise one short
/// FFprobe per file version. Not stored in the project. Images and URLs: none.
pub fn hdr(path: &Path) -> Option<Hdr> {
    let image = path.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)));
    if image || is_url(path) {
        return None;
    }
    let key = file_key(path);
    if let Some(h) = hdr_cache().get(&key) {
        return *h;
    }
    let h = command("ffprobe")
        .ok()
        .and_then(|mut c| {
            c.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=color_transfer", "-of", "default=nw=1:nk=1"])
                .arg(path)
                .stdin(Stdio::null())
                .output()
                .ok()
        })
        .and_then(|o| hdr_of(Some(&String::from_utf8_lossy(&o.stdout))));
    hdr_cache().insert(key, h);
    h
}

/// HLG to SDR BT.709: HLG is built to be shown as SDR, a plain transfer and gamut conversion keeps
/// the look (colours inside SDR stay exact, brighter highlights clip).
const HLG_TO_SDR: &str = "zscale=t=bt709:p=bt709:m=bt709:r=tv,format=yuv420p10le";
/// PQ to SDR BT.709: linear light with reference white at 203 cd/m² (BT.2408), highlights rolled
/// off by `mobius` above 70 % so SDR colours stay as they are.
const PQ_TO_SDR: &str = "zscale=t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,tonemap=mobius:param=0.7:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p10le";

/// Filters this FFmpeg has (`-filters`), asked once.
fn has_filter(name: &str) -> bool {
    static LIST: OnceLock<String> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        command("ffmpeg")
            .and_then(|mut c| Ok(c.args(["-hide_banner", "-filters"]).stdin(Stdio::null()).output()?))
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    });
    list.lines().any(|l| l.split_whitespace().nth(1) == Some(name))
}

/// Filter chain that turns the picture of an HDR video into SDR BT.709 (first thing after decoding;
/// export, preview and proxies use the same). `None` for SDR, and when this FFmpeg lacks `zscale`
/// or `tonemap` (one log line; the picture then stays as before).
pub fn sdr_filter(path: &Path) -> Option<&'static str> {
    let chain = match hdr(path)? {
        Hdr::Hlg => HLG_TO_SDR,
        Hdr::Pq => PQ_TO_SDR,
    };
    static OK: OnceLock<bool> = OnceLock::new();
    let ok = *OK.get_or_init(|| {
        let ok = has_filter("zscale") && has_filter("tonemap");
        if !ok {
            log::warn!(target: "media", "FFmpeg lacks zscale/tonemap: HDR videos are shown without conversion");
        }
        ok
    });
    ok.then_some(chain)
}

/// `graph` (input `[0:v]`) with `chain` applied to the decoded picture first.
pub fn with_source_filter(graph: &str, chain: &str) -> String {
    let n = graph.matches("[0:v]").count();
    if n == 0 {
        return graph.to_string();
    }
    let labels: Vec<String> = (0..n).map(|k| format!("[sdr{k}]")).collect();
    let mut out = if n == 1 { format!("[0:v]{chain}{}", labels[0]) } else { format!("[0:v]{chain},split={n}{}", labels.concat()) };
    out.push(';');
    let mut rest = graph;
    for l in &labels {
        let (a, b) = rest.split_once("[0:v]").expect("counted");
        out.push_str(a);
        out.push_str(l);
        rest = b;
    }
    out.push_str(rest);
    out
}

/// Does the stream carry alpha? A pixel format with an alpha plane (palette transparency is not
/// counted) or WebM VP8/VP9 with `alpha_mode=1` (there the pix_fmt says yuv420p). Remembers the
/// decoder for [`decoder_args`].
fn remember_alpha(path: &Path, v: &ProbeStream) -> bool {
    let f = v.pix_fmt.as_deref().unwrap_or("");
    let alpha = ["yuva", "ya", "gbrap", "rgba", "bgra", "argb", "abgr"].iter().any(|p| f.starts_with(p))
        || v.tags.as_ref().is_some_and(|t| t.alpha_mode.as_deref() == Some("1"));
    decoders().insert(path.to_path_buf(), alpha_decoder(v.codec_name.as_deref(), alpha));
    alpha
}

/// Decoder to name before `-i` so the picture keeps its alpha: FFmpeg's own VP8/VP9 decoders drop
/// the WebM alpha channel, libvpx keeps it. Every FFmpeg call that decodes a source picture puts
/// [`decoder_args`] before its `-i`.
fn alpha_decoder(codec: Option<&str>, has_alpha: bool) -> Option<&'static str> {
    let dec = match codec? {
        "vp9" => "libvpx-vp9",
        "vp8" => "libvpx",
        _ => return None,
    };
    (has_alpha && has_decoder(dec)).then_some(dec)
}

/// Is decoder `name` in this FFmpeg build? (without it: default decoder, picture opaque as before)
fn has_decoder(name: &str) -> bool {
    static LIST: OnceLock<String> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        command("ffmpeg")
            .and_then(|mut c| Ok(c.args(["-hide_banner", "-decoders"]).stdin(Stdio::null()).output()?))
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    });
    list.lines().any(|l| l.split_whitespace().nth(1) == Some(name))
}

/// Decoder per source path (filled by [`probe`] and [`probe_alpha`], otherwise once per session
/// with a short FFprobe – only for Matroska/WebM, the only containers with VP8/VP9 alpha).
fn decoders() -> std::sync::MutexGuard<'static, std::collections::HashMap<PathBuf, Option<&'static str>>> {
    static D: OnceLock<Mutex<std::collections::HashMap<PathBuf, Option<&'static str>>>> = OnceLock::new();
    D.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Input options for decoding the picture of `path` (before `-i`): empty or `-c:v libvpx…`.
pub fn decoder_args(path: &Path) -> Vec<&'static str> {
    let known = decoders().get(path).copied();
    let matroska = || path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("webm") || e.eq_ignore_ascii_case("mkv"));
    let dec = match known {
        Some(d) => d,
        None if matroska() => {
            if probe_alpha(path).is_err() {
                decoders().insert(path.to_path_buf(), None);
            }
            decoders().get(path).copied().flatten()
        }
        None => None,
    };
    dec.map_or(Vec::new(), |d| vec!["-c:v", d])
}

/// Only the alpha part of [`probe`] (old projects without `has_alpha`): short FFprobe of the first
/// video stream. Also remembers the decoder for [`decoder_args`].
pub fn probe_alpha(path: &Path) -> Result<bool> {
    let out = command("ffprobe")?
        .args(["-v", "error", "-select_streams", "v:0", "-print_format", "json", "-show_entries", "stream=codec_name,pix_fmt:stream_tags=alpha_mode"])
        .arg(path)
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(MediaError::Unreadable(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    let p: ProbeOut = serde_json::from_slice(&out.stdout)?;
    Ok(p.streams.first().is_some_and(|v| remember_alpha(path, v)))
}

/// RGBA8 image (unpremultiplied).
#[derive(Clone)]
pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for RgbaFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RgbaFrame({}x{})", self.width, self.height)
    }
}

/// Target size that fits in `max_w`×`max_h` and keeps the aspect ratio (even values).
pub fn fit_size(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (max_w.max(2) & !1, max_h.max(2) & !1);
    }
    let s = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
    let w = ((src_w as f64 * s).round() as u32).max(2) & !1;
    let h = ((src_h as f64 * s).round() as u32).max(2) & !1;
    (w, h)
}

/// Decodes a single frame at source time `at`, scaled to `w`×`h`.
pub fn decode_frame(path: &Path, at: Time, w: u32, h: u32) -> Result<RgbaFrame> {
    decode_frame_fx(path, at, w, h, None)
}

/// Like [`decode_frame`], optionally with a filter graph (`[0:v]` → `[out]`, delivers `w`×`h` RGBA).
pub fn decode_frame_fx(
    path: &Path,
    at: Time,
    w: u32,
    h: u32,
    graph: Option<&str>,
) -> Result<RgbaFrame> {
    decode_frame_opts(path, at, w, h, graph, false, None).map(|(f, _)| f)
}

/// How a single frame was produced (for measurements).
#[derive(Debug, Clone, Copy, Default)]
pub struct DecodeInfo {
    /// with hardware decoding
    pub hw: bool,
    /// CPU time of the FFmpeg process (not obtainable on every system)
    pub cpu: Option<Duration>,
}

/// Cancels a running single-frame job from another thread: kills the
/// FFmpeg at once, the job ends with [`MediaError::Cancelled`].
#[derive(Default)]
pub struct KillSwitch(Mutex<(bool, Option<Child>)>);

impl KillSwitch {
    pub fn kill(&self) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.0 = true;
        if let Some(c) = g.1.as_mut() {
            let _ = c.kill();
        }
    }
    pub fn is_killed(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).0
    }
    fn hold(&self, mut c: Child) -> Result<()> {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if g.0 {
            let _ = c.kill();
            let _ = c.wait();
            return Err(MediaError::Cancelled);
        }
        g.1 = Some(c);
        Ok(())
    }
    fn release(&self) -> Option<Child> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).1.take()
    }
}

/// Single frame with options. `hw`: try hardware decoding; if it fails, the frame comes
/// from software, and the file is read only in software for the rest of the session.
/// `kill`: cancel the job from outside.
pub fn decode_frame_opts(
    path: &Path,
    at: Time,
    w: u32,
    h: u32,
    graph: Option<&str>,
    hw: bool,
    kill: Option<&KillSwitch>,
) -> Result<(RgbaFrame, DecodeInfo)> {
    if let Some(slot) = if hw { HwSlot::acquire(path) } else { None } {
        match decode_once(path, at, w, h, graph, Some(slot.accel), kill) {
            Ok((f, cpu)) => return Ok((f, DecodeInfo { hw: true, cpu })),
            Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
            Err(_) => {
                drop(slot);
                let (f, cpu) = decode_once(path, at, w, h, graph, None, kill)?;
                // only remember if software has a frame at the same position
                hw_failed(path);
                return Ok((f, DecodeInfo { hw: false, cpu }));
            }
        }
    }
    decode_once(path, at, w, h, graph, None, kill).map(|(f, cpu)| (f, DecodeInfo { hw: false, cpu }))
}

/// `n` consecutive frames from source time `from` in one FFmpeg (software), scaled to
/// `w`×`h`: window for reverse playback. Frame `k` is the same as [`decode_frame`] at the
/// `k`-th frame after `from`; only those with `keep(k)` stay in memory (number, frame). At the
/// end of the file fewer, none at all = error.
pub fn decode_frames(path: &Path, from: Time, n: u32, w: u32, h: u32, keep: &dyn Fn(u32) -> bool, kill: Option<&KillSwitch>) -> Result<Vec<(u32, RgbaFrame)>> {
    let mut frames = Vec::new();
    decode_raw(path, from, n.max(1), w, h, None, None, &mut |k, data| {
        if keep(k) {
            frames.push((k, RgbaFrame { width: w, height: h, data }));
        }
    }, kill)?;
    Ok(frames)
}

/// Like [`decode_frames`], but each frame goes to `each` as soon as it is decoded (scrub window:
/// the picture follows while the window fills), optionally through `graph` like [`decode_frame_fx`].
/// Returns the number of frames read.
#[allow(clippy::too_many_arguments)]
pub fn decode_frames_each(path: &Path, from: Time, n: u32, w: u32, h: u32, graph: Option<&str>, kill: Option<&KillSwitch>, each: &mut dyn FnMut(u32, RgbaFrame)) -> Result<u32> {
    let mut read = 0;
    decode_raw(path, from, n.max(1), w, h, graph, None, &mut |k, data| {
        read = k + 1;
        each(k, RgbaFrame { width: w, height: h, data });
    }, kill)?;
    Ok(read)
}

fn decode_once(
    path: &Path,
    at: Time,
    w: u32,
    h: u32,
    graph: Option<&str>,
    accel: Option<&str>,
    kill: Option<&KillSwitch>,
) -> Result<(RgbaFrame, Option<Duration>)> {
    let mut f = Vec::new();
    let cpu = decode_raw(path, at, 1, w, h, graph, accel, &mut |_, data| f = data, kill)?;
    Ok((RgbaFrame { width: w, height: h, data: f }, cpu))
}

/// `scheme:…` such as `https://host/x.mp4` from a project file: FFmpeg would go online. Purely
/// syntactic (no disk access, fine per frame); a drive letter `C:` has a one-letter scheme and passes.
/// Preview, thumbnails, waveform and channel check refuse such paths (the export checks `is_local`).
pub fn is_url(path: &Path) -> bool {
    let s = path.as_os_str().to_string_lossy();
    s.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() >= 2 && scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    })
}

fn not_url(path: &Path) -> Result<()> {
    if is_url(path) {
        return Err(MediaError::Unreadable("not a local file".into()));
    }
    Ok(())
}

/// `-ss` before an input: nothing at the start. FFmpeg reads a JPEG or TGA as a one-picture
/// sequence, and any seek in it, even to 0, ends the input without a frame.
pub fn seek_args(secs: f64) -> Vec<String> {
    if secs <= 0.0 {
        return Vec::new();
    }
    vec!["-ss".into(), format!("{secs:.6}")]
}

/// Size and RGBA of a plain decode. `full_chroma_int`: without it YUV → RGB lost up to 2 levels
/// (green), so the preview differed from the export.
fn plain_scale(w: u32, h: u32) -> String {
    format!("scale={w}:{h}:flags=bilinear+full_chroma_int,format=rgba")
}

#[cfg(test)]
thread_local! {
    /// FFmpeg processes started by `decode_raw` in this thread (tests)
    static SPAWNS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Raw RGBA bytes of up to `n` frames from `at` (at least one read, otherwise error), each handed
/// to `sink(k, bytes)` as soon as it is read
#[allow(clippy::too_many_arguments)]
fn decode_raw(
    path: &Path,
    at: Time,
    n: u32,
    w: u32,
    h: u32,
    graph: Option<&str>,
    accel: Option<&str>,
    sink: &mut dyn FnMut(u32, Vec<u8>),
    kill: Option<&KillSwitch>,
) -> Result<Option<Duration>> {
    not_url(path)?;
    // already stale (scrubbing: overtaken while waiting for its turn): no process at all
    if kill.is_some_and(KillSwitch::is_killed) {
        return Err(MediaError::Cancelled);
    }
    #[cfg(test)]
    SPAWNS.with(|s| s.set(s.get() + 1));
    let mut cmd = command_with("ffmpeg", kill.is_none())?;
    cmd.args(["-v", "error", "-nostdin"]);
    if kill.is_some() {
        limit_threads(&mut cmd, accel.is_some());
    }
    if let Some(a) = accel {
        cmd.args(["-hwaccel", a]);
    }
    cmd.args(decoder_args(path));
    cmd.args(seek_args(at.as_secs_f64())).arg("-i").arg(path);
    let sdr = sdr_filter(path);
    match (graph, sdr) {
        (Some(g), Some(c)) => graph_arg(&mut cmd, &with_source_filter(g, c))?.args(["-map", "[out]"]),
        (Some(g), None) => graph_arg(&mut cmd, g)?.args(["-map", "[out]"]),
        (None, _) => cmd.args(["-vf", &format!("{}{}", sdr.map_or(String::new(), |c| format!("{c},")), plain_scale(w, h))]),
    };
    // every decoded frame once: after `setpts` in a graph FFmpeg 7 forgets the frame rate, takes 25/s and
    // drops frames of a window run (frame k was no longer the k-th after `at`)
    let mut child = cmd
        .args(["-frames:v", &n.to_string(), "-an", "-sn", "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // single frame of the player (with cancel switch): ahead of other load like the streams
    if kill.is_some() {
        raise_priority(&child);
    }
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    // read stderr alongside: a full buffer would stall FFmpeg
    let err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let local = KillSwitch::default();
    let ks = kill.unwrap_or(&local);
    ks.hold(child)?;
    let need = (w * h * 4) as usize;
    let (mut read, mut buf) = (0u32, vec![0u8; need]);
    while read < n && out.read_exact(&mut buf).is_ok() {
        sink(read, std::mem::replace(&mut buf, vec![0u8; need]));
        read += 1;
    }
    let mut child = ks.release();
    if let Some(c) = child.as_mut() {
        let _ = c.wait();
    }
    let cpu = child.as_ref().and_then(cpu_time);
    let err = err.join().unwrap_or_default();
    if ks.is_killed() {
        return Err(MediaError::Cancelled);
    }
    if read == 0 {
        let err = err.trim().to_string();
        // without error text: there is no frame at this position (e.g. after the last one)
        return Err(MediaError::Unreadable(if err.is_empty() {
            format!("no frame at {:.3} s in {}", at.as_secs_f64(), path.display())
        } else {
            err
        }));
    }
    Ok(cpu)
}

/// Maximum number of simultaneous hardware decoders (NVDEC sessions etc. are limited); every
/// further job runs in software.
pub const MAX_HW_DECODERS: usize = 3;
static HW_ACTIVE: AtomicUsize = AtomicUsize::new(0);

/// `-hwaccel` of this system: Windows D3D11VA, macOS VideoToolbox, otherwise none (untested).
/// `CUTLINE_NO_HWDEC` turns off hardware decoding for the preview.
pub fn hwaccel() -> Option<&'static str> {
    if std::env::var_os("CUTLINE_NO_HWDEC").is_some() {
        return None;
    }
    if cfg!(windows) {
        Some("d3d11va")
    } else if cfg!(target_os = "macos") {
        Some("videotoolbox")
    } else {
        None
    }
}

fn hw_broken() -> std::sync::MutexGuard<'static, HashSet<PathBuf>> {
    static B: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    B.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn hw_failed(path: &Path) {
    hw_broken().insert(path.to_path_buf());
}

/// A hardware stream of this file gave no first frame in time. The first time only that stream goes
/// to software (a deep seek in a long GOP can just be slow, and software is slower still there); the
/// second time the file is remembered as failed for the session.
fn hw_timed_out(path: &Path) {
    static SLOW: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    let first = SLOW.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf());
    if !first {
        hw_failed(path);
    }
}

/// Did the hardware path fail for this file in this session?
pub fn hw_decode_failed(path: &Path) -> bool {
    hw_broken().contains(path)
}

/// Take a slot below `max` (counts up if free).
fn take_slot(n: &AtomicUsize, max: usize) -> bool {
    let mut v = n.load(Ordering::Acquire);
    while v < max {
        match n.compare_exchange_weak(v, v + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(x) => v = x,
        }
    }
    false
}

/// Occupied hardware decoder; frees the slot when dropped.
struct HwSlot {
    accel: &'static str,
}

impl HwSlot {
    fn acquire(path: &Path) -> Option<Self> {
        let accel = hwaccel()?;
        if hw_decode_failed(path) || !take_slot(&HW_ACTIVE, MAX_HW_DECODERS) {
            return None;
        }
        Some(Self { accel })
    }
}

impl Drop for HwSlot {
    fn drop(&mut self) {
        HW_ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Peak levels (0..1) for the waveform display, `per_sec` values per second.
pub fn waveform(path: &Path, per_sec: u32) -> Result<Vec<f32>> {
    waveform_head(path, per_sec, None)
}

/// Like [`waveform`], but only the first `max_secs` seconds (hour-long files: time and memory).
pub fn waveform_head(path: &Path, per_sec: u32, max_secs: Option<f64>) -> Result<Vec<f32>> {
    waveform_of(path, per_sec, max_secs, 0)
}

/// Like [`waveform`] for audio stream `stream` of the file (0 = first).
pub fn waveform_stream(path: &Path, per_sec: u32, stream: u32) -> Result<Vec<f32>> {
    waveform_of(path, per_sec, None, stream)
}

fn waveform_of(path: &Path, per_sec: u32, max_secs: Option<f64>, stream: u32) -> Result<Vec<f32>> {
    const RATE: u32 = 8000;
    not_url(path)?;
    let mut cmd = command("ffmpeg")?;
    cmd.args(["-v", "error", "-nostdin", "-i"]).arg(path);
    if stream > 0 {
        cmd.args(["-map", &format!("0:a:{stream}")]);
    }
    if let Some(t) = max_secs {
        cmd.args(["-t", &format!("{t:.3}")]);
    }
    let mut child = cmd
        .args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            &RATE.to_string(),
            "-f",
            "s16le",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    // read stderr alongside: a full buffer would stall FFmpeg
    let err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    // running maximum per bucket while reading: a 3 h file would otherwise hold ~0.5 GB of samples
    let bucket = (RATE / per_sec.max(1)).max(1) as usize;
    let (mut peaks, mut peak, mut n) = (Vec::new(), 0.0f32, 0usize);
    let mut r = std::io::BufReader::with_capacity(1 << 16, out);
    let mut b = [0u8; 2];
    while r.read_exact(&mut b).is_ok() {
        peak = peak.max((i16::from_le_bytes(b) as f32 / 32768.0).abs());
        n += 1;
        if n == bucket {
            peaks.push(peak);
            (peak, n) = (0.0, 0);
        }
    }
    if n > 0 {
        peaks.push(peak);
    }
    let status = child.wait()?;
    let err = err.join().unwrap_or_default();
    if !status.success() {
        return Err(MediaError::Unreadable(err.trim().to_string()));
    }
    Ok(peaks)
}

/// Is only one channel used in a stereo file? Returns the index of the silent channel
/// (0 = left, 1 = right). Checks the first 90 s, the result is cached per file.
pub fn silent_channel(path: &Path) -> Option<u8> {
    silent_channel_opt(path, true)
}

/// Like [`silent_channel`]; with `wait = false` it never waits for FFmpeg (for
/// playback): if the result is not known yet, it is determined in the background and
/// `None` is returned this time.
pub fn silent_channel_opt(path: &Path, wait: bool) -> Option<u8> {
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    static CACHE: Mutex<Option<HashMap<PathBuf, Option<u8>>>> = Mutex::new(None);
    static PENDING: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
    if let Some(r) = CACHE.lock().ok()?.get_or_insert_with(HashMap::new).get(path) {
        return *r;
    }
    if !wait {
        if PENDING.lock().ok()?.get_or_insert_with(HashSet::new).insert(path.to_path_buf()) {
            let p = path.to_path_buf();
            std::thread::spawn(move || {
                silent_channel_opt(&p, true);
            });
        }
        return None;
    }
    let r = (|| {
        not_url(path).ok()?;
        let out = command("ffmpeg")
            .ok()?
            .args(["-v", "info", "-nostdin", "-t", "90", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:a:0",
                "-af",
                "astats=measure_overall=none:measure_perchannel=Peak_level",
                "-f",
                "null",
                "-",
            ])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        let err = String::from_utf8_lossy(&out.stderr);
        let peaks: Vec<f64> = err
            .lines()
            .filter_map(|l| l.split("Peak level dB:").nth(1))
            .map(|v| v.trim().parse::<f64>().unwrap_or(f64::NEG_INFINITY))
            .collect();
        match peaks[..] {
            [l, r] if l < -70.0 && r > -50.0 => Some(0),
            [l, r] if r < -70.0 && l > -50.0 => Some(1),
            _ => None,
        }
    })();
    if let Ok(mut c) = CACHE.lock() {
        c.get_or_insert_with(HashMap::new).insert(path.to_path_buf(), r);
    }
    r
}

/// Continuous frame stream for playback (own thread, bounded buffer).
/// Dropping does not block: the process is only killed, it is reaped in the reader thread.
pub struct FrameStream {
    shared: Arc<StreamShared>,
    rx: Receiver<RgbaFrame>,
    pub width: u32,
    pub height: u32,
    pub fps: Rational,
    pub start: Time,
}

struct StreamShared {
    /// running processes: software and possibly hardware (see [`FrameStream::open_opts`])
    children: Mutex<Vec<Child>>,
    stop: AtomicBool,
    /// Frame from which the hardware delivered (`u64::MAX`: never)
    hw_from: AtomicU64,
}

/// Filter graph as argument. Long graphs (paths of censor areas) go through a file:
/// the Windows command line holds only 32,767 characters. The file is named after its content;
/// files older than an hour are cleaned up along the way (FFmpeg reads them at start).
fn graph_arg<'a>(cmd: &'a mut Command, g: &str) -> Result<&'a mut Command> {
    if g.len() < 16_000 {
        return Ok(cmd.args(["-filter_complex", g]));
    }
    cleanup_graphs();
    let file = graph_file(&std::env::temp_dir(), g)?;
    Ok(cmd.arg("-/filter_complex").arg(file))
}

/// File for graph `g` in `dir`. Same name = same content: an existing file
/// is not rewritten (another decoder may be reading it right now), only its time
/// renewed so the cleanup does not catch it. A new one is created via a temporary file
/// and rename – never visible half-written.
fn graph_file(dir: &Path, g: &str) -> Result<PathBuf> {
    use std::hash::{Hash, Hasher};
    static N: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    g.hash(&mut h);
    let file = dir.join(format!("cutline-graph-{:016x}.txt", h.finish()));
    if let Ok(f) = std::fs::File::options().append(true).open(&file) {
        let _ = f.set_modified(std::time::SystemTime::now());
        return Ok(file);
    }
    let tmp = dir.join(format!("cutline-graph-{}-{}.tmp", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&tmp, g)?;
    // fails on Windows if a concurrent call has already created it and FFmpeg is reading
    if let Err(e) = std::fs::rename(&tmp, &file) {
        let _ = std::fs::remove_file(&tmp);
        if !file.exists() {
            return Err(e.into());
        }
    }
    Ok(file)
}

/// Remove graph files (and leftovers of them) in the temp folder that are older than an hour.
pub fn cleanup_graphs() {
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok());
        if e.file_name().to_string_lossy().starts_with("cutline-graph-") && old.is_some_and(|d| d.as_secs() > 3600) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn spawn_stream(
    path: &Path,
    start: Time,
    (w, h): (u32, u32),
    fps: Rational,
    graph: Option<&str>,
    accel: Option<&str>,
) -> Result<Child> {
    not_url(path)?;
    let mut cmd = command_with("ffmpeg", false)?;
    cmd.args(["-v", "error", "-nostdin"]);
    limit_threads(&mut cmd, accel.is_some());
    if let Some(a) = accel {
        cmd.args(["-hwaccel", a]);
    }
    cmd.args(decoder_args(path));
    cmd.args(["-ss", &format!("{:.6}", start.as_secs_f64().max(0.0))])
        .arg("-i")
        .arg(path)
        .args(["-an", "-sn"]);
    let sdr = sdr_filter(path);
    match (graph, sdr) {
        (Some(g), Some(c)) => graph_arg(&mut cmd, &with_source_filter(g, c))?.args(["-map", "[out]"]),
        (Some(g), None) => graph_arg(&mut cmd, g)?.args(["-map", "[out]"]),
        (None, _) => cmd.args([
            "-vf",
            &format!("{}fps={}/{},{}", sdr.map_or(String::new(), |c| format!("{c},")), fps.num, fps.den, plain_scale(w, h)),
        ]),
    };
    // pass frames through unchanged (the `fps` in the graph already delivers the grid). Not `-r`:
    // without it FFmpeg 7 did forget the frame rate after `setpts` (25 frames/s), but with `-r`
    // FFmpeg 8 fills the time before with copies of the first frame for a graph whose time starts
    // mid-clip (`setpts=…+t`, effects and speed) – the picture stood still for that many seconds.
    Ok(cmd
        .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?)
}

/// Decoding of a playback stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hw {
    Off,
    /// Hardware from the start (ended or [`HW_TAKEOVER_MAX`] without a first frame: software)
    On,
    /// Software first (first frame faster), the hardware takes over seamlessly; only for sources
    /// that software can briefly decode alongside (otherwise it slows the hardware down)
    AfterSoftware,
}

/// Hardware stream that does not catch up within this long (alone: has no first frame): give up,
/// software only. A healthy hardware start takes 0.3–0.8 s longer than software (see `open_opts`).
const HW_TAKEOVER_MAX: Duration = Duration::from_secs(4);

/// Test fake of a stream's hardware path: (file, FFmpeg arguments the "hardware" process runs
/// instead, `{size}` = frame size; software processes started for the file since)
#[cfg(test)]
static FAKE_HW: Mutex<Vec<(PathBuf, &'static [&'static str], u32)>> = Mutex::new(Vec::new());
/// [`HW_TAKEOVER_MAX`] with a fake: shorter test, still far above the start of an FFmpeg under load
#[cfg(test)]
const FAKE_HW_LIMIT: Duration = Duration::from_secs(2);

#[cfg(test)]
fn fake_hw(path: &Path) -> Option<&'static [&'static str]> {
    FAKE_HW.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|f| f.0 == path).map(|f| f.1)
}

/// Reads frames (`len` bytes) from `out` into a channel (`ahead` in advance); ends with the process.
fn read_frames(mut out: std::process::ChildStdout, len: usize, ahead: usize) -> Receiver<Vec<u8>> {
    let (tx, rx) = sync_channel(ahead);
    let _ = std::thread::Builder::new().name("cl-frame-read".into()).spawn(move || loop {
        let mut buf = vec![0u8; len];
        if out.read_exact(&mut buf).is_err() || tx.send(buf).is_err() {
            return;
        }
    });
    rx
}

enum HwCatch {
    /// Frame number `n` (the next one due): from here the hardware delivers
    Frame(Vec<u8>),
    Wait,
    Gone,
}

/// Drop hardware frames before number `n` (software has already delivered them).
fn hw_catch_up(rx: &Receiver<Vec<u8>>, read: &mut u64, n: u64) -> HwCatch {
    loop {
        match rx.try_recv() {
            Ok(b) => {
                *read += 1;
                if *read > n {
                    return HwCatch::Frame(b);
                }
            }
            Err(TryRecvError::Empty) => return HwCatch::Wait,
            Err(TryRecvError::Disconnected) => return HwCatch::Gone,
        }
    }
}

/// Next hardware frame from number `n` (blocking), `None` at the end.
fn hw_next(rx: &Receiver<Vec<u8>>, read: &mut u64, n: u64) -> Option<Vec<u8>> {
    loop {
        let b = rx.recv().ok()?;
        *read += 1;
        if *read > n {
            return Some(b);
        }
    }
}

impl FrameStream {
    pub fn open(path: &Path, start: Time, w: u32, h: u32, fps: Rational) -> Result<Self> {
        Self::open_fx(path, start, w, h, fps, None)
    }

    /// Stream with its own filter graph (`[0:v]` → `[out]`, must set `fps`, size and RGBA itself).
    pub fn open_fx(
        path: &Path,
        start: Time,
        w: u32,
        h: u32,
        fps: Rational,
        graph: Option<&str>,
    ) -> Result<Self> {
        Self::open_opts(path, start, w, h, fps, graph, Hw::Off)
    }

    /// Like [`FrameStream::open_fx`]; `hw`: hardware decoding (at most [`MAX_HW_DECODERS`]
    /// at once), see [`Hw`]. A hardware decoder needs 0.3–0.8 s longer until the first frame
    /// (measured FFmpeg 8.1/D3D11VA, seek from the keyframe); with [`Hw::AfterSoftware`]
    /// both run from the same position, and as soon as the hardware has the next frame due,
    /// it takes over and the software ends. If the hardware delivers nothing at all, it stays with
    /// software (for the rest of the session, see `hw_failed`).
    pub fn open_opts(
        path: &Path,
        start: Time,
        w: u32,
        h: u32,
        fps: Rational,
        graph: Option<&str>,
        hw: Hw,
    ) -> Result<Self> {
        let slot = if hw == Hw::Off { None } else { HwSlot::acquire(path) };
        let spawn = {
            let (path, graph) = (path.to_path_buf(), graph.map(str::to_string));
            move |accel: Option<&str>| -> Result<Child> {
                #[cfg(test)]
                if let Some(args) = fake_hw(&path) {
                    if accel.is_some() {
                        let size = format!("{w}x{h}");
                        let mut cmd = command_with("ffmpeg", false)?;
                        cmd.args(["-v", "error", "-nostdin"]).args(args.iter().map(|a| a.replace("{size}", &size)));
                        return Ok(cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
                    }
                    let mut fakes = FAKE_HW.lock().unwrap_or_else(|e| e.into_inner());
                    fakes.iter_mut().filter(|f| f.0 == path).for_each(|f| f.2 += 1);
                }
                let c = spawn_stream(&path, start, (w, h), fps, graph.as_deref(), accel)?;
                // playback: ahead of other load (see `raise_priority`)
                raise_priority(&c);
                Ok(c)
            }
        };
        let frame_len = (w * h * 4) as usize;
        let mut children = Vec::new();
        let mut start_one = |accel: Option<&str>, ahead: usize| -> Result<(u32, Receiver<Vec<u8>>)> {
            let mut c = spawn(accel)?;
            let r = (c.id(), read_frames(c.stdout.take().expect("piped"), frame_len, ahead));
            children.push(c);
            Ok(r)
        };
        let sw = if slot.is_none() || hw == Hw::AfterSoftware { Some(start_one(None, 1)?) } else { None };
        let hw_proc = match &slot {
            // without a software stream the hardware must start, otherwise only try
            Some(s) if sw.is_none() => Some(start_one(Some(s.accel), 2)?),
            Some(s) => start_one(Some(s.accel), 2).ok(),
            None => None,
        };
        let mut slot = slot.filter(|_| hw_proc.is_some());
        let hw = hw_proc;
        let shared = Arc::new(StreamShared {
            children: Mutex::new(children),
            stop: AtomicBool::new(false),
            hw_from: AtomicU64::new(u64::MAX),
        });
        let (tx, rx) = sync_channel::<RgbaFrame>(6);
        let sh = shared.clone();
        let path = path.to_path_buf();
        std::thread::Builder::new()
            .name("cl-frame-stream".into())
            .spawn(move || {
                let send = |data: Vec<u8>| tx.send(RgbaFrame { width: w, height: h, data }).is_ok();
                let end = |pid: u32| {
                    let mut g = sh.children.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(i) = g.iter().position(|c| c.id() == pid) {
                        let mut c = g.remove(i);
                        let _ = c.kill();
                        let _ = c.wait();
                    }
                };
                let (mut sw, mut hw) = (sw, hw);
                // frames sent, frames read from the hardware
                let (mut n, mut hw_n) = (0u64, 0u64);
                let opened = std::time::Instant::now();
                #[cfg(test)]
                let first_limit = if fake_hw(&path).is_some() { FAKE_HW_LIMIT } else { HW_TAKEOVER_MAX };
                #[cfg(not(test))]
                let first_limit = HW_TAKEOVER_MAX;
                let (mut fallback, mut timed_out) = (false, false);
                while !sh.stop.load(Ordering::Acquire) {
                    let catch = match (&sw, &hw) {
                        (Some(_), Some((_, h))) => Some(hw_catch_up(h, &mut hw_n, n)),
                        _ => None,
                    };
                    match catch {
                        Some(HwCatch::Frame(buf)) => {
                            if let Some((pid, _)) = sw.take() {
                                end(pid);
                            }
                            sh.hw_from.store(n, Ordering::Release);
                            if !send(buf) {
                                break;
                            }
                            n += 1;
                            continue;
                        }
                        Some(HwCatch::Wait) if n == 0 || opened.elapsed() < HW_TAKEOVER_MAX => {}
                        // ended without a single frame or does not catch up: software only
                        Some(c) => {
                            if matches!(c, HwCatch::Gone) && hw_n == 0 && n > 0 {
                                hw_failed(&path);
                            }
                            if let Some((pid, _)) = hw.take() {
                                end(pid);
                            }
                            slot = None;
                        }
                        None => {}
                    }
                    let next = match (&sw, &hw) {
                        (Some((_, s)), Some(_)) => match s.recv_timeout(Duration::from_millis(5)) {
                            Ok(b) => Some(b),
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                            // software finished: continue with the hardware (from the next frame)
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                                sw = None;
                                continue;
                            }
                        },
                        (Some((_, s)), None) => s.recv().ok(),
                        // hardware alone before its first frame: a starved or hung decoder would
                        // block here for good, so after the limit software takes over
                        (None, Some((_, h))) if n == 0 && !fallback => match h.recv_timeout(first_limit.saturating_sub(opened.elapsed())) {
                            Ok(b) => {
                                hw_n += 1;
                                Some(b)
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                // alive but silent (unlike a process that ends: no frame there)
                                hw_timed_out(&path);
                                timed_out = true;
                                log::warn!(target: "playback", "hardware decoder gave no frame in {:.1} s: software takes over", first_limit.as_secs_f64());
                                None
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => None,
                        },
                        (None, Some((_, h))) => hw_next(h, &mut hw_n, n),
                        (None, None) => None,
                    };
                    // hardware only and not a single frame: once more in software
                    if next.is_none() && n == 0 && hw.is_some() && sw.is_none() && !fallback && !sh.stop.load(Ordering::Acquire) {
                        fallback = true;
                        if let Some((pid, _)) = hw.take() {
                            end(pid);
                        }
                        slot = None;
                        match spawn(None) {
                            Ok(mut c) => {
                                sw = Some((c.id(), read_frames(c.stdout.take().expect("piped"), frame_len, 1)));
                                sh.children.lock().unwrap_or_else(|e| e.into_inner()).push(c);
                                continue;
                            }
                            Err(_) => break,
                        }
                    }
                    // software after a timeout proves nothing about the decoder (see `hw_timed_out`)
                    if fallback && !timed_out && n == 0 && next.is_some() {
                        hw_failed(&path);
                    }
                    let Some(buf) = next else { break };
                    if !send(buf) {
                        break;
                    }
                    n += 1;
                }
                drop(slot);
                // clean up here instead of in the UI thread
                let cs = std::mem::take(&mut *sh.children.lock().unwrap_or_else(|e| e.into_inner()));
                for mut c in cs {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            })?;
        Ok(Self {
            shared,
            rx,
            width: w,
            height: h,
            fps,
            start,
        })
    }

    /// Frame from which the hardware delivered (`None`: so far software only)
    pub fn hw_from(&self) -> Option<u64> {
        Some(self.shared.hw_from.load(Ordering::Acquire)).filter(|n| *n != u64::MAX)
    }

    /// Next frame if already decoded. `Ok(None)` = not ready yet, `Err` = end.
    pub fn try_next(&self) -> std::result::Result<Option<RgbaFrame>, ()> {
        match self.rx.try_recv() {
            Ok(f) => Ok(Some(f)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(()),
        }
    }

    /// Blocking (for tests and export).
    pub fn next_blocking(&self) -> Option<RgbaFrame> {
        self.rx.recv().ok()
    }
}

impl Drop for FrameStream {
    fn drop(&mut self) {
        // only kill, don't wait: the reader thread gets a read or send error
        // (the receiver is dropped right after) and reaps the process itself.
        self.shared.stop.store(true, Ordering::Release);
        for c in self.shared.children.lock().unwrap_or_else(|e| e.into_inner()).iter_mut() {
            let _ = c.kill();
        }
    }
}

/// For tests in several crates: one second, 64×36, 25 fps, transparent except an opaque yellow box
/// in the bottom right quarter (x 32…63, y 18…35), in the five formats with alpha:
/// ProRes 4444, QuickTime Animation, PNG in MOV, VP9 and VP8 WebM.
#[doc(hidden)]
pub fn write_alpha_samples(dir: &Path) -> Vec<PathBuf> {
    const SRC: &str = "color=c=red@0.0:s=64x36:d=1:r=25,format=rgba,drawbox=x=32:y=18:w=32:h=18:c=yellow@1:t=fill:replace=1";
    let files: [(&str, &[&str]); 5] = [
        ("prores4444.mov", &["-c:v", "prores_ks", "-profile:v", "4444", "-pix_fmt", "yuva444p10le"]),
        ("qtrle.mov", &["-c:v", "qtrle"]),
        ("png.mov", &["-c:v", "png"]),
        ("vp9.webm", &["-c:v", "libvpx-vp9", "-pix_fmt", "yuva420p"]),
        ("vp8.webm", &["-c:v", "libvpx", "-pix_fmt", "yuva420p", "-auto-alt-ref", "0"]),
    ];
    files
        .iter()
        .map(|(name, args)| {
            let out = dir.join(name);
            let st = command("ffmpeg")
                .and_then(|mut c| Ok(c.args(["-v", "error", "-y", "-f", "lavfi", "-i", SRC]).args(*args).arg(&out).stdin(Stdio::null()).status()?))
                .expect("ffmpeg");
            assert!(st.success(), "{name}");
            out
        })
        .collect()
}

/// Escape a path as the value of a filter option in the filter graph (`C:/x.cube` → `C\\:/x.cube`).
/// Two levels: first for the option (`:` and `'`), then for the graph (`\ ' [ ] , ;`) –
/// so even an apostrophe in the path survives both.
pub fn escape_path(p: &str) -> String {
    let opt = p.replace('\\', "/").replace(':', "\\:").replace('\'', "\\'");
    let mut out = String::with_capacity(opt.len() + 8);
    for c in opt.chars() {
        if matches!(c, '\\' | '\'' | '[' | ']' | ',' | ';') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tools_skips_or_panics() {
        assert!(tools_decision(true, false));
        assert!(tools_decision(true, true));
        assert!(!tools_decision(false, false));
        let e = std::panic::catch_unwind(|| tools_decision(false, true)).unwrap_err();
        assert!(e.downcast_ref::<&str>().is_some_and(|m| m.contains("CUTLINE_REQUIRE_TOOLS=1")));
    }

    /// Long graphs: an existing file is not rewritten (another decoder may be reading
    /// it right now); concurrent calls never see a half file, nothing is left behind.
    #[test]
    fn graph_file_is_written_once_and_never_partially() {
        let dir = tempfile::tempdir().unwrap();
        let g = "null,".repeat(20_000);
        let f = graph_file(dir.path(), &g).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), g);
        // stand-in for "being read right now": the content must not be touched
        std::fs::write(&f, "read").unwrap();
        assert_eq!(graph_file(dir.path(), &g).unwrap(), f);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "read");
        let g2 = "copy,".repeat(20_000);
        let read: Vec<String> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8)
                .map(|_| s.spawn(|| std::fs::read_to_string(graph_file(dir.path(), &g2).unwrap()).unwrap()))
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(read.iter().all(|r| *r == g2));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn escape_path_keeps_every_character() {
        // one backslash drops per level (graph, option); nothing is deleted
        assert_eq!(escape_path(r"C:\a'b[1],c;d"), r"C\\:/a\\\'b\[1\]\,c\;d");
    }

    #[test]
    fn detects_one_sided_stereo() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mk = |name: &str, pan: &str| {
            let out = dir.path().join(name);
            let st = command("ffmpeg")
                .unwrap()
                .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=2", "-af", pan, "-ac", "2"])
                .arg(&out)
                .status()
                .unwrap();
            assert!(st.success());
            out
        };
        assert_eq!(silent_channel(&mk("l.wav", "pan=stereo|c0=c0|c1=0*c0")), Some(1));
        assert_eq!(silent_channel(&mk("r.wav", "pan=stereo|c0=0*c0|c1=c0")), Some(0));
        assert_eq!(silent_channel(&mk("b.wav", "pan=stereo|c0=c0|c1=c0")), None);
    }

    fn make_clip(dir: &Path) -> PathBuf {
        let out = dir.join("t.mp4");
        let st = command("ffmpeg")
            .unwrap()
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=25:duration=2",
            ])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=2"])
            .args([
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&out)
            .status()
            .unwrap();
        assert!(st.success());
        out
    }

    /// A stream with its own graph delivers every frame of the graph on the grid of the stream frame rate,
    /// even if the graph reports another frame rate (FFmpeg 7: none at all after `setpts`, then 25).
    #[test]
    fn graph_stream_keeps_every_frame_at_the_stream_rate() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = make_clip(dir.path());
        // 20 frames (2 s at 10/s), timestamps on the 30 grid; the graph still reports 10/s
        let g = "[0:v]fps=10,setpts=N/(30*TB),scale=32:18,format=rgba[out]";
        let s = FrameStream::open_fx(&src, Time::ZERO, 32, 18, Rational::new(30, 1), Some(g)).unwrap();
        // FFmpeg 8: + 2 for the duration of the last frame (1/10 s), FFmpeg 7 does not know it (−1);
        // without frame rate at the output 9 (FFmpeg 8) or 16 (FFmpeg 7)
        let n = std::iter::from_fn(|| s.next_blocking()).count();
        assert!((19..=22).contains(&n), "{n}");
    }

    /// Retest K7: stream with a graph whose time starts mid-clip (speed 2 from clip time 20 s:
    /// `setpts=…+20 s`). With `-r` FFmpeg 8 first delivered 20 s of copies of the first frame – the
    /// layer stayed a still. Now the picture moves at once.
    #[test]
    fn graph_stream_with_a_late_clip_time_moves_at_once() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = gen(dir.path(), "run.mp4", &["-f", "lavfi", "-i", "testsrc2=s=64x36:r=30:d=4", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-g", "30"]);
        let g = "[0:v]setpts=PTS-STARTPTS,setpts=(PTS-STARTPTS)/2,fps=30/1,scale=32:18[pre];[pre]setpts=PTS-STARTPTS+round(20/TB)[pc];[pc]format=rgba[out]";
        let s = FrameStream::open_fx(&src, Time::ZERO, 32, 18, Rational::new(30, 1), Some(g)).unwrap();
        let frames: Vec<Vec<u8>> = std::iter::from_fn(|| s.next_blocking().map(|f| f.data)).take(20).collect();
        assert_eq!(frames.len(), 20);
        let distinct = frames.iter().collect::<HashSet<_>>().len();
        assert!(distinct >= 15, "{distinct} verschiedene von 20 Bildern");
    }

    /// Reverse window: every frame of the window is byte-identical to the single frame at its
    /// grid time (as the player rounds it); at the end of the file fewer frames come.
    #[test]
    fn window_frames_equal_single_frames() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = gen(dir.path(), "window.mp4", &["-f", "lavfi", "-i", "testsrc2=s=64x36:r=60:d=3", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-g", "60"]);
        let at = |i: i64| Time::from_secs_f64(i as f64 / 60.0);
        let win = decode_frames(&src, at(97), 16, 32, 18, &|_| true, None).unwrap();
        assert_eq!(win.len(), 16);
        for (k, f) in &win {
            let one = decode_frame(&src, at(97 + *k as i64), 32, 18).unwrap();
            assert!(one.data == f.data, "frame {} deviates", 97 + k);
        }
        assert_ne!(win[0].1.data, win[1].1.data, "consecutive frames");
        // keep only selected ones: the same frames at the same numbers
        let some = decode_frames(&src, at(97), 16, 32, 18, &|k| k < 3 || k == 15, None).unwrap();
        assert_eq!(some.iter().map(|x| x.0).collect::<Vec<_>>(), vec![0, 1, 2, 15]);
        assert!(some[3].1.data == win[15].1.data);
        let tail = decode_frames(&src, at(172), 16, 32, 18, &|_| true, None).unwrap();
        assert!((1..=8).contains(&tail.len()), "{} frames at the end", tail.len());
    }

    /// Window run through an effect graph (starts with `setpts`, like `cl_fx::preview_graph`): frame k is
    /// the single frame k frames after the start. FFmpeg 7.1 without `-fps_mode passthrough` gave
    /// frames 31, 32, 34, 36, … for a run from 31 (25/s output rate after `setpts`).
    #[test]
    fn graph_window_frames_equal_single_frames() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = gen(dir.path(), "fx.mp4", &["-f", "lavfi", "-i", "testsrc2=s=128x72:r=60:d=3", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-g", "60"]);
        let at = |i: i64| Time::from_secs_f64(i as f64 / 60.0);
        let graph = |off: f64| format!("[0:v]setpts=PTS-STARTPTS,scale=64:36:flags=bilinear[pre];[pre]setpts=PTS-STARTPTS+round({off:.6}/TB),eq=brightness=0.06,format=rgba[out]");
        for first in [30, 31] {
            let mut win = Vec::new();
            let read = decode_frames_each(&src, at(first), 8, 64, 36, Some(&graph(0.0)), None, &mut |k, f| win.push((k, f))).unwrap();
            assert_eq!(read, 8);
            for (k, f) in &win {
                let i = first + *k as i64;
                let one = decode_frame_fx(&src, at(i), 64, 36, Some(&graph(at(i).as_secs_f64()))).unwrap();
                assert!(one.data == f.data, "run from {first}: frame {i} differs");
            }
        }
    }

    /// Graphs over 32,767 characters (long censor paths) go through a file instead of
    /// blowing up the command line – single frame and stream. Long, not deep (like censor
    /// paths): a chain of thousands of filters overflows FFmpeg's 512 KB filter thread stack on macOS.
    #[test]
    fn long_graph_goes_through_a_file() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = make_clip(dir.path());
        let label = "l".repeat(20_000);
        let g = format!("[0:v]null[{label}];[{label}]scale=32:18,format=rgba[out]");
        assert!(g.len() > 40_000);
        assert!(decode_frame_fx(&src, Time::ZERO, 32, 18, Some(&g)).is_ok());
        let s = FrameStream::open_fx(&src, Time::ZERO, 32, 18, Rational::new(30, 1), Some(&g)).unwrap();
        assert!(s.next_blocking().is_some());
    }

    /// A URL from a project file never reaches FFmpeg (preview, thumbnail, waveform); local paths pass.
    #[test]
    fn urls_are_refused_before_ffmpeg() {
        for p in ["https://127.0.0.1:9/x.mp4", "rtmp://h/live", "concat:a.mp4|b.mp4", "file:x.mp4"] {
            assert!(is_url(Path::new(p)), "{p}");
        }
        for p in [r"C:\Videos\a.mp4", "C:/Videos/a.mp4", r"\\?\C:\a.mp4", r"\\nas\share\a b.mp4", "/home/u/a:b.mp4", "clip 1.mp4"] {
            assert!(!is_url(Path::new(p)), "{p}");
        }
        if !test_tools() {
            return;
        }
        let url = Path::new("https://127.0.0.1:9/x.mp4");
        let no = |r: Result<()>| assert!(matches!(&r, Err(MediaError::Unreadable(e)) if e == "not a local file"), "{r:?}");
        no(waveform(url, 10).map(|_| ()));
        no(decode_frame(url, Time::ZERO, 16, 16).map(|_| ()));
        assert_eq!(silent_channel(url), None);
    }

    /// Streaming peaks match the peaks computed directly from known samples (lossless WAV at the
    /// waveform rate, length not a multiple of the bucket: the last short bucket counts too).
    #[test]
    fn waveform_peaks_match_the_samples() {
        if !test_tools() {
            return;
        }
        let samples: Vec<i16> = (0..8000 * 2 + 300).map(|i: i32| ((i * 37 % 2000 - 1000) * (1 + i / 900)).clamp(-32768, 32767) as i16).collect();
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        for v in [16u32, 1 | (1 << 16), 8000, 16000, 2 | (16 << 16)] {
            wav.extend_from_slice(&v.to_le_bytes());
        }
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&data);
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("t.wav");
        std::fs::write(&f, wav).unwrap();
        let want: Vec<f32> = samples.chunks(800).map(|c| c.iter().map(|&s| (s as f32 / 32768.0).abs()).fold(0.0, f32::max)).collect();
        assert_eq!(want.len(), 21);
        assert_eq!(waveform(&f, 10).unwrap(), want);
    }

    #[test]
    fn probe_swaps_size_for_rotated_video() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = make_clip(dir.path());
        // mimic a portrait phone video: stored landscape, rotation as side data (90° and 270°:
        // the side data holds a negative and a positive angle)
        for deg in ["90", "270"] {
            let rot = dir.path().join(format!("rot{deg}.mp4"));
            let st = command("ffmpeg")
                .unwrap()
                .args(["-v", "error", "-y", "-display_rotation", deg, "-i"])
                .arg(&src)
                .args(["-c", "copy"])
                .arg(&rot)
                .status()
                .unwrap();
            assert!(st.success());
            let m = probe(&rot).unwrap();
            assert_eq!((m.width, m.height), (180, 320), "{deg}°");
        }
        assert_eq!((probe(&src).unwrap().width, probe(&src).unwrap().height), (320, 180));
    }

    #[test]
    fn source_filter_goes_before_every_use_of_the_input() {
        assert_eq!(with_source_filter("[0:v]eq[out]", "c"), "[0:v]c[sdr0];[sdr0]eq[out]");
        assert_eq!(with_source_filter("[0:v]split[a][b];[0:v]x[c]", "c"), "[0:v]c,split=2[sdr0][sdr1];[sdr0]split[a][b];[sdr1]x[c]");
        assert_eq!(with_source_filter("color=red[out]", "c"), "color=red[out]");
    }

    /// Bug: HDR phone videos (HLG, PQ in BT.2020) were shown and exported as if they were SDR: dim
    /// and pale ((149, 106, 79) came back as (89, 70, 54)). Colour patches made HDR come back as the
    /// SDR colour, in the plain decode, through a graph and from a hardware decoder if there is one.
    /// The plain decode of SDR video is exact too (it lost 2 levels of green before).
    #[test]
    fn hdr_videos_decode_as_their_sdr_colours() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let want = [[200u8, 60, 40], [40, 180, 90], [149, 108, 79], [40, 40, 40]];
        let mut src = "color=c=black:s=256x64:r=30:d=1,format=rgb24".to_string();
        for (i, [r, g, b]) in want.iter().enumerate() {
            src += &format!(",drawbox=x={}:y=0:w=64:h=64:color=0x{r:02x}{g:02x}{b:02x}:t=fill", i * 64);
        }
        let make = |t: &str, npl: &str| format!("format=gbrpf32le,zscale=tin=bt709:pin=bt709:min=gbr:rin=full:npl={npl}:t={t}:p=bt2020:m=2020_ncl:r=tv,format=yuv420p10le");
        let x265 = ["-c:v", "libx265", "-x265-params", "lossless=1:log-level=error", "-color_primaries", "bt2020", "-colorspace", "bt2020nc", "-color_range", "tv"];
        let cases = [
            ("hlg.mp4", make("arib-std-b67", "100"), Some(Hdr::Hlg), &x265[..], Some("arib-std-b67")),
            ("pq.mp4", make("smpte2084", "203"), Some(Hdr::Pq), &x265[..], Some("smpte2084")),
            ("sdr.mp4", "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv".into(), None, &["-c:v", "libx264", "-qp", "0"][..], None),
        ];
        let mut bad = Vec::new();
        for (name, vf, kind, enc, trc) in cases {
            let f = dir.path().join(name);
            let mut c = command("ffmpeg").unwrap();
            c.args(["-v", "error", "-y", "-f", "lavfi", "-i", &src, "-vf", &vf]).args(enc);
            if let Some(t) = trc {
                c.args(["-color_trc", t]);
            }
            assert!(c.arg(&f).status().unwrap().success(), "{name}");
            assert_eq!(hdr(&f), kind, "{name}");
            let graph = "[0:v]scale=256:64:flags=bilinear+full_chroma_int,format=rgba[out]";
            let mut frames = vec![("plain", decode_frame(&f, Time::ZERO, 256, 64).unwrap()), ("graph", decode_frame_fx(&f, Time::ZERO, 256, 64, Some(graph)).unwrap())];
            if let Some(a) = hwaccel() {
                if let Ok((fr, _)) = decode_once(&f, Time::ZERO, 256, 64, None, Some(a), None) {
                    frames.push(("hardware", fr));
                }
            }
            for (how, fr) in frames {
                for (i, w) in want.iter().enumerate() {
                    let p = ((32 * 256 + i * 64 + 32) * 4) as usize;
                    let err = (0..3).map(|k| (fr.data[p + k] as i32 - w[k] as i32).abs()).max().unwrap();
                    // PQ: the roll-off lifts a dark channel of a saturated colour by up to 3
                    if err > 3 {
                        bad.push(format!("{name} {how}: patch {i} {:?} instead of {w:?}", &fr.data[p..p + 3]));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// A JPEG or TGA still on the timeline stayed black, without tile and thumbnail: FFmpeg reads
    /// such a file as a one-picture sequence, and a seek before the input (even to 0) ends it.
    #[test]
    fn stills_read_as_a_sequence_decode_at_zero() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // 736 px: a JPEG under 2 kB is recognised by its content and was never affected
        for name in ["s.jpg", "s.tga", "s.png"] {
            let img = dir.path().join(name);
            let st = command("ffmpeg").unwrap().args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=0x1A2360:size=736x736", "-frames:v", "1"]).arg(&img).status().unwrap();
            assert!(st.success());
            let f = decode_frame(&img, Time::ZERO, 32, 32).unwrap_or_else(|e| panic!("{name}: {e}"));
            let px = &f.data[..3];
            assert!(px[2] > px[0] + 40 && px[2] > px[1] + 40, "{name}: blue expected, got {px:?}");
            let mut n = 0;
            decode_frames_each(&img, Time::ZERO, 4, 32, 32, None, None, &mut |_, _| n += 1).unwrap_or_else(|e| panic!("{name} window: {e}"));
            assert_eq!(n, 1, "{name}: one picture");
        }
        assert!(seek_args(0.0).is_empty());
        assert_eq!(seek_args(1.5), ["-ss", "1.500000"]);
    }

    #[test]
    fn missing_frame_error_names_time_and_file() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let clip = make_clip(dir.path());
        // after the last frame: FFmpeg delivers nothing and reports nothing either
        let e = decode_frame(&clip, Time::from_millis(2500), 32, 18).unwrap_err().to_string();
        assert!(e.contains("no frame at 2.500 s") && e.contains("t.mp4"), "{e}");
        assert!(decode_frame(&clip, Time::from_millis(1900), 32, 18).is_ok());
    }

    #[test]
    fn probe_decode_and_stream() {
        if !test_tools() {
            eprintln!("FFmpeg missing, test skipped");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let clip = make_clip(dir.path());
        let m = probe(&clip).unwrap();
        assert_eq!(m.kind, MediaKind::Video);
        assert_eq!((m.width, m.height), (320, 180));
        assert_eq!(m.fps, Some(Rational::new(25, 1)));
        assert!(m.has_audio);
        assert!((m.duration.as_secs_f64() - 2.0).abs() < 0.1);

        let (w, h) = fit_size(m.width, m.height, 160, 160);
        assert_eq!((w, h), (160, 90));
        let f = decode_frame(&clip, Time::from_secs_f64(1.0), w, h).unwrap();
        assert_eq!(f.data.len(), (160 * 90 * 4) as usize);

        let s =
            FrameStream::open(&clip, Time::from_secs_f64(1.0), w, h, Rational::new(25, 1)).unwrap();
        let mut n = 0;
        while s.next_blocking().is_some() {
            n += 1;
        }
        assert!((23..=27).contains(&n), "{n} frames from 1 s, expected ~25");
    }

    #[test]
    fn waveform_has_expected_resolution() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let clip = make_clip(dir.path());
        let w = waveform(&clip, 50).unwrap();
        assert!((95..=105).contains(&w.len()), "{}", w.len());
        assert!(
            w.iter().any(|v| *v > 0.1),
            "sine (amplitude 1/8) should show a peak"
        );
    }

    #[test]
    fn dropping_full_stream_does_not_deadlock() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let clip = make_clip(dir.path());
        let s = FrameStream::open(&clip, Time::ZERO, 64, 36, Rational::new(25, 1)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500)); // channel fills up (makes the case likely, not required)
        // a deadlock never returns; the generous limit only turns a hang into a failure
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(s);
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(Duration::from_secs(30)).is_ok(), "drop of a full stream hangs");
    }

    #[test]
    fn hw_slots_are_limited() {
        let n = AtomicUsize::new(0);
        assert!((0..3).all(|_| take_slot(&n, 3)));
        assert!(!take_slot(&n, 3), "vierter Hardware-Decoder");
        n.fetch_sub(1, Ordering::AcqRel);
        assert!(take_slot(&n, 3));
        assert!(!take_slot(&AtomicUsize::new(0), 0));
    }

    #[test]
    fn killed_job_returns_cancelled() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let clip = make_clip(dir.path());
        let k = KillSwitch::default();
        k.kill();
        let spawns = || SPAWNS.with(|s| s.get());
        let before = spawns();
        let r = decode_frame_opts(&clip, Time::from_millis(500), 32, 18, None, false, Some(&k));
        assert!(matches!(r, Err(MediaError::Cancelled)));
        assert_eq!(spawns(), before, "a job killed before its start spawns no process");
        let (f, info) =
            decode_frame_opts(&clip, Time::from_millis(500), 32, 18, None, false, Some(&KillSwitch::default())).unwrap();
        assert_eq!((f.data.len(), info.hw), (32 * 18 * 4, false));
        assert_eq!(spawns(), before + 1);
    }

    /// Serializes the hardware tests: together they could take all [`MAX_HW_DECODERS`] slots, and a
    /// test whose probe got hardware would then see its stream fall back to software.
    static HW_TESTS: Mutex<()> = Mutex::new(());

    fn mean_diff(a: &[u8], b: &[u8]) -> f64 {
        a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as f64).sum::<f64>() / a.len().max(1) as f64
    }

    /// Hardware and software decoding deliver the same frame at the same position (tolerance
    /// for rounding in color conversion). Skipped without a hardware decoder.
    #[test]
    fn hw_and_sw_frames_match() {
        if !test_tools() {
            return;
        }
        if hwaccel().is_none() {
            eprintln!("skipped (no hardware decoder)");
            return;
        }
        let _hw = HW_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let clip = gen(
            dir.path(),
            "hd.mp4",
            &["-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=30:d=2", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-g", "15"],
        );
        let at = Time::from_millis(1234);
        let (sw, _) = decode_frame_opts(&clip, at, 480, 270, None, false, None).unwrap();
        let (hw, info) = decode_frame_opts(&clip, at, 480, 270, None, true, None).unwrap();
        if !info.hw {
            eprintln!("no hardware decoder: comparison skipped");
            return;
        }
        let d = mean_diff(&sw.data, &hw.data);
        assert!(d < 2.0, "mean deviation HW/SW {d:.2}");
        // stream: same frame count and same first frame
        let count = |hw: bool| {
            let s = FrameStream::open_opts(&clip, Time::from_secs_f64(1.0), 480, 270, Rational::new(30, 1), None, if hw { Hw::On } else { Hw::Off }).unwrap();
            let first = s.next_blocking().unwrap();
            (1 + std::iter::from_fn(|| s.next_blocking()).count(), first.data)
        };
        let (n_sw, f_sw) = count(false);
        let (n_hw, f_hw) = count(true);
        assert_eq!(n_sw, n_hw);
        assert!(mean_diff(&f_sw, &f_hw) < 2.0);
    }

    /// Hardware stream starts in software (first frame faster) and the hardware takes over
    /// without a jump: every frame equals that of the pure software stream, none missing or doubled.
    #[test]
    fn hw_stream_starts_in_software_and_takes_over_seamlessly() {
        if !test_tools() {
            return;
        }
        if hwaccel().is_none() {
            eprintln!("skipped (no hardware decoder)");
            return;
        }
        let _hw = HW_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let clip = gen(
            dir.path(),
            "lang.mp4",
            &["-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=30:d=8", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-g", "120"],
        );
        let works = decode_frame_opts(&clip, Time::from_secs_f64(3.0), 320, 180, None, true, None).is_ok_and(|(_, i)| i.hw);
        // fetch at playback pace (otherwise software is done before the hardware starts)
        let frames = |hw: bool| {
            let s = FrameStream::open_opts(&clip, Time::from_secs_f64(3.0), 320, 180, Rational::new(30, 1), None, if hw { Hw::AfterSoftware } else { Hw::Off }).unwrap();
            let v: Vec<Vec<u8>> = std::iter::from_fn(|| {
                std::thread::sleep(Duration::from_millis(20));
                s.next_blocking().map(|f| f.data)
            })
            .collect();
            (v, s.hw_from())
        };
        let (sw, none) = frames(false);
        assert_eq!(none, None);
        let (hw, from) = frames(true);
        eprintln!("hardware from frame {from:?} of {}", hw.len());
        assert_ne!(from, Some(0), "first frame from software");
        if works {
            assert!(from.is_some(), "hardware takes over");
        }
        assert_eq!(sw.len(), hw.len(), "no frame missing or doubled");
        for (i, (a, b)) in sw.iter().zip(&hw).enumerate() {
            assert!(mean_diff(a, b) < 2.0, "frame {i} deviates");
        }
    }

    /// If the hardware path fails (here: file without a frame at the end), no false
    /// "broken" mark results as long as software has no frame either. The positive case (hardware
    /// fails, software works → remembered) needs a file only the hardware decoder rejects; FFmpeg
    /// falls back to software by itself for unsupported formats, so there is no such test file.
    #[test]
    fn hw_failure_is_only_remembered_when_software_works() {
        if !test_tools() {
            return;
        }
        if hwaccel().is_none() {
            eprintln!("skipped (no hardware decoder)");
            return;
        }
        let _hw = HW_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let clip = make_clip(dir.path());
        assert!(decode_frame_opts(&clip, Time::from_secs_f64(9.0), 32, 18, None, true, None).is_err());
        assert!(!hw_decode_failed(&clip));
    }

    /// Stream `Hw::On` of `clip` whose hardware process is the fake `args`; frames as fetched
    /// (each at most 30 s apart, then the list ends), software processes started
    fn fake_hw_stream(clip: &Path, args: &'static [&'static str], frames: usize) -> (Vec<Vec<u8>>, u32, Option<u64>) {
        FAKE_HW.lock().unwrap().push((clip.to_path_buf(), args, 0));
        let s = FrameStream::open_opts(clip, Time::ZERO, 32, 18, Rational::new(30, 1), None, Hw::On).unwrap();
        let mut got = Vec::new();
        'frames: while got.len() < frames {
            // polled with a far deadline: without the fallback the silent fake blocks for good
            let until = std::time::Instant::now() + Duration::from_secs(30);
            while std::time::Instant::now() < until {
                match s.try_next() {
                    Ok(Some(f)) => {
                        got.push(f.data);
                        continue 'frames;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                    Err(()) => break 'frames,
                }
            }
            break;
        }
        let from = s.hw_from();
        drop(s);
        let mut fakes = FAKE_HW.lock().unwrap();
        let i = fakes.iter().position(|f| f.0 == clip).unwrap();
        (got, fakes.remove(i).2, from)
    }

    fn red(f: &[u8]) -> bool {
        f.chunks_exact(4).all(|p| p[0] > 200 && p[1] < 60 && p[2] < 60)
    }

    /// A hardware decoder that stays alive without a first frame: software takes over after the
    /// limit. Review finding: one slow start marked the file for the whole session; now the first
    /// timeout only moves that stream to software, the second one remembers the file.
    #[test]
    fn silent_hw_stream_falls_back_to_software() {
        if !test_tools() || hwaccel().is_none() {
            return;
        }
        let _hw = HW_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let clip = make_clip(dir.path());
        // runs in real time until killed and never writes a frame
        let (frames, sw, from) = fake_hw_stream(&clip, &["-re", "-f", "lavfi", "-i", "anullsrc", "-f", "null", "-"], 1);
        assert_eq!(frames.len(), 1, "a software frame arrives");
        assert!(!red(&frames[0]));
        assert_eq!((sw, from), (1, None));
        assert!(!hw_decode_failed(&clip), "one slow start does not mark the file");
        let (frames, sw, from) = fake_hw_stream(&clip, &["-re", "-f", "lavfi", "-i", "anullsrc", "-f", "null", "-"], 1);
        assert_eq!((frames.len(), sw, from), (1, 1, None), "software again");
        assert!(hw_decode_failed(&clip), "the second timeout remembers the file");
    }

    /// A hardware decoder that delivers its first frame in time keeps the stream: no software
    /// process, also not when the next frame comes only after a pause longer than the limit.
    #[test]
    fn hw_stream_with_first_frame_keeps_hardware_through_a_pause() {
        if !test_tools() || hwaccel().is_none() {
            return;
        }
        let _hw = HW_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let clip = make_clip(dir.path());
        // first frame at once, the next 3 s later (> FAKE_HW_LIMIT); FFmpeg holds each frame back
        // until the following one, hence two frames at the start
        const SRC: &str = "color=c=red:s={size}:r=30,select='lt(n\\,2)+gte(n\\,90)',realtime=limit=10";
        let (frames, sw, _) = fake_hw_stream(&clip, &["-f", "lavfi", "-i", SRC, "-pix_fmt", "rgba", "-f", "rawvideo", "-"], 3);
        assert_eq!(frames.len(), 3);
        assert!(frames.iter().all(|f| red(f)), "both frames from the hardware process");
        assert_eq!(sw, 0, "no software process");
        assert!(!hw_decode_failed(&clip));
    }

    /// Measurement test (manual): single frame from the original at 10 positions, software against
    /// hardware, wall clock and CPU time of the FFmpeg. Needs a hardware decoder and the files under
    /// `F:/cutline-testmedien` (missing ones are left out, so without them it checks nothing).
    /// `cargo test --release -p cl-media -- --ignored --nocapture measure_still_frames`
    #[test]
    #[ignore]
    fn measure_still_frames() {
        let files = [
            "F:/cutline-testmedien/1080p60_gop10s.mp4",
            "F:/cutline-testmedien/4k60_h264_80mbit.mp4",
            "F:/cutline-testmedien/4k60_hevc10_50mbit.mp4",
        ];
        for f in files.iter().map(Path::new).filter(|p| p.is_file()) {
            let m = probe(f).unwrap();
            let (w, h) = fit_size(m.width, m.height, 696, 392);
            // alternating SW and HW at the same position: same load for both
            let mut wall = [Vec::new(), Vec::new()];
            let mut cpu = [Duration::ZERO; 2];
            let mut used_hw = 0;
            for i in 0..10 {
                let at = Time::from_secs_f64(m.duration.as_secs_f64() * (i as f64 + 0.37) / 10.5);
                for hw in [false, true] {
                    let t = std::time::Instant::now();
                    let (_, info) = decode_frame_opts(f, at, w, h, None, hw, None).unwrap();
                    wall[hw as usize].push(t.elapsed().as_millis() as u64);
                    cpu[hw as usize] += info.cpu.unwrap_or_default();
                    used_hw += info.hw as u32;
                }
            }
            for (i, label) in ["SW", "HW"].iter().enumerate() {
                wall[i].sort();
                println!(
                    "{} {label}: median {} ms, max {} ms, CPU per frame {} ms",
                    f.file_name().unwrap().to_string_lossy(),
                    wall[i][5],
                    wall[i][9],
                    cpu[i].as_millis() / 10
                );
            }
            assert_eq!(used_hw, 10, "hardware path not used");
        }
    }

    #[test]
    fn probe_image_and_garbage() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // bug (window test of 0.19.1): an SVG was taken as an image, but nothing can decode it
        let svg = dir.path().join("b.svg");
        std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#).unwrap();
        assert!(matches!(probe(&svg), Err(MediaError::Unreadable(_))));
        let png = dir.path().join("frame.png");
        let st = command("ffmpeg")
            .unwrap()
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=red:size=64x32",
                "-frames:v",
                "1",
            ])
            .arg(&png)
            .status()
            .unwrap();
        assert!(st.success());
        let m = probe(&png).unwrap();
        assert_eq!(m.kind, MediaKind::Image);
        assert_eq!((m.width, m.height), (64, 32));

        let bad = dir.path().join("broken.mp4");
        std::fs::write(&bad, b"no video").unwrap();
        assert!(matches!(probe(&bad), Err(MediaError::Unreadable(_))));
    }

    #[test]
    fn fit_size_edge_cases() {
        assert_eq!(fit_size(0, 0, 100, 50), (100, 50));
        assert_eq!(fit_size(1920, 1080, 0, 0), (2, 2));
        assert_eq!(fit_size(10000, 1, 640, 360), (640, 2));
        assert_eq!(fit_size(1, 10000, 640, 360), (2, 360));
        assert_eq!(fit_size(u32::MAX, u32::MAX, 101, 101), (100, 100));
        let (w, h) = fit_size(1080, 1920, 1920, 1080);
        assert!(w % 2 == 0 && h == 1080 && w <= 1920);
    }

    fn gen(dir: &Path, name: &str, args: &[&str]) -> PathBuf {
        let out = dir.join(name);
        let st = command("ffmpeg")
            .unwrap()
            .args(["-v", "error", "-y"])
            .args(args)
            .args(["-threads", "2"])
            .arg(&out)
            .status()
            .unwrap();
        assert!(st.success(), "{name}");
        out
    }

    /// Alpha of the pixel (x, y) of a 64×36 frame
    fn alpha_at(f: &RgbaFrame, x: usize, y: usize) -> u8 {
        assert_eq!((f.width, f.height), (64, 36));
        f.data[(y * 64 + x) * 4 + 3]
    }

    #[test]
    fn probe_and_decode_keep_alpha() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for p in write_alpha_samples(dir.path()) {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            assert!(probe(&p).unwrap().has_alpha, "{name}: probe should report alpha");
            // a fresh path (no probe in this session): the decoder must be found on its own, as for
            // a project loaded with `has_alpha` already stored
            let copy = dir.path().join(format!("copy-{name}"));
            std::fs::copy(&p, &copy).unwrap();
            for src in [&p, &copy] {
                let f = decode_frame(src, Time::ZERO, 64, 36).unwrap();
                assert_eq!(alpha_at(&f, 4, 4), 0, "{name}: single frame, transparent corner");
                assert_eq!(alpha_at(&f, 48, 27), 255, "{name}: single frame, opaque box");
                assert!(f.data[(27 * 64 + 48) * 4] > 200 && f.data[(27 * 64 + 48) * 4 + 1] > 200, "{name}: box stays yellow");
            }
            let s = FrameStream::open(&p, Time::ZERO, 64, 36, Rational::new(25, 1)).unwrap();
            let f = s.next_blocking().unwrap();
            assert_eq!((alpha_at(&f, 4, 4), alpha_at(&f, 48, 27)), (0, 255), "{name}: playback stream");
            let w = decode_frames(&p, Time::ZERO, 3, 64, 36, &|_| true, None).unwrap();
            assert_eq!((alpha_at(&w[2].1, 4, 4), alpha_at(&w[2].1, 48, 27)), (0, 255), "{name}: reverse window");
        }
    }

    #[test]
    fn opaque_files_have_no_alpha() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = ["-f", "lavfi", "-i", "testsrc2=s=64x36:r=25:d=1"];
        for (name, args) in [
            ("h264.mp4", &["-c:v", "libx264", "-pix_fmt", "yuv420p"][..]),
            ("prores422.mov", &["-c:v", "prores_ks", "-profile:v", "2"]),
            ("plain.webm", &["-c:v", "libvpx-vp9"]),
        ] {
            let p = gen(dir.path(), name, &[&src[..], args].concat());
            let m = probe(&p).unwrap();
            assert!(!m.has_alpha, "{name}");
            assert!(!probe_alpha(&p).unwrap(), "{name}");
            assert!(decoder_args(&p).is_empty(), "{name}: default decoder");
        }
    }

    #[test]
    fn probe_unusual_files() {
        if !test_tools() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty.mp4");
        std::fs::write(&empty, b"").unwrap();
        assert!(probe(&empty).is_err());
        assert!(probe(&dir.path().join("missing.mp4")).is_err());
        assert!(probe(dir.path()).is_err(), "Folder");
        // audio only
        let a = gen(dir.path(), "sound ä.m4a", &["-f", "lavfi", "-i", "sine=d=1", "-c:a", "aac"]);
        let m = probe(&a).unwrap();
        assert_eq!((m.kind, m.fps, m.width, m.has_audio), (MediaKind::Audio, None, 0, true));
        // image only, 23.976 fps, umlaut/emoji in the name
        let v = gen(dir.path(), "Image ö 🎬.mp4", &["-f", "lavfi", "-i", "testsrc2=s=64x36:r=24000/1001:d=1", "-pix_fmt", "yuv420p"]);
        let m = probe(&v).unwrap();
        assert_eq!((m.kind, m.has_audio), (MediaKind::Video, false));
        assert_eq!(m.fps, Some(cl_core::Rational::new(24000, 1001)));
        // a single frame as video
        let one = gen(dir.path(), "four.mp4", &["-f", "lavfi", "-i", "testsrc2=s=64x36:r=25:d=0.04", "-pix_fmt", "yuv420p"]);
        let m = probe(&one).unwrap();
        assert_eq!((m.kind, m.width, m.height), (MediaKind::Video, 64, 36));
        // truncated file: a clean "unreadable" error or the video as it is, never a crash
        let data = std::fs::read(&v).unwrap();
        let cut = dir.path().join("half.mp4");
        std::fs::write(&cut, &data[..data.len() / 2]).unwrap();
        match probe(&cut) {
            Ok(m) => assert_eq!((m.kind, m.width, m.height), (MediaKind::Video, 64, 36), "{m:?}"),
            Err(e) => assert!(matches!(e, MediaError::Unreadable(_)), "{e:?}"),
        }
        // frame after the end, frame from garbage, stream from garbage: error instead of crash/hang
        assert!(decode_frame(&v, Time::from_secs_f64(50.0), 32, 18).is_err());
        assert!(decode_frame(&empty, Time::ZERO, 32, 18).is_err());
        assert!(decode_frame(&a, Time::ZERO, 32, 18).is_err(), "no frame in audio");
        let s = FrameStream::open(&empty, Time::ZERO, 32, 18, cl_core::Rational::new(25, 1)).unwrap();
        assert!(s.next_blocking().is_none());
        assert!(waveform(&empty, 50).is_err());
        assert!(waveform(&v, 50).map(|w| w.is_empty()).unwrap_or(true), "video without audio");
        let w = waveform(&a, 0).unwrap();
        assert!(!w.is_empty());
        assert_eq!(silent_channel(&a), None, "Mono");
        assert_eq!(silent_channel(&v), None, "without audio");
    }
}
