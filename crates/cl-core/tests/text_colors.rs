//! Colored parts of a text: they follow the text through edits, and old projects stay as they were.

use cl_core::*;

const R: [u8; 4] = [255, 0, 0, 255];
const B: [u8; 4] = [0, 0, 255, 255];

/// `marks`: one letter per character of `text` (r, b, anything else = the text's own color)
fn style(text: &str, marks: &str) -> TextStyle {
    let mut s = TextStyle { text: text.into(), ..Default::default() };
    assert_eq!(text.chars().count(), marks.chars().count());
    let v: Vec<_> = marks.chars().map(|m| [('r', R), ('b', B)].iter().find(|c| c.0 == m).map(|c| c.1)).collect();
    s.set_char_colors(&v);
    s
}

fn marks(s: &TextStyle) -> String {
    s.char_colors().iter().map(|c| c.map_or('.', |c| if c == R { 'r' } else { 'b' })).collect()
}

#[test]
fn colored_parts_follow_every_edit() {
    // (text, marks, text after the edit, cursor after it, marks after it)
    let cases = [
        ("one two", "....rrr", "Xone two", 1, ".....rrr", "before"),
        ("one two", "rrr....", "one two!", 8, "rrr.....", "behind"),
        ("one two", "rrr....", "oXne two", 2, "rrrr....", "inside"),
        ("one two", "rrr....", "o ne two", 2, "rrrr....", "a space inside"),
        ("one two", "rrr....", "ones two", 4, "rrrr....", "at the end: the word goes on"),
        ("one", "rrr", "one ", 4, "rrr.", "a space ends it"),
        ("one two", "....rrr", "one Xtwo", 5, ".....rrr", "right in front of it"),
        ("onetwo", "rrrbbb", "oneXtwo", 4, "rrrrbbb", "between two colors"),
        ("one two", "....rrr", "ne two", 0, "...rrr", "delete before"),
        ("one two", "....rrr", "one to", 5, "....rr", "delete inside"),
        ("one two", "....rrr", "one ", 4, "....", "delete it"),
        ("one two six", "rrr.....bbb", "on six", 2, "rr.bbb", "delete across"),
        ("one two", "....rrr", "one six", 7, "....rrr", "type over the word"),
        ("one two", "....rrr", "X", 1, ".", "type over two colors"),
        ("one two", "....rrr", "", 0, "", "delete everything"),
        ("one two", "....rrr", "one\ntwo", 4, "....rrr", "line break"),
        // repeated letters: only the cursor tells where it came in
        ("aha", "r..", "aaha", 1, ".r..", "same letter in front"),
        ("aaha", "r...", "aha", 0, "...", "first of two deleted"),
        ("aaha", "r...", "aha", 1, "r..", "second of two deleted"),
        ("Grüße 🎉 da", "........rr", "Grüße 🎉🎉 da", 8, ".........rr", "beyond ASCII"),
    ];
    for (text, before, after, cursor, want, what) in cases {
        let mut s = style(text, before);
        s.set_text(after.into(), Some(cursor));
        assert_eq!((s.text.as_str(), marks(&s).as_str()), (after, want), "{what}");
        assert!(s.colors.windows(2).all(|w| w[0].end <= w[1].start) && s.colors.iter().all(|r| r.start < r.end), "{what}: {:?}", s.colors);
    }
}

#[test]
fn part_is_colored_recolored_and_cleared() {
    let mut s = style("one two", ".......");
    assert!(s.colors.is_empty());
    s.color_chars(4..7, Some(R));
    assert_eq!(s.colors, [ColorRange { start: 4, end: 7, color: R }]);
    s.color_chars(2..5, Some(B));
    assert_eq!(marks(&s), "..bbbrr");
    s.color_chars(5..99, Some(B));
    assert_eq!(s.colors, [ColorRange { start: 2, end: 7, color: B }]);
    s.color_chars(3..4, None);
    assert_eq!(marks(&s), "..b.bbb");
    s.color_chars(0..7, None);
    assert!(s.colors.is_empty());
}

/// Uppercase may be longer than the typed text: the colors stay on their letters.
#[test]
fn uppercase_keeps_colors_on_their_letters() {
    let mut s = style("Straße rot", ".......rrr");
    s.uppercase = true;
    let (text, colors) = s.shown();
    assert_eq!(text, "STRASSE ROT");
    assert_eq!(colors, [vec![None; 8], vec![Some(R); 3]].concat());
    // the ß becomes two letters of its color
    s.color_chars(4..5, Some(B));
    assert_eq!(s.shown().1[3..7], [None, Some(B), Some(B), None]);
}

/// Ranges from a hand-edited file that do not fit the text neither panic nor color anything else.
#[test]
fn ranges_outside_the_text_are_cut() {
    let r = |start, end| ColorRange { start, end, color: R };
    let s = TextStyle { text: "abc".into(), colors: vec![r(2, 900), r(50, 60), r(2, 1), r(usize::MAX, usize::MAX)], ..Default::default() };
    assert_eq!(marks(&s), "..r");
}

/// Format 8: a text without colored parts is written as before and an older file loads;
/// colors survive saving.
#[test]
fn colors_round_trip_and_old_projects_stay_as_before() {
    const { assert!(PROJECT_SCHEMA_VERSION >= 8) };
    let mut p = Project::new("T");
    let mut t = Track::new(TrackKind::Text);
    t.clips.push(Clip::new(ClipContent::Text(TextStyle::default()), Time::ZERO, Time::from_secs_f64(1.0)));
    p.timeline.tracks.push(t);
    let json = p.to_json();
    assert!(!json.contains("\"colors\""), "{json}");
    let old = json.replace(&format!("\"schema_version\": {PROJECT_SCHEMA_VERSION}"), "\"schema_version\": 7");
    assert_ne!(old, json);
    assert_eq!(Project::from_json(&old).unwrap(), p);
    p.timeline.tracks[0].clips[0].content = ClipContent::Text(style("one two", "....rrr"));
    assert_eq!(Project::from_json(&p.to_json()).unwrap(), p);
}
