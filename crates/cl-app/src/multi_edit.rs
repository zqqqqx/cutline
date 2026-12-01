//! Edit several clips at once: changes to the shown clip are carried over field by field
//! to the other selected clips (only the changed fields, only where they exist).

use cl_core::*;
use serde_json::Value;

/// Fields that stay per clip (position, length, source, membership).
const OWN: &[&str] = &[
    "id",
    "start",
    "duration",
    "source_in",
    "group",
    "label",
    "transition_out",
    "keyframes",
];

/// Changed leaves from `a` to `b` (objects are walked, lists and values as a whole). `None`: the
/// key is gone in `b` – a value set back to its default, which the JSON leaves out.
fn diff(a: &Value, b: &Value, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, Option<Value>)>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, vb) in y {
                path.push(k.clone());
                match x.get(k) {
                    Some(va) => diff(va, vb, path, out),
                    None => out.push((path.clone(), Some(vb.clone()))),
                }
                path.pop();
            }
            for k in x.keys().filter(|k| !y.contains_key(*k)) {
                path.push(k.clone());
                out.push((path.clone(), None));
                path.pop();
            }
        }
        _ if a != b => out.push((path.clone(), Some(b.clone()))),
        _ => {}
    }
}

/// Set the value at `path` if the parent node exists (creates nothing new); `None` removes it,
/// so reading the clip back fills in the default.
fn set_path(v: &mut Value, path: &[String], val: Option<Value>) -> bool {
    let Some((last, parents)) = path.split_last() else {
        return false;
    };
    let mut cur = v;
    for k in parents {
        match cur.get_mut(k.as_str()) {
            Some(n) => cur = n,
            None => return false,
        }
    }
    match (cur.as_object_mut(), val) {
        (Some(o), Some(val)) => {
            o.insert(last.clone(), val);
            true
        }
        (Some(o), None) => o.remove(last).is_some(),
        (None, _) => false,
    }
}

/// Clip as JSON, also with an empty crop (otherwise missing from the file, so a single crop edge
/// could not be carried over to a clip without crop).
fn to_value(c: &Clip) -> serde_json::Result<Value> {
    let mut v = serde_json::to_value(c)?;
    if let Some(o) = v.as_object_mut() {
        o.entry("crop").or_insert(serde_json::to_value(Crop::default())?);
    }
    Ok(v)
}

/// Replacements for the other clips in `selection` that correspond to `orig → edited` on the main clip.
pub fn propagate(p: &Project, orig: &Clip, edited: &Clip, selection: &[ClipId]) -> Vec<EditOp> {
    let others: Vec<&Clip> = selection
        .iter()
        .filter(|id| **id != orig.id)
        .filter_map(|id| p.find_clip(*id).map(|(_, c)| c))
        .collect();
    if others.is_empty() {
        return Vec::new();
    }
    let (Ok(a), Ok(b)) = (to_value(orig), to_value(edited)) else {
        return Vec::new();
    };
    let mut changes = Vec::new();
    diff(&a, &b, &mut Vec::new(), &mut changes);
    // colored parts belong to one text: carried over below, to clips with the same text only
    let colors = |c: &Clip| match &c.content {
        ClipContent::Text(s) => s.colors.clone(),
        _ => Vec::new(),
    };
    let recolored = colors(orig) != colors(edited);
    // Never carry over the source of a media clip
    changes.retain(|(path, _)| {
        !path.first().is_some_and(|k| OWN.contains(&k.as_str()))
            && path.join("/") != "content/Text/colors"
            && !(path.first().map(String::as_str) == Some("content")
                && path.get(1).map(String::as_str) == Some("Media"))
    });
    if changes.is_empty() && !recolored {
        return Vec::new();
    }
    let mut ops = Vec::new();
    for o in others {
        let Ok(mut v) = to_value(o) else {
            continue;
        };
        let mut any = recolored;
        for (path, val) in &changes {
            any |= set_path(&mut v, path, val.clone());
        }
        if !any {
            continue;
        }
        if let Ok(mut n) = serde_json::from_value::<Clip>(v) {
            if let (ClipContent::Text(s), ClipContent::Text(old), ClipContent::Text(e)) = (&mut n.content, &o.content, &edited.content) {
                let text = std::mem::replace(&mut s.text, old.text.clone());
                s.set_text(text, None);
                if recolored && s.text == e.text {
                    s.colors = e.colors.clone();
                }
            }
            if n != *o {
                ops.push(EditOp::ReplaceClip { clip: n });
            }
        }
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_and_effects_go_to_all_selected_clips_but_timing_stays() {
        let mut p = Project::new("t");
        let a = Clip::new(
            ClipContent::Text(TextStyle {
                text: "a".into(),
                ..Default::default()
            }),
            Time::ZERO,
            Time::from_secs_f64(2.0),
        );
        let b = Clip::new(
            ClipContent::Text(TextStyle {
                text: "b".into(),
                ..Default::default()
            }),
            Time::from_secs_f64(5.0),
            Time::from_secs_f64(3.0),
        );
        let mut t = Track::new(TrackKind::Text);
        t.clips = vec![a.clone(), b.clone()];
        p.timeline.tracks.push(t);
        let mut e = a.clone();
        e.transform.scale = 2.0;
        e.fx.effects.push(FxRef {
            id: "glow".into(),
            intensity: 1.0,
            params: Default::default(),
        });
        e.duration = Time::from_secs_f64(9.0);
        let ops = propagate(&p, &a, &e, &[a.id, b.id]);
        assert_eq!(ops.len(), 1);
        let EditOp::ReplaceClip { clip } = &ops[0] else {
            panic!()
        };
        assert_eq!(clip.id, b.id);
        assert_eq!(clip.transform.scale, 2.0);
        assert_eq!(clip.fx.effects.len(), 1);
        assert_eq!(clip.duration, b.duration, "length stays");
        assert_eq!(clip.start, b.start, "position stays");
        let ClipContent::Text(s) = &clip.content else {
            panic!()
        };
        assert_eq!(s.text, "b", "text stays if it was not changed");
    }

    /// The blend mode goes to all selected clips, also back to Normal (stored only when set).
    #[test]
    fn blend_mode_goes_to_all_selected_clips_and_back() {
        let mut p = Project::new("t");
        let mk = |at: f64| Clip::new(ClipContent::Text(TextStyle { text: "a".into(), ..Default::default() }), Time::from_secs_f64(at), Time::from_secs_f64(1.0));
        let (a, b) = (mk(0.0), mk(2.0));
        let mut t = Track::new(TrackKind::Text);
        t.clips = vec![a.clone(), b.clone()];
        p.timeline.tracks.push(t);
        let mut e = a.clone();
        e.fx.blend = Blend::Multiply;
        let ops = propagate(&p, &a, &e, &[a.id, b.id]);
        let [EditOp::ReplaceClip { clip }] = &ops[..] else { panic!("{ops:?}") };
        assert_eq!(clip.fx.blend, Blend::Multiply);
        // both blended: back to Normal on the shown one
        p.timeline.tracks[0].clips[1] = clip.clone();
        let ops = propagate(&p, &e, &a, &[a.id, b.id]);
        let [EditOp::ReplaceClip { clip }] = &ops[..] else { panic!("{ops:?}") };
        assert_eq!(clip.fx.blend, Blend::Normal);
    }

    /// Values set back to their default drop out of the JSON; they go to the other clips too
    /// (bug: reverb 0, channels "Auto", karaoke off stayed on the others), and fields the user
    /// did not touch stay as they are on each clip.
    #[test]
    fn back_to_default_goes_to_all_selected_clips() {
        let mut p = Project::new("t");
        let karaoke = Some(Karaoke { color: [255, 0, 0, 255], fill: true, words: Vec::new() });
        let mk = |at: f64, volume: f32| {
            let mut c = Clip::new(ClipContent::Text(TextStyle { text: "a".into(), karaoke: karaoke.clone(), ..Default::default() }), Time::from_secs_f64(at), Time::from_secs_f64(1.0));
            c.audio.reverb = 0.4;
            c.audio.reverb_size = 0.8;
            c.audio.channels = Some(Channels::Mono);
            c.volume_db = volume;
            c
        };
        let (a, b) = (mk(0.0, 0.0), mk(2.0, -6.0));
        let mut t = Track::new(TrackKind::Text);
        t.clips = vec![a.clone(), b.clone()];
        p.timeline.tracks.push(t);
        let other = |e: &Clip| match &propagate(&p, &a, e, &[a.id, b.id])[..] {
            [EditOp::ReplaceClip { clip }] => clip.clone(),
            o => panic!("{o:?}"),
        };
        let mut e = a.clone();
        e.audio.reverb = 0.0;
        let c = other(&e);
        assert_eq!((c.audio.reverb, c.audio.reverb_size, c.audio.channels), (0.0, 0.8, Some(Channels::Mono)));
        let mut e = a.clone();
        e.audio.channels = None;
        let c = other(&e);
        assert_eq!((c.audio.reverb, c.audio.channels), (0.4, None));
        let mut e = a.clone();
        if let ClipContent::Text(s) = &mut e.content {
            s.karaoke = None;
        }
        let c = other(&e);
        assert!(matches!(&c.content, ClipContent::Text(s) if s.karaoke.is_none()), "{c:?}");
        assert_eq!((c.volume_db, c.audio.reverb), (-6.0, 0.4), "untouched fields stay");
    }

    /// Colored parts go to clips with the same text only (also when they are taken away); a
    /// changed text color reaches all clips and leaves their parts alone.
    #[test]
    fn colored_parts_stay_with_their_text() {
        let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        let mk = |text: &str, at: f64| {
            let mut s = TextStyle { text: text.into(), ..Default::default() };
            s.color_chars(0..1, Some(blue));
            Clip::new(ClipContent::Text(s), Time::from_secs_f64(at), Time::from_secs_f64(1.0))
        };
        let mut p = Project::new("t");
        let mut t = Track::new(TrackKind::Text);
        t.clips = vec![mk("same", 0.0), mk("same", 2.0), mk("other", 4.0)];
        let (a, ids) = (t.clips[0].clone(), t.clips.iter().map(|c| c.id).collect::<Vec<_>>());
        p.timeline.tracks.push(t);
        let run = |f: &dyn Fn(&mut TextStyle)| {
            let mut e = a.clone();
            if let ClipContent::Text(s) = &mut e.content {
                f(s);
            }
            let mut q = p.clone();
            for op in propagate(&p, &a, &e, &ids) {
                let EditOp::ReplaceClip { clip } = op else { panic!() };
                *q.timeline.tracks[0].clips.iter_mut().find(|c| c.id == clip.id).unwrap() = clip.clone();
            }
            let style = |i: usize| match &q.timeline.tracks[0].clips[i].content {
                ClipContent::Text(s) => s.clone(),
                _ => panic!(),
            };
            (style(1), style(2))
        };
        let part = |start, end, color| vec![ColorRange { start, end, color }];
        let (same, other) = run(&|s| s.color_chars(0..4, Some(red)));
        assert_eq!((same.colors, other.colors), (part(0, 4, red), part(0, 1, blue)));
        let (same, other) = run(&|s| s.colors.clear());
        assert_eq!((same.colors, other.colors), (vec![], part(0, 1, blue)));
        let (same, other) = run(&|s| s.color = red);
        assert_eq!((same.color, same.colors), (red, part(0, 1, blue)));
        assert_eq!((other.color, other.colors), (red, part(0, 1, blue)));
        // a new text goes to all clips as before, with its parts
        let (same, other) = run(&|s| s.set_text("Xsame".into(), Some(1)));
        assert_eq!((same.text.as_str(), same.colors), ("Xsame", part(1, 2, blue)));
        assert_eq!((other.text.as_str(), other.colors), ("Xsame", part(1, 2, blue)));
    }

    /// The crop is missing from the JSON when empty: setting, changing and resetting still
    /// carry over to the other selected clips.
    #[test]
    fn crop_goes_to_all_selected_clips() {
        let mut p = Project::new("t");
        let mk = |s: f64| Clip::new(ClipContent::Text(TextStyle::default()), Time::from_secs_f64(s), Time::from_secs_f64(1.0));
        let (mut a, mut b) = (mk(0.0), mk(2.0));
        a.crop.left = 0.2;
        let mut t = Track::new(TrackKind::Text);
        t.clips = vec![a.clone(), b.clone()];
        p.timeline.tracks.push(t);
        let bid = b.id;
        let other = |orig: &Clip, e: &Clip, p: &Project| match propagate(p, orig, e, &[orig.id, bid]).as_slice() {
            [EditOp::ReplaceClip { clip }] => clip.crop,
            o => panic!("{o:?}"),
        };
        // Change: b has no crop yet
        let mut e = a.clone();
        e.crop.top = 0.3;
        assert_eq!(other(&a, &e, &p), Crop { top: 0.3, ..Default::default() });
        // Reset (the field drops out of the JSON)
        b.crop = Crop { left: 0.5, ..Default::default() };
        p.timeline.tracks[0].clips[1] = b.clone();
        let mut e = a.clone();
        e.crop = Crop::default();
        assert_eq!(other(&a, &e, &p), Crop::default());
    }
}
