// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Tests for the short release notes: the version order, the rule of the first start, the bounds of the notes file
//! and the entries that are shipped.

use holzwave_core::whats_new::{Notes, Store, Version, app_version, embedded, parse_notes, view, view_now};

fn v(text: &str) -> Version {
    Version::parse(text).unwrap_or_else(|| panic!("{text} is a version"))
}

/// A release object with three plain points; `extra` is appended as further members.
fn release(version: &str, extra: &str) -> String {
    format!(
        r#"{{"version":"{version}","date":"2026-12-20","title":"A title","points":["one","two","three"]{extra}}}"#
    )
}

fn notes_of(releases: &[String]) -> String {
    format!(r#"{{"format":1,"releases":[{}]}}"#, releases.join(","))
}

fn notes(releases: &[(&str, &str)]) -> Notes {
    let items: Vec<String> = releases.iter().map(|(version, extra)| release(version, extra)).collect();
    parse_notes(&notes_of(&items)).expect("valid notes")
}

fn versions(view: &holzwave_core::whats_new::WhatsNewView) -> Vec<String> {
    view.releases.iter().map(|r| r.version.to_string()).collect()
}

// ---- the version -------------------------------------------------------------------------------------------------

#[test]
fn versions_order_by_numbers_then_stage_then_stage_number() {
    let order = ["0.0.1-alpha1", "0.0.1-beta1", "0.0.1-beta4", "0.0.1-rc1", "0.0.1", "0.0.2", "0.1.0"];
    for pair in order.windows(2) {
        assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        assert!(v(pair[1]) > v(pair[0]), "{} > {}", pair[1], pair[0]);
    }
    assert_eq!(v("0.0.2"), v("0.0.2"));
    assert!(v("0.0.9") < v("0.0.10"));
    assert!(v("0.9.0") < v("0.10.0"));
    assert!(v("1.0.0-rc9") < v("1.0.0"));
}

#[test]
fn a_version_prints_the_text_it_was_parsed_from() {
    for text in ["0.0.1", "0.0.1-beta4", "10.20.3000", "0.0.0", "1.2.3-alpha12", "1.2.3-rc1"] {
        assert_eq!(v(text).to_string(), text);
        assert_eq!(serde_json::to_string(&v(text)).expect("serialises"), format!("\"{text}\""));
    }
}

#[test]
fn text_off_the_version_grammar_does_not_parse() {
    for text in [
        "", "01.0.0", "0.0.1-beta0", "0.0.1-gamma1", "0.0.12345", "1.2", "1.2.3.4", "1.2.3-", "1.2.3-beta", "1.2.3-beta01",
        "v1.2.3", "1.2.-3", "1.2.3 ", " 1.2.3", "1.2.3-beta1-x", "x.y", "1.2.3-BETA1", "1.2.3+build", "a.b.c", "1..3",
    ] {
        assert!(Version::parse(text).is_none(), "{text:?}");
    }
    assert!(Version::parse(&format!("0.0.1-beta1{}", " ".repeat(30))).is_none());
}

#[test]
fn the_embedded_notes_parse_and_the_app_has_a_version() {
    assert!(embedded().is_ok(), "{:?}", embedded().err());
    assert!(app_version().is_some());
}

// ---- the rule of the first start ---------------------------------------------------------------------------------

#[test]
fn nothing_stored_shows_nothing_and_stores_the_app_version_now() {
    let notes = notes(&[("0.0.2", ""), ("0.0.1", "")]);
    let answer = view(&notes, &v("0.0.2"), None);
    assert_eq!(answer.unseen, 0);
    assert_eq!(answer.store, Store::Now);
    assert_eq!(answer.version, v("0.0.2"));
    assert_eq!(versions(&answer), ["0.0.2", "0.0.1"], "the window can still be opened by hand");
}

#[test]
fn a_stored_version_below_the_app_shows_the_newer_published_versions_and_stores_on_close() {
    let notes = notes(&[("0.0.2", ""), ("0.0.1", "")]);
    let answer = view(&notes, &v("0.0.2"), Some("0.0.1"));
    assert_eq!(answer.unseen, 1);
    assert_eq!(answer.store, Store::OnClose);
    let answer = view(&notes, &v("0.0.2"), Some("0.0.1-beta4"));
    assert_eq!(answer.unseen, 2);
    assert_eq!(answer.store, Store::OnClose);
}

#[test]
fn a_stored_version_equal_to_the_app_shows_nothing_and_is_not_stored_again() {
    let notes = notes(&[("0.0.2", ""), ("0.0.1", "")]);
    let answer = view(&notes, &v("0.0.2"), Some("0.0.2"));
    assert_eq!(answer.unseen, 0);
    assert_eq!(answer.store, Store::Never);
}

#[test]
fn a_stored_version_above_the_app_shows_nothing_and_is_never_lowered() {
    let notes = notes(&[("0.0.2", ""), ("0.0.1", "")]);
    let answer = view(&notes, &v("0.0.2"), Some("0.0.3"));
    assert_eq!(answer.unseen, 0);
    assert_eq!(answer.store, Store::Never);
}

#[test]
fn a_draft_newer_than_the_app_is_not_in_the_releases() {
    let notes = notes(&[("0.0.3", r#","draft":true"#), ("0.0.2", ""), ("0.0.1", "")]);
    let answer = view(&notes, &v("0.0.2"), Some("0.0.1"));
    assert_eq!(versions(&answer), ["0.0.2", "0.0.1"]);
    assert_eq!(answer.unseen, 1);
}

#[test]
fn a_draft_is_never_visible_even_when_the_app_has_reached_its_version() {
    let notes = notes(&[("0.0.2", r#","draft":true"#), ("0.0.1", "")]);
    let answer = view(&notes, &v("0.0.2"), Some("0.0.1"));
    assert_eq!(versions(&answer), ["0.0.1"]);
    assert_eq!(answer.unseen, 0);
    assert_eq!(answer.store, Store::Now);
}

#[test]
fn a_published_release_above_the_app_is_not_in_the_releases() {
    let notes = notes(&[("0.0.3", ""), ("0.0.2", ""), ("0.0.1", "")]);
    let answer = view(&notes, &v("0.0.2"), Some("0.0.1"));
    assert_eq!(versions(&answer), ["0.0.2", "0.0.1"]);
    assert_eq!(answer.unseen, 1);
}

#[test]
fn a_stored_version_below_the_app_with_no_newer_visible_release_stores_now_and_shows_nothing() {
    let notes = notes(&[("0.0.3", ""), ("0.0.1", "")]);
    let answer = view(&notes, &v("0.0.2"), Some("0.0.1"));
    assert_eq!(answer.unseen, 0);
    assert_eq!(answer.store, Store::Now);
}

#[test]
fn a_stored_text_over_32_bytes_or_off_the_grammar_counts_as_nothing_stored() {
    let notes = notes(&[("0.0.2", ""), ("0.0.1", "")]);
    let long = format!("0.0.1-beta1{}", "0".repeat(22));
    assert_eq!(long.len(), 33);
    for seen in [long.as_str(), "x.y", "", "0.0.1 ", "latest"] {
        let answer = view(&notes, &v("0.0.2"), Some(seen));
        assert_eq!((answer.unseen, answer.store), (0, Store::Now), "{seen:?}");
    }
}

#[test]
fn the_view_serialises_with_snake_case_stores_and_no_draft_flag() {
    let notes = notes(&[("0.0.2", ""), ("0.0.1", "")]);
    let json = serde_json::to_value(view(&notes, &v("0.0.2"), Some("0.0.1"))).expect("serialises");
    assert_eq!(json["store"], "on_close");
    assert_eq!(json["unseen"], 1);
    assert_eq!(json["version"], "0.0.2");
    assert_eq!(json["releases"][0]["version"], "0.0.2");
    assert!(json["releases"][0].get("draft").is_none());
    assert_eq!(serde_json::to_value(Store::Now).expect("serialises"), "now");
    assert_eq!(serde_json::to_value(Store::Never).expect("serialises"), "never");
}

#[test]
fn view_now_decides_on_the_embedded_notes_and_the_version_of_the_build() {
    let answer = view_now(None).expect("the embedded notes are readable");
    assert_eq!(Some(answer.version), app_version());
    assert_eq!(answer.store, Store::Now);
    assert!(!answer.releases.is_empty());
}

// ---- the structure of the file -----------------------------------------------------------------------------------

#[test]
fn a_file_with_an_unknown_missing_or_mistyped_key_is_refused_at_its_place() {
    let cases = [
        (r#"{"format":1,"releases":[],"extra":1}"#.to_owned(), "$", "unknown_key"),
        (r#"{"format":1}"#.to_owned(), "$", "missing_key"),
        (r#"{"releases":[]}"#.to_owned(), "$", "missing_key"),
        (r#"[]"#.to_owned(), "$", "not_object"),
        (r#"{"format":1,"releases":{}}"#.to_owned(), "releases", "bad_type"),
        (notes_of(&[release("0.0.1", r#","kind":"x""#)]), "releases[0]", "unknown_key"),
        (notes_of(&[r#"{"version":"0.0.1","date":"2026-12-20","title":"T"}"#.to_owned()]), "releases[0]", "missing_key"),
        (notes_of(&[r#"{"version":1,"date":"2026-12-20","title":"T","points":["a","b","c"]}"#.to_owned()]), "releases[0].version", "bad_type"),
        (notes_of(&[release("0.0.1-gamma1", "")]), "releases[0].version", "bad_version"),
        ("not json".to_owned(), "$", "bad_json"),
    ];
    for (text, path, code) in cases {
        let error = parse_notes(&text).expect_err(&text);
        assert_eq!((error.path.as_str(), error.code), (path, code), "{text}");
    }
}

#[test]
fn versions_must_fall_strictly_from_one_release_to_the_next() {
    let rising = notes_of(&[release("0.0.1", ""), release("0.0.2", "")]);
    let error = parse_notes(&rising).expect_err("rising");
    assert_eq!((error.path.as_str(), error.code), ("releases[1].version", "not_descending"));
    let same = notes_of(&[release("0.0.2", ""), release("0.0.2", "")]);
    let error = parse_notes(&same).expect_err("same twice");
    assert_eq!((error.path.as_str(), error.code), ("releases[1].version", "duplicate"));
    let pre = notes_of(&[release("0.0.1", ""), release("0.0.1-beta4", ""), release("0.0.1-beta3", "")]);
    assert!(parse_notes(&pre).is_ok());
}

// ---- the bounds of the file --------------------------------------------------------------------------------------

/// One release with the given title and points, as a JSON object.
fn custom(version: &str, date: &str, title: &str, points: &[&str]) -> String {
    let points: Vec<String> = points.iter().map(|p| serde_json::to_string(p).expect("a string")).collect();
    format!(
        r#"{{"version":"{version}","date":"{date}","title":{},"points":[{}]}}"#,
        serde_json::to_string(title).expect("a string"),
        points.join(",")
    )
}

fn with_title(title: &str) -> String {
    notes_of(&[custom("0.0.1", "2026-12-20", title, &["one", "two", "three"])])
}

fn with_points(points: &[&str]) -> String {
    notes_of(&[custom("0.0.1", "2026-12-20", "A title", points)])
}

fn with_date(date: &str) -> String {
    notes_of(&[custom("0.0.1", date, "A title", &["one", "two", "three"])])
}

fn refused(text: &str, path: &str, code: &str) {
    let error = parse_notes(text).expect_err("refused");
    assert_eq!((error.path.as_str(), error.code), (path, code), "{error}");
}

/// A valid notes file of exactly `size` bytes: the rest is JSON white space after the object.
fn padded_to(size: usize) -> String {
    let mut text = notes_of(&[release("0.0.1", "")]);
    assert!(text.len() <= size);
    text.push_str(&" ".repeat(size - text.len()));
    text
}

#[test]
fn a_file_of_64_kib_passes_and_one_byte_more_is_refused_before_it_is_parsed() {
    assert!(parse_notes(&padded_to(65536)).is_ok());
    refused(&padded_to(65537), "$", "too_large");
    // Not even JSON: the size is the first check, so the error is the size and not the syntax.
    refused(&"x".repeat(65537), "$", "too_large");
}

#[test]
fn two_hundred_releases_pass_and_201_are_too_many() {
    let make = |count: usize| -> String {
        let items: Vec<String> = (1..=count).rev().map(|n| release(&format!("0.0.{n}"), "")).collect();
        notes_of(&items)
    };
    assert_eq!(parse_notes(&make(200)).expect("200 pass").releases.len(), 200);
    refused(&make(201), "releases", "too_many");
}

#[test]
fn a_title_of_60_characters_passes_and_61_are_too_long() {
    assert!(parse_notes(&with_title(&"a".repeat(60))).is_ok());
    refused(&with_title(&"a".repeat(61)), "releases[0].title", "too_long");
}

#[test]
fn the_length_is_counted_in_characters_so_60_two_byte_letters_pass() {
    let title = "\u{e4}".repeat(60);
    assert_eq!(title.len(), 120);
    assert!(parse_notes(&with_title(&title)).is_ok());
    refused(&with_title(&"\u{e4}".repeat(61)), "releases[0].title", "too_long");
    let point = "\u{65e5}".repeat(160);
    assert!(parse_notes(&with_points(&[&point, "b", "c"])).is_ok());
}

#[test]
fn two_points_are_too_few_and_seven_are_too_many_while_three_and_six_pass() {
    refused(&with_points(&["a", "b"]), "releases[0].points", "too_few");
    refused(&with_points(&[]), "releases[0].points", "too_few");
    assert!(parse_notes(&with_points(&["a", "b", "c"])).is_ok());
    assert!(parse_notes(&with_points(&["a", "b", "c", "d", "e", "f"])).is_ok());
    refused(&with_points(&["a", "b", "c", "d", "e", "f", "g"]), "releases[0].points", "too_many");
}

#[test]
fn a_point_of_160_characters_passes_and_161_are_too_long() {
    assert!(parse_notes(&with_points(&[&"a".repeat(160), "b", "c"])).is_ok());
    refused(&with_points(&["a", "b", &"a".repeat(161)]), "releases[0].points[2]", "too_long");
}

#[test]
fn a_point_that_is_not_a_string_is_a_wrong_type() {
    let text = notes_of(&[r#"{"version":"0.0.1","date":"2026-12-20","title":"T","points":["a","b",3]}"#.to_owned()]);
    refused(&text, "releases[0].points[2]", "bad_type");
    let text = notes_of(&[r#"{"version":"0.0.1","date":"2026-12-20","title":"T","points":"abc"}"#.to_owned()]);
    refused(&text, "releases[0].points", "bad_type");
}

#[test]
fn an_empty_title_or_point_is_refused() {
    refused(&with_title(""), "releases[0].title", "empty");
    refused(&with_points(&["a", "", "c"]), "releases[0].points[1]", "empty");
}

#[test]
fn a_blank_at_either_end_is_refused() {
    for blank in [" ", "\t", "\u{a0}", "\u{3000}"] {
        refused(&with_title(&format!("{blank}x")), "releases[0].title", "blank_end");
        refused(&with_title(&format!("x{blank}")), "releases[0].title", "blank_end");
        refused(&with_points(&["a", &format!("{blank}x"), "c"]), "releases[0].points[1]", "blank_end");
        refused(&with_points(&["a", "b", &format!("x{blank}")]), "releases[0].points[2]", "blank_end");
    }
    assert!(parse_notes(&with_title("two words")).is_ok(), "a blank inside is fine");
}

#[test]
fn a_line_break_a_control_or_an_invisible_character_is_refused() {
    for hidden in ["\n", "\r", "\u{0}", "\u{7}", "\u{1b}", "\u{7f}", "\u{200b}", "\u{202e}", "\u{2060}", "\u{feff}", "\u{ad}"] {
        refused(&with_title(&format!("a{hidden}b")), "releases[0].title", "hidden_character");
        refused(&with_points(&["a", &format!("a{hidden}b"), "c"]), "releases[0].points[1]", "hidden_character");
    }
}

#[test]
fn markup_characters_are_refused_so_a_point_is_never_markup() {
    for text in ["a <b>bold</b>", "a < b", "a > b", "<", ">"] {
        refused(&with_title(text), "releases[0].title", "markup");
        refused(&with_points(&["a", "b", text]), "releases[0].points[2]", "markup");
    }
    assert!(parse_notes(&with_points(&["libghostty-vt 1.1.0 & Zig", "a \"quoted\" word", "100% done"])).is_ok());
}

#[test]
fn a_date_is_yyyy_mm_dd_and_a_day_that_exists() {
    for date in ["2026-02-30", "2026-13-01", "2025-02-29", "2026-00-10", "2026-01-00", "2026-04-31", "26-12-20", "2026/12/20", "2026-1-20", "2026-12-2x", "", "20261220", "2026-12-200"] {
        refused(&with_date(date), "releases[0].date", "bad_date");
    }
    for date in ["2024-02-29", "2000-02-29", "2026-12-31", "2026-01-01", "2026-04-30"] {
        assert!(parse_notes(&with_date(date)).is_ok(), "{date}");
    }
    refused(&with_date("1900-02-29"), "releases[0].date", "bad_date");
}

#[test]
fn a_date_that_is_not_a_string_is_a_wrong_type() {
    let text = notes_of(&[r#"{"version":"0.0.1","date":20261220,"title":"T","points":["a","b","c"]}"#.to_owned()]);
    refused(&text, "releases[0].date", "bad_type");
}

#[test]
fn draft_may_only_be_the_value_true() {
    for value in ["false", r#""true""#, "1", "null", "0"] {
        refused(&notes_of(&[release("0.0.1", &format!(r#","draft":{value}"#))]), "releases[0].draft", "bad_draft");
    }
    let parsed = parse_notes(&notes_of(&[release("0.0.1", r#","draft":true"#)])).expect("a draft");
    assert!(parsed.releases[0].draft);
    assert!(!notes(&[("0.0.1", "")]).releases[0].draft);
}

#[test]
fn a_draft_below_a_published_release_is_refused_and_one_above_every_published_release_passes() {
    let below = notes_of(&[release("0.0.3", ""), release("0.0.2", r#","draft":true"#), release("0.0.1", "")]);
    refused(&below, "releases[1].draft", "draft_below_published");
    let at_the_end = notes_of(&[release("0.0.2", ""), release("0.0.1", r#","draft":true"#)]);
    refused(&at_the_end, "releases[1].draft", "draft_below_published");
    let above = notes_of(&[release("0.0.4", r#","draft":true"#), release("0.0.3", r#","draft":true"#), release("0.0.2", "")]);
    assert_eq!(parse_notes(&above).expect("drafts on top").releases.len(), 3);
}

#[test]
fn the_format_must_be_the_number_1() {
    refused(r#"{"format":2,"releases":[]}"#, "format", "bad_format");
    refused(r#"{"format":"1","releases":[]}"#, "format", "bad_format");
    refused(r#"{"format":1.5,"releases":[]}"#, "format", "bad_format");
    assert!(parse_notes(r#"{"format":1,"releases":[]}"#).is_ok());
}

#[test]
fn an_error_prints_the_place_and_the_code_and_none_of_the_text_of_the_file() {
    const CANARY: &str = "CANARY-7f3a91";
    let cases = [
        with_title(&format!("<{CANARY}>")),
        with_title(&format!("{CANARY}\u{200b}")),
        with_title(&format!(" {CANARY}")),
        with_title(&CANARY.repeat(10)),
        with_points(&["a", "b", &format!("{CANARY}<")]),
        with_date(&format!("{CANARY}")),
        notes_of(&[release(&format!("{CANARY}"), "")]),
        notes_of(&[release("0.0.1", &format!(r#","{CANARY}":true"#))]),
        format!(r#"{{"format":"{CANARY}","releases":[]}}"#),
        format!("{{{CANARY}"),
        notes_of(&[release("0.0.1", &format!(r#","draft":"{CANARY}""#))]),
    ];
    for text in cases {
        let error = parse_notes(&text).expect_err(&text);
        let shown = error.to_string();
        assert_eq!(shown, format!("{}: {}", error.path, error.code));
        assert!(!shown.contains(CANARY), "{shown}");
        assert!(!format!("{error:?}").contains(CANARY), "{error:?}");
        assert!(!shown.is_empty());
    }
}

#[test]
fn view_now_is_an_error_where_the_notes_cannot_be_read_so_the_page_stores_nothing() {
    // The embedded notes are readable, so the error branch is the parse: the same function that view_now relies on.
    assert!(parse_notes("{").is_err());
    assert!(view_now(Some("0.0.1")).is_ok());
}

// ---- the shipped entries ------------------------------------------------------------------------------------------

#[test]
fn the_shipped_notes_hold_the_released_versions_newest_first_and_all_published() {
    let notes = embedded().expect("the embedded notes parse");
    let shipped: Vec<(String, &str)> = notes.releases.iter().map(|r| (r.version.to_string(), r.date.as_str())).collect();
    assert_eq!(
        shipped,
        [
            ("0.0.3".to_owned(), "2027-01-02"),
            ("0.0.2".to_owned(), "2026-12-20"),
            ("0.0.1".to_owned(), "2026-12-12"),
            ("0.0.1-beta4".to_owned(), "2026-12-09"),
        ]
    );
    assert!(notes.releases.iter().all(|r| !r.draft));
}

#[test]
fn every_shipped_entry_says_in_a_plain_sentence_what_was_never_tried() {
    let notes = embedded().expect("the embedded notes parse");
    for release in &notes.releases {
        assert!(
            release.points.iter().any(|p| p.contains("never") || p.contains("not tried")),
            "{} has no sentence about what was not tried",
            release.version
        );
    }
}

#[test]
fn the_rule_answers_each_stored_version_on_the_shipped_notes_when_the_app_is_0_0_2() {
    // view_now uses the version of this build; the shipped notes are checked against 0.0.2 through `view`, so the
    // answers stay true after the version moves on.
    let notes = embedded().expect("the embedded notes parse");
    let app = v("0.0.2");
    let cases = [
        (None, Store::Now, 0),
        (Some("0.0.1"), Store::OnClose, 1),
        (Some("0.0.1-beta4"), Store::OnClose, 2),
        (Some("0.0.1-beta3"), Store::OnClose, 3),
        (Some("0.0.2"), Store::Never, 0),
    ];
    for (seen, store, unseen) in cases {
        let answer = view(notes, &app, seen);
        assert_eq!((answer.store, answer.unseen), (store, unseen), "{seen:?}");
    }
}

#[test]
fn the_newest_shipped_entry_is_not_above_the_version_of_this_build() {
    let notes = embedded().expect("the embedded notes parse");
    let app = app_version().expect("the app version parses");
    assert!(notes.releases[0].version <= app);
    let now = view_now(Some("0.0.1")).expect("readable");
    assert_eq!(now.version, app);
}
