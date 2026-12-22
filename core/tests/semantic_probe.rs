// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Can the semantic-prompt callback of the engine stand in for the scanner of the command-end mark
//! ([`holzwave_core::attention::CommandMarks`])? Both read the same bytes here: what real shells write with the hooks of
//! `wsh/hooks`, byte-faithful streams for the shells that are not installed, and a table of edge cases.
//!
//! Every row of a shell prints `PROBE <shell>: old=[..] new=[..] same`; a shell that is not installed prints
//! `semantic_probe: skipped <shell>: <reason>`.
//!
//! Revision: libghostty-vt 1.1.0 (libghostty-rs 0d92d01ea5da465961d82f33a3eacbdb40b38a56), Zig 0.17.1
//!
//! This file is also the guard for an engine bump: a revision that changes an answer fails a row here.
#![cfg(feature = "ghostty")]

mod common;
mod semantic_support;

#[cfg(unix)]
use semantic_support::count;
use semantic_support::{MARK_A, Seen, Session, command_ends, count_kind, find_program, new_events, old_marks};
use libghostty_vt::effect::SemanticPromptKind;

// ---- what both report for the same bytes --------------------------------------------------------------------------

/// The statuses of a stream as the scanner and as the callback report them, the callback fed in pieces of 1, 7 and
/// 4096 bytes. Panics when a piece size changes the answer of the callback.
fn both(shell: &str, bytes: &[u8]) -> (Vec<Option<u32>>, Vec<Seen>) {
    let old = old_marks(bytes);
    let events = new_events(bytes, 4096);
    for piece in [1, 7] {
        assert_eq!(new_events(bytes, piece), events, "{shell}: pieces of {piece} bytes change what the callback reports");
    }
    (old, events)
}

/// Assert that both report exactly `want`, and print the row.
fn assert_row(row: &str, bytes: &[u8], want: &[u32]) -> Vec<Seen> {
    let (old, events) = both(row, bytes);
    let new = command_ends(&events);
    let old_text = old.iter().map(|s| s.map_or("-".to_owned(), |s| s.to_string())).collect::<Vec<_>>().join(",");
    let new_text = new.iter().map(|s| s.map_or("-".to_owned(), |s| s.to_string())).collect::<Vec<_>>().join(",");
    let prompts = count_kind(&events, SemanticPromptKind::PromptStart);
    let outputs = count_kind(&events, SemanticPromptKind::OutputStart);
    let same = old.len() == new.len() && old.iter().zip(&new).all(|(o, n)| *o == n.and_then(|n| u32::try_from(n).ok()));
    println!(
        "PROBE {row}: old=[{old_text}] new=[{new_text}] {} (prompts={prompts} outputs={outputs} bytes={})",
        if same { "same" } else { "DIFFERENT" },
        bytes.len()
    );
    assert!(same, "{row}: the scanner and the callback disagree: {}", common::ascii(bytes));
    assert_eq!(old, want.iter().map(|&s| Some(s)).collect::<Vec<_>>(), "{row}: {}", common::ascii(bytes));
    events
}

fn skipped(shell: &str, why: &str) {
    println!("semantic_probe: skipped {shell}: {why}");
}

// ---- real shells --------------------------------------------------------------------------------------------------

/// The path of a hook file of this repository.
#[cfg(unix)]
fn hook_path(file: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../wsh/hooks").join(file);
    assert!(path.is_file(), "{} is missing", path.display());
    path
}

/// Load the hook into a started shell, run the commands of the row and compare. The commands end with 0, 1, 7, 137 (a
/// death by SIGKILL) and, after a lot of output, 0; an empty line ends no command.
#[cfg(unix)]
fn posix_row(row: &str, mut session: Session, hook: &str, seven: &str) {
    session.run(&format!("source '{}'", hook_path(hook).display()));
    let loaded = session.raw().len();
    let prompts = count(session.raw(), MARK_A);
    for line in ["true", "false", seven, "sh -c 'kill -9 $$'", "seq 1 3000", ""] {
        session.run(line);
    }
    let raw = session.raw().to_vec();
    let want = [0, 1, 7, 137, 0];
    // A shell that marks by itself (fish 4) also marks the end of the line that loaded the hook.
    let before = old_marks(&raw[..loaded]).len();
    let all: Vec<u32> = std::iter::repeat_n(0, before).chain(want).collect();
    let events = assert_row(row, &raw, &all);
    assert_eq!(old_marks(&raw[loaded..]), want.map(Some), "{row}");
    assert_eq!(count_kind(&events, SemanticPromptKind::PromptStart), count(&raw, MARK_A), "{row}: one prompt start per mark");
    assert_eq!(count(&raw, MARK_A) - prompts, 6, "{row}: one prompt per line");
    assert_eq!(count_kind(&events, SemanticPromptKind::OutputStart), 5 + before, "{row}: one output start per command");
}

/// Bash 4.4 is the first with `PS0`, which the hook needs to mark the start of a command.
#[cfg(unix)]
#[test]
fn bash_live() {
    let modern = semantic_support::find_programs("bash").into_iter().find(|program| {
        std::process::Command::new(program)
            .args(["-c", "[ \"${BASH_VERSINFO[0]}\" -gt 4 ] || { [ \"${BASH_VERSINFO[0]}\" -eq 4 ] && [ \"${BASH_VERSINFO[1]}\" -ge 4 ]; }"])
            .env_remove("BASH_ENV")
            .status()
            .is_ok_and(|s| s.success())
    });
    let Some(bash) = modern else { return skipped("bash", "no bash 4.4 or newer") };
    let args = ["--norc", "--noprofile", "-i"].map(str::to_owned);
    let mut session = Session::start(&bash, &args, &[]);
    session.send("PS1='$ '");
    session.send("printf 'SYNC<%s>\\n' ok");
    session.wait_count(b"SYNC<ok>\r\n", 1, "the shell to answer");
    posix_row("bash", session, "bash.sh", "(exit 7)");
}

#[cfg(unix)]
#[test]
fn zsh_live() {
    let Some(zsh) = find_program("zsh") else { return skipped("zsh", "not installed") };
    let args = ["-f", "-i"].map(str::to_owned);
    let mut session = Session::start(&zsh, &args, &[]);
    session.send("unsetopt prompt_sp");
    session.send("PROMPT='%# '");
    session.send("printf 'SYNC<%s>\\n' ok");
    session.wait_count(b"SYNC<ok>\r\n", 1, "the shell to answer");
    posix_row("zsh", session, "zsh.zsh", "(exit 7)");
}

/// A fish that is installed, once with the marks it writes by itself (fish 4) and once with only the hook's.
#[cfg(unix)]
#[test]
fn fish_live() {
    let Some(fish) = find_program("fish") else { return skipped("fish", "not installed") };
    for (row, features) in [("fish (live)", None), ("fish (live, hook marks only)", Some("no-mark-prompt"))] {
        let args = ["--no-config", "-i"].map(str::to_owned);
        let env: Vec<(&str, &str)> = features.map(|f| ("fish_features", f)).into_iter().collect();
        let mut session = Session::start(&fish, &args, &env);
        // Fish probes the terminal and turns on bracketed paste when it is ready for its first line.
        session.wait_count(b"\x1b[?2004h", 1, "fish to be ready");
        session.send("printf 'SYNC<%s>\\n' ok");
        session.wait_count(b"SYNC<ok>\r\n", 1, "the shell to answer");
        posix_row(row, session, "fish.fish", "sh -c 'exit 7'");
    }
}

/// PowerShell 7 with the wrapper the product starts it with, on any system that has `pwsh` (through ConPTY on Windows).
#[test]
fn powershell_live() {
    let Some(pwsh) = find_program("pwsh") else { return skipped("powershell", "pwsh not installed") };
    let mut args = vec!["-NoLogo".to_owned(), "-NoProfile".to_owned()];
    args.extend(holzwave_core::winshell::powershell_integration_args());
    let mut session = Session::start(&pwsh, &args, &[]);
    session.wait_count(MARK_A, 1, "the first prompt of the wrapper");
    for line in ["$true", "pwsh -NoProfile -Command 'exit 3'", "Write-Error 'probe'", "throw 'probe'", "$true"] {
        session.run(line);
    }
    // The wrapper knows success or failure, not the exit code.
    assert_row("powershell (live)", session.raw(), &[0, 1, 1, 1, 0]);
}

// ---- the shells that are not installed: the bytes their hooks write ------------------------------------------------

/// The fixture is built from these lines of `wsh/hooks/fish.fish`. In the single quotes of fish two backslashes are one,
/// and `printf` makes one byte of the two that are left: the four in the source are one backslash in the stream.
const FISH_FORMATS: [&str; 3] = [
    r"printf '\033]133;A\033\\\\'",
    r"printf '\033]133;B\033\\\\\033]133;C\033\\\\'",
    r"printf '\033]133;D;%d\033\\\\' $s",
];

#[test]
fn fish_fixture() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../wsh/hooks/fish.fish");
    let hook = std::fs::read_to_string(path).expect("the fish hook");
    for format in FISH_FORMATS {
        assert!(hook.contains(format), "wsh/hooks/fish.fish no longer writes {format}: write the fixture again");
    }
    assert_eq!(hook.matches("]133;").count(), 4, "wsh/hooks/fish.fish writes another set of marks: write the fixture again");
    let a = "\x1b]133;A\x1b\\";
    let started = "\x1b]133;B\x1b\\\x1b]133;C\x1b\\";
    let mut stream = a.to_owned();
    for status in [0, 1, 130] {
        stream += &format!("$ command\r\n{started}output\r\n\x1b]133;D;{status}\x1b\\{a}");
    }
    assert_row("fish (fixture)", stream.as_bytes(), &[0, 1, 130]);
}

/// The fixture is built from these lines of the PowerShell wrapper.
const POWERSHELL_WRITES: [&str; 3] = [
    r"[Console]::Write($esc + ']133;B' + $esc + '\' + $esc + ']133;C' + $esc + '\')",
    r"[Console]::Write($esc + ']133;D;' + [int](-not $holzwaveOk) + $esc + '\')",
    r"[Console]::Write($esc + ']133;A' + $esc + '\')",
];

#[test]
fn powershell_fixture() {
    let wrapper = holzwave_core::winshell::POWERSHELL_PROMPT_SCRIPT;
    for write in POWERSHELL_WRITES {
        assert!(wrapper.contains(write), "the PowerShell wrapper no longer has {write}: write the fixture again");
    }
    assert_eq!(wrapper.matches("']133;").count(), 4, "the wrapper writes another set of marks: write the fixture again");
    // A prompt writes A and then announces the directory; a command writes B and C when the line is read and D before
    // the next A, with 0 for success and 1 for failure.
    let a = "\x1b]133;A\x1b\\\x1b]7;file://PC/C:/Users/probe\x1b\\";
    let started = "\x1b]133;B\x1b\\\x1b]133;C\x1b\\";
    let mut stream = a.to_owned();
    for status in [0, 1] {
        stream += &format!("PS C:\\> command\r\n{started}output\r\n\x1b]133;D;{status}\x1b\\{a}");
    }
    assert_row("powershell (fixture)", stream.as_bytes(), &[0, 1]);
}

// ---- the edge table -----------------------------------------------------------------------------------------------

/// How the callback's answer compares with the scanner's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// The same command ends with the same statuses.
    Same,
    /// Every end the scanner reports, with its status, and more.
    Improvement,
    /// An end or a status that the scanner reports is missing or different.
    Regression,
}

fn class(old: &[Option<u32>], new: &[Option<i32>]) -> Class {
    // Every end of the scanner must appear among those of the callback, in order, with the same status.
    let mut rest = new.iter();
    for status in old {
        let found = rest.any(|n| match status {
            Some(status) => n.and_then(|n| u32::try_from(n).ok()) == Some(*status),
            None => n.is_none(),
        });
        if !found {
            return Class::Regression;
        }
    }
    if old.len() == new.len() { Class::Same } else { Class::Improvement }
}

/// The one gap that is known: the callback's status is an `i32`, so a decimal status above `i32::MAX` arrives as an end
/// without a status. A regression for any other input fails the test.
fn known_gap(old: &[Option<u32>], new: &[Option<i32>]) -> bool {
    old.len() == new.len()
        && old.iter().zip(new).all(|(o, n)| match o {
            Some(status) if i32::try_from(*status).is_err() => n.is_none(),
            _ => *o == n.and_then(|n| u32::try_from(n).ok()),
        })
}

/// Runs of equal neighbours as `item xN`, so that a flood stays one readable line.
fn runs(items: impl Iterator<Item = String>) -> String {
    let mut out: Vec<(String, usize)> = Vec::new();
    for item in items {
        match out.last_mut() {
            Some((last, n)) if *last == item => *n += 1,
            _ => out.push((item, 1)),
        }
    }
    out.into_iter().map(|(item, n)| if n > 1 { format!("{item} x{n}") } else { item }).collect::<Vec<_>>().join(" ")
}

/// What the callback reported, one word per call.
fn describe(events: &[Seen]) -> String {
    runs(events.iter().map(|e| match e.kind {
        Some(SemanticPromptKind::PromptStart) => format!("prompt:{:?}", e.prompt_kind.expect("a known prompt kind")).to_lowercase(),
        Some(SemanticPromptKind::InputStart) => "input".to_owned(),
        Some(SemanticPromptKind::OutputStart) if e.command_len > 0 => format!("output:cmd={}", e.command_len),
        Some(SemanticPromptKind::OutputStart) => "output".to_owned(),
        Some(SemanticPromptKind::CommandEnd) => {
            let status = e.exit_code.map_or("-".to_owned(), |c| c.to_string());
            if e.error_len > 0 { format!("end:{status}:err={}", e.error_len) } else { format!("end:{status}") }
        }
        _ => "unknown".to_owned(),
    }))
}

struct Row {
    name: String,
    bytes: Vec<u8>,
    /// What the scanner reports, as [`show_old`] writes it.
    old: &'static str,
    /// What the callback reports, as [`describe`] writes it.
    new: &'static str,
    class: Class,
}

fn show_old(old: &[Option<u32>]) -> String {
    runs(old.iter().map(|s| s.map_or("-".to_owned(), |s| s.to_string())))
}

fn row(name: &str, bytes: &[u8], old: &'static str, new: &'static str, class: Class) -> Row {
    Row { name: name.to_owned(), bytes: bytes.to_vec(), old, new, class }
}

/// The payloads after `ESC ]133;` that are each run with the string terminator and with BEL.
const BOTH_TERMINATORS: [(&str, &str, &str, Class); 22] = {
    use Class::{Improvement, Regression, Same};
    [
        ("D", "-", "end:-", Same),
        ("D;0", "0", "end:0", Same),
        ("D;1", "1", "end:1", Same),
        ("D;255", "255", "end:255", Same),
        ("D;256", "256", "end:256", Same),
        ("D;-1", "", "end:-1", Improvement),
        ("D;+1", "", "end:1", Improvement),
        ("D;2147483647", "2147483647", "end:2147483647", Same),
        ("D;2147483648", "2147483648", "end:-", Regression),
        ("D;3221225477", "3221225477", "end:-", Regression),
        ("D;4294967295", "4294967295", "end:-", Regression),
        ("D;4294967296", "", "end:-", Improvement),
        ("D;99999999999", "", "end:-", Improvement),
        ("D;abc", "", "end:-", Improvement),
        ("D;1x", "", "end:-", Improvement),
        ("D;1_0", "", "end:-", Improvement),
        ("D;1;2", "1", "end:1", Same),
        ("D;err=1", "", "end:-:err=1", Improvement),
        ("D;1;err=boom", "1", "end:1:err=4", Same),
        ("D;;aid=1", "", "end:-", Improvement),
        ("D;", "", "end:-", Improvement),
        ("D;00", "0", "end:0", Same),
    ]
};

/// Everything that is not a payload between `ESC ]133;` and a terminator.
fn special_rows() -> Vec<Row> {
    use Class::{Improvement, Same};
    let mut rows = vec![
        // Statuses and options around the scanner's own limits.
        row("D;0000000003 (ten digits)", b"\x1b]133;D;0000000003\x07", "3", "end:3", Same),
        row("D with options of 20 bytes", b"\x1b]133;D;7;aid=12345678\x07", "7", "end:7", Same),
        row("D with options over 24 bytes", b"\x1b]133;D;7;aid=1234567890123\x07", "", "end:7", Improvement),
        row("DX", b"\x1b]133;DX\x07", "", "", Same),
        row("13;D", b"\x1b]13;D\x07", "", "", Same),
        row("1333;D", b"\x1b]1333;D\x07", "", "", Same),
        row("no introducer", b"133;D;1 plain text\r\n", "", "", Same),
        // Introducers and terminators of eight bits: the engine reads UTF-8 and honours none of them.
        row("8-bit introducer 0x9D, string terminator", b"\x9d133;D;1\x1b\\", "", "", Same),
        row("8-bit introducer 0x9D, 8-bit terminator", b"\x9d133;D;1\x9c", "", "", Same),
        row("UTF-8 U+009D as introducer", "\u{9d}133;D;1\u{9c}".as_bytes(), "", "", Same),
        row("8-bit terminator 0x9C, then BEL", b"\x1b]133;D;1\x9c\x07", "", "end:-", Improvement),
        row("8-bit terminator 0x9C alone", b"\x1b]133;D;1\x9c", "", "", Same),
        // Inside other sequences.
        row("133;D as text of a title", b"\x1b]2;title 133;D;1\x07", "", "", Same),
        row("a mark that begins inside a title", b"\x1b]2;title\x1b]133;D;1\x07", "1", "end:1", Same),
        row("a mark after an unfinished DCS", b"\x1bPq#0;\x1b]133;D;1\x07", "1", "end:1", Same),
        row("a mark in a tmux passthrough", b"\x1bPtmux;\x1b\x1b]133;D;1\x07\x1b\\", "1", "end:1", Same),
        row("a mark after an unfinished APC", b"\x1b_Gf=100;AAAA\x1b]133;D;1\x07", "1", "end:1", Same),
        row("a mark after an unfinished CSI", b"\x1b[38;2;1\x1b]133;D;1\x07", "1", "end:1", Same),
        row("a mark after half a UTF-8 character", b"\xe2\x82\x1b]133;D;1\x07", "1", "end:1", Same),
        // Sequences that are cancelled or cut off: CAN and SUB cancel in both; an ESC that starts something else ends the
        // mark for the engine and cancels it for the scanner.
        row("CAN inside the mark", b"\x1b]133;D;1\x18\x07", "", "", Same),
        row("SUB inside the mark", b"\x1b]133;D;1\x1a\x07", "", "", Same),
        row("ESC X inside the mark", b"\x1b]133;D;1\x1bX\x07", "", "end:1", Improvement),
        row("a new mark inside a mark", b"\x1b]133;D;1\x1b]133;D;2\x07", "2", "end:1 end:2", Improvement),
        row("a mark that never ends", b"\x1b]133;D;1", "", "", Same),
        // Where and how often.
        row("two marks back to back", b"\x1b]133;D;1\x07\x1b]133;D;2\x1b\\", "1 2", "end:1 end:2", Same),
        row("D with no prompt before it", b"output\r\n\x1b]133;D;9\x07", "9", "end:9", Same),
        row("D on the alternate screen", b"\x1b[?1049h\x1b]133;D;3\x07\x1b[?1049l", "3", "end:3", Same),
        row("D after a full reset", b"\x1bc\x1b]133;D;3\x07", "3", "end:3", Same),
        // The other steps of a command.
        row("A", b"\x1b]133;A\x07", "", "prompt:primary", Same),
        row("A;k=s", b"\x1b]133;A;k=s\x07", "", "prompt:secondary", Same),
        row("A;aid=1;cl=m", b"\x1b]133;A;aid=1;cl=m\x07", "", "prompt:primary", Same),
        row("B", b"\x1b]133;B\x07", "", "input", Same),
        row("C", b"\x1b]133;C\x07", "", "output", Same),
        row("C;cmdline=ls%20-l", b"\x1b]133;C;cmdline=ls%20-l\x07", "", "output:cmd=7", Same),
        row("C;cmdline_url=ls%20-l", b"\x1b]133;C;cmdline_url=ls%20-l\x07", "", "output:cmd=5", Same),
        row("AX (malformed)", b"\x1b]133;AX\x07", "", "", Same),
        row("133;Z (unknown)", b"\x1b]133;Z\x07", "", "", Same),
        row("133; (empty)", b"\x1b]133;\x07", "", "", Same),
    ];
    let mut flood = Vec::new();
    for _ in 0..10_000 {
        flood.extend_from_slice(b"\x1b]133;D;1\x07");
    }
    rows.push(row("D;1 repeated 10000 times in one feed", &flood, "1 x10000", "end:1 x10000", Same));
    // The engine holds one mark in a fixed buffer of 2048 bytes and drops what is longer.
    let long = |head: &str, len: usize| {
        let mut bytes = format!("\x1b]133;{head}").into_bytes();
        bytes.extend(std::iter::repeat_n(b'a', len));
        bytes.push(0x07);
        bytes
    };
    rows.push(row("C;cmdline= of 2000 bytes", &long("C;cmdline=", 2000), "", "output:cmd=2000", Same));
    rows.push(row("C;cmdline= of 1 MiB", &long("C;cmdline=", 1 << 20), "", "", Same));
    rows.push(row("D;1;aid= of 2000 bytes", &long("D;1;aid=", 2000), "", "end:1", Improvement));
    rows.push(row("D;1;aid= of 1 MiB", &long("D;1;aid=", 1 << 20), "", "", Same));
    let mut after = long("D;1;aid=", 1 << 20);
    after.extend_from_slice(b"\x1b]133;D;5\x1b\\");
    rows.push(row("D;5 after a mark of 1 MiB", &after, "5", "end:5", Same));
    rows
}

#[test]
fn the_edge_table() {
    let mut rows = Vec::new();
    for (payload, old, new, class) in BOTH_TERMINATORS {
        for (suffix, terminator) in [("ST", "\x1b\\"), ("BEL", "\x07")] {
            let bytes = format!("\x1b]133;{payload}{terminator}");
            rows.push(Row { name: format!("{payload} {suffix}"), bytes: bytes.into_bytes(), old, new, class });
        }
    }
    rows.extend(special_rows());

    let mut wrong = Vec::new();
    let mut splits = 0usize;
    for r in &rows {
        let old = old_marks(&r.bytes);
        let events = new_events(&r.bytes, r.bytes.len());
        let ends = command_ends(&events);
        let measured = class(&old, &ends);
        let (old_text, new_text) = (show_old(&old), describe(&events));
        println!("EDGE {}: old=[{old_text}] new=[{new_text}] {}", r.name, format!("{measured:?}").to_lowercase());
        if old_text != r.old || new_text != r.new || measured != r.class {
            wrong.push(format!("{}: the table says old=[{}] new=[{}] {:?}, measured old=[{old_text}] new=[{new_text}] {measured:?}", r.name, r.old, r.new, r.class));
        }
        if measured == Class::Regression && !known_gap(&old, &ends) {
            wrong.push(format!("{}: a regression outside the known gap: old=[{old_text}] new=[{new_text}]", r.name));
        }
        assert!(events.iter().all(|e| e.command_len <= 2048 && e.error_len <= 2048), "{}: more than the engine's buffer", r.name);
        // Every split of the stream across two feeds gives both the same answer as one feed.
        if r.bytes.len() <= 64 {
            for at in 0..=r.bytes.len() {
                splits += 1;
                let mut recorder = semantic_support::Recorder::new();
                recorder.feed(&r.bytes[..at]);
                recorder.feed(&r.bytes[at..]);
                assert_eq!(recorder.events(), events, "{}: split at {at}", r.name);
                let mut scanner = holzwave_core::attention::CommandMarks::new();
                let mut marks = Vec::new();
                scanner.feed(&r.bytes[..at], |s| marks.push(s));
                scanner.feed(&r.bytes[at..], |s| marks.push(s));
                assert_eq!(marks, old, "{}: the scanner, split at {at}", r.name);
            }
        }
    }
    println!("EDGE total: {} rows, {splits} splits in two feeds, none changes an answer", rows.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A MiB of random bytes (without ESC, CAN and SUB, so that the noise neither starts nor cancels a sequence) with marks
/// planted in it: both find exactly the planted ones, also when the noise ends in half a character.
#[test]
fn a_random_mib_with_planted_marks() {
    let mut rng = common::Xorshift64::new(0x9E37_79B9_7F4A_7C15);
    let mut stream = Vec::with_capacity(1 << 20);
    let mut planted = Vec::new();
    while stream.len() < (1 << 20) {
        for _ in 0..rng.below(600) {
            let b = (rng.next_u64() & 0xff) as u8;
            stream.push(if matches!(b, 0x1b | 0x18 | 0x1a) { b'.' } else { b });
        }
        let status = rng.below(300) as u32;
        let with_status = !rng.chance(25);
        let bel = rng.chance(50);
        stream.extend_from_slice(b"\x1b]133;D");
        if with_status {
            stream.extend_from_slice(format!(";{status}").as_bytes());
        }
        planted.push(with_status.then_some(status));
        stream.extend_from_slice(if bel { b"\x07" } else { b"\x1b\\" });
    }
    let (old, events) = both("noise", &stream);
    let new: Vec<Option<u32>> = command_ends(&events).into_iter().map(|s| s.map(|s| u32::try_from(s).expect("a status"))).collect();
    println!("EDGE random MiB with {} planted marks: old={} new={}", planted.len(), old.len(), new.len());
    assert_eq!(old, planted);
    assert_eq!(new, planted);
}

// ---- cost ---------------------------------------------------------------------------------------------------------

/// What the two paths cost on 64 MiB, fed in the 64 KiB reads of a pane. A measurement, not a test of speed: run it
/// with `-- --ignored --nocapture`, the best of three runs is printed.
#[test]
#[ignore = "a measurement, run by hand"]
fn the_cost_of_both_paths() {
    const SIZE: usize = 64 << 20;
    let line = b"the quick brown fox jumps over the lazy dog 0123456789 abcdefghij\r\n";
    let plain: Vec<u8> = line.iter().copied().cycle().take(SIZE).collect();
    let mut marked = Vec::with_capacity(SIZE + (SIZE >> 8));
    for chunk in plain.chunks(4096) {
        marked.extend_from_slice(chunk);
        marked.extend_from_slice(b"\x1b]133;D;0\x1b\\");
    }
    let best = |run: &dyn Fn() -> usize| {
        let mut fastest = std::time::Duration::MAX;
        let mut marks = 0;
        for _ in 0..3 {
            let start = std::time::Instant::now();
            marks = run();
            fastest = fastest.min(start.elapsed());
        }
        (fastest.as_secs_f64() * 1000.0, marks)
    };
    let build = if cfg!(debug_assertions) { "debug" } else { "release" };
    for (name, stream) in [("plain", &plain), ("a mark every 4 KiB", &marked)] {
        let scanner = best(&|| {
            let mut scanner = holzwave_core::attention::CommandMarks::new();
            let mut marks = 0;
            for chunk in stream.chunks(64 * 1024) {
                scanner.feed(std::hint::black_box(chunk), |_| marks += 1);
            }
            marks
        });
        let terminal = |make: fn() -> semantic_support::Recorder| {
            move || {
                let mut recorder = make();
                for chunk in stream.chunks(64 * 1024) {
                    recorder.feed(chunk);
                }
                recorder.events().len()
            }
        };
        let silent = best(&terminal(semantic_support::Recorder::silent));
        let recording = best(&terminal(semantic_support::Recorder::new));
        println!(
            "COST {build}, 64 MiB {name}: scanner {:.0} ms ({} marks), terminal without the callback {:.0} ms, with it {:.0} ms ({} calls)",
            scanner.0, scanner.1, silent.0, recording.0, recording.1
        );
    }
}
