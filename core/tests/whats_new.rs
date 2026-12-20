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
