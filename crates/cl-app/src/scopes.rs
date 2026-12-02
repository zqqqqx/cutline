//! Scopes over the player: luma histogram and RGB parade of the shown picture.
//!
//! shortcut: there is no composed CPU frame of the preview (layers are drawn as GPU meshes), so the
//! scopes read the topmost visible media layer's decoded frame (with its effects and adjustments,
//! without texts, stickers, opacity or the layers below); upgrade to a GPU read-back of the
//! composed canvas if that ever matters.

use std::collections::HashMap;

use cl_core::ClipId;
use eframe::egui::{self, pos2, vec2, Color32, Rect};

use crate::app::App;

/// Width of the measured copy
const MAX_W: usize = 256;
/// Columns per channel and levels of the parade texture
const COLS: usize = 96;
const ROWS: usize = 128;
const HIST_H: usize = 48;
/// Measurement interval while playing (s)
const PLAY_GAP: f64 = 0.2;

/// Point-sampled small copy of a frame (RGBA).
#[derive(Clone)]
pub struct Small {
    pub w: usize,
    pub data: Vec<u8>,
}

pub fn downsample(f: &cl_media::RgbaFrame) -> Small {
    let (fw, fh) = (f.width as usize, f.height as usize);
    let step = fw.div_ceil(MAX_W).max(1);
    let w = fw.div_ceil(step);
    let mut data = Vec::with_capacity(w * fh.div_ceil(step) * 4);
    for y in (0..fh).step_by(step) {
        for x in (0..fw).step_by(step) {
            let i = (y * fw + x) * 4;
            data.extend_from_slice(f.data.get(i..i + 4).unwrap_or(&[0; 4]));
        }
    }
    Small { w, data }
}

fn luma(p: &[u8]) -> usize {
    ((299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32 + 500) / 1000) as usize
}

/// Luma histogram (256 bins).
pub fn histogram(s: &Small) -> [u32; 256] {
    let mut h = [0u32; 256];
    for p in s.data.chunks_exact(4) {
        h[luma(p).min(255)] += 1;
    }
    h
}

/// RGB parade: for channel `c`, column `x` (of `cols`) and level `l` (of `rows`, 0 = black) the
/// number of samples, at `(c * cols + x) * rows + l`.
pub fn parade(s: &Small, cols: usize, rows: usize) -> Vec<u32> {
    let mut v = vec![0u32; 3 * cols * rows];
    if s.w == 0 {
        return v;
    }
    for (i, p) in s.data.chunks_exact(4).enumerate() {
        let x = (i % s.w) * cols / s.w;
        for c in 0..3 {
            v[(c * cols + x) * rows + p[c] as usize * rows / 256] += 1;
        }
    }
    v
}

/// Histogram above, parade below, as one image (transparent background).
fn image(s: &Small) -> egui::ColorImage {
    let w = 3 * COLS;
    let mut img = egui::ColorImage::new([w, HIST_H + 4 + ROWS], Color32::TRANSPARENT);
    let hist = histogram(s);
    let peak = hist.iter().copied().max().unwrap_or(0).max(1) as f32;
    for x in 0..w {
        let n = hist[x * 256 / w] as f32 / peak;
        let top = HIST_H - (n * HIST_H as f32).round() as usize;
        for y in top..HIST_H {
            img.pixels[y * w + x] = Color32::from_white_alpha(200);
        }
    }
    let par = parade(s, COLS, ROWS);
    // samples falling in one column bucket
    let per_col = (s.data.len() / 4).max(1) as f32 / COLS as f32;
    for c in 0..3 {
        for x in 0..COLS {
            for l in 0..ROWS {
                let n = par[(c * COLS + x) * ROWS + l];
                if n == 0 {
                    continue;
                }
                let a = ((n as f32 / per_col * 12.0).sqrt().min(1.0) * 255.0) as u8;
                let mut rgb = [60u8; 3];
                rgb[c] = 255;
                img.pixels[(HIST_H + 4 + ROWS - 1 - l) * w + c * COLS + x] = Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], a);
            }
        }
    }
    img
}

#[derive(Default)]
pub struct Scopes {
    pub on: bool,
    /// latest small copy per clip and when it came (UI time)
    small: HashMap<ClipId, (Small, f64, u64)>,
    serial: u64,
    /// what the texture shows: (clip, serial)
    shown: Option<(ClipId, u64)>,
    tex: Option<egui::TextureHandle>,
}

impl Scopes {
    /// A decoded frame for `clip` arrived. Only when on (switching on fetches the shown frames again);
    /// while playing at most every [`PLAY_GAP`].
    pub fn feed(&mut self, clip: ClipId, f: &cl_media::RgbaFrame, playing: bool, now: f64) {
        if !self.on || (playing && self.small.get(&clip).is_some_and(|s| now - s.1 < PLAY_GAP)) {
            return;
        }
        self.serial += 1;
        self.small.insert(clip, (downsample(f), now, self.serial));
    }

    /// Draw over the top right corner of `view`. `layers`: clip ids bottom first.
    pub fn show(&mut self, ui: &mut egui::Ui, view: Rect, layers: &[ClipId]) {
        self.small.retain(|id, _| layers.contains(id));
        if !self.on {
            self.shown = None;
            self.tex = None;
            return;
        }
        let Some((&top, (s, _, serial))) = layers.iter().rev().find_map(|id| self.small.get_key_value(id)) else {
            return;
        };
        if self.shown != Some((top, *serial)) {
            let img = image(s);
            match &mut self.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.tex = Some(ui.ctx().load_texture("scopes", img, egui::TextureOptions::LINEAR)),
            }
            self.shown = Some((top, *serial));
        }
        let Some(tex) = &self.tex else { return };
        let size = vec2(240.0, 240.0 * (HIST_H + 4 + ROWS) as f32 / (3 * COLS) as f32);
        let r = Rect::from_min_size(pos2(view.right() - size.x - 16.0, view.top() + 8.0), size + vec2(8.0, 8.0));
        // the panel takes the clicks on itself, nothing outside it
        ui.interact(r, egui::Id::new("scopes-panel"), egui::Sense::click_and_drag());
        let p = ui.painter_at(view);
        p.rect_filled(r, 6.0, Color32::from_black_alpha(170));
        p.image(tex.id(), r.shrink(4.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
}

impl App {
    pub fn toggle_scopes(&mut self) {
        self.scopes.on = !self.scopes.on;
        if self.scopes.on {
            // frames while off were not measured: the shown ones come once more
            self.core.forget_stills();
        }
        self.save_last_used();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32, px: impl Fn(u32, u32) -> u8) -> cl_media::RgbaFrame {
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = px(x, y);
                data.extend([v, v, v, 255]);
            }
        }
        cl_media::RgbaFrame { width: w, height: h, data }
    }

    #[test]
    fn flat_gray_is_one_bin_and_one_line() {
        let s = downsample(&frame(640, 360, |_, _| 128));
        assert!(s.w <= MAX_W && s.data.len() % (s.w * 4) == 0);
        let h = histogram(&s);
        assert_eq!(h[128] as usize, s.data.len() / 4);
        assert_eq!(h.iter().filter(|&&n| n > 0).count(), 1);
        let p = parade(&s, 16, 64);
        for c in 0..3 {
            for x in 0..16 {
                let col = &p[(c * 16 + x) * 64..][..64];
                assert_eq!(col.iter().filter(|&&n| n > 0).count(), 1, "one level per column");
                assert!(col[32] > 0);
            }
        }
    }

    #[test]
    fn a_ramp_is_an_even_histogram_and_a_diagonal() {
        let s = downsample(&frame(256, 8, |x, _| x as u8));
        let h = histogram(&s);
        assert!(h.iter().all(|&n| n == 8), "{h:?}");
        let (cols, rows) = (16, 16);
        let p = parade(&s, cols, rows);
        for c in 0..3 {
            for x in 0..cols {
                let col = &p[(c * cols + x) * rows..][..rows];
                // column x holds exactly level x: the diagonal
                assert_eq!(col[x], 8 * 16, "channel {c} column {x}: {col:?}");
            }
        }
    }

    #[test]
    fn scopes_toggle_persists() {
        let on = crate::quick::last_used(r#"{"scopes": true}"#).5;
        let off = crate::quick::last_used("").5;
        assert!(on && !off);
    }

    #[test]
    fn playing_measures_at_a_reduced_rate() {
        let mut s = Scopes { on: true, ..Default::default() };
        let id = ClipId::new();
        let f = frame(64, 36, |_, _| 10);
        s.feed(id, &f, true, 1.0);
        s.feed(id, &f, true, 1.05);
        assert_eq!(s.small[&id].2, 1, "the second frame came too soon");
        s.feed(id, &f, true, 1.3);
        assert_eq!(s.small[&id].2, 2);
        s.feed(id, &f, false, 1.31);
        assert_eq!(s.small[&id].2, 3, "stopped: every frame");
    }

    /// Off: no frame is copied, also when stopped or scrubbing (each copy costs the UI thread)
    #[test]
    fn off_measures_nothing() {
        let mut s = Scopes::default();
        let f = frame(64, 36, |_, _| 10);
        for playing in [false, true] {
            s.feed(ClipId::new(), &f, playing, 1.0);
        }
        assert!(s.small.is_empty() && s.serial == 0);
    }
}
