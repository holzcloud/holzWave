// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The Homebrew channel tells the truth: the cask the release script writes and the cask that is committed carry a
//! `caveats` stanza that says what the cask does to the Mac (an ad hoc signature, no Apple notarization, the removal of
//! the quarantine attribute, who publishes it), and the release notes say the same. These are text tests: the script
//! is shell and the cask is Ruby, so the facts are pinned by phrase, and whitespace is squashed first so a line wrap
//! cannot hide a phrase. `ruby -c Casks/holzwave@preview.rb` is the syntax check and runs outside this file.

const RELEASE_SCRIPT: &str = include_str!("../../../scripts/release-macos.sh");
const RELEASE_WORKFLOW: &str = include_str!("../../../.github/workflows/release.yml");
const PREVIEW_CASK: &str = include_str!("../../../Casks/holzwave@preview.rb");

/// Collapse every run of whitespace to one space.
fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The squashed text of the `caveats <<~EOS ... EOS` block of a cask (or of the script's template).
fn caveats(source: &str) -> String {
    let start = source.find("caveats <<~EOS").expect("the source has a caveats stanza");
    let body = &source[start + "caveats <<~EOS".len()..];
    let end = body.find("\n  EOS").expect("the caveats stanza is closed");
    squash(&body[..end])
}

/// The caveats of the cask template that `write_cask` writes, without the shell variable that carries the optional
/// pre-release sentence.
fn template_caveats() -> String {
    caveats(RELEASE_SCRIPT).replace("$pre_note", "")
}

/// The caveats of the committed cask, without the pre-release sentence.
fn cask_caveats() -> String {
    caveats(PREVIEW_CASK).replace(PRE_RELEASE, "")
}

const PRE_RELEASE: &str = "This is a pre-release.";

/// The four facts, in the order the text tells them.
fn assert_four_facts(text: &str, whose: &str) {
    let ad_hoc = text.find("signed ad hoc").unwrap_or_else(|| panic!("{whose} does not say the app is signed ad hoc"));
    let notarized = text
        .find("not notarized by Apple")
        .unwrap_or_else(|| panic!("{whose} does not say the app is not notarized by Apple"));
    let quarantine = text
        .find("removes the quarantine attribute")
        .unwrap_or_else(|| panic!("{whose} does not say the cask removes the quarantine attribute"));
    let bypass = text
        .find("bypasses a protection of macOS")
        .unwrap_or_else(|| panic!("{whose} does not call the removal a bypass of a macOS protection"));
    let publisher = text
        .find("holzcloud.ch")
        .unwrap_or_else(|| panic!("{whose} does not name the publisher holzcloud.ch"));
    assert!(ad_hoc < notarized, "{whose}: ad hoc comes before not notarized");
    assert!(notarized < quarantine, "{whose}: not notarized comes before the quarantine removal");
    assert!(quarantine < bypass, "{whose}: the removal comes before the word bypass");
    assert!(bypass < publisher, "{whose}: the publisher comes last");
}

#[test]
fn the_template_and_the_committed_cask_have_the_four_facts() {
    assert_four_facts(&template_caveats(), "the cask template of scripts/release-macos.sh");
    assert_four_facts(&cask_caveats(), "Casks/holzwave@preview.rb");
}

#[test]
fn the_template_and_the_committed_cask_say_the_same() {
    assert_eq!(
        squash(&template_caveats()),
        squash(&cask_caveats()),
        "the caveats of the template and of the committed cask differ"
    );
}

/// The lines of the script that decide something by the version. Each is a `case` of one line.
fn version_cases() -> Vec<&'static str> {
    RELEASE_SCRIPT.lines().map(str::trim).filter(|line| line.contains("case \"$version\" in")).collect()
}

/// The rule the release workflow has too: a version with a hyphen or one that starts with `0.0.` is a pre-release.
/// The script and the workflow each state it in shell, and both are run against [`VERSIONS`].
fn is_pre_release(version: &str) -> bool {
    version.contains('-') || version.starts_with("0.0.")
}

/// The version a cask states.
fn cask_version(cask: &str) -> &str {
    cask.lines()
        .find_map(|line| line.trim().strip_prefix("version \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .expect("the cask has a version")
}

/// The committed stable cask. None until a plain version was released.
fn stable_cask() -> Option<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Casks/holzwave.rb");
    path.exists().then(|| std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display())))
}

#[test]
fn a_hyphen_or_a_0_0_version_is_a_pre_release() {
    // The three places that decide by the version, and no other: the flag of the draft, the sentence of the casks, and
    // the stable cask, which follows a version without a hyphen.
    let cases = version_cases();
    assert_eq!(cases.len(), 3, "the script decides something else by the version: {cases:#?}");
    assert_eq!(cases[0], "case \"$version\" in *-* | 0.0.*) flag=--prerelease ;; esac");
    assert_eq!(cases[1], "case \"$version\" in *-* | 0.0.*) pre_note=$(printf '\\n    This is a pre-release.') ;; esac");
    assert!(
        cases[2].starts_with("case \"$version\" in *-*) ;; *) write_cask \"holzwave\" \"Casks/holzwave.rb\" "),
        "the stable cask no longer follows a version without a hyphen: {}",
        cases[2]
    );
    assert_eq!(RELEASE_SCRIPT.matches("--prerelease").count(), 1, "the flag is set in a second place");
    assert_eq!(RELEASE_SCRIPT.matches("pre_note=").count(), 2, "the note is set in a second place");
    // The note is empty first, so a normal release gets no sentence.
    let init = RELEASE_SCRIPT.find("pre_note=\n").expect("pre_note is initialised empty before the case");
    let set = RELEASE_SCRIPT.find("pre_note=$(").expect("pre_note is set in a case");
    assert!(init < set, "pre_note must be emptied before the case sets it");
}

/// (version, pre-release, stable cask)
const VERSIONS: [(&str, bool, bool); 8] = [
    ("0.0.1-beta4", true, false),
    ("0.0.1", true, true),
    ("0.0.12", true, true),
    ("0.1.0-rc1", true, false),
    ("0.1.0", false, true),
    ("0.10.0", false, true),
    ("1.0.0", false, true),
    ("10.0.1", false, true),
];

/// What the three `case` lines of the script do for a version, run by the shell: the draft flag, the sentence, and
/// whether the stable cask is written.
#[cfg(unix)]
#[test]
fn the_shell_decides_each_version_as_the_rule_says() {
    let program = format!(
        "version=$1\nflag=\npre_note=\nwrite_cask() {{ echo \"stable $1\"; }}\n{}\necho \"flag $flag\"\necho \"note $pre_note\"",
        version_cases().join("\n")
    );
    for (version, pre, stable) in VERSIONS {
        let out = std::process::Command::new("/bin/sh").args(["-c", &program, "sh", version]).output().expect("sh runs");
        assert!(out.status.success(), "{version}: the case lines fail in the shell");
        let out = squash(&String::from_utf8_lossy(&out.stdout));
        assert_eq!(out.contains("flag --prerelease"), pre, "{version}: the draft flag, {out:?}");
        assert_eq!(out.contains(PRE_RELEASE), pre, "{version}: the sentence of the casks, {out:?}");
        assert_eq!(out.contains("stable holzwave"), stable, "{version}: the stable cask, {out:?}");
        assert_eq!(is_pre_release(version), pre, "{version}: the rule of this file");
    }
}

/// The shell lines of the workflow's draft step that choose the flag: from the empty `flag=` to the command that uses it.
#[cfg(unix)]
fn workflow_flag_lines() -> &'static str {
    let start = RELEASE_WORKFLOW.find("\n          flag=\n").expect("the release workflow empties `flag` before it chooses it") + 1;
    let end = RELEASE_WORKFLOW[start..].find("gh release create").expect("the release workflow creates the draft after the choice");
    &RELEASE_WORKFLOW[start..start + end]
}

/// The draft of the workflow is the one that is published, so the rule is run there too and not only searched for.
#[cfg(unix)]
#[test]
fn the_release_workflow_decides_each_version_as_the_rule_says() {
    let program = format!("set -eu\nVERSION=$1\n{}\necho \"flag $flag\"", workflow_flag_lines());
    for (version, pre, _) in VERSIONS {
        let out = std::process::Command::new("/bin/sh").args(["-c", &program, "sh", version]).output().expect("sh runs");
        assert!(out.status.success(), "{version}: the lines of the workflow fail in the shell");
        let out = squash(&String::from_utf8_lossy(&out.stdout));
        assert_eq!(out, if pre { "flag --prerelease" } else { "flag" }, "{version}: the draft flag of the release workflow");
    }
}

#[test]
fn the_release_workflow_hands_the_flag_to_the_draft() {
    let creates: Vec<&str> = RELEASE_WORKFLOW.lines().map(str::trim).filter(|line| line.starts_with("gh release create ")).collect();
    assert_eq!(creates.len(), 1, "the workflow creates a release in a second place: {creates:#?}");
    assert!(creates[0].contains(" --draft $flag "), "the flag no longer reaches the draft: {}", creates[0]);
    assert_eq!(RELEASE_WORKFLOW.matches("--prerelease").count(), 1, "the flag is set in a second place");
}

/// The `sha256` a cask states, when it is 64 hex digits.
fn cask_sum(cask: &str) -> Option<&str> {
    cask.lines()
        .find_map(|line| line.trim().strip_prefix("sha256 \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .filter(|sum| sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// What `stable`, the text of `Casks/holzwave.rb`, lacks to be the stable cask beside its version and its caveats: the
/// preview cask of the same release has the same version and may have the same caveats. `preview` is the preview cask.
fn stable_cask_problems(stable: &str, preview: &str) -> Vec<&'static str> {
    let has = |wanted: &str| stable.lines().any(|line| line.trim() == wanted);
    let mut problems: Vec<&'static str> = [
        ("cask \"holzwave\" do", "another token than holzwave"),
        ("conflicts_with cask: \"holzwave@preview\"", "no conflict with the preview cask"),
        ("postflight_steps do", "no structured quarantine step"),
        ("depends_on arch: :arm64", "no dependency on arm64"),
    ]
    .into_iter()
    .filter(|(line, _)| !has(line))
    .map(|(_, problem)| problem)
    .collect();
    match cask_sum(stable) {
        None => problems.push("no sha256 of 64 hex digits"),
        // One version, one disk image.
        Some(sum) if cask_version(stable) == cask_version(preview) && cask_sum(preview) != Some(sum) => {
            problems.push("another sha256 than the preview cask of the same version");
        }
        Some(_) => {}
    }
    problems
}

#[test]
fn the_stable_cask_check_refuses_the_preview_cask_and_a_lost_field() {
    // The stable cask as the release script writes it: the preview cask with the token and the conflict of the stable one.
    let stable = PREVIEW_CASK
        .replace("cask \"holzwave@preview\" do", "cask \"holzwave\" do")
        .replace("conflicts_with cask: \"holzwave\"", "conflicts_with cask: \"holzwave@preview\"");
    let problems = |text: &str| stable_cask_problems(text, PREVIEW_CASK);
    assert_eq!(problems(&stable), Vec::<&str>::new());
    assert_eq!(problems(PREVIEW_CASK), ["another token than holzwave", "no conflict with the preview cask"]);
    assert_eq!(problems(&stable.replace("postflight_steps do", "postflight do")), ["no structured quarantine step"]);
    assert_eq!(problems(&stable.replace("depends_on arch: :arm64", "")), ["no dependency on arm64"]);
    let sum = cask_sum(PREVIEW_CASK).expect("the preview cask has a sum");
    assert_eq!(problems(&stable.replace(sum, "")), ["no sha256 of 64 hex digits"]);
    let other = stable.replace(sum, &"0".repeat(64));
    assert_eq!(problems(&other), ["another sha256 than the preview cask of the same version"]);
    // A later preview leaves the stable cask at its own version and sum.
    let older = other.replace(&format!("version \"{}\"", cask_version(PREVIEW_CASK)), "version \"0.0.0\"");
    assert_eq!(problems(&older), Vec::<&str>::new());
}

#[test]
fn a_committed_cask_agrees_with_the_rule() {
    let version = cask_version(PREVIEW_CASK);
    assert_eq!(
        caveats(PREVIEW_CASK).contains(PRE_RELEASE),
        is_pre_release(version),
        "the committed preview cask {version} and its pre-release sentence disagree"
    );
    let Some(stable) = stable_cask() else { return };
    assert_eq!(stable_cask_problems(&stable, PREVIEW_CASK), Vec::<&str>::new(), "Casks/holzwave.rb is not the stable cask");
    let version = cask_version(&stable);
    assert!(!version.contains('-'), "the stable cask states {version}, which is not a plain version");
    assert_eq!(
        caveats(&stable).contains(PRE_RELEASE),
        is_pre_release(version),
        "the committed stable cask {version} and its pre-release sentence disagree"
    );
    let text = caveats(&stable).replace(PRE_RELEASE, "");
    assert_four_facts(&text, "Casks/holzwave.rb");
    assert_eq!(squash(&text), squash(&template_caveats()), "Casks/holzwave.rb differs from the template");
}

#[test]
fn a_written_cask_starts_with_the_licence_header() {
    // A cask of the release run is copied into Casks/ as it is, and the licence check of a pull request reads its header.
    let header: Vec<&str> = PREVIEW_CASK.lines().take(2).collect();
    assert!(header.iter().all(|line| line.starts_with("# SPDX-")), "the committed cask lost its header: {header:?}");
    let start = RELEASE_SCRIPT.find("<<CASK\n").expect("the script writes the cask from a here-document") + "<<CASK\n".len();
    assert!(
        RELEASE_SCRIPT[start..].starts_with(&format!("{}\n# $4\n", header.join("\n"))),
        "the template does not start with the licence header of the committed cask"
    );
}

#[test]
fn the_release_notes_say_the_same_facts() {
    let script = squash(RELEASE_SCRIPT);
    assert!(script.contains("the app is signed ad hoc only"), "the release notes do not say ad hoc");
    assert!(script.contains("is not notarized by Apple"), "the release notes do not say not notarized");
    assert!(script.contains("the cask removes the quarantine attribute"), "the release notes lost the quarantine sentence");
    assert!(script.contains("Published by holzcloud.ch"), "the release notes do not name the publisher");
}

/// The squashed text of the block of the release script that writes the notes of a published release.
fn publish_notes() -> String {
    let start = RELEASE_SCRIPT.find("notes=$(mktemp)").expect("the script writes its notes into a temporary file");
    let end = RELEASE_SCRIPT[start..].find("gh release create").expect("the script creates the release after the notes");
    squash(&RELEASE_SCRIPT[start..start + end])
}

#[test]
fn the_publish_notes_keep_the_facts_and_claim_only_what_is_attached() {
    let notes = publish_notes();
    for phrase in [
        "signed ad hoc only",
        "is not notarized by Apple",
        "the cask removes the quarantine attribute, a bypass of a macOS protection",
        "Published by holzcloud.ch",
        "SHA-256",
        "packaging/release/$version.md",
    ] {
        assert!(notes.contains(phrase), "the notes block does not contain {phrase:?}");
    }
    let only = "Attached: the DMG for Apple Silicon and its .sha256 file, nothing else; this release has no Windows or Linux package.";
    assert!(notes.contains(only), "the notes do not say what is attached");
    // Beside that sentence, nothing of the notes speaks of another system, its packages or its release scripts.
    let rest = notes.replace(only, "");
    for word in ["Windows", "Linux", "release-windows", "release-linux", ".exe", ".deb", ".rpm", "AppImage"] {
        assert!(!rest.contains(word), "the notes of the macOS route name {word:?}, which it does not attach");
    }
}

#[test]
fn the_publish_step_makes_a_draft() {
    let start = RELEASE_SCRIPT.find("gh release create").expect("the script creates a release");
    let end = RELEASE_SCRIPT[start..].find("|| exit 1").expect("a failed create stops the script");
    let command = squash(&RELEASE_SCRIPT[start..start + end]);
    assert!(command.split(' ').any(|word| word == "--draft"), "the release is not created as a draft: {command}");
}

#[test]
fn a_publish_without_a_release_text_stops_before_the_build() {
    let check = RELEASE_SCRIPT
        .find("[ -s \"packaging/release/$version.md\" ]")
        .expect("the script checks that the release text of the version exists and is not empty");
    let build = RELEASE_SCRIPT.find("npm --prefix app ci").expect("the script builds the page");
    assert!(check < build, "the release text must be checked before the build starts");
}

#[test]
fn the_committed_cask_keeps_its_release_fields() {
    // This channel text is not a release: the fields that make one stay as they are, and the structured postflight stays.
    assert!(PREVIEW_CASK.contains("postflight_steps do"), "the quarantine step is no longer a structured step");
    assert!(PREVIEW_CASK.contains("depends_on arch: :arm64"), "the cask no longer depends on arm64");
    assert!(PREVIEW_CASK.contains("conflicts_with cask: \"holzwave\""), "the preview cask lost its conflict");
}

const HOMEBREW_PAGE: &str = include_str!("../../../docs/homebrew.md");

#[test]
fn the_page_says_why_the_official_repository_is_out_of_reach() {
    let page = squash(HOMEBREW_PAGE);
    for phrase in [
        "Homebrew/homebrew-cask",
        "holzcloud.ch",
        "2026-11-05",
        "not notarized",
        "pre-release",
        "2026-09-01",
        "Notability",
        "3 problems in 1 cask detected",
        "GitHub repository not notable enough",
        "Intel Macs",
        "has not been made by anyone",
    ] {
        assert!(page.contains(phrase), "docs/homebrew.md does not contain {phrase:?}");
    }
    assert!(
        page.contains("No pull request to `Homebrew/homebrew-cask` is opened"),
        "the page does not say that no pull request is opened"
    );
}

#[test]
fn the_page_does_not_state_the_apple_price_as_fact() {
    let page = squash(HOMEBREW_PAGE);
    let at = page.find("$99").expect("the page names the price of the Apple program");
    let around = &page[at.saturating_sub(40)..(at + 60).min(page.len())];
    assert!(around.contains("about $99"), "the price must be written as about $99: {around:?}");
    assert!(around.contains("as far as the author knows"), "the price must be marked as the author's belief: {around:?}");
}

#[test]
fn the_page_carries_no_label_of_the_planning_tree() {
    for (name, text) in [("docs/homebrew.md", HOMEBREW_PAGE), ("Casks/holzwave@preview.rb", PREVIEW_CASK), ("scripts/release-macos.sh", RELEASE_SCRIPT)] {
        // Built from pieces, so that this file holds no label itself (the repository guard reads it too).
        let phase = String::from("1") + "3";
        assert!(!text.contains(&format!("T-{phase}-")), "{name} carries a threat id");
        assert!(!text.contains(&format!("{phase}-verteilung")), "{name} carries a phase directory name");
        assert!(!text.contains(concat!("D", "-18")) && !text.contains(concat!("D", "-13")), "{name} carries a decision id");
    }
}
