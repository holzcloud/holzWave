// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The public texts about distribution agree with each other and say only what is true, and the README says plainly what
//! of the server sync and the remote sessions was never run. The release run does not push an image tag twice, and every
//! documented check of an attestation names the one workflow and the one branch that may have made it.
//!
//! `docs/distribution.md` is the one page that gives every channel a status, in a closed set of words. The README and the
//! signing page must not say more than it does. These tests read the files as text (std only, no
//! crate). Every matcher has an in-memory self-test, so a matcher that stopped matching would fail here instead of
//! letting a wrong claim through.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const PAGE: &str = include_str!("../../docs/distribution.md");
const README: &str = include_str!("../../README.md");
const SIGNING: &str = include_str!("../../docs/signing.md");
const BUILDING: &str = include_str!("../../docs/building.md");
const RELEASE_WORKFLOW: &str = include_str!("../../.github/workflows/release.yml");
const PRIVACY: &str = include_str!("../../PRIVACY.md");
const INSTALL: &str = include_str!("../../docs/install.md");
const SERVER: &str = include_str!("../../docs/server.md");
const NOTES: &str = include_str!("../../packaging/release/notes.md");

/// The only words a channel's status may be.
const STATUS_WORDS: [&str; 6] = ["not built", "not submitted", "in review", "available", "on hold", "refused"];

/// The channels of the page, by the text its table row starts with after the first bold mark.
const CHANNELS: [&str; 7] = ["GitHub downloads", "Homebrew", "Container image", "Flathub", "Microsoft Store", "Obtainium", "F-Droid"];

/// For each channel, the lower-case text that names it as a way to install in the README.
const ROUTE_KEYS: [(&str, &[&str]); 7] = [
    ("GitHub downloads", &["github.com/holzcloud/holzwave/releases"]),
    ("Homebrew", &["brew "]),
    ("Container image", &["ghcr.io/holzcloud"]),
    ("Flathub", &["flathub", "flatpak install", "flatpak remote"]),
    ("Microsoft Store", &["microsoft store", "apps.microsoft.com", "ms-windows-store"]),
    ("Obtainium", &["obtainium"]),
    ("F-Droid", &["f-droid", "fdroid"]),
];

/// The text with every run of white space made one blank.
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text of the `## <title>` section, up to the next `## ` heading or the end.
fn section<'a>(text: &'a str, title: &str) -> &'a str {
    let heading = format!("## {title}");
    let start = if text.starts_with(&format!("{heading}\n")) {
        0
    } else {
        text.find(&format!("\n{heading}\n")).map(|at| at + 1).unwrap_or_else(|| panic!("no section {title:?}"))
    };
    let body = &text[start + heading.len()..];
    let end = body.find("\n## ").unwrap_or(body.len());
    &body[..end]
}

/// The words between backticks in `cell`.
fn code_spans(cell: &str) -> Vec<&str> {
    cell.split('`').skip(1).step_by(2).collect()
}

/// The table rows of the channel table: the row's name and its status cell. A row whose status cell does not start with a
/// backticked word of the closed set, or that holds a second such word, is reported by name in the second list.
fn channel_statuses(page: &str) -> (Vec<(String, String)>, Vec<String>) {
    let mut found = Vec::new();
    let mut problems = Vec::new();
    for line in page.lines().filter(|l| l.starts_with("| **")) {
        let name = line[4..].split("**").next().unwrap_or("").to_owned();
        let cells: Vec<&str> = line.trim_matches('|').split('|').collect();
        let Some(cell) = cells.get(1).map(|c| c.trim()) else {
            problems.push(format!("{name}: the row has no status cell"));
            continue;
        };
        let words: Vec<&str> = code_spans(cell).into_iter().filter(|w| STATUS_WORDS.contains(w)).collect();
        let first = cell.strip_prefix('`').and_then(|rest| rest.split('`').next());
        match first {
            Some(word) if STATUS_WORDS.contains(&word) && words.len() == 1 => found.push((name, word.to_owned())),
            Some(word) if !STATUS_WORDS.contains(&word) => problems.push(format!("{name}: `{word}` is not a status word")),
            Some(_) => problems.push(format!("{name}: the status cell holds {} status words, not one", words.len())),
            None => problems.push(format!("{name}: the status cell does not start with a status word")),
        }
    }
    (found, problems)
}

/// The status of the channel that starts with `channel`, if the table has one.
fn status_of<'a>(statuses: &'a [(String, String)], channel: &str) -> Option<&'a str> {
    statuses.iter().find(|(name, _)| name.starts_with(channel)).map(|(_, word)| word.as_str())
}

/// The channels `readme` names as a way to install: in a heading, inside a code fence, anywhere in an `Install` section, or
/// in the text or address of a link to a web address. A mention in running prose elsewhere is not a route.
fn readme_routes(readme: &str) -> BTreeSet<&'static str> {
    let mut routes = BTreeSet::new();
    let mut fenced = false;
    let mut install = false;
    for line in readme.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if !fenced && line.starts_with("## ") {
            install = line.to_lowercase().starts_with("## install");
        }
        let lowered = line.to_lowercase();
        let heading = !fenced && line.starts_with('#');
        for (channel, keys) in ROUTE_KEYS {
            let named = keys.iter().any(|k| lowered.contains(k));
            if named && (fenced || heading || install) {
                routes.insert(channel);
            }
            if !fenced && web_links(line).iter().any(|(text, target)| keys.iter().any(|k| text.to_lowercase().contains(k) || target.to_lowercase().contains(k))) {
                routes.insert(channel);
            }
        }
    }
    routes
}

/// The `(text, target)` of each Markdown link on `line` whose target is a web address.
fn web_links(line: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = line[from..].find("](") {
        let close = from + rel;
        let open = line[..close].rfind('[').map_or(0, |at| at + 1);
        let tail = &line[close + 2..];
        let Some(end) = tail.find(')') else { break };
        let target = &tail[..end];
        if target.contains("://") {
            out.push((line[open..close].to_owned(), target.to_owned()));
        }
        from = close + 2 + end;
    }
    out
}

/// The channels the README names as a way to install while the page does not call them `available`.
fn route_violations(readme: &str, page: &str) -> Vec<String> {
    let (statuses, _) = channel_statuses(page);
    readme_routes(readme)
        .into_iter()
        .filter_map(|channel| match status_of(&statuses, channel) {
            Some("available") => None,
            Some(other) => Some(format!("the README names {channel} as a way to install, and the page says `{other}`")),
            None => Some(format!("the README names {channel} as a way to install, and the page has no row for it")),
        })
        .collect()
}

/// A small page with the channel table's rows in the page's own shape.
fn page_with(rows: &[(&str, &str)]) -> String {
    let mut page = String::from("| Channel | Status today | Cost |\n|---|---|---|\n");
    for (name, status) in rows {
        page.push_str(&format!("| **{name}** (more) | `{status}`. Some text | Nothing |\n"));
    }
    page
}

/// The Android channels that the page calls `available` while it says that the Android app is not built.
fn android_violations(page: &str) -> Vec<String> {
    if !flat(page).contains("No Android release is signed or published") {
        return vec!["the page does not say that the Android app is not built".to_owned()];
    }
    let (statuses, _) = channel_statuses(page);
    ["Obtainium", "F-Droid"]
        .into_iter()
        .filter(|c| status_of(&statuses, c) == Some("available"))
        .map(|c| format!("{c} is `available` while the Android app is not built"))
        .collect()
}

/// The GitHub slug of a heading.
fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-')
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// The links of `text` that do not resolve: a file link whose target `exists` says is missing, and a bare `#anchor` that no
/// heading of `text` has. Links with a scheme and mail links are not checked.
fn broken_links(text: &str, exists: &dyn Fn(&str) -> bool) -> Vec<String> {
    let anchors: BTreeSet<String> = text.lines().filter(|l| l.starts_with('#')).map(|l| slug(l.trim_start_matches('#'))).collect();
    let mut broken = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("](") {
        rest = &rest[at + 2..];
        let Some(end) = rest.find(')') else { break };
        let target = rest[..end].to_owned();
        rest = &rest[end..];
        if target.is_empty() || target.contains("://") || target.starts_with("mailto:") {
            continue;
        }
        if let Some(anchor) = target.strip_prefix('#') {
            if !anchors.contains(anchor) {
                broken.push(format!("no heading for {target}"));
            }
            continue;
        }
        let file = target.split('#').next().unwrap_or("");
        if !exists(file) {
            broken.push(format!("{target} does not exist"));
        }
    }
    broken
}

/// The names that `untested_section` has to carry, each in a bullet that states a limit or a recorded result.
const UNTESTED_NAMES: [&str; 6] = ["Linux desktops", "Linux aarch64", "Windows ARM64", "Flatpak", "MSIX", "Android"];

/// The names of `UNTESTED_NAMES` that no bullet of the section carries together with a limit (`not`, `never`, `none`,
/// `nothing`, `no`) or a recorded `pass` or `fail`.
fn untested_gaps(section_text: &str) -> Vec<&'static str> {
    let mut bullets: Vec<String> = Vec::new();
    for line in section_text.lines() {
        if line.starts_with("- ") {
            bullets.push(line.to_owned());
        } else if let Some(last) = bullets.last_mut() {
            last.push(' ');
            last.push_str(line.trim());
        }
    }
    UNTESTED_NAMES
        .into_iter()
        .filter(|name| {
            !bullets.iter().any(|b| {
                let words: Vec<String> = b.to_lowercase().split(|c: char| !c.is_alphanumeric()).map(str::to_owned).collect();
                let limit = ["not", "never", "none", "nothing", "no", "pass", "fail"].iter().any(|w| words.iter().any(|x| x == w));
                b.to_lowercase().contains(&name.to_lowercase()) && limit
            })
        })
        .collect()
}

/// Whether `text` says that no release has been signed.
fn says_unsigned(text: &str) -> bool {
    let lowered = flat(text).to_lowercase();
    lowered.contains("no release has been signed") || lowered.contains("none of the releases made so far carries")
}

/// The first block quote of the page (its status box).
fn status_box(text: &str) -> String {
    text.lines().skip_while(|l| !l.starts_with('>')).take_while(|l| l.starts_with('>')).collect::<Vec<_>>().join("\n")
}

/// Whether `text` holds `version` as a whole token, so that `0.0.1` is not found inside `0.0.1-beta4`, `0.0.12` or `10.0.1`.
fn names_version(text: &str, version: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
    text.match_indices(version).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + version.len()..].chars().next();
        // A full stop that ends a sentence after the version is not part of it.
        let after_part = match after {
            Some('.') => text[at + version.len() + 1..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric()),
            Some(c) => is_part(c),
            None => false,
        };
        !before.is_some_and(is_part) && !after_part
    })
}

fn docs_has(file: &str) -> bool {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("docs").join(file).exists()
}

fn root_has(file: &str) -> bool {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(file).exists()
}

#[test]
fn every_channel_has_one_status_word_from_the_closed_set() {
    // The matcher first, on strings.
    let ok = page_with(&[("Flathub", "not submitted"), ("Obtainium", "not built")]);
    let (found, problems) = channel_statuses(&ok);
    assert_eq!(found, [("Flathub".to_owned(), "not submitted".to_owned()), ("Obtainium".to_owned(), "not built".to_owned())]);
    assert!(problems.is_empty());
    let (_, outside) = channel_statuses(&page_with(&[("Flathub", "live")]));
    assert_eq!(outside.len(), 1);
    assert!(outside[0].starts_with("Flathub:") && outside[0].contains("live"), "{outside:?}");
    let (_, two) = channel_statuses("| **F-Droid** | `not built`, `not submitted`. text | x |\n");
    assert!(two.len() == 1 && two[0].starts_with("F-Droid:") && two[0].contains("2 status words"), "{two:?}");
    let (_, none) = channel_statuses("| **Homebrew** | Exists, not built | x |\n");
    assert!(none.len() == 1 && none[0].starts_with("Homebrew:"), "{none:?}");

    // Then the page.
    let (found, problems) = channel_statuses(PAGE);
    assert!(problems.is_empty(), "the status cell of a channel row is wrong:\n{}", problems.join("\n"));
    for channel in CHANNELS {
        assert!(status_of(&found, channel).is_some(), "the page has no row for {channel}");
    }
    assert_eq!(found.len(), CHANNELS.len(), "the page has a row that is not one of the known channels: {found:?}");
    // The words are defined once, in a table of the page.
    let flat_page = flat(PAGE);
    for word in STATUS_WORDS {
        assert!(flat_page.contains(&format!("| `{word}` |")), "the page does not define the status word `{word}`");
    }
}

#[test]
fn the_readme_names_a_channel_as_a_way_to_install_only_when_the_page_says_available() {
    let available = page_with(&[("Flathub", "available"), ("Homebrew", "available")]);
    let held = page_with(&[("Flathub", "not submitted"), ("Homebrew", "available")]);

    // The matcher first, on strings: each shape of a route is found, and running prose is not one.
    let routes = |text: &str| readme_routes(text).into_iter().collect::<Vec<_>>();
    assert_eq!(routes("## Install\n\n- Get it from Flathub.\n"), ["Flathub"]);
    assert_eq!(routes("## Other\n\n### Flathub\n"), ["Flathub"]);
    assert_eq!(routes("## Other\n\n```sh\nflatpak install flathub ch.holzcloud.holzwave\n```\n"), ["Flathub"]);
    assert_eq!(routes("## Other\n\nGet it [here](https://flathub.org/apps/x).\n"), ["Flathub"]);
    assert_eq!(routes("## Other\n\n[Obtainium](https://obtainium.imranr.dev)\n"), ["Obtainium"]);
    assert_eq!(routes("## Install\n\nOn the Microsoft Store.\n"), ["Microsoft Store"]);
    assert_eq!(routes("## Install\n\nSearch F-Droid.\n"), ["F-Droid"]);
    assert_eq!(routes("## Install\n\n```sh\ndocker pull ghcr.io/holzcloud/holzwave-server:1\n```\n"), ["Container image"]);
    assert_eq!(routes("## Install\n\n```sh\nbrew install --cask x\n```\n"), ["Homebrew"]);
    assert_eq!(routes("## Install\n\n[releases](https://github.com/holzcloud/holzWave/releases)\n"), ["GitHub downloads"]);
    assert!(routes("## Built with AI help\n\nThe Flathub manifest is written by hand. See [the page](docs/distribution.md).\n").is_empty());
    assert!(routes("## Install\n\nA [guide](docs/flathub-submission.md) and nothing else.\n").len() == 1, "an Install section counts any mention");
    assert!(routes("## Other\n\nSee [the Flathub checklist](docs/flathub-submission.md).\n").is_empty(), "a link to a file is not a route");

    // A pass and a failure.
    assert!(route_violations("## Install\n\n- Get it from Flathub.\n", &available).is_empty());
    let failures = route_violations("## Install\n\n- Get it from Flathub.\n", &held);
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("Flathub") && failures[0].contains("not submitted"), "{failures:?}");
    assert_eq!(route_violations("## Install\n\n- Flathub\n", &page_with(&[("Homebrew", "available")])).len(), 1, "no row is a failure too");
    assert!(route_violations("## Built with AI help\n\nThe Flathub manifest is written by hand.\n", &held).is_empty());

    // The real texts.
    let real = readme_routes(README);
    assert!(real.contains("GitHub downloads") && real.contains("Homebrew"), "the matcher no longer sees the README's own routes: {real:?}");
    let failures = route_violations(README, PAGE);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn no_android_channel_is_available_while_the_app_is_not_built() {
    let built = "No Android release is signed or published.";
    let ok = format!("{}\n{built}\n", page_with(&[("Obtainium", "not built"), ("F-Droid", "not built")]));
    assert!(android_violations(&ok).is_empty());
    let bad = format!("{}\n{built}\n", page_with(&[("Obtainium", "available"), ("F-Droid", "not built")]));
    assert_eq!(android_violations(&bad), ["Obtainium is `available` while the Android app is not built"]);
    let silent = page_with(&[("Obtainium", "not built"), ("F-Droid", "not built")]);
    assert_eq!(android_violations(&silent).len(), 1, "a page that stops saying the app is missing fails");

    let violations = android_violations(PAGE);
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn every_link_of_the_distribution_page_and_the_readme_resolves() {
    // The matcher first, on strings.
    let text = "# Top\n## The channels\n[a](a.md), [b](b.md#x), [c](https://x.y/z), [d](#top), [e](#the-channels), [f](#nowhere), [g](mailto:a@b.c)";
    let present = |f: &str| f == "a.md";
    assert_eq!(broken_links(text, &present), ["b.md#x does not exist", "no heading for #nowhere"]);
    assert_eq!(slug("What would cost money, and is not planned"), "what-would-cost-money-and-is-not-planned");
    assert_eq!(slug("Flathub"), "flathub");

    // Then the files, with no exception for any page.
    let broken = broken_links(PAGE, &docs_has);
    assert!(broken.is_empty(), "docs/distribution.md: {}", broken.join("; "));
    let broken = broken_links(README, &root_has);
    assert!(broken.is_empty(), "README.md: {}", broken.join("; "));
    assert!(PAGE.contains("](homebrew.md)"), "the page lost its link to the Homebrew page");
    assert!(docs_has("homebrew.md"));
}

#[test]
fn the_untested_list_names_every_build_that_was_never_run() {
    let full = "- **Linux desktops:** none was started.\n- **Linux aarch64:** never run.\n- **Windows ARM64:** was not run.\n- **The Flatpak:** never started.\n- **The MSIX:** no package exists.\n- **Android:** nothing exists.\n";
    assert!(untested_gaps(full).is_empty());
    // A result that was recorded may replace the limit.
    assert!(untested_gaps(&full.replace("**Android:** nothing exists.", "**Android:** the owner's run holds pass.")).is_empty());
    // A name that is missing, or named without a limit, is found.
    assert_eq!(untested_gaps(&full.replace("- **The MSIX:** no package exists.\n", "")), ["MSIX"]);
    assert_eq!(untested_gaps(&full.replace("**Android:** nothing exists.", "**Android:** planned.")), ["Android"]);
    assert_eq!(untested_gaps(&full.replace("**Linux aarch64:** never run.\n", "**Linux aarch64:** never run.\n").replace("Linux desktops", "Desktops")), ["Linux desktops"]);
    // A bullet that wraps keeps its limit.
    assert!(untested_gaps("- **Linux desktops:**\n  GNOME and the rest.\n  None was started.\n").len() == 5);

    let gaps = untested_gaps(section(PAGE, "Untested"));
    assert!(gaps.is_empty(), "the Untested list lacks a limit statement for: {gaps:?}");
}

#[test]
fn the_readme_and_the_signing_page_say_the_same_about_signed_releases() {
    assert!(says_unsigned("> **Status.** No release has been signed yet."));
    assert!(says_unsigned("none of the\nreleases made so far carries one"));
    assert!(!says_unsigned("The release 0.0.1-beta3 was signed."));
    assert_eq!(status_box("# T\n\n> one\n> two\n\nafter\n> later\n"), "> one\n> two");

    let signing = status_box(SIGNING);
    assert!(!signing.is_empty(), "docs/signing.md lost its status box");
    assert_eq!(
        says_unsigned(&signing),
        says_unsigned(README),
        "the status box of docs/signing.md and the README disagree on whether any release has been signed"
    );
    // Whichever way it is, the box names the version it speaks about.
    let version = env!("CARGO_PKG_VERSION");
    assert!(names_version("see `0.0.1`, which", "0.0.1") && names_version("0.0.1", "0.0.1") && names_version("(0.0.1)", "0.0.1"));
    assert!(!names_version("the latest is 0.0.1-beta4.", "0.0.1") && !names_version("version 10.0.1", "0.0.1") && !names_version("0.0.12", "0.0.1"));
    assert!(names_version(&flat(&signing), version), "the status box does not name the version of this tree, {version}");
}

/// The privacy statement ships at the release tag, which cannot be moved afterwards: the sentence that says which release it
/// describes has to name the version of this tree.
#[test]
fn the_privacy_statement_names_the_version_of_this_tree() {
    let version = env!("CARGO_PKG_VERSION");
    let described = passage(PRIVACY, "this statement describes").expect("PRIVACY.md no longer says which release it describes");
    assert!(names_version(&described, version), "PRIVACY.md does not name the version of this tree, {version}: {described}");
}

/// What a text about the server sync and the remote sessions has to name as never run, in lower case, with the restart limit.
const NEVER_RUN: [&str; 10] =
    ["real phone", "real desktop", "real network", "passkey", "single sign-on", "reverse proxy", "two real people", "android", "doze", "restart"];

/// The paragraph (lines between blank lines) of `text` that holds `marker`, made one line.
fn passage(text: &str, marker: &str) -> Option<String> {
    text.split("\n\n").find(|block| flat(block).contains(marker)).map(flat)
}

/// What the passage lacks: the words `never run`, a name of [`NEVER_RUN`], or the sentence that a restart ends every remote
/// session.
fn never_run_gaps(passage: &str) -> Vec<&'static str> {
    let lowered = passage.to_lowercase();
    let mut gaps: Vec<&'static str> = Vec::new();
    if !lowered.contains("never run") {
        gaps.push("never run");
    }
    gaps.extend(NEVER_RUN.into_iter().filter(|name| !lowered.contains(name)));
    if !lowered.contains("restart ends every remote session") {
        gaps.push("restart ends every remote session");
    }
    gaps
}

#[test]
fn the_readme_says_what_of_the_server_sync_and_the_remote_sessions_was_never_run() {
    // The matcher first, on strings.
    let full = "Remote sessions are built. They were never run on a real phone or a real desktop against a real server over a real network, with a real passkey or single sign-on, behind a real reverse proxy, with two real people, on Android under Doze, or across a restart. A server restart ends every remote session.";
    assert!(never_run_gaps(full).is_empty(), "{:?}", never_run_gaps(full));
    assert_eq!(never_run_gaps(&full.replace("never run", "run")), ["never run"]);
    assert_eq!(never_run_gaps(&full.replace(", with two real people", "")), ["two real people"]);
    assert_eq!(never_run_gaps(&full.replace("A server restart ends every remote session.", "")), ["restart ends every remote session"]);
    assert_eq!(passage("a\n\nfirst line\nthe marker here\n\nb", "the marker").as_deref(), Some("first line the marker here"));
    assert_eq!(passage("a\n\nb", "the marker"), None);

    // Then the text: the row of the README's table.
    let row = README.lines().find(|l| l.starts_with("| **Remote sessions:**")).expect("the README has the row of the remote sessions");
    let gaps = never_run_gaps(row);
    assert!(gaps.is_empty(), "the README's row of the remote sessions lacks {gaps:?}");
}

/// What the checklist of a release has to hold: the commands that start and check the run, the line of the notes that a
/// person replaces, what a mistake costs, and the checksum list under the name the workflow gives it.
const CHECKLIST_NEEDLES: [&str; 9] = [
    "gh workflow run release.yml --ref main -f version=",
    "-f release=true",
    "release-preflight.sh",
    "gh attestation verify",
    "git ls-remote --tags origin",
    "DRAFT:",
    "new version",
    "holzWave_<version>_SHA256SUMS.txt",
    "core/src/whats_new.json",
];

/// The names of the inputs of the manual start of a workflow, in the order it declares them.
fn dispatch_inputs(workflow: &str) -> Vec<&str> {
    let head = "\n  workflow_dispatch:\n    inputs:\n";
    let Some(at) = workflow.find(head) else { return Vec::new() };
    workflow[at + head.len()..]
        .lines()
        .take_while(|line| line.is_empty() || line.starts_with("      "))
        .filter(|line| line.starts_with("      ") && !line.starts_with("       "))
        .filter_map(|line| line.trim().strip_suffix(':'))
        .collect()
}

/// Where the checklist, the release workflow and the build guide no longer fit together.
fn checklist_gaps(checklist: &str, workflow: &str, building: &str) -> Vec<String> {
    let text = flat(checklist);
    let mut gaps: Vec<String> =
        CHECKLIST_NEEDLES.iter().filter(|needle| !text.contains(*needle)).map(|needle| format!("the checklist lacks {needle:?}")).collect();
    let inputs = dispatch_inputs(workflow);
    if inputs != ["version", "release"] {
        gaps.push(format!("the workflow's inputs are {inputs:?}, not version and release"));
    }
    if !workflow.contains("holzWave_${VERSION}_SHA256SUMS.txt") {
        gaps.push("the workflow no longer writes the checksum list under that name".to_owned());
    }
    if !building.contains("](release-checklist.md)") {
        gaps.push("docs/building.md does not link to release-checklist.md".to_owned());
    }
    gaps
}

#[test]
fn the_release_checklist_fits_the_release_workflow() {
    // The matcher first, on strings.
    let page = CHECKLIST_NEEDLES.join("\n");
    let workflow = "on:\n  workflow_dispatch:\n    inputs:\n      version:\n        type: string\n\n      release:\n        type: boolean\njobs:\n  x: >\"holzWave_${VERSION}_SHA256SUMS.txt\"\n";
    let guide = "See [the checklist](release-checklist.md).";
    assert_eq!(checklist_gaps(&page, workflow, guide), Vec::<String>::new());
    for needle in CHECKLIST_NEEDLES {
        let gaps = checklist_gaps(&page.replace(needle, ""), workflow, guide);
        assert_eq!(gaps, [format!("the checklist lacks {needle:?}")]);
    }
    assert!(checklist_gaps(&page.replace("new version", "new\nversion"), workflow, guide).is_empty(), "a wrapped phrase counts");
    assert_eq!(dispatch_inputs(workflow), ["version", "release"]);
    assert_eq!(checklist_gaps(&page, &workflow.replace("      release:", "      publish:"), guide).len(), 1);
    assert_eq!(checklist_gaps(&page, &workflow.replace("      release:", "      sign:\n      release:"), guide).len(), 1);
    assert_eq!(checklist_gaps(&page, &workflow.replace("_SHA256SUMS", "_SUMS"), guide).len(), 1);
    assert_eq!(checklist_gaps(&page, workflow, "See release-checklist.md."), ["docs/building.md does not link to release-checklist.md"]);

    // Then the files. The checklist is read at run time, so that a missing page is a failure that names what is gone.
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("docs").join("release-checklist.md");
    let checklist = std::fs::read_to_string(&path).unwrap_or_default();
    let gaps = checklist_gaps(&checklist, RELEASE_WORKFLOW, BUILDING);
    assert!(gaps.is_empty(), "{gaps:#?}");
    let broken = broken_links(&checklist, &docs_has);
    assert!(broken.is_empty(), "docs/release-checklist.md: {}", broken.join("; "));
}

#[test]
fn the_files_are_where_the_tests_expect_them() {
    let root: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for file in ["docs/distribution.md", "README.md", "docs/signing.md", "docs/homebrew.md"] {
        assert!(root.join(file).is_file(), "{file} is missing");
    }
}

/// A file of `packaging/release/`: the template of the release notes, or the release text of one version.
fn release_file(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("packaging").join("release").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// What `scripts/release-notes.sh` fills into the template.
const NOTES_MARKERS: [&str; 6] = ["@VERSION@", "@COMMIT@", "@RUN_URL@", "@CHECKSUMS@", "@IMAGE@", "@TEXT@"];

#[test]
fn the_release_notes_template_is_a_draft_and_says_what_is_unsigned() {
    let notes = release_file("notes.md");
    for marker in NOTES_MARKERS {
        assert!(notes.contains(marker), "the template has no {marker}");
    }
    assert!(notes.lines().any(|line| line.starts_with("DRAFT:")), "the template has no DRAFT line for the owner to replace");
    assert_eq!(
        says_unsigned(&notes),
        says_unsigned(README),
        "the release notes and the README disagree on whether any release has been signed"
    );
    for word in ["Authenticode", "notarized", "minisign", "attestation"] {
        assert!(notes.contains(word), "the template does not name {word}");
    }
}

#[test]
fn the_release_text_of_this_version_says_what_changed_and_what_was_not_tested() {
    let version = env!("CARGO_PKG_VERSION");
    let text = release_file(&format!("{version}.md"));
    assert!(text.lines().any(|line| line.starts_with("## Changes since ")), "{version}: no list of changes");
    assert!(text.lines().any(|line| line == "## Not tested"), "{version}: no list of what was not tested");
    for phrase in ["stays trusted", "calculated, not measured"] {
        assert!(flat(&text).contains(phrase), "{version}: the release text does not say {phrase:?}");
    }
}

/// The names that the `## Not tested` section of every release text carries, so that a release that lists what changed
/// cannot leave out what was never run. Compared in lower case with the white space made single.
const NOT_TESTED_NAMES: [&str; 9] = [
    "Windows installer",
    "own window bar",
    "Linux desktops",
    "Linux aarch64",
    "Windows ARM64",
    "Android",
    "reverse proxy",
    "real Nextcloud",
    "real cluster",
];

/// The first `@NAME@` marker of the notes template that `text` still holds.
fn leftover_marker(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(start) = text[at..].find('@').map(|i| i + at) {
        let name_len = bytes[start + 1..].iter().take_while(|b| b.is_ascii_uppercase() || **b == b'_').count();
        if name_len > 0 && bytes.get(start + 1 + name_len) == Some(&b'@') {
            return Some(text[start..start + name_len + 2].to_owned());
        }
        at = start + 1;
    }
    None
}

// The licence tags in the strings below are samples of a release text, not statements about this file.
// REUSE-IgnoreStart
/// What the release text `text` of the file `name` lacks: the SPDX header, a list of changes, the three other sections, a
/// marker left over from the template, and each name of [`NOT_TESTED_NAMES`] that its `## Not tested` section does not carry.
fn release_text_problems(name: &str, text: &str) -> Vec<String> {
    let mut problems = Vec::new();
    if !text.starts_with("<!--") || !text.lines().take(4).any(|l| l.contains("SPDX-License-Identifier:")) {
        problems.push(format!("{name}: no SPDX header comment"));
    }
    if !text.lines().any(|line| line.starts_with("## Changes since ")) {
        problems.push(format!("{name}: no `## Changes since ` section"));
    }
    for title in ["Not tested", "Limits", "Upgrading"] {
        if !text.lines().any(|line| line == format!("## {title}")) {
            problems.push(format!("{name}: no `## {title}` section"));
        }
    }
    if let Some(marker) = leftover_marker(text) {
        problems.push(format!("{name}: the marker {marker} is left in the text"));
    }
    if text.lines().any(|line| line == "## Not tested") {
        let tested = flat(section(text, "Not tested")).to_lowercase();
        for missing in NOT_TESTED_NAMES.into_iter().filter(|n| !tested.contains(&n.to_lowercase())) {
            problems.push(format!("{name}: the Not tested section does not name {missing:?}"));
        }
    }
    problems
}

#[test]
fn every_release_text_has_its_four_sections_and_names_what_was_not_tested() {
    // The matcher first, on strings.
    let names = NOT_TESTED_NAMES.map(|n| format!("- The {n} was never run.")).join("\n");
    let full = format!(
        "<!--\n  SPDX-FileCopyrightText: 2026 holzcloud.ch\n  SPDX-License-Identifier: GPL-3.0-only\n-->\n## Changes since 0.0.0\n\n- A change.\n\n## Not tested\n\n{names}\n\n## Limits\n\n- One.\n\n## Upgrading\n\n- Two.\n"
    );
    assert_eq!(release_text_problems("full", &full), Vec::<String>::new());
    // Each name that is left out is reported by that name, and by no other.
    for name in NOT_TESTED_NAMES {
        let without = full.replace(&format!("- The {name} was never run.\n"), "");
        let problems = release_text_problems("t", &without);
        assert_eq!(problems.len(), 1, "{name}: {problems:?}");
        assert!(problems[0].contains(&format!("{name:?}")), "{name}: {problems:?}");
    }
    // A name that stands in another section does not count, and a name that wraps over two lines does.
    assert_eq!(release_text_problems("t", &full.replace("real Nextcloud", "r").replace("## Limits", "## Limits\n\nreal Nextcloud")).len(), 1);
    assert!(release_text_problems("t", &full.replace("real Nextcloud", "real\nNextcloud")).is_empty());
    // A missing header, a missing section and a marker left over are found.
    assert_eq!(release_text_problems("t", &full.replacen("<!--", "<!-- x", 1).replace("SPDX-License-Identifier:", "")).len(), 1);
    assert_eq!(release_text_problems("t", &full.replace("## Changes since 0.0.0", "## Changes")), ["t: no `## Changes since ` section"]);
    assert_eq!(release_text_problems("t", &full.replace("## Limits", "## Limit")), ["t: no `## Limits` section"]);
    assert_eq!(release_text_problems("t", &full.replace("## Upgrading", "## Upgrade")), ["t: no `## Upgrading` section"]);
    assert_eq!(release_text_problems("t", &format!("{full}\n@VERSION@\n")), ["t: the marker @VERSION@ is left in the text"]);
    assert_eq!(release_text_problems("t", &full.replace("- One.", "- Mail a@b.ch or @user.")), Vec::<String>::new());
    assert_eq!(leftover_marker("a @x@ b @RUN_URL@"), Some("@RUN_URL@".to_owned()));
    assert_eq!(leftover_marker("@@ @"), None);

    // REUSE-IgnoreEnd

    // Then every file of the folder but the template: a later release text cannot drop a section or a name.
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("packaging").join("release");
    let mut seen = 0;
    for entry in std::fs::read_dir(&folder).unwrap_or_else(|error| panic!("{}: {error}", folder.display())) {
        let path = entry.expect("a directory entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).expect("a file name").to_owned();
        if name == "notes.md" || !name.ends_with(".md") {
            continue;
        }
        seen += 1;
        let problems = release_text_problems(&name, &release_file(&name));
        assert!(problems.is_empty(), "{problems:#?}");
    }
    assert!(seen > 0, "packaging/release/ holds no release text");
}

// ---- no image tag is pushed twice ---------------------------------------------------------------------------------

/// The name of the step of the release workflow that asks the registry for the three tags of the version.
const TAG_STEP: &str = "The image tags do not exist yet";

/// The text of one job of a workflow: from its `  <name>:` line to the next job.
fn workflow_job<'a>(workflow: &'a str, name: &str) -> &'a str {
    let start = workflow.find(&format!("\n  {name}:\n")).unwrap_or_else(|| panic!("the workflow has no job {name}")) + 1;
    let rest = &workflow[start..];
    let mut end = 0;
    for (index, line) in rest.split_inclusive('\n').enumerate() {
        let next_job = line.starts_with("  ") && !line.starts_with("   ") && line.trim_end().ends_with(':') && !line.trim().starts_with('#');
        if index > 0 && next_job {
            break;
        }
        end += line.len();
    }
    &rest[..end]
}

/// The lines of the step `name` of a job, without its first line. `None` when the job has no such step.
fn step_of<'a>(job: &'a str, name: &str) -> Option<Vec<&'a str>> {
    let mut lines = job.lines().skip_while(|line| line.trim() != format!("- name: {name}"));
    lines.next()?;
    Some(lines.take_while(|line| line.is_empty() || line.starts_with("        ")).collect())
}

/// The shell block under `run: |` of a step, without the indentation of the workflow.
fn run_block(step: &[&str]) -> Option<String> {
    let at = step.iter().position(|line| line.trim() == "run: |")?;
    let block: Vec<&str> =
        step[at + 1..].iter().take_while(|l| l.is_empty() || l.starts_with("          ")).map(|l| l.get(10..).unwrap_or("")).collect();
    Some(format!("{}\n", block.join("\n").trim_end()))
}

fn tag_check_of(job: &str) -> String {
    let job_text = workflow_job(RELEASE_WORKFLOW, job);
    let step = step_of(job_text, TAG_STEP).unwrap_or_else(|| panic!("the job {job} has no step {TAG_STEP:?}"));
    run_block(&step).unwrap_or_else(|| panic!("the step {TAG_STEP:?} of the job {job} runs no block"))
}

#[test]
fn both_jobs_check_the_image_tags_with_the_same_text_before_anything_is_built_or_pushed() {
    // The reader of the steps first, on strings.
    let sample = "on:\njobs:\n  a:\n    steps:\n      - name: One\n        run: |\n          echo 1\n\n          echo 2\n      - name: Two\n        if: x\n        run: echo\n  b:\n    steps: []\n";
    let job = workflow_job(sample, "a");
    assert!(!job.contains("  b:"), "{job}");
    assert_eq!(run_block(&step_of(job, "One").expect("a step")).as_deref(), Some("echo 1\n\necho 2\n"));
    assert_eq!(run_block(&step_of(job, "Two").expect("a step")), None);
    assert!(step_of(job, "Three").is_none());

    let (early, late) = (tag_check_of("preflight"), tag_check_of("image-push"));
    assert_eq!(early, late, "the two checks differ");

    // Early: beside the check of the git tag, and under the same condition, which is none.
    let preflight = workflow_job(RELEASE_WORKFLOW, "preflight");
    for name in ["The tag does not exist yet", TAG_STEP] {
        let step = step_of(preflight, name).unwrap_or_else(|| panic!("no step {name:?}"));
        assert!(!step.iter().any(|l| l.trim_start().starts_with("if:")), "the step {name:?} has a condition");
    }
    let at = |job: &str, needle: &str| job.find(needle).unwrap_or_else(|| panic!("no {needle:?} in the job"));
    assert!(at(preflight, "The tag does not exist yet") < at(preflight, TAG_STEP));
    assert!(at(preflight, TAG_STEP) < at(preflight, "Install the pinned Rust toolchain"), "the check runs before anything is built");

    // Late: after the sign-in, right before the first push.
    let push = workflow_job(RELEASE_WORKFLOW, "image-push");
    assert!(at(push, "docker login") < at(push, TAG_STEP) && at(push, TAG_STEP) < at(push, "docker push"));
    let between = &push[at(push, TAG_STEP)..at(push, "docker push")];
    assert_eq!(between.matches("- name: ").count(), 1, "another step stands between the check and the push: {between}");
}

/// A `curl` that answers from the environment and writes down what it was asked: the arguments, and what came on standard
/// input when the arguments ask it to read a config from there.
#[cfg(unix)]
const FAKE_CURL: &str = r#"#!/bin/sh
printf '%s\n' "ARGS $*" >>"$FAKE_LOG"
url=
config=
previous=
for arg in "$@"; do
    case "$arg" in https://*) url=$arg ;; esac
    [ "$previous" = --config ] && [ "$arg" = - ] && config=1
    previous=$arg
done
[ -z "$config" ] || sed 's/^/STDIN /' >>"$FAKE_LOG"
case "$url" in
    https://ghcr.io/token\?*)
        [ "$FAKE_TOKEN_EXIT" = 0 ] || exit "$FAKE_TOKEN_EXIT"
        printf '%s' "$FAKE_TOKEN_BODY"
        ;;
    https://ghcr.io/v2/*)
        [ "$FAKE_CURL_EXIT" = 0 ] || { printf '000'; exit "$FAKE_CURL_EXIT"; }
        if [ "${url##*/}" = "$FAKE_TAG" ]; then printf '%s' "$FAKE_TAG_CODE"; else printf '%s' "$FAKE_CODE"; fi
        ;;
    *) exit 99 ;;
esac
"#;

/// What the fake registry answers in one run.
#[cfg(unix)]
struct Answer {
    token_exit: &'static str,
    token_body: &'static str,
    curl_exit: &'static str,
    code: &'static str,
    /// One tag that gets another code than the rest.
    tag: &'static str,
    tag_code: &'static str,
}

#[cfg(unix)]
const FREE: Answer = Answer {
    token_exit: "0",
    token_body: r#"{"token":"c2FtcGxlLXB1bGwtdG9rZW4="}"#,
    curl_exit: "0",
    code: "404",
    tag: "",
    tag_code: "",
};

/// Run the block of the workflow with the fake `curl` in front on `PATH`: did it pass, what did it print, and what was
/// `curl` asked.
#[cfg(unix)]
fn run_tag_check(block: &str, answer: &Answer) -> (bool, String, String) {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static RUN: AtomicUsize = AtomicUsize::new(0);

    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("the clock is after 1970").as_nanos();
    let dir = std::env::temp_dir().join(format!("holzwave-tags-{}-{}-{nanos}", std::process::id(), RUN.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).expect("the scratch folder is created");
    let curl = dir.join("curl");
    std::fs::write(&curl, FAKE_CURL).expect("the fake curl is written");
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).expect("the fake curl is executable");
    let log = dir.join("log");
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").expect("PATH is set"));
    // GitHub runs a `run:` block with `bash -e`.
    let out = std::process::Command::new("bash")
        .args(["-e", "-c", block])
        .env("PATH", path)
        .env("VERSION", "1.2.3")
        .env("FAKE_LOG", &log)
        .env("FAKE_TOKEN_EXIT", answer.token_exit)
        .env("FAKE_TOKEN_BODY", answer.token_body)
        .env("FAKE_CURL_EXIT", answer.curl_exit)
        .env("FAKE_CODE", answer.code)
        .env("FAKE_TAG", answer.tag)
        .env("FAKE_TAG_CODE", answer.tag_code)
        .output()
        .expect("bash runs");
    let asked = std::fs::read_to_string(&log).unwrap_or_default();
    std::fs::remove_dir_all(&dir).expect("the scratch folder is removed");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.success(), said, asked)
}

#[cfg(unix)]
#[test]
fn the_tag_check_passes_only_when_the_registry_says_not_found_for_all_three_tags() {
    let block = tag_check_of("preflight");
    let (passed, said, asked) = run_tag_check(&block, &FREE);
    assert!(passed, "three times 404 did not pass: {said}");
    assert!(!said.contains("c2FtcGxlLXB1bGwtdG9rZW4"), "the token is printed: {said}");

    // What was asked: the token for a pull only, then the three tags, each over https with time limits.
    let calls: Vec<&str> = asked.lines().filter(|l| l.starts_with("ARGS ")).collect();
    assert_eq!(calls.len(), 4, "{asked}");
    assert!(calls[0].ends_with("https://ghcr.io/token?service=ghcr.io&scope=repository:holzcloud/holzwave-server:pull"), "{}", calls[0]);
    for (call, tag) in calls[1..].iter().zip(["1.2.3", "1.2.3-amd64", "1.2.3-arm64"]) {
        assert!(call.ends_with(&format!("https://ghcr.io/v2/holzcloud/holzwave-server/manifests/{tag}")), "{call}");
        for accept in ["application/vnd.oci.image.index.v1+json", "application/vnd.oci.image.manifest.v1+json"] {
            assert!(call.contains(accept), "{call}");
        }
    }
    for call in &calls {
        for option in ["--proto =https", "--connect-timeout", "--max-time"] {
            assert!(call.contains(option), "no {option}: {call}");
        }
        // The token goes in through standard input, never on the command line.
        assert!(!call.contains("c2FtcGxlLXB1bGwtdG9rZW4") && !call.contains("Bearer"), "{call}");
    }
    assert_eq!(asked.matches("STDIN header = \"Authorization: Bearer c2FtcGxlLXB1bGwtdG9rZW4=\"").count(), 3, "{asked}");

    // A tag that exists, whichever of the three it is, is named and stops the run.
    for tag in ["1.2.3", "1.2.3-amd64", "1.2.3-arm64"] {
        let (passed, said, _) = run_tag_check(&block, &Answer { tag, tag_code: "200", ..FREE });
        assert!(!passed, "the tag {tag} exists and the check passed: {said}");
        assert!(said.contains(&format!("::error::the image tag {tag} exists already")), "{said}");
    }
    // Every other answer stops the run and is named: an unclear answer is not a free tag.
    for code in ["401", "403", "429", "500", "302", "000", "", "404404"] {
        for (tag, answer) in [("1.2.3", Answer { code, ..FREE }), ("1.2.3-arm64", Answer { tag: "1.2.3-arm64", tag_code: code, ..FREE })] {
            let (passed, said, _) = run_tag_check(&block, &answer);
            assert!(!passed, "the answer {code:?} for {tag} passed: {said}");
            assert!(said.contains("::error::") && said.contains(&format!("'{code}' for the tag {tag}")), "{code:?}: {said}");
        }
    }
    // A token request that fails, one that answers no usable token, and a curl that fails.
    for answer in [
        Answer { token_exit: "22", ..FREE },
        Answer { token_exit: "28", ..FREE },
        Answer { token_body: "", ..FREE },
        Answer { token_body: "not json", ..FREE },
        Answer { token_body: r#"{"errors":[{"code":"DENIED"}]}"#, ..FREE },
        Answer { token_body: r#"{"token":""}"#, ..FREE },
        Answer { token_body: r#"{"token":"a\"\noutput = \"x"}"#, ..FREE },
        Answer { curl_exit: "7", ..FREE },
        Answer { curl_exit: "28", code: "404", ..FREE },
    ] {
        let (passed, said, _) = run_tag_check(&block, &answer);
        assert!(!passed, "token exit {} body {:?} curl exit {} passed: {said}", answer.token_exit, answer.token_body, answer.curl_exit);
        assert!(said.contains("::error::"), "no error line: {said}");
    }
}

// ---- every check of an attestation is strict ----------------------------------------------------------------------

const VERIFY: &str = "gh attestation verify";

/// The commands `gh attestation verify ...` of a text, each as one line. In a fenced block, and in a text that is all
/// shell (`shell`), a command is the rest of its line, with the continuation lines joined. In prose it is a code span,
/// which may wrap. A mention that names the command and gives it no argument is not a command.
fn verify_commands(text: &str, shell: bool) -> Vec<String> {
    let mut commands = Vec::new();
    let mut prose = String::new();
    let mut code = String::new();
    let mut fenced = false;
    for line in text.lines() {
        if !shell && line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if shell || fenced {
            if !line.trim_start().starts_with('#') {
                match line.strip_suffix('\\') {
                    Some(head) => code.push_str(head),
                    None => {
                        code.push_str(line);
                        code.push('\n');
                    }
                }
            }
        } else {
            prose.push_str(line);
            prose.push('\n');
        }
    }
    let spans = flat(&prose);
    let in_spans = spans.split('`').skip(1).step_by(2);
    let in_code = code.lines().map(flat).collect::<Vec<_>>();
    for piece in in_spans.map(str::to_owned).chain(in_code) {
        for (at, _) in piece.match_indices(VERIFY) {
            let command = &piece[at..];
            if !command[VERIFY.len()..].trim().is_empty() {
                commands.push(command.to_owned());
            }
        }
    }
    commands
}

/// Whether `command` names the signer workflow (in one of the two spellings) and the branch.
fn is_strict(command: &str, signer: &str) -> bool {
    let words = format!("{command} ");
    words.contains(&format!(" --signer-workflow {signer} ")) && words.contains(" --source-ref refs/heads/main ")
}

#[test]
fn every_documented_check_of_an_attestation_names_the_release_workflow_and_main() {
    let signer = "holzcloud/holzWave/.github/workflows/release.yml";
    // The matcher first, on strings.
    let good = format!("gh attestation verify f --repo holzcloud/holzWave --signer-workflow {signer} --source-ref refs/heads/main");
    assert!(is_strict(&good, signer));
    assert!(!is_strict(&good.replace("release.yml", "checks.yml"), signer));
    assert!(!is_strict(&good.replace("release.yml", "release.yml@x"), signer));
    assert!(!is_strict(&good.replace("heads/main", "heads/maintenance"), signer));
    assert!(!is_strict(&good.replace(" --source-ref refs/heads/main", ""), signer));
    assert_eq!(verify_commands(&format!("Run `{good}`."), false), [good.clone()]);
    assert_eq!(verify_commands(&format!("Run `{}`.", good.replace(" --", "\n--")), false), [good.clone()], "a wrapped span");
    assert_eq!(verify_commands(&format!("```sh\n{}\n```\n", good.replace(" --repo", " \\\n  --repo")), false), [good.clone()]);
    assert_eq!(verify_commands("```sh\ngh attestation verify f -R o/r\n```", false), ["gh attestation verify f -R o/r"]);
    assert_eq!(verify_commands("  run: |\n    gh attestation verify \"$f\" \\\n      --repo r\n", true), ["gh attestation verify \"$f\" --repo r"]);
    assert_eq!(verify_commands("# gh attestation verify f\n", true), Vec::<String>::new());
    let named = "Check it with `gh attestation verify` of a file; `gh\nattestation verify` was run by hand, as gh attestation verify says.";
    assert_eq!(verify_commands(named, false), Vec::<String>::new(), "prose that only names the command");
    // Two commands, one strict: only the other is reported, also after a fenced block.
    let mixed = format!("```sh\n{good}\n```\nand `gh attestation verify x --repo r`.");
    assert_eq!(verify_commands(&mixed, false).iter().filter(|c| !is_strict(c, signer)).count(), 1);

    // Then the files, with the number of commands each one has at least, so that a matcher that finds nothing fails.
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("docs").join("release-checklist.md");
    let checklist = std::fs::read_to_string(&docs).unwrap_or_else(|error| panic!("{}: {error}", docs.display()));
    let pages: [(&str, &str, usize); 7] = [
        ("docs/install.md", INSTALL, 2),
        ("docs/signing.md", SIGNING, 2),
        ("docs/server.md", SERVER, 1),
        ("docs/release-checklist.md", &checklist, 3),
        ("packaging/release/notes.md", NOTES, 2),
        ("docs/building.md", BUILDING, 0),
        ("docs/distribution.md", PAGE, 0),
    ];
    for (name, text, at_least) in pages {
        let commands = verify_commands(text, false);
        assert!(commands.len() >= at_least, "{name}: {} commands found, not {at_least}", commands.len());
        for command in commands {
            assert!(is_strict(&command, signer), "{name}: {command:?} does not name the release workflow and main");
        }
    }
    let in_workflow = verify_commands(RELEASE_WORKFLOW, true);
    assert_eq!(in_workflow.len(), 1, "{in_workflow:?}");
    assert!(is_strict(&in_workflow[0], "\"$GH_REPO/.github/workflows/release.yml\""), "{}", in_workflow[0]);

    // The signing page says what the two options add.
    for needle in ["`--signer-workflow`", "`--source-ref`", "from any branch"] {
        assert!(flat(SIGNING).contains(needle), "docs/signing.md does not say {needle:?}");
    }
}
