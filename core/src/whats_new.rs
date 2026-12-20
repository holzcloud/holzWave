// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The short release notes behind the What's new window, and the rule for when the window opens by itself.
//!
//! The notes are one list that is compiled into the core (`whats_new.json`): one entry per released version with a
//! title, three to six points and a date. They are not the long release text of GitHub; that stays there. Every text
//! of the notes is shown as text and never as markup, so the validator refuses the characters that would make it
//! more: `<` and `>`, control characters and the invisible format characters of [`crate::links::has_hidden_char`]'s
//! table. A text that breaks a bound makes the whole file unusable, and the error names the place and a fixed code,
//! never the text that was wrong.
//!
//! **First start.** [`view`] decides what the window does, given the version the device stored the last time:
//! nothing stored stores the app version and shows nothing (a first install has no old list); a stored version below
//! the app version shows the published versions newer than it; a stored version equal to or above the app version
//! shows nothing and is never lowered. A visible release is one that is not a draft and not newer than the app, so a
//! note written before its release stays out of sight until the build that ships it.
//!
//! The behaviour follows the What's New window of holzBar.

use std::fmt;
use std::sync::OnceLock;

use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::ai::tools::is_hidden;

/// The largest notes file that is parsed, in bytes. The check is made before the text reaches the JSON parser.
pub const MAX_NOTES_BYTES: usize = 64 * 1024;
/// The most releases the notes hold.
pub const MAX_RELEASES: usize = 200;
/// The longest title of a release, in characters.
pub const MAX_TITLE_CHARS: usize = 60;
/// The fewest points a release has.
pub const MIN_POINTS: usize = 3;
/// The most points a release has.
pub const MAX_POINTS: usize = 6;
/// The longest point, in characters.
pub const MAX_POINT_CHARS: usize = 160;
/// The longest version text that is parsed, in bytes. A stored version longer than this counts as nothing stored.
pub const MAX_VERSION_BYTES: usize = 32;
/// The format number the notes file carries.
pub const NOTES_FORMAT: u64 = 1;

/// The error codes of [`NotesError`]. Each one is a fixed word; none repeats text from the file.
pub mod code {
    pub const TOO_LARGE: &str = "too_large";
    pub const BAD_JSON: &str = "bad_json";
    pub const NOT_OBJECT: &str = "not_object";
    pub const UNKNOWN_KEY: &str = "unknown_key";
    pub const MISSING_KEY: &str = "missing_key";
    pub const BAD_TYPE: &str = "bad_type";
    pub const BAD_FORMAT: &str = "bad_format";
    pub const BAD_VERSION: &str = "bad_version";
    pub const BAD_DATE: &str = "bad_date";
    pub const BAD_DRAFT: &str = "bad_draft";
    pub const DRAFT_BELOW_PUBLISHED: &str = "draft_below_published";
    pub const DUPLICATE: &str = "duplicate";
    pub const NOT_DESCENDING: &str = "not_descending";
    pub const TOO_MANY: &str = "too_many";
    pub const TOO_FEW: &str = "too_few";
    pub const TOO_LONG: &str = "too_long";
    pub const EMPTY: &str = "empty";
    pub const BLANK_END: &str = "blank_end";
    pub const HIDDEN_CHARACTER: &str = "hidden_character";
    pub const MARKUP: &str = "markup";
}

/// Why the notes cannot be used: the place in the file and a fixed code. Never the text that was wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotesError {
    /// For example `releases[1].points[2]`; `$` is the whole file.
    pub path: String,
    pub code: &'static str,
}

impl NotesError {
    fn new(path: impl Into<String>, code: &'static str) -> NotesError {
        NotesError { path: path.into(), code }
    }
}

impl fmt::Display for NotesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.code)
    }
}

impl std::error::Error for NotesError {}

/// What a pre-release is, in the order it ranks: alpha below beta below release candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Alpha,
    Beta,
    Candidate,
}

impl Stage {
    fn word(self) -> &'static str {
        match self {
            Stage::Alpha => "alpha",
            Stage::Beta => "beta",
            Stage::Candidate => "rc",
        }
    }
}

/// A version of this repository's grammar: `MAJOR.MINOR.PATCH`, optionally followed by `-alpha<N>`, `-beta<N>` or
/// `-rc<N>`. The order is the numbers first, then a release above every pre-release of the same numbers, then alpha
/// below beta below rc, then the pre-release number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    pre: Option<(Stage, u16)>,
}

impl Version {
    /// The version in `text`, or `None` when it is longer than [`MAX_VERSION_BYTES`] or off the grammar. Each of the
    /// three numbers is `0` or one to four digits without a leading zero; the pre-release number is one to four
    /// digits without a leading zero.
    pub fn parse(text: &str) -> Option<Version> {
        if text.len() > MAX_VERSION_BYTES {
            return None;
        }
        let (numbers, pre) = match text.split_once('-') {
            Some((numbers, pre)) => (numbers, Some(pre)),
            None => (text, None),
        };
        let mut parts = numbers.split('.');
        let major = number(parts.next()?, true)?;
        let minor = number(parts.next()?, true)?;
        let patch = number(parts.next()?, true)?;
        if parts.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => None,
            Some(pre) => {
                let (stage, rest) = if let Some(rest) = pre.strip_prefix("alpha") {
                    (Stage::Alpha, rest)
                } else if let Some(rest) = pre.strip_prefix("beta") {
                    (Stage::Beta, rest)
                } else if let Some(rest) = pre.strip_prefix("rc") {
                    (Stage::Candidate, rest)
                } else {
                    return None;
                };
                Some((stage, number(rest, false)?))
            }
        };
        Some(Version { major, minor, patch, pre })
    }

    /// The sort key: a release ranks above every pre-release of the same numbers.
    fn key(&self) -> (u16, u16, u16, u8, Option<Stage>, u16) {
        match self.pre {
            None => (self.major, self.minor, self.patch, 1, None, 0),
            Some((stage, n)) => (self.major, self.minor, self.patch, 0, Some(stage), n),
        }
    }
}

/// A number of one to four ASCII digits without a leading zero; `0` itself only where `allow_zero` is set.
fn number(text: &str, allow_zero: bool) -> Option<u16> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > 4 || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if bytes[0] == b'0' && !(allow_zero && bytes.len() == 1) {
        return None;
    }
    text.parse().ok()
}

impl Ord for Version {
    fn cmp(&self, other: &Version) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        match self.pre {
            Some((stage, n)) => write!(f, "-{}{}", stage.word(), n),
            None => Ok(()),
        }
    }
}

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// The version of this build: the workspace version, which the core crate carries.
pub fn app_version() -> Option<Version> {
    Version::parse(env!("CARGO_PKG_VERSION"))
}

/// One entry of the notes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// `YYYY-MM-DD`.
    pub date: String,
    pub title: String,
    pub points: Vec<String>,
    /// A note written before its release: never shown, whatever the app version.
    pub draft: bool,
}

/// The parsed notes, newest release first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notes {
    pub releases: Vec<Release>,
}

fn object_keys<'a>(
    value: &'a Value,
    path: &str,
    allowed: &[&str],
    required: &[&str],
) -> Result<&'a serde_json::Map<String, Value>, NotesError> {
    let Some(map) = value.as_object() else {
        return Err(NotesError::new(path, code::NOT_OBJECT));
    };
    if map.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(NotesError::new(path, code::UNKNOWN_KEY));
    }
    if required.iter().any(|key| !map.contains_key(*key)) {
        return Err(NotesError::new(path, code::MISSING_KEY));
    }
    Ok(map)
}

/// Whether `year-month-day` of a `YYYY-MM-DD` text is a day of the Gregorian calendar.
fn valid_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = &bytes[range];
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        part.iter().try_fold(0u32, |acc, d| Some(acc * 10 + u32::from(d - b'0')))
    };
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}

/// The check a title and a point share: not empty, no white space at either end, no control or invisible
/// character, no `<` or `>`, at most `max` characters.
fn check_text(path: &str, text: &str, max: usize) -> Result<(), NotesError> {
    if text.is_empty() {
        return Err(NotesError::new(path, code::EMPTY));
    }
    if text.chars().next().is_some_and(char::is_whitespace) || text.chars().next_back().is_some_and(char::is_whitespace) {
        return Err(NotesError::new(path, code::BLANK_END));
    }
    if text.chars().any(|c| c.is_control() || is_hidden(c)) {
        return Err(NotesError::new(path, code::HIDDEN_CHARACTER));
    }
    if text.contains(['<', '>']) {
        return Err(NotesError::new(path, code::MARKUP));
    }
    if text.chars().count() > max {
        return Err(NotesError::new(path, code::TOO_LONG));
    }
    Ok(())
}

fn string_at<'a>(value: &'a Value, path: &str) -> Result<&'a str, NotesError> {
    value.as_str().ok_or_else(|| NotesError::new(path, code::BAD_TYPE))
}

fn parse_release(value: &Value, index: usize) -> Result<Release, NotesError> {
    let at = format!("releases[{index}]");
    let map = object_keys(value, &at, &["version", "date", "title", "points", "draft"], &["version", "date", "title", "points"])?;
    let version_path = format!("{at}.version");
    let version = Version::parse(string_at(&map["version"], &version_path)?)
        .ok_or_else(|| NotesError::new(version_path, code::BAD_VERSION))?;
    let date_path = format!("{at}.date");
    let date = string_at(&map["date"], &date_path)?;
    if !valid_date(date) {
        return Err(NotesError::new(date_path, code::BAD_DATE));
    }
    let title_path = format!("{at}.title");
    let title = string_at(&map["title"], &title_path)?;
    check_text(&title_path, title, MAX_TITLE_CHARS)?;
    let points_path = format!("{at}.points");
    let Some(list) = map["points"].as_array() else {
        return Err(NotesError::new(points_path, code::BAD_TYPE));
    };
    if list.len() < MIN_POINTS {
        return Err(NotesError::new(points_path, code::TOO_FEW));
    }
    if list.len() > MAX_POINTS {
        return Err(NotesError::new(points_path, code::TOO_MANY));
    }
    let mut points = Vec::with_capacity(list.len());
    for (n, point) in list.iter().enumerate() {
        let path = format!("{points_path}[{n}]");
        let text = string_at(point, &path)?;
        check_text(&path, text, MAX_POINT_CHARS)?;
        points.push(text.to_owned());
    }
    let draft = match map.get("draft") {
        None => false,
        Some(Value::Bool(true)) => true,
        Some(_) => return Err(NotesError::new(format!("{at}.draft"), code::BAD_DRAFT)),
    };
    Ok(Release { version, date: date.to_owned(), title: title.to_owned(), points, draft })
}

/// Reads a notes file. The size is checked before the text is parsed; every other bound and the order of the
/// versions are checked while reading, and the first break is the error.
pub fn parse_notes(text: &str) -> Result<Notes, NotesError> {
    if text.len() > MAX_NOTES_BYTES {
        return Err(NotesError::new("$", code::TOO_LARGE));
    }
    let root: Value = serde_json::from_str(text).map_err(|_| NotesError::new("$", code::BAD_JSON))?;
    let map = object_keys(&root, "$", &["format", "releases"], &["format", "releases"])?;
    if map["format"].as_u64() != Some(NOTES_FORMAT) {
        return Err(NotesError::new("format", code::BAD_FORMAT));
    }
    let Some(list) = map["releases"].as_array() else {
        return Err(NotesError::new("releases", code::BAD_TYPE));
    };
    if list.len() > MAX_RELEASES {
        return Err(NotesError::new("releases", code::TOO_MANY));
    }
    let mut releases: Vec<Release> = Vec::with_capacity(list.len());
    let mut published_seen = false;
    for (index, value) in list.iter().enumerate() {
        let release = parse_release(value, index)?;
        if let Some(before) = releases.last() {
            let path = format!("releases[{index}].version");
            if release.version == before.version {
                return Err(NotesError::new(path, code::DUPLICATE));
            }
            if release.version > before.version {
                return Err(NotesError::new(path, code::NOT_DESCENDING));
            }
        }
        if release.draft && published_seen {
            return Err(NotesError::new(format!("releases[{index}].draft"), code::DRAFT_BELOW_PUBLISHED));
        }
        published_seen |= !release.draft;
        releases.push(release);
    }
    Ok(Notes { releases })
}

/// The notes of this build, parsed once from `whats_new.json`.
pub fn embedded() -> Result<&'static Notes, &'static NotesError> {
    static NOTES: OnceLock<Result<Notes, NotesError>> = OnceLock::new();
    NOTES.get_or_init(|| parse_notes(include_str!("whats_new.json"))).as_ref()
}

/// When the version the window is closed with is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Store {
    /// Store the app version at once: there is nothing to show, or nothing newer than what was seen.
    Now,
    /// Store it when the window is closed, in any way.
    OnClose,
    /// Store nothing: the stored version is equal to or above the app version and is never lowered.
    Never,
}

/// One release as the window shows it. A draft is never sent, so there is no flag for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReleaseView {
    pub version: Version,
    pub date: String,
    pub title: String,
    pub points: Vec<String>,
}

/// What the page needs: the visible releases and what the first start does with them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WhatsNewView {
    /// The app version.
    pub version: Version,
    /// Every visible release, newest first.
    pub releases: Vec<ReleaseView>,
    /// How many of them are newer than the stored version; 0 means the window does not open by itself.
    pub unseen: usize,
    pub store: Store,
}

/// The decision of the first start. `seen` is the version the device stored; one that is absent, longer than
/// [`MAX_VERSION_BYTES`] or off the grammar counts as nothing stored.
pub fn view(notes: &Notes, app: &Version, seen: Option<&str>) -> WhatsNewView {
    let releases: Vec<&Release> = notes.releases.iter().filter(|r| !r.draft && r.version <= *app).collect();
    let (unseen, store) = match seen.and_then(Version::parse) {
        None => (0, Store::Now),
        Some(stored) if stored >= *app => (0, Store::Never),
        Some(stored) => {
            let unseen = releases.iter().filter(|r| r.version > stored).count();
            (unseen, if unseen == 0 { Store::Now } else { Store::OnClose })
        }
    };
    WhatsNewView {
        version: *app,
        releases: releases
            .into_iter()
            .map(|r| ReleaseView { version: r.version, date: r.date.clone(), title: r.title.clone(), points: r.points.clone() })
            .collect(),
        unseen,
        store,
    }
}

/// [`view`] on the notes of this build and this app version. Notes that cannot be read, or an app version that does
/// not parse, are an error, so the page stores nothing.
pub fn view_now(seen: Option<&str>) -> Result<WhatsNewView, NotesError> {
    let notes = embedded().map_err(Clone::clone)?;
    let app = app_version().ok_or_else(|| NotesError::new("app_version", code::BAD_VERSION))?;
    Ok(view(notes, &app, seen))
}
