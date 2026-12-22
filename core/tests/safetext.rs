// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Text a program, a far host or a synced file chooses and a person reads: what hides or reorders it is removed, what
//! emoji and scripts need stays.
//!
//! Every character outside ASCII is written as a braced escape, never typed, so that a case says which code points it
//! holds.

mod common;

use holzwave_core::engine::{MAX_EVENT_BYTES, sanitize_program_text};
use holzwave_core::layout::{Layout, LoadStatus};
use holzwave_core::profiles::{Profile, Profiles};
use holzwave_core::safetext;
use holzwave_core::server_link::{LinkFileError, ServerLinkFile};

/// One case: a name, what goes in and what must come out.
struct Case {
    name: String,
    input: String,
    expected: String,
}

fn case(name: &str, input: &str, expected: &str) -> Case {
    Case { name: name.to_owned(), input: input.to_owned(), expected: expected.to_owned() }
}

/// A case that must come out as it went in.
fn kept(name: &str, text: &str) -> Case {
    case(name, text, text)
}

/// Text that needs a joiner, a selector, a mark or a tag character: none of it may be touched.
fn survivors() -> Vec<Case> {
    vec![
        kept("family", "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"),
        kept("profession-with-skin-tone", "\u{1F469}\u{1F3FD}\u{200D}\u{1F4BB}"),
        kept("health-worker", "\u{1F468}\u{200D}\u{2695}\u{FE0F}"),
        kept("rainbow-flag", "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}"),
        kept("couple-with-heart", "\u{1F469}\u{200D}\u{2764}\u{FE0F}\u{200D}\u{1F468}"),
        kept("eye-in-speech-bubble", "\u{1F441}\u{FE0F}\u{200D}\u{1F5E8}\u{FE0F}"),
        kept("flags", "\u{1F1E8}\u{1F1ED} \u{1F1EF}\u{1F1F5}"),
        kept("flag-of-england", "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}"),
        kept("flag-of-scotland", "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}"),
        kept("flag-of-wales", "\u{1F3F4}\u{E0067}\u{E0062}\u{E0077}\u{E006C}\u{E0073}\u{E007F}"),
        kept("keycap-digit", "press 1\u{FE0F}\u{20E3}"),
        kept("keycap-hash-and-star", "#\u{FE0F}\u{20E3} *\u{FE0F}\u{20E3}"),
        kept("emoji-presentation", "i \u{2764}\u{FE0F} this"),
        kept("text-presentation", "\u{00A9}\u{FE0E} 2026"),
        kept("persian-non-joiner", "\u{0645}\u{06CC}\u{200C}\u{0631}\u{0648}\u{0645}"),
        kept("hindi-conjunct-joiner", "\u{0915}\u{094D}\u{200D}\u{0937}"),
        kept("hindi-non-joiner", "\u{0915}\u{094D}\u{200C}\u{0937}"),
        kept("sinhala-joiner", "\u{0D9A}\u{0DCA}\u{200D}\u{0DBB}"),
        kept("malayalam-chillu-at-the-end", "\u{0D05}\u{0D35}\u{0D28}\u{0D4D}\u{200D}"),
        kept("malayalam-chillu-before-a-space", "\u{0D28}\u{0D4D}\u{200D} ok"),
        kept("arabic-with-points", "\u{0627}\u{0644}\u{0652}\u{0639}\u{064E}\u{0631}\u{064E}\u{0628}\u{0650}\u{064A}\u{064E}\u{0651}\u{0629}"),
        kept("arabic-number-sign-and-end-of-ayah", "\u{0600}\u{0661}\u{0662} \u{06DD}\u{0663}"),
        kept("hebrew-with-points", "\u{05E9}\u{05B8}\u{05C1}\u{05DC}\u{05D5}\u{05B9}\u{05DD}"),
        kept("right-to-left-and-left-to-right-mixed", "ls \u{05E9}\u{05DC}\u{05D5}\u{05DD}.txt"),
        kept("japanese-ideographic-variant", "\u{845B}\u{E0100}\u{57CE}"),
        kept("math-standardized-variant", "\u{2229}\u{FE00}"),
        kept("mongolian-free-variation", "\u{1820}\u{180B}\u{1828}"),
        kept("egyptian-joiner", "\u{13000}\u{13430}\u{13001}"),
        kept("combining-marks", "e\u{0301}a\u{0308}"),
        kept("wide-and-no-break-spaces", "a\u{00A0}b\u{3000}c"),
        kept("plain-ascii", "vim ~/notes.md - host (2)"),
    ]
}

/// What has to go.
fn hidden() -> Vec<Case> {
    let mut all = vec![
        case("right-to-left-override", "report\u{202E}fdp.exe", "reportfdp.exe"),
        case("embeddings-and-overrides", "a\u{202A}b\u{202B}c\u{202C}d\u{202D}e\u{202E}f", "abcdef"),
        case("isolates", "a\u{2066}b\u{2067}c\u{2068}d\u{2069}e", "abcde"),
        case("direction-marks", "a\u{200E}b\u{200F}c\u{061C}d", "abcd"),
        case("zero-width-space-and-word-joiner", "pay\u{200B}pal\u{2060}.com", "paypal.com"),
        case("invisible-operators", "a\u{2061}b\u{2062}c\u{2063}d\u{2064}e", "abcde"),
        case("byte-order-mark-soft-hyphen-vowel-separator", "\u{FEFF}a\u{00AD}b\u{180E}c", "abc"),
        case("line-and-paragraph-separators", "one\u{2028}two\u{2029}three", "onetwothree"),
        case("interlinear-annotation", "a\u{FFF9}b\u{FFFA}c\u{FFFB}d", "abcd"),
        case("deprecated-and-musical-format", "a\u{206A}b\u{206F}c\u{1D173}d\u{1BCA0}e", "abcde"),
        case("reserved-default-ignorable", "a\u{2065}b\u{FFF0}c\u{E0000}d\u{E0FFF}e", "abcde"),
        case("control-characters", "a\u{1}b\u{1B}c\u{7F}d\u{85}e\u{9B}f\u{9F}g\th\ni\u{0}", "abcdefghi"),
        case("joiner-between-ascii-letters", "ad\u{200D}min", "admin"),
        case("non-joiner-between-ascii-letters", "ad\u{200C}min", "admin"),
        case("joiner-run", "\u{0915}\u{200D}\u{200D}\u{0937}", "\u{0915}\u{0937}"),
        case("joiner-at-the-start", "\u{200D}\u{1F468}", "\u{1F468}"),
        case("joiner-at-the-end", "\u{1F468}\u{200D}", "\u{1F468}"),
        case("joiner-next-to-a-space", "\u{1F468}\u{200D} \u{200D}\u{1F469}", "\u{1F468} \u{1F469}"),
        case("joiner-before-ascii", "\u{1F468}\u{200D}x", "\u{1F468}x"),
        case("joiner-before-a-selector", "\u{1F468}\u{200D}\u{FE0F}", "\u{1F468}"),
        case("chillu-joiner-after-another-consonant", "\u{0D2E}\u{0D4D}\u{200D}", "\u{0D2E}\u{0D4D}"),
        case("selector-after-a-letter", "pay\u{FE0F}pal\u{FE0E}", "paypal"),
        case("second-selector", "\u{2764}\u{FE0F}\u{FE0F}", "\u{2764}\u{FE0F}"),
        case("selector-at-the-start", "\u{FE0F}x", "x"),
        case("selector-after-a-digit-without-keycap", "1\u{FE0F}2", "12"),
        case("ideographic-selector-after-ascii", "a\u{E0100}b\u{FE00}", "ab"),
        case("selector-after-a-wide-space", "\u{3000}\u{FE00}", "\u{3000}"),
        case("selector-run-after-an-emoji", "\u{1F600}\u{E0141}\u{E0142}\u{E0143}", "\u{1F600}\u{E0141}"),
        case("tag-smuggling-in-ascii", "a\u{E0041}\u{E0042}\u{E0001}\u{E007F}b", "ab"),
        case("flag-with-unknown-region", "\u{1F3F4}\u{E0067}\u{E0062}\u{E0078}\u{E0079}\u{E007A}\u{E007F}", "\u{1F3F4}"),
        case("flag-without-cancel-tag", "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}x", "\u{1F3F4}x"),
        case(
            "tags-after-a-flag-sequence",
            "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}\u{E0041}\u{E007F}",
            "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
        ),
        case("flag-tags-without-the-flag", "x\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}", "x"),
        case("only-invisible", "\u{200B}\u{2060}\u{FEFF}\u{202E}\u{200D}\u{FE0F}", ""),
        case("empty", "", ""),
    ];
    // An over-long title is cut at 4096 bytes on a character boundary.
    all.push(case("over-long", &"a".repeat(5000), &"a".repeat(4096)));
    // The cut takes the second half of a joined pair: the joiner that is left goes too.
    all.push(case(
        "over-long-cut-after-a-joiner",
        &format!("{}\u{1F468}\u{200D}\u{1F469}", "a".repeat(4089)),
        &format!("{}\u{1F468}", "a".repeat(4089)),
    ));
    // The cut takes the end of a flag: the tags that are left go too.
    all.push(case(
        "over-long-cut-in-a-flag",
        &format!("{}\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}", "a".repeat(4080)),
        &format!("{}\u{1F3F4}", "a".repeat(4080)),
    ));
    all
}

fn check(cases: Vec<Case>) {
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|c| {
            let got = sanitize_program_text(&c.input);
            (got != c.expected).then(|| format!("{}: {:?} gave {:?}, not {:?}", c.name, short(&c.input), short(&got), short(&c.expected)))
        })
        .collect();
    assert!(wrong.is_empty(), "{} case(s):\n{}", wrong.len(), wrong.join("\n"));
}

/// The end of a long text, so that a failure can be read.
fn short(text: &str) -> String {
    let count = text.chars().count();
    if count <= 40 { text.to_owned() } else { format!("[{count} characters] ...{}", text.chars().skip(count - 12).collect::<String>()) }
}

#[test]
fn the_text_that_must_survive_is_unchanged() {
    check(survivors());
}

#[test]
fn what_hides_or_reorders_text_is_removed() {
    check(hidden());
}

#[test]
fn a_joiner_between_ascii_letters_is_removed() {
    assert_eq!(sanitize_program_text("ad\u{200D}min"), "admin");
    assert_eq!(sanitize_program_text("ad\u{200C}min"), "admin");
}

#[test]
fn every_result_is_a_fixed_point_and_no_longer_than_its_input() {
    for c in survivors().into_iter().chain(hidden()) {
        let once = sanitize_program_text(&c.input);
        assert_eq!(sanitize_program_text(&once), once, "{}", c.name);
        assert!(once.len() <= c.input.len(), "{}", c.name);
        assert!(once.len() <= MAX_EVENT_BYTES, "{}: {} bytes", c.name, once.len());
    }
}

// ---- every name sink goes through the same boundary; a saved record is cleaned, never dropped ----

/// A name that shows one thing and means another: an override, a zero-width space and a short run of tags.
const SPOOFED: &str = "Pay\u{202E}e\u{200B}xe\u{E0041}\u{E0042}.txt";
const CLEANED: &str = "Payexe.txt";
const FAMILY: &str = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";

#[test]
fn layout_names_are_cleaned_when_they_are_typed() {
    let (mut layout, pane) = Layout::new();
    assert!(layout.rename_workspace(0, SPOOFED));
    assert!(layout.rename_tab(0, SPOOFED));
    assert!(layout.rename_pane(pane, SPOOFED));
    assert_eq!(layout.workspaces[0].name, CLEANED);
    assert_eq!(layout.workspaces[0].tabs[0].title, CLEANED);
    assert_eq!(layout.pane_name(pane), Some(CLEANED));
    assert!(layout.new_workspace(SPOOFED).is_some());
    assert_eq!(layout.workspaces[1].name, CLEANED);
    // Nothing left is the default name, as blank text always was.
    assert!(layout.rename_workspace(1, "\u{200B}\u{202E}"));
    assert_eq!(layout.workspaces[1].name, "ws 2");
}

#[test]
fn a_loaded_layout_keeps_its_workspaces_and_tabs_and_cleans_their_names() {
    let (mut layout, pane) = Layout::new();
    layout.workspaces[0].name = SPOOFED.to_owned();
    layout.workspaces[0].tabs[0].title = format!("\u{2066}{FAMILY}\u{2069}");
    assert!(layout.rename_pane(pane, "x"));
    let text = serde_json::to_string(&layout).expect("json").replace("\"x\"", &serde_json::to_string(SPOOFED).expect("json"));

    let (loaded, status) = Layout::from_json(&text);
    assert!(matches!(status, LoadStatus::Repaired(_)), "{status:?}");
    assert_eq!(loaded.workspaces.len(), 1);
    assert_eq!(loaded.workspaces[0].tabs.len(), 1);
    assert_eq!(loaded.workspaces[0].name, CLEANED);
    assert_eq!(loaded.workspaces[0].tabs[0].title, FAMILY);
    assert_eq!(loaded.pane_name(pane), Some(CLEANED));

    // What was written back loads clean: no repair on every start.
    let (again, status) = Layout::from_json(&serde_json::to_string(&loaded).expect("json"));
    assert_eq!(status, LoadStatus::Clean);
    assert_eq!(again, loaded);
}

#[test]
fn a_long_layout_name_cut_in_an_emoji_family_stays_clean() {
    // 128 characters are kept; the cut falls after a joiner, which goes too, so the next load repairs nothing.
    let name = format!("{}{FAMILY}", "a".repeat(126));
    let (mut layout, _) = Layout::new();
    assert!(layout.rename_workspace(0, &name));
    assert_eq!(layout.workspaces[0].name, format!("{}\u{1F468}", "a".repeat(126)));
    let (_, status) = Layout::from_json(&serde_json::to_string(&layout).expect("json"));
    assert_eq!(status, LoadStatus::Clean);
}

#[test]
fn a_server_link_name_is_cleaned_and_refused_only_when_nothing_is_left() {
    let link = ServerLinkFile::new("https://holz.example", "7", "Home\u{200B} Server\u{202E}").expect("a link");
    assert_eq!(link.name(), "Home Server");
    let read = ServerLinkFile::from_json(&link.to_json().replace("Home Server", "Home\u{200B} Server\u{2066}")).expect("read");
    assert_eq!(read.name(), "Home Server");
    assert_eq!(ServerLinkFile::new("https://holz.example", "7", "\u{200B}\u{202E}"), Err(LinkFileError::Name));
    assert_eq!(ServerLinkFile::new("https://holz.example", "7", ""), Err(LinkFileError::Name));
    assert_eq!(ServerLinkFile::new("https://holz.example", "7", "a\u{1}b"), Err(LinkFileError::Name));
}

fn profile(id: &str, name: &str) -> Profile {
    let mut profile = Profile::new(id, name, "host.example.org");
    profile.user = "holz".to_owned();
    profile.key_path = "~/.ssh/id_ed25519".to_owned();
    profile
}

#[test]
fn a_saved_connection_with_hidden_characters_in_its_name_is_kept_with_the_cleaned_name() {
    let list = Profiles { version: 1, items: vec![profile("a", SPOOFED), profile("b", FAMILY)] };
    let (loaded, status) = Profiles::from_json(&list.to_json());
    assert_eq!(loaded.items.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), [CLEANED, FAMILY]);
    let LoadStatus::Repaired(notes) = status else { panic!("the change is noted: {status:?}") };
    assert_eq!(notes.len(), 1, "{notes:?}");

    let mut list = Profiles::default();
    list.upsert(profile("c", SPOOFED)).expect("saved");
    assert_eq!(list.items[0].name, CLEANED);
}

#[test]
fn a_connection_still_loses_nothing_it_did_not_lose_before() {
    // A name of which nothing is left is an empty name; a control character in another field is refused as before; and
    // no other field is rewritten.
    assert!(Profiles::default().upsert(profile("a", "\u{200B}\u{202E}")).is_err());
    let mut bad = profile("b", "B");
    bad.user = "ho\u{1}lz".to_owned();
    assert!(Profiles::default().upsert(bad).is_err());
    let mut list = Profiles::default();
    let mut odd = profile("c", "C");
    odd.startup = "printf '\u{200B}'".to_owned();
    odd.key_path = "~/a\u{200D}b".to_owned();
    list.upsert(odd.clone()).expect("saved");
    assert_eq!(list.items[0], odd);
}

#[test]
fn a_notice_line_shows_controls_as_gaps_and_nothing_hidden() {
    assert_eq!(safetext::clean_line("a\r\nb\u{202E}c\u{1B}[31m", MAX_EVENT_BYTES), "a  bc [31m");
    assert_eq!(safetext::clean_line(&"\u{00E9}".repeat(10), 5), "\u{00E9}\u{00E9}");
}
