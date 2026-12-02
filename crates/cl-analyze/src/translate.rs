//! Offline translation of captions with OPUS-MT (Helsinki-NLP, Marian transformer) as ONNX:
//! encoder + decoder with cache (int8), SentencePiece for the source text, greedy search.
//!
//! Captions are joined into sentences first (a sentence often runs over several captions), each
//! sentence is translated as a whole and its words are spread back over the same captions.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ort::value::{DynValue, Tensor};

use crate::asr::Segment;
use crate::{session_threads, Models};

/// Folder of the translation models in the model folder
pub const MODEL_DIR: &str = "opus-mt";
/// Directions the model package brings (source, target)
pub const PAIRS: [(&str, &str); 2] = [("de", "en"), ("en", "de")];
/// Files of the package (relative to [`MODEL_DIR`])
pub const FILES: [&str; 7] = ["de-en-encoder.onnx", "de-en-decoder.onnx", "en-de-encoder.onnx", "en-de-decoder.onnx", "de.spm", "en.spm", "vocab.json"];

/// End of sequence and padding (= decoder start) in the Marian vocabulary
const EOS: i64 = 0;
const PAD: i64 = 58100;
/// A pause this long (s) between two captions ends a sentence
const GAP: f64 = 1.0;
/// At most this many captions / characters per sentence (the model reads at most 512 tokens)
const MAX_LINES: usize = 8;
const MAX_CHARS: usize = 400;
/// Most source tokens the model reads (its position table), the end token included
const MAX_TOKENS: usize = 512;
/// Threads per model: one sentence at a time is small work, more threads only wait on each other
/// (measured: 2 threads 136–188 ms per 10-word sentence, 8 threads 363 ms on a busy 6-core CPU)
const THREADS: usize = 2;

/// Captions that form one sentence: consecutive lines until one ends with sentence punctuation
/// (closing quotes or brackets after it allowed) or a pause of more than [`GAP`] follows.
/// An empty caption stands alone. The ranges cover every caption once, in order.
pub fn sentences(segs: &[Segment]) -> Vec<Range<usize>> {
    let blank = |s: &Segment| s.text.trim().is_empty();
    let mut out = Vec::new();
    let (mut a, mut chars) = (0, 0);
    for (i, s) in segs.iter().enumerate() {
        chars += s.text.chars().count() + 1;
        let end = s.text.trim_end().trim_end_matches(['"', '\'', '“', '”', '„', '«', '»', ')', ']']).ends_with(['.', '!', '?', '…', ';']);
        let next = segs.get(i + 1);
        if blank(s)
            || end
            || next.is_none_or(|n| blank(n) || n.start - s.end > GAP)
            || i + 1 - a >= MAX_LINES
            || chars + next.map_or(0, |n| n.text.chars().count()) > MAX_CHARS
        {
            out.push(a..i + 1);
            (a, chars) = (i + 1, 0);
        }
    }
    out
}

/// The words of `text` spread over lines in proportion to `weights` (the source words per line):
/// as many lines as weights, every line gets at least one word while there are enough.
pub fn spread(text: &str, weights: &[usize]) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let total: usize = weights.iter().map(|w| (*w).max(1)).sum();
    let (mut at, mut cum) = (0, 0);
    weights
        .iter()
        .enumerate()
        .map(|(i, w)| {
            cum += (*w).max(1);
            let left = weights.len() - 1 - i;
            let end = if left == 0 {
                words.len()
            } else {
                ((words.len() * cum + total / 2) / total).min(words.len().saturating_sub(left)).max(at + 1).min(words.len())
            };
            let line = words[at..end].join(" ");
            at = end;
            line
        })
        .collect()
}

/// Translate the captions `segs` from `from` to `to` (language codes of [`PAIRS`]): one text per
/// caption, same order and count (timing stays with the caller).
pub fn translate(models: &Models, segs: &[Segment], from: &str, to: &str, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Vec<String>, String> {
    let mut m = Marian::load(models, from, to)?;
    translate_with(segs, |s| m.text(s), progress, cancel)
}

/// `text` in pieces that each `fits`: halved while one does not, at a space near the middle (after
/// sentence punctuation or a comma when there is one in the middle half), without spaces at a character.
/// Joined with spaces the pieces give `text` again (whitespace runs at the cuts become one space).
fn split_to_fit(text: &str, fits: &mut dyn FnMut(&str) -> Result<bool, String>) -> Result<Vec<String>, String> {
    if fits(text)? {
        return Ok(vec![text.to_string()]);
    }
    let Some(at) = cut(text) else { return Ok(vec![text.to_string()]) };
    let (a, b) = text.split_at(at);
    let mut v = split_to_fit(a.trim(), fits)?;
    v.extend(split_to_fit(b.trim(), fits)?);
    Ok(v)
}

/// Where to halve `text` (byte index, both sides non-empty), see [`split_to_fit`]
fn cut(text: &str) -> Option<usize> {
    let (len, mid) = (text.len(), text.len() as i64 / 2);
    let near = |i: &usize| (*i as i64 - mid).abs();
    let spaces: Vec<usize> = text.char_indices().filter(|(i, c)| *i > 0 && c.is_whitespace()).map(|(i, _)| i).collect();
    let after_punct = spaces.iter().filter(|&&i| i > len / 4 && i < len * 3 / 4 && text[..i].trim_end().ends_with(['.', '!', '?', ';', ',', '…'])).min_by_key(|i| near(i));
    after_punct
        .or_else(|| spaces.iter().min_by_key(|i| near(i)))
        .copied()
        .filter(|&i| !text[..i].trim().is_empty() && !text[i..].trim().is_empty())
        .or_else(|| text.char_indices().map(|(i, _)| i).filter(|&i| i > 0).min_by_key(near))
}

/// [`translate`] with any sentence translator `one`
fn translate_with(segs: &[Segment], mut one: impl FnMut(&str) -> Result<String, String>, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Vec<String>, String> {
    let groups = sentences(segs);
    let mut out = Vec::with_capacity(segs.len());
    for (k, g) in groups.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Canceled".into());
        }
        let lines = &segs[g.clone()];
        let src = lines.iter().map(|s| s.text.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(" ");
        let text = if src.is_empty() { String::new() } else { one(&src)? };
        out.extend(spread(&text, &lines.iter().map(|s| s.text.split_whitespace().count()).collect::<Vec<_>>()));
        progress((k + 1) as f32 / groups.len() as f32);
    }
    Ok(out)
}

/// Greedy search: `step(token)` feeds the last token and returns the scores of the next one.
/// Ends at the end token, after `max` tokens, or when the output loops (see [`looping`]).
fn greedy(max: usize, mut step: impl FnMut(i64) -> Result<Vec<f32>, String>) -> Result<Vec<i64>, String> {
    let mut out: Vec<i64> = Vec::new();
    let mut tok = PAD;
    while out.len() < max {
        let scores = step(tok)?;
        // padding is never an output (`bad_words_ids` of the model)
        tok = scores.iter().enumerate().filter(|(i, _)| *i as i64 != PAD).max_by(|a, b| a.1.total_cmp(b.1)).map_or(EOS, |(i, _)| i as i64);
        if tok == EOS {
            break;
        }
        out.push(tok);
        if let Some(keep) = looping(&out) {
            out.truncate(keep);
            break;
        }
    }
    Ok(out)
}

/// Length to keep when the output ends in the same block of 1–8 tokens four times in a row
/// (a stuck model): the first two copies stay.
fn looping(t: &[i64]) -> Option<usize> {
    (1..=8).find_map(|n| {
        let k = 4;
        if t.len() < n * k {
            return None;
        }
        let tail = &t[t.len() - n..];
        (1..k).all(|j| &t[t.len() - n * (j + 1)..t.len() - n * j] == tail).then(|| t.len() - n * (k - 2))
    })
}

/// One direction: encoder, decoder with cache, source SentencePiece and the shared vocabulary.
struct Marian {
    enc: ort::session::Session,
    dec: ort::session::Session,
    spm: sentencepiece_rust::SentencePieceProcessor,
    ids: HashMap<String, i64>,
    pieces: Vec<String>,
    unk: i64,
}

impl Marian {
    fn load(models: &Models, from: &str, to: &str) -> Result<Self, String> {
        if !PAIRS.contains(&(from, to)) {
            return Err(format!("No translation model for {from} → {to}"));
        }
        let d = models.opus_mt().ok_or("Translation model missing (Settings → Models)")?;
        let (ids, spm) = tokenizer(&d, from)?;
        let mut pieces = vec![String::new(); ids.values().map(|i| *i as usize + 1).max().unwrap_or(0)];
        for (p, i) in &ids {
            pieces[*i as usize] = p.clone();
        }
        Ok(Self {
            unk: *ids.get("<unk>").ok_or("vocab.json: <unk> missing")?,
            enc: session_threads(models, &d.join(format!("{from}-{to}-encoder.onnx")), THREADS)?,
            dec: session_threads(models, &d.join(format!("{from}-{to}-decoder.onnx")), THREADS)?,
            spm,
            ids,
            pieces,
        })
    }

    fn encode(&self, text: &str) -> Result<Vec<i64>, String> {
        encode(&self.spm, &self.ids, self.unk, text)
    }

    /// Text of output tokens (SentencePiece pieces joined, `▁` = space)
    fn decode(&self, toks: &[i64]) -> String {
        let s: String = toks.iter().filter_map(|t| self.pieces.get(*t as usize)).filter(|p| !p.starts_with('<') || !p.ends_with('>')).map(|p| p.as_str()).collect();
        s.replace('\u{2581}', " ").trim().to_string()
    }

    /// A sentence of any length: too long for the model, it is translated in pieces
    fn text(&mut self, text: &str) -> Result<String, String> {
        let pieces = split_to_fit(text, &mut |t| Ok(self.encode(t)?.len() <= MAX_TOKENS))?;
        let mut out = Vec::new();
        for p in pieces {
            out.push(self.sentence(&p)?);
        }
        Ok(out.into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" "))
    }

    fn sentence(&mut self, text: &str) -> Result<String, String> {
        let e = |e: ort::Error| e.to_string();
        let mut src = self.encode(text)?;
        // a single piece still too long (one huge word): its tail is left out rather than failing
        if src.len() > MAX_TOKENS {
            src.truncate(MAX_TOKENS - 1);
            src.push(EOS);
        }
        let n = src.len();
        let mask = Tensor::from_array(([1usize, n], vec![1i64; n])).map_err(e)?;
        let ids = Tensor::from_array(([1usize, n], src)).map_err(e)?;
        let hidden = self
            .enc
            .run(ort::inputs!["input_ids" => ids, "attention_mask" => &mask])
            .map_err(e)?
            .remove("last_hidden_state")
            .ok_or("encoder output missing")?;
        // empty cache for the first step (the decoder then fills the encoder part itself)
        let mut past: Vec<(String, DynValue)> = Vec::new();
        for i in self.dec.inputs().iter().filter(|i| i.name().starts_with("past_key_values.")) {
            past.push((i.name().to_string(), Tensor::from_array(([1usize, 8, 0, 64], Vec::<f32>::new())).map_err(e)?.into_dyn()));
        }
        let dec = &mut self.dec;
        let mut first = true;
        let out = greedy((2 * n + 10).min(256), |tok| {
            let mut inputs: Vec<(String, ort::session::SessionInputValue)> = vec![
                ("input_ids".into(), Tensor::from_array(([1usize, 1], vec![tok])).map_err(e)?.into()),
                ("encoder_attention_mask".into(), (&mask).into()),
                ("encoder_hidden_states".into(), (&hidden).into()),
                ("use_cache_branch".into(), Tensor::from_array(([1usize], vec![!first])).map_err(e)?.into()),
            ];
            inputs.extend(past.iter().map(|(k, v)| (k.clone(), v.into())));
            let mut res = dec.run(inputs).map_err(e)?;
            for (k, v) in past.iter_mut() {
                // the encoder part of the cache is computed once, in the first step
                if first || !k.contains(".encoder.") {
                    *v = res.remove(k.replace("past_key_values", "present")).ok_or("decoder cache output missing")?;
                }
            }
            first = false;
            // [1, 1, vocabulary]: the scores of the next token
            let (_, logits) = res["logits"].try_extract_tensor::<f32>().map_err(e)?;
            Ok(logits.to_vec())
        })?;
        Ok(self.decode(&out))
    }
}

/// Vocabulary (piece → ID) and the source SentencePiece model of language `from` in `dir`
fn tokenizer(dir: &Path, from: &str) -> Result<(HashMap<String, i64>, sentencepiece_rust::SentencePieceProcessor), String> {
    let vocab = std::fs::read_to_string(dir.join("vocab.json")).map_err(|e| e.to_string())?;
    let ids: HashMap<String, i64> = serde_json::from_str(&vocab).map_err(|e| format!("vocab.json: {e}"))?;
    let spm = sentencepiece_rust::SentencePieceProcessor::open(dir.join(format!("{from}.spm"))).map_err(|e| format!("{from}.spm: {e}"))?;
    Ok((ids, spm))
}

/// Token IDs of a source text with the end token, as `MarianTokenizer` gives them
fn encode(spm: &sentencepiece_rust::SentencePieceProcessor, ids: &HashMap<String, i64>, unk: i64, text: &str) -> Result<Vec<i64>, String> {
    let mut v: Vec<i64> = spm.encode_pieces(text).map_err(|e| e.to_string())?.iter().map(|p| ids.get(p).copied().unwrap_or(unk)).collect();
    v.push(EOS);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil;

    fn seg(start: f64, end: f64, text: &str) -> Segment {
        Segment { start, end, text: text.into(), words: vec![] }
    }

    #[test]
    fn sentences_follow_punctuation_pauses_and_empty_lines() {
        let s = [
            seg(0.0, 1.0, "Today I show you"),
            seg(1.0, 2.0, "how to cut."),
            seg(2.1, 3.0, "Really?”"),
            seg(3.0, 4.0, "no end here"),
            seg(6.0, 7.0, "after a pause"),
            seg(7.0, 8.0, "  "),
            seg(8.0, 9.0, "last"),
        ];
        assert_eq!(sentences(&s), [0..2, 2..3, 3..4, 4..5, 5..6, 6..7]);
        assert!(sentences(&[]).is_empty());
        // long runs without punctuation are cut: the model reads at most 512 tokens
        let many: Vec<Segment> = (0..30).map(|i| seg(i as f64, i as f64 + 1.0, "word word word")).collect();
        let g = sentences(&many);
        assert!(g.iter().all(|r| r.len() <= MAX_LINES));
        assert_eq!(g.iter().map(|r| r.len()).sum::<usize>(), 30);
        assert!(g.windows(2).all(|w| w[0].end == w[1].start) && g[0].start == 0);
    }

    #[test]
    fn spread_keeps_the_line_count_and_every_word() {
        assert_eq!(spread("a b c d e f", &[2, 4]), ["a b", "c d e f"]);
        assert_eq!(spread("one two three", &[1]), ["one two three"]);
        // a long source line next to a short one: the short one still gets a word
        assert_eq!(spread("a b c", &[20, 1, 1]), ["a", "b", "c"]);
        // fewer words than lines: nothing is dropped or reordered, the rest stays empty
        assert_eq!(spread("yes", &[1, 1]), ["yes", ""]);
        assert_eq!(spread("", &[3, 0]), ["", ""]);
        for (text, w) in [("a b c d e f g h i j", vec![1, 5, 1, 3]), ("x y", vec![0, 0, 0]), ("p q r s", vec![7])] {
            let l = spread(text, &w);
            assert_eq!(l.len(), w.len());
            assert_eq!(l.iter().flat_map(|s| s.split_whitespace()).collect::<Vec<_>>().join(" "), text);
        }
    }

    #[test]
    fn translation_keeps_count_order_and_untranslated_empty_lines() {
        let s = [seg(0.0, 1.0, "eins zwei"), seg(1.0, 2.0, "drei."), seg(2.0, 3.0, ""), seg(5.0, 6.0, "vier")];
        let mut seen = Vec::new();
        let n = std::cell::Cell::new(0.0f32);
        let out = translate_with(
            &s,
            |t| {
                seen.push(t.to_string());
                Ok(t.to_uppercase())
            },
            &|p| n.set(p),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(seen, ["eins zwei drei.", "vier"], "one call per sentence, empty captions skipped");
        assert_eq!(out, ["EINS ZWEI", "DREI.", "", "VIER"]);
        assert_eq!(n.get(), 1.0);
        let cancel = AtomicBool::new(true);
        assert!(translate_with(&s, |t| Ok(t.into()), &|_| {}, &cancel).is_err());
        assert!(translate_with(&s, |_| Err("boom".into()), &|_| {}, &AtomicBool::new(false)).is_err());
    }

    /// Text too long for the model is halved at a safe place until every piece fits: after punctuation
    /// when there is one in the middle, otherwise at a space, without spaces at a character; no word is
    /// lost or cut
    #[test]
    fn overlong_text_is_split_into_pieces_that_fit() {
        let mut fits = |t: &str| Ok::<bool, String>(t.chars().count() <= 20);
        assert_eq!(split_to_fit("short enough", &mut fits).unwrap(), ["short enough"]);
        let long = "one two three four five six seven eight nine ten eleven twelve thirteen";
        let p = split_to_fit(long, &mut fits).unwrap();
        assert!(p.len() > 1 && p.iter().all(|x| x.chars().count() <= 20 && !x.is_empty()), "{p:?}");
        assert_eq!(p.join(" "), long);
        // a full stop near the middle is the cut
        assert_eq!(split_to_fit("First part here. Second part now", &mut fits).unwrap(), ["First part here.", "Second part now"]);
        // no spaces (CJK): cut between characters, nothing lost
        let cjk = "今日は動画の編集方法を紹介します今日は動画の編集方法を紹介します";
        let p = split_to_fit(cjk, &mut fits).unwrap();
        assert!(p.iter().all(|x| x.chars().count() <= 20), "{p:?}");
        assert_eq!(p.concat(), cjk);
        // a single character that does not fit stays (the model call caps it)
        assert_eq!(split_to_fit("x", &mut |_| Ok(false)).unwrap(), ["x"]);
        assert!(split_to_fit(long, &mut |_| Err("boom".into())).is_err());
    }

    /// Real model: one caption far longer than the model reads is translated in pieces, not an error
    #[test]
    fn an_overlong_caption_is_translated() {
        let Some(models) = testutil::models() else { return };
        if models.opus_mt().is_none() || models.ort_dll().is_none() {
            eprintln!("skipped (no translation model or ONNX Runtime)");
            return;
        }
        let text = "Heute zeige ich euch, wie man ein Video schneidet, und danach sprechen wir über den Ton ".repeat(30);
        let out = translate(&models, &[seg(0.0, 60.0, &text)], "de", "en", &|_| {}, &AtomicBool::new(false)).unwrap();
        let low = out[0].to_lowercase();
        assert!(low.contains("video") && low.split_whitespace().count() > 50, "{} words", low.split_whitespace().count());
    }

    /// A fake model: the scores pick the next token of a script, then the end token.
    #[test]
    fn greedy_follows_the_scores_and_stops() {
        let scores = |best: i64| {
            let mut v = vec![0f32; PAD as usize + 1];
            v[PAD as usize] = 100.0; // padding is never chosen
            v[best as usize] = 1.0;
            v
        };
        let script = [5i64, 7, 9, EOS];
        let mut fed = Vec::new();
        let out = greedy(50, |t| {
            fed.push(t);
            Ok(scores(script[fed.len() - 1]))
        })
        .unwrap();
        assert_eq!(out, [5, 7, 9]);
        assert_eq!(fed, [PAD, 5, 7, 9], "starts with the padding token, then feeds its own output");
        // length cap
        assert_eq!(greedy(3, |t| Ok(scores(t % 50 + 1))).unwrap().len(), 3);
        // a model stuck in a loop is cut off after two copies of the block
        let mut i = 0;
        let out = greedy(200, |_| {
            i += 1;
            Ok(scores([11, 12, 13][(i - 1) % 3]))
        })
        .unwrap();
        assert_eq!(out, [11, 12, 13, 11, 12, 13]);
        // a legit double word stays
        let mut j = 0;
        let out = greedy(200, |_| {
            j += 1;
            Ok(scores([4, 4, 6, EOS][j - 1]))
        })
        .unwrap();
        assert_eq!(out, [4, 4, 6]);
        assert!(greedy(5, |_| Err::<Vec<f32>, _>("x".into())).is_err());
    }

    /// The Rust tokenizer gives the same IDs as `MarianTokenizer` (transformers 4.57.6) on a fixed
    /// sample: captions, news sentences, odd characters (fixture: text TAB ids).
    #[test]
    fn tokenizer_matches_marian() {
        let Some(models) = testutil::models() else { return };
        let Some(dir) = models.opus_mt() else {
            eprintln!("skipped (no translation model)");
            return;
        };
        for (lang, fixture) in [("de", include_str!("../testdata/opus-mt-de.tsv")), ("en", include_str!("../testdata/opus-mt-en.tsv"))] {
            let (ids, spm) = tokenizer(&dir, lang).unwrap();
            let unk = ids["<unk>"];
            for line in fixture.lines() {
                let (text, want) = line.split_once('\t').unwrap();
                let text = text.replace("\\t", "\t");
                let want: Vec<i64> = want.split(' ').map(|i| i.parse().unwrap()).collect();
                assert_eq!(encode(&spm, &ids, unk, &text).unwrap(), want, "{lang}: {text:?}");
            }
        }
    }

    /// Real model: known sentences come out in the other language with the expected key words.
    #[test]
    fn translates_german_and_english() {
        let Some(models) = testutil::models() else { return };
        if models.opus_mt().is_none() || models.ort_dll().is_none() {
            eprintln!("skipped (no translation model or ONNX Runtime)");
            return;
        }
        let cases = [
            ("de", "en", "Heute zeige ich euch, wie man ein Video schneidet.", &["today", "video"][..]),
            ("de", "en", "Das hat mich ungefähr 250 Euro gekostet.", &["250", "cost"]),
            ("de", "en", "Wir sehen uns im nächsten Video, tschüss!", &["next", "video"]),
            ("de", "en", "Der Akku hält ungefähr 12 Stunden.", &["battery", "12", "hours"]),
            ("de", "en", "Können Sie mich gut hören?", &["hear"]),
            ("en", "de", "Thanks for watching and see you soon.", &["danke"]),
            ("en", "de", "The battery lasts about 12 hours.", &["12", "stunden"]),
            ("en", "de", "Don't forget to subscribe to the channel.", &["vergessen", "kanal"]),
            ("en", "de", "Today I will show you how to edit a video.", &["heute", "video"]),
            ("en", "de", "Anna and Thomas are driving to Hamburg.", &["anna", "thomas", "hamburg"]),
        ];
        for (from, to) in PAIRS {
            let segs: Vec<Segment> = cases.iter().filter(|c| c.0 == from).enumerate().map(|(i, c)| seg(i as f64 * 3.0, i as f64 * 3.0 + 2.0, c.2)).collect();
            let out = translate(&models, &segs, from, to, &|_| {}, &AtomicBool::new(false)).unwrap();
            println!("{from} → {to}: {out:?}");
            for ((c, s), t) in cases.iter().filter(|c| c.0 == from).zip(&segs).zip(&out) {
                let low = t.to_lowercase();
                assert!(!t.is_empty() && *t != s.text, "{t:?}");
                assert!(c.3.iter().all(|k| low.contains(k)), "{} → {t:?}", s.text);
            }
        }
        assert!(translate(&models, &[], "de", "fr", &|_| {}, &AtomicBool::new(false)).is_err());
    }
}
