//! Compound clips: create, dissolve, undo, file format, render names, sanitize.

mod common;
use cl_core::*;
use common::*;
use std::path::PathBuf;

fn media_of(c: &Clip) -> MediaId {
    match c.content {
        ClipContent::Media { media, .. } => media,
        _ => panic!("no media clip"),
    }
}

/// Main track: video 0–4 with a transition into video 4–9; text 0.5–2.5 and 4–7; audio 1–7.
fn project() -> (Document, Rich) {
    let mut r = rich();
    let main = r.doc.project().timeline.tracks.iter().find(|t| t.main).unwrap().clips[0].id;
    apply(&mut r.doc, EditOp::SetTransition { clip: main, transition: Some(TransitionRef { id: "dissolve".into(), duration: s(0.5) }) });
    (Document::new(r.doc.project().clone()), r)
}

#[test]
fn create_keeps_times_tracks_and_main_and_undo_restores_everything() {
    let (mut d, r) = project();
    let before = d.project().clone();
    let start = |p: &Project, id| p.find_clip(id).unwrap().1.start;
    let (v2_at, t2_at, a1_at) = (start(&before, r.v2), start(&before, r.t2), start(&before, r.a1));
    // v2 starts first: the compound takes its place on the main track
    let mut d2 = Document::new(before.clone());
    let id2 = clip_out(apply(&mut d2, EditOp::CreateCompound { clips: vec![r.v2, r.t2], name: "C".into() }));
    let (tr, c) = d2.project().find_clip(id2).unwrap();
    assert!(tr.main && c.start == v2_at, "on the main track, where v2 was");
    check(d2.project(), "create on main");
    let out = apply(&mut d, EditOp::CreateCompound { clips: vec![r.v2, r.t2, r.a1], name: "Compound 1".into() });
    let id = clip_out(out);
    let p = d.project().clone();
    check(&p, "create");
    let (tr, c) = p.find_clip(id).unwrap();
    // the audio starts earlier: on the main track the magnet would move it, so above it, in sync
    assert!(!tr.main && tr.kind == TrackKind::Video, "{tr:?}");
    let t0 = a1_at.min(v2_at).min(t2_at);
    assert_eq!(c.start, t0);
    let seq = p.compound_of(media_of(c)).unwrap();
    assert_eq!(seq.name, "Compound 1");
    assert_eq!(c.label(&p), "Compound 1");
    // tracks mirrored in order, the main one stays main, times relative to the earliest
    let kinds: Vec<(TrackKind, bool)> = seq.timeline.tracks.iter().map(|t| (t.kind, t.main)).collect();
    let src_kinds: Vec<(TrackKind, bool)> = before.timeline.tracks.iter().filter(|t| t.clips.iter().any(|c| [r.v2, r.t2, r.a1].contains(&c.id))).map(|t| (t.kind, t.main)).collect();
    assert_eq!(kinds, src_kinds);
    let inner = |id| seq.timeline.tracks.iter().flat_map(|t| &t.clips).find(|c| c.id == id).unwrap().clone();
    assert_eq!(inner(r.v2).start, v2_at - t0);
    assert_eq!(inner(r.t2).start, t2_at - t0);
    assert_eq!(inner(r.a1).start, a1_at - t0);
    // the transition from v1 into v2 crossed the boundary: gone on both sides
    assert!(p.timeline.tracks.iter().flat_map(|t| &t.clips).all(|c| c.transition_out.is_none()));
    let m = p.media(media_of(c)).unwrap();
    assert_eq!((m.duration, m.has_alpha, m.has_audio, m.kind), (seq.timeline.duration(), true, true, MediaKind::Video));
    assert!(is_compound_path(&m.path) && m.path.extension().unwrap() == "mov", "{}", m.path.display());
    assert_eq!(c.duration, m.duration);
    // one step back: everything as before (ids, transitions, tracks)
    assert_eq!(d.undo_entries().len(), 1);
    assert_eq!(d.undo().unwrap(), "Create compound clip");
    assert_eq!(d.project(), &before);
    d.redo().unwrap();
    assert_eq!(d.project(), &p);
}

#[test]
fn transition_inside_the_selection_stays() {
    let (mut d, r) = project();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.v1, r.v2], name: "C".into() }));
    let p = d.project();
    let seq = p.compound_of(media_of(p.find_clip(id).unwrap().1)).unwrap();
    assert!(seq.timeline.tracks[0].clips[0].transition_out.is_some());
}

#[test]
fn dissolve_puts_the_shown_range_back_in_one_step() {
    let (mut d, r) = project();
    let before = d.project().clone();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.v2, r.t2], name: "C".into() }));
    let c = d.project().find_clip(id).unwrap().1.clone();
    // untouched: dissolving gives the clips back as they were
    apply(&mut d, EditOp::DissolveCompound { clip: id });
    check(d.project(), "dissolve");
    let back = |p: &Project, id| p.find_clip(id).map(|(t, c)| (t.main, t.kind, c.start, c.duration, c.source_in));
    for x in [r.v2, r.t2] {
        assert_eq!(back(d.project(), x), back(&before, x), "{x}");
    }
    assert!(d.project().sequences.is_empty() && d.project().media.iter().all(|m| !is_compound_path(&m.path)), "unused content goes");
    assert_eq!(d.undo().unwrap(), "Dissolve compound clip");
    // trimmed window: 1 s off the front, 2 s off the end – only the shown range comes back
    apply(&mut d, EditOp::TrimClip { clip: id, edge: Edge::Start, to: c.start + s(1.0) });
    let c = d.project().find_clip(id).unwrap().1.clone();
    apply(&mut d, EditOp::TrimClip { clip: id, edge: Edge::End, to: c.end() - s(2.0) });
    let c = d.project().find_clip(id).unwrap().1.clone();
    let (a, b) = (c.start, c.end());
    let n = d.undo_entries().len();
    apply(&mut d, EditOp::DissolveCompound { clip: id });
    assert_eq!(d.undo_entries().len(), n + 1);
    let p = d.project();
    check(p, "dissolve trimmed");
    let inside: Vec<&Clip> = p.timeline.tracks.iter().flat_map(|t| &t.clips).filter(|x| x.start >= a && x.end() <= b && x.start < b).collect();
    assert!(!inside.is_empty());
    // v2 was 4–9 with source 2 s: its shown part starts 1 s later in the source, where the compound began
    let main = p.timeline.tracks.iter().find(|t| t.main).unwrap();
    let v2 = main.clips.iter().find(|x| x.start == a).unwrap();
    assert_eq!((v2.source_in, v2.duration), (s(3.0), b - a));
}

#[test]
fn dissolve_drops_speed_and_refuses_reverse() {
    let (mut d, r) = project();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1, r.t2], name: "C".into() }));
    let mut c = d.project().find_clip(id).unwrap().1.clone();
    c.fx.reverse = true;
    apply(&mut d, EditOp::ReplaceClip { clip: c.clone() });
    assert_eq!(d.apply(EditOp::DissolveCompound { clip: id }, OpSource::Ui), Err(CoreError::CannotDissolve));
    c.fx.reverse = false;
    c.fx.speed_curve = Some("ramp".into());
    apply(&mut d, EditOp::ReplaceClip { clip: c });
    assert_eq!(d.apply(EditOp::DissolveCompound { clip: id }, OpSource::Ui), Err(CoreError::CannotDissolve));
    // not a compound
    assert_eq!(d.apply(EditOp::DissolveCompound { clip: r.v1 }, OpSource::Ui), Err(CoreError::InvalidValue));
}

#[test]
fn text_only_compound_gets_a_video_track_and_audio_only_one_stays_audio() {
    let (mut d, r) = project();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1], name: "T".into() }));
    let (t, c) = d.project().find_clip(id).unwrap();
    assert_eq!((t.kind, t.main), (TrackKind::Video, false));
    let m = d.project().media(media_of(c)).unwrap();
    assert!(!m.has_audio && m.kind == MediaKind::Video);
    check(d.project(), "text");
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.a1], name: "A".into() }));
    let (t, c) = d.project().find_clip(id).unwrap();
    assert_eq!(t.kind, TrackKind::Audio);
    let m = d.project().media(media_of(c)).unwrap();
    assert!(m.kind == MediaKind::Audio && m.has_audio && !m.has_alpha && m.path.extension().unwrap() == "wav");
}

#[test]
fn saves_and_loads_and_format_10_opens_unchanged() {
    let (mut d, r) = project();
    let plain = d.project().to_json();
    assert!(!plain.contains("sequences"), "no field while unused");
    let old = plain.replace(&format!("\"schema_version\": {PROJECT_SCHEMA_VERSION}"), "\"schema_version\": 10");
    assert_ne!(old, plain);
    let back = Project::from_json(&old).unwrap();
    assert_eq!(&back, d.project());
    assert_eq!(back.to_json(), plain);
    apply(&mut d, EditOp::CreateCompound { clips: vec![r.v2, r.t2], name: "C".into() });
    assert_eq!(roundtrip(d.project()), *d.project());
}

#[test]
fn forged_render_path_is_overwritten() {
    let (mut d, r) = project();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1], name: "C".into() }));
    let real = d.project().media(media_of(d.project().find_clip(id).unwrap().1)).unwrap().path.clone();
    let json = d.project().to_json();
    let real_json = serde_json::to_string(&real).unwrap();
    let forged = json.replace(&real_json, "\"C:/Users/someone/private.mov\"");
    assert_ne!(forged, json);
    let p = Project::from_json(&forged).unwrap();
    assert_eq!(p.media(media_of(p.find_clip(id).unwrap().1)).unwrap().path, real);
    // and the ops refuse to point it elsewhere (MCP)
    let m = media_of(d.project().find_clip(id).unwrap().1);
    assert_eq!(d.apply(EditOp::RelinkMedia { media: m, path: PathBuf::from("C:/x.mov") }, OpSource::Mcp("x".into())), Err(CoreError::InvalidValue));
}

#[test]
fn render_name_is_stable_and_follows_its_content() {
    let (mut d, r) = project();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.v2, r.t2], name: "C".into() }));
    let path = |p: &Project| p.media(media_of(p.find_clip(id).unwrap().1)).unwrap().path.clone();
    let a = path(d.project());
    // same content, other process run: same name (FNV, no random seed)
    assert_eq!(path(&Project::from_json(&d.project().to_json()).unwrap()), a);
    // inner media moved: other render
    apply(&mut d, EditOp::RelinkMedia { media: r.video.id, path: PathBuf::from("moved.mp4") });
    let b = path(d.project());
    assert_ne!(a, b);
    // project size: other render
    let mut st = d.project().settings.clone();
    st.width = 1280;
    st.height = 720;
    apply(&mut d, EditOp::SetSettings { settings: st });
    assert_ne!(path(d.project()), b);
    assert_eq!(d.project().media(media_of(d.project().find_clip(id).unwrap().1)).unwrap().width, 1280);
}

#[test]
fn nesting_reaches_parents_and_stops_at_eight() {
    let (mut d, r) = project();
    let mut id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1], name: "1".into() }));
    for i in 2..=MAX_NESTING {
        id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![id], name: i.to_string() }));
    }
    let p = d.project().clone();
    assert_eq!(p.compound_depth(media_of(p.find_clip(id).unwrap().1)), MAX_NESTING);
    assert_eq!(d.apply(EditOp::CreateCompound { clips: vec![id], name: "9".into() }, OpSource::Ui), Err(CoreError::CompoundTooDeep));
    // a change deep inside renames every level above it
    let paths = |p: &Project| p.sequences.iter().map(|s| p.media(s.media).unwrap().path.clone()).collect::<Vec<_>>();
    let mut q = p.clone();
    q.sequences[0].timeline.tracks[0].clips[0].duration = s(1.0);
    q.refresh_compounds();
    assert!(paths(&q).iter().zip(paths(&p)).all(|(a, b)| *a != b), "all levels re-render");
}

#[test]
fn sanitize_cuts_loops_and_too_deep_nesting() {
    let (mut d, r) = project();
    let a = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1], name: "A".into() }));
    let b = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t2], name: "B".into() }));
    let mut p = d.project().clone();
    let (ma, mb) = (media_of(p.find_clip(a).unwrap().1), media_of(p.find_clip(b).unwrap().1));
    // hand edit: A contains B and B contains A
    let clip_of = |m: MediaId| Clip::new(ClipContent::Media { media: m, kind: MediaKind::Video }, Time::ZERO, s(1.0));
    let ia = p.sequences.iter().position(|s| s.media == ma).unwrap();
    let ib = p.sequences.iter().position(|s| s.media == mb).unwrap();
    let mut vt = Track::new(TrackKind::Video);
    vt.clips.push(clip_of(mb));
    p.sequences[ia].timeline.tracks.push(vt.clone());
    vt.clips[0] = clip_of(ma);
    p.sequences[ib].timeline.tracks.push(vt);
    let q = Project::from_json(&p.to_json()).unwrap();
    // no compound reaches itself any more, both still exist
    for m in [ma, mb] {
        assert!(q.compound_depth(m) <= 2, "{}", q.compound_depth(m));
    }
    assert_eq!(q.sequences.len(), 2);
    // a chain of ten: cut below level eight
    let mut p = Project::new("deep");
    let ids: Vec<MediaId> = (0..10).map(|_| MediaId::new()).collect();
    for (k, m) in ids.iter().enumerate() {
        let mut t = Track::new(TrackKind::Video);
        if let Some(next) = ids.get(k + 1) {
            t.clips.push(clip_of(*next));
        } else {
            t.clips.push(text_clip(0.0, 1.0));
            t.kind = TrackKind::Text;
        }
        let mut tl = Timeline::default();
        tl.tracks.push(t);
        p.sequences.push(Sequence { id: SequenceId::new(), name: k.to_string(), media: *m, timeline: tl, key: Default::default() });
    }
    let mut root = Track::new(TrackKind::Video);
    root.main = true;
    root.clips.push(clip_of(ids[0]));
    p.timeline.tracks.push(root);
    let q = Project::from_json(&p.to_json()).unwrap();
    assert!(q.compound_depth(ids[0]) <= MAX_NESTING, "{}", q.compound_depth(ids[0]));
    assert!(q.media.iter().filter(|m| ids.contains(&m.id)).count() == 10, "missing MediaRefs are created");
}

#[test]
fn undo_cap_counts_clips_inside_compounds() {
    let mut p = Project::new("Large");
    let mut t = Track::new(TrackKind::Text);
    t.clips = (0..5000).map(|i| text_clip(i as f64, 1.0)).collect();
    let mut tl = Timeline::default();
    tl.tracks.push(t);
    p.sequences.push(Sequence { id: SequenceId::new(), name: "big".into(), media: MediaId::new(), timeline: tl, key: Default::default() });
    p.refresh_compounds();
    let mut d = Document::new(p);
    for i in 0..30 {
        apply(&mut d, EditOp::Rename { name: format!("{i}") });
    }
    assert_eq!(d.undo_entries().len(), 20, "like 5000 clips on the main timeline");
}

// ---------------------------------------------------------------- stage 2: open and edit inside

fn seq_of(p: &Project, clip: ClipId) -> SequenceId {
    p.compound_of(media_of(p.find_clip(clip).unwrap().1)).unwrap().id
}

fn text_of(p: &Project) -> String {
    p.timeline.tracks.iter().flat_map(|t| &t.clips).find_map(|c| match &c.content {
        ClipContent::Text(t) => Some(t.text.clone()),
        _ => None,
    }).unwrap()
}

/// Plan section 4: create, enter, edit inside, leave; undo walks back into the level and out.
#[test]
fn undo_and_redo_cross_levels() {
    let (mut d, r) = project();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1], name: "C".into() }));
    let created = d.project().clone();
    assert!(d.enter(seq_of(d.project(), id)));
    assert_eq!(d.undo_entries().len(), 1, "entering is no step");
    let inner = d.project().timeline.tracks[0].clips[0].id;
    apply(&mut d, EditOp::SetText { clip: inner, style: TextStyle { text: "inside".into(), ..Default::default() } });
    assert!(d.leave());
    let left = d.project().clone();
    assert!(left.open.is_empty());
    assert_ne!(left.media(media_of(left.find_clip(id).unwrap().1)).unwrap().path, created.media(media_of(created.find_clip(id).unwrap().1)).unwrap().path);
    d.undo().unwrap();
    assert_eq!(d.project().open.len(), 1, "back inside, before the edit");
    assert_ne!(text_of(d.project()), "inside");
    d.undo().unwrap();
    assert!(d.project().open.is_empty() && d.project().sequences.is_empty(), "out and before the compound");
    d.redo().unwrap();
    assert_eq!(d.project().open.len(), 1);
    d.redo().unwrap();
    assert_eq!(d.project(), &left);
}

#[test]
fn saving_inside_writes_the_whole_project() {
    let (mut d, r) = project();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1, r.t2], name: "C".into() }));
    d.enter(seq_of(d.project(), id));
    let inner = d.project().timeline.tracks[0].clips[0].id;
    apply(&mut d, EditOp::MoveClip { clip: inner, track: None, start: s(0.25) });
    let closed = d.project().closed().into_owned();
    assert!(closed.open.is_empty() && closed.find_clip(r.v1).is_some(), "the root is back");
    assert_eq!(d.project().to_json(), closed.to_json());
    let back = Project::from_json(&d.project().to_json()).unwrap();
    assert_eq!(back, closed);
    assert_eq!(back.sequences[0].timeline.tracks[0].clips[0].start, s(0.25), "the edit inside is saved");
}

#[test]
fn leaving_renames_the_render_and_every_parent() {
    let (mut d, r) = project();
    let a = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1], name: "A".into() }));
    let b = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![a], name: "B".into() }));
    let paths = |p: &Project| p.sequences.iter().map(|s| (s.name.clone(), p.media(s.media).unwrap().path.clone())).collect::<std::collections::BTreeMap<_, _>>();
    let before = paths(d.project());
    d.enter(seq_of(d.project(), b));
    let a_inside = d.project().timeline.tracks[0].clips[0].id;
    d.enter(seq_of(d.project(), a_inside));
    let t = d.project().timeline.tracks[0].clips[0].id;
    apply(&mut d, EditOp::TrimClip { clip: t, edge: Edge::End, to: s(1.0) });
    assert_eq!(paths(d.project()), before, "nothing renders while open");
    d.leave();
    d.leave();
    let after = paths(d.project());
    assert!(before.iter().all(|(n, p)| after[n] != *p), "{before:?} {after:?}");
    // the outer clip ends with the now shorter content
    let p = d.project();
    let outer = p.find_clip(b).unwrap().1;
    assert_eq!(outer.duration, p.media(media_of(outer)).unwrap().duration);
    assert_eq!(outer.duration, s(1.0), "the text inside now ends at 1 s");
}

#[test]
fn a_compound_cannot_be_put_inside_itself() {
    let (mut d, r) = project();
    let a = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1], name: "A".into() }));
    let b = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![a], name: "B".into() }));
    let mb = media_of(d.project().find_clip(b).unwrap().1);
    d.enter(seq_of(d.project(), b));
    let a_inside = d.project().timeline.tracks[0].clips[0].clone();
    let ma = media_of(&a_inside);
    d.enter(seq_of(d.project(), a_inside.id));
    let clip = |m: MediaId| Clip::new(ClipContent::Media { media: m, kind: MediaKind::Video }, s(3.0), s(0.5));
    for m in [ma, mb] {
        assert_eq!(d.apply(EditOp::AddClip { track: None, clip: clip(m) }, OpSource::Ui), Err(CoreError::CompoundCycle));
    }
    // one level up, another copy of A is fine
    d.leave();
    apply(&mut d, EditOp::AddClip { track: None, clip: clip(ma) });
    // and replacing a clip's content with its own parent is refused too
    let mut c = d.project().timeline.tracks[0].clips[0].clone();
    c.content = ClipContent::Media { media: mb, kind: MediaKind::Video };
    assert_eq!(d.apply(EditOp::ReplaceClip { clip: c }, OpSource::Ui), Err(CoreError::CompoundCycle));
}

/// Two copies of one compound dissolved: their clips do not end up in one group.
#[test]
fn dissolving_two_copies_keeps_their_groups_apart() {
    let (mut d, r) = project();
    for id in [r.t1, r.t2] {
        let mut c = d.project().find_clip(id).unwrap().1.clone();
        c.group = Some(7);
        apply(&mut d, EditOp::ReplaceClip { clip: c });
    }
    let a = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1, r.t2], name: "A".into() }));
    let mut copy = d.project().find_clip(a).unwrap().1.clone();
    copy.id = ClipId::new();
    copy.start = s(20.0);
    let b = clip_out(apply(&mut d, EditOp::AddClip { track: None, clip: copy }));
    let groups = |p: &Project| p.timeline.tracks.iter().flat_map(|t| &t.clips).filter_map(|c| c.group).collect::<Vec<u64>>();
    apply(&mut d, EditOp::DissolveCompound { clip: a });
    let first = groups(d.project());
    apply(&mut d, EditOp::DissolveCompound { clip: b });
    let all = groups(d.project());
    assert_eq!(all.len(), 4);
    let second: std::collections::HashSet<u64> = all.iter().copied().filter(|g| !first.contains(g)).collect();
    assert_eq!(second.len(), 1, "the second copy's clips: one group of their own {all:?}");
}

// ---------------------------------------------------------------- review 0.27.0

/// Bug: a compound pasted inside another one and dissolved there deleted the content although the
/// root still showed it (the levels around the open one were not looked at).
#[test]
fn dissolving_inside_keeps_content_the_root_still_shows() {
    let (mut d, r) = project();
    let a = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1], name: "A".into() }));
    let b = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t2], name: "B".into() }));
    let b_clip = d.project().find_clip(b).unwrap().1.clone();
    d.enter(seq_of(d.project(), a));
    let mut copy = b_clip.clone();
    copy.id = ClipId::new();
    copy.start = s(3.0);
    let pasted = clip_out(apply(&mut d, EditOp::AddClip { track: None, clip: copy }));
    apply(&mut d, EditOp::DissolveCompound { clip: pasted });
    d.leave();
    let p = d.project();
    assert!(p.compound_of(media_of(&b_clip)).is_some() && p.media(media_of(&b_clip)).is_some(), "B is still shown at the root");
    check(p, "dissolve inside");
}

/// Bug: inside a compound the undo cap counted only the small inner timeline, so a large project
/// kept far more full snapshots than planned.
#[test]
fn undo_cap_inside_counts_the_levels_around() {
    let mut p = Project::new("Large");
    let mut t = Track::new(TrackKind::Text);
    t.clips = (0..5000).map(|i| text_clip(10.0 + i as f64, 1.0)).collect();
    p.timeline.tracks.push(t);
    let mut small = Track::new(TrackKind::Text);
    small.clips.push(text_clip(0.0, 1.0));
    let first = small.clips[0].id;
    p.timeline.tracks.push(small);
    let mut d = Document::new(p);
    let c = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![first], name: "S".into() }));
    d.enter(seq_of(d.project(), c));
    let inner = d.project().timeline.tracks[0].clips[0].id;
    for i in 0..40 {
        apply(&mut d, EditOp::SetOpacity { clip: inner, opacity: 0.1 + i as f32 * 0.01 });
    }
    assert!(d.undo_entries().len() <= 20, "{} steps of a 5000-clip project", d.undo_entries().len());
}

/// Bug: a compound emptied inside kept its outer clip, whose render then failed ("The project is
/// empty") and blocked the export. Rule: like a clip trimmed to nothing, it goes.
#[test]
fn an_emptied_compound_leaves_the_timeline() {
    let (mut d, r) = project();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1], name: "C".into() }));
    d.enter(seq_of(d.project(), id));
    let inner: Vec<ClipId> = d.project().timeline.tracks.iter().flat_map(|t| &t.clips).map(|c| c.id).collect();
    for c in inner {
        apply(&mut d, EditOp::RemoveClip { clip: c });
    }
    // saving while still inside sees the same
    assert!(d.project().closed().find_clip(id).is_none());
    d.leave();
    assert!(d.project().find_clip(id).is_none());
    assert!(d.project().used_compounds(None).is_empty());
    check(d.project(), "emptied");
}

/// Bug: renaming or locking a track or setting a marker inside gave the compound a new render name
/// (a full new render) though nothing in its picture or sound changed.
#[test]
fn edits_that_change_no_picture_keep_the_render() {
    let (mut d, r) = project();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1, r.v2], name: "C".into() }));
    let path = |p: &Project| p.media(media_of(p.find_clip(id).unwrap().1)).unwrap().path.clone();
    let before = path(d.project());
    d.enter(seq_of(d.project(), id));
    let tr = d.project().timeline.tracks[0].id;
    apply(&mut d, EditOp::RenameTrack { track: tr, name: Some("Mine".into()) });
    apply(&mut d, EditOp::SetTrackFlags { track: tr, locked: true, hidden: false, muted: false });
    let m = Marker { id: 1, at: s(0.5), duration: Time::ZERO, name: "x".into(), note: String::new(), color: 2 };
    apply(&mut d, EditOp::SetMarkers { markers: vec![m] });
    d.leave();
    assert_eq!(path(d.project()), before);
    // a real change still renames it
    d.enter(seq_of(d.project(), id));
    apply(&mut d, EditOp::SetTrackFlags { track: tr, locked: false, hidden: true, muted: false });
    d.leave();
    assert_ne!(path(d.project()), before);
}

/// Bug: create and dissolve made plain tracks, so captions in a compound were no captions any more
/// (list, SRT, translation), and a muted inner main track sounded again after dissolving.
#[test]
fn caption_tracks_and_track_settings_survive_create_and_dissolve() {
    let (mut d, r) = project();
    let caps = d.project().find_clip(r.t1).unwrap().0.id;
    apply(&mut d, EditOp::RenameTrack { track: caps, name: Some(legacy::CAPTION_TRACK.into()) });
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1, r.v2], name: "C".into() }));
    let seq = d.project().compound_of(media_of(d.project().find_clip(id).unwrap().1)).unwrap().clone();
    assert!(seq.timeline.tracks.iter().any(|t| t.name.as_deref() == Some(legacy::CAPTION_TRACK)), "caption track inside");
    // inside: mute the main track, then dissolve
    d.enter(seq.id);
    let main = d.project().timeline.tracks.iter().find(|t| t.main).unwrap().id;
    apply(&mut d, EditOp::SetTrackFlags { track: main, locked: false, hidden: false, muted: true });
    d.leave();
    apply(&mut d, EditOp::DissolveCompound { clip: id });
    let p = d.project();
    let (t, c) = p.find_clip(r.t1).unwrap();
    assert_eq!(t.name.as_deref(), Some(legacy::CAPTION_TRACK), "{c:?}");
    let (home, v2) = p.find_clip(r.v2).unwrap();
    assert!(home.muted || v2.volume_db <= -60.0, "the muted clip stays silent");
    check(p, "dissolve captions");
}

/// Bug: a picture added inside a sound-only compound was silently never shown (it renders WAV).
#[test]
fn a_sound_only_compound_takes_no_picture() {
    let (mut d, r) = project();
    let id = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.a1], name: "A".into() }));
    d.enter(seq_of(d.project(), id));
    assert_eq!(d.apply(EditOp::AddClip { track: None, clip: text_clip(0.0, 1.0) }, OpSource::Ui), Err(CoreError::SoundOnlyCompound));
    apply(&mut d, EditOp::AddClip { track: None, clip: media_clip(&r.audio, 3.0, 1.0) });
}

/// Bug: a deleted compound clip's content stayed "used": renders and exports waited for it.
#[test]
fn used_compounds_follow_the_clips_and_the_range() {
    let (mut d, r) = project();
    let a = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![r.t1], name: "A".into() }));
    let ma = media_of(d.project().find_clip(a).unwrap().1);
    let b = clip_out(apply(&mut d, EditOp::CreateCompound { clips: vec![a], name: "B".into() }));
    let mb = media_of(d.project().find_clip(b).unwrap().1);
    let mut used = d.project().used_compounds(None);
    used.sort();
    let mut want = vec![ma, mb];
    want.sort();
    assert_eq!(used, want, "nested ones too");
    let c = d.project().find_clip(b).unwrap().1.clone();
    assert!(d.project().used_compounds(Some((c.end() + s(1.0), c.end() + s(2.0)))).is_empty(), "outside the range");
    apply(&mut d, EditOp::RemoveClip { clip: b });
    assert!(d.project().used_compounds(None).is_empty(), "deleted: no longer used");
    assert_eq!(d.project().sequences.len(), 2, "kept for undo");
}

/// Bug: a crafted file of eight levels, each with many clips of the next, took k^7 steps to load
/// (k = 40: days). Each sequence is walked once now; without that this test does not finish.
#[test]
fn a_crafted_deep_project_loads() {
    let k = 40;
    let mut p = Project::new("dag");
    let ids: Vec<MediaId> = (0..8).map(|_| MediaId::new()).collect();
    for lvl in 0..8 {
        let mut t = Track::new(TrackKind::Video);
        for i in 0..k {
            t.clips.push(match ids.get(lvl + 1) {
                Some(next) => Clip::new(ClipContent::Media { media: *next, kind: MediaKind::Video }, s(i as f64), s(1.0)),
                None => text_clip(i as f64, 1.0),
            });
        }
        let mut tl = Timeline::default();
        tl.tracks.push(t);
        p.sequences.push(Sequence { id: SequenceId::new(), name: lvl.to_string(), media: ids[lvl], timeline: tl, key: Default::default() });
    }
    let q = Project::from_json(&p.to_json()).unwrap();
    assert_eq!(q.compound_depth(ids[0]), 8);
    assert!(!q.reaches(ids[0], &[SequenceId::new()]));
}
