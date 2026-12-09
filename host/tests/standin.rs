// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The headless Linux desktop of the server stand-in: the real `AppCore` and the real desktop command functions of
//! `holzwave_host::commands::server`, with the platform's certificate verifier, the secrets in memory and no window, signing
//! in to a server that sits behind a Caddy proxy with a private certificate authority and typing into a session of it.
//!
//! Nothing here runs in a plain `cargo test`: every test is `#[ignore]` and needs the variables that `sh
//! scripts/server-standin.sh drive <row>` sets, a stand-in that is up, and a certificate authority in the system store of
//! the Linux machine it runs on (the script installs it in the container). The test never touches Docker. What it needs from
//! the outside it asks for in words on standard output, one line each, and the script answers:
//!
//! - `STANDIN CODE <user code>`: the person has to approve this code in the browser (the script does it);
//! - `STANDIN STEP <name>`: do this to the stand-in (`pause-proxy`, `stop-server` and so on) and write the answer into the
//!   control directory; the test waits for it;
//! - `STANDIN RESULT <row> ok|fail <facts>`: what the row found. `fail` is a finding about the product. A test that panics
//!   without a result is a broken harness, and the script says so with another exit status.
//! - `STANDIN NOTE <words>`: one line of evidence while a row runs (a change of what a pane says, with its time). The script
//!   passes it on and does nothing else with it.
//!
//! A row finds facts and says them; it never changes the product to make them come out. A fact that differs from what the guide
//! (`docs/server.md`) says is written after `DIFFERS:` in the result line, and the result is `fail`.
//!
//! Not proved here: a real proxy, a public certificate authority, a second computer, the macOS certificate verifier.

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use holzwave_core::engine::DomKey;
use holzwave_core::layout::PaneId;
use holzwave_core::remote::hub::HubError;
use holzwave_core::remote::link::{NOTICE_RECONNECTING, NOTICE_UNREACHABLE};
use holzwave_core::remote::proto::ErrorWord;
use holzwave_core::server_link::Fault;
use holzwave_core::server_signin::SignInError;
use holzwave_host::commands::server as desktop;
use holzwave_host::seams::NeutralHost;
use holzwave_host::state::{AppCore, Out, ShellSpec, Sink, Target};
use holzwave_host::windows::{CursorSpot, Place};

/// The window every command of the desktop names.
const WINDOW: &str = "main";

/// How long a person gets to approve a code, how long a pane gets to attach, how long a typed line gets to come back, and how
/// long the script gets to do a step.
const APPROVE_WITHIN: Duration = Duration::from_secs(180);
const ATTACH_WITHIN: Duration = Duration::from_secs(30);
const ECHO_WITHIN: Duration = Duration::from_secs(30);
const STEP_WITHIN: Duration = Duration::from_secs(180);

/// The guide says a silent connection is noticed within about 20 seconds (a beat every 10 seconds, an answer within 10 seconds):
/// a pane that says `Reconnecting…` later than this after the network went silent differs from it.
const NOTICED_WITHIN: f64 = 25.0;
/// The guide keeps what a pane that writes typed for 30 seconds; the short cut of the network ends before this.
const SHORT_CUT_UNTIL: f64 = 26.0;
/// The long cut, as long as the earlier round's, so that the two can be compared.
const LONG_CUT: f64 = 90.0;

// ---------------------------------------------------------------------------------------------------------------------
// The outside

/// What the script tells the test: where the stand-in is and where the answers to steps are written.
struct Stand {
    /// `https://hw.localtest.me:<port>`.
    url: String,
    /// A directory shared with the script.
    control: PathBuf,
}

fn variable(name: &str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() => value,
        _ => panic!("{name} is not set: run `sh scripts/server-standin.sh drive <row>`, which sets it"),
    }
}

impl Stand {
    fn read() -> Stand {
        let control = PathBuf::from(variable("HOLZWAVE_STANDIN_CONTROL"));
        assert!(control.is_dir(), "the control directory {} is not there", control.display());
        Stand { url: variable("HOLZWAVE_STANDIN_URL"), control }
    }

    /// Asks the script to do `name` to the stand-in and waits for its answer, which is `ok <milliseconds>` or
    /// `failed <words>`. The milliseconds are the script's own clock. A step that cannot be done is a broken harness.
    fn step(&self, name: &str) -> u64 {
        self.step_detail(name).0
    }

    /// As [`Stand::step`], and the words the script added to its answer (the number of devices, for the step that counts them).
    fn step_detail(&self, name: &str) -> (u64, String) {
        assert!(name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == ' '), "a step name is lower case words");
        let answer = self.control.join("answer");
        let _ = fs::remove_file(&answer);
        println!("STANDIN STEP {name}");
        let started = Instant::now();
        loop {
            if let Ok(text) = fs::read_to_string(&answer) {
                let mut words = text.split_whitespace();
                match (words.next(), words.next().and_then(|ms| ms.parse::<u64>().ok())) {
                    (Some("ok"), Some(at)) => {
                        let detail = words.collect::<Vec<_>>().join(" ");
                        note(&format!("step {name} done in {:.1}s", started.elapsed().as_secs_f64()));
                        return (at, detail);
                    }
                    _ => panic!("the stand-in could not do the step '{name}': {}", text.trim()),
                }
            }
            assert!(started.elapsed() < STEP_WITHIN, "the script did not answer the step '{name}' within {STEP_WITHIN:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// One line the script reads: the result of a row.
fn report(row: &str, ok: bool, facts: &str) {
    println!("STANDIN RESULT {row} {} {facts}", if ok { "ok" } else { "fail" });
}

/// One line of evidence.
fn note(words: &str) {
    println!("STANDIN NOTE {words}");
}

/// Seconds with one decimal, or `never`.
fn secs(at: Option<f64>) -> String {
    at.map_or_else(|| "never".to_owned(), |s| format!("{s:.1}s"))
}

/// What a row found: facts, in the order they were found, and the ones that differ from what the guide says.
struct Verdict {
    facts: Vec<String>,
    differs: Vec<String>,
}

impl Verdict {
    fn new() -> Verdict {
        Verdict { facts: Vec::new(), differs: Vec::new() }
    }

    /// A fact, `key=value`; a value has no blank.
    fn fact(&mut self, key: &str, value: impl std::fmt::Display) {
        self.facts.push(format!("{key}={}", value.to_string().replace(' ', "_")));
    }

    /// A fact that differs from the guide.
    fn differs(&mut self, text: impl Into<String>) {
        self.differs.push(text.into());
    }

    fn finish(self, row: &str) {
        let facts = self.facts.join(" ");
        if self.differs.is_empty() {
            report(row, true, &facts);
        } else {
            report(row, false, &format!("{facts} DIFFERS: {}", self.differs.join("; ")));
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The screen of a pane, as the frames the core sends say

/// A sink that keeps the text of every pane's screen, row by row. Nothing else of what the core sends is kept.
#[derive(Default)]
struct Screens {
    rows: Mutex<HashMap<u64, Vec<String>>>,
    exits: Mutex<HashMap<u64, Option<u32>>>,
    frames: AtomicUsize,
}

impl Screens {
    /// Whether some row of the pane's screen is exactly `text` (blanks at the end of a row do not count).
    fn has_line(&self, pane: PaneId, text: &str) -> bool {
        let rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        rows.get(&pane).is_some_and(|lines| lines.iter().any(|line| line.trim_end() == text))
    }

    /// How many rows of the pane's screen are exactly `text`.
    fn count_lines(&self, pane: PaneId, text: &str) -> usize {
        let rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        rows.get(&pane).map_or(0, |lines| lines.iter().filter(|line| line.trim_end() == text).count())
    }

    /// How many rows of the pane's screen hold `text` somewhere.
    fn rows_with(&self, pane: PaneId, text: &str) -> usize {
        let rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        rows.get(&pane).map_or(0, |lines| lines.iter().filter(|line| line.contains(text)).count())
    }

    /// The first row of the pane's screen for which `pick` says something.
    fn find_row<T>(&self, pane: PaneId, pick: impl Fn(&str) -> Option<T>) -> Option<T> {
        let rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        rows.get(&pane).and_then(|lines| lines.iter().find_map(|line| pick(line.trim_end())))
    }

    /// The last row of the pane's screen for which `pick` says something.
    fn find_last_row<T>(&self, pane: PaneId, pick: impl Fn(&str) -> Option<T>) -> Option<T> {
        let rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        rows.get(&pane).and_then(|lines| lines.iter().rev().find_map(|line| pick(line.trim_end())))
    }

    /// Whether some row after the last row that holds `text` ends like a shell prompt (`$` or `#`).
    fn prompt_after(&self, pane: PaneId, text: &str) -> bool {
        let rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(lines) = rows.get(&pane) else { return false };
        let Some(at) = lines.iter().rposition(|line| line.contains(text)) else { return false };
        lines[at + 1..].iter().any(|line| line.trim_end().ends_with('$') || line.trim_end().ends_with('#'))
    }

    /// The end of the pane's program: `Some(code)` once it ended.
    fn exit(&self, pane: PaneId) -> Option<Option<u32>> {
        self.exits.lock().unwrap_or_else(PoisonError::into_inner).get(&pane).copied()
    }

    /// The rows of the pane, for a message that says what was on the screen instead.
    fn text(&self, pane: PaneId) -> String {
        let rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        rows.get(&pane).map(|lines| lines.iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("|")).unwrap_or_default()
    }
}

impl Sink for Screens {
    fn send(&self, _target: Target, out: Out) {
        let frame = match out {
            Out::Frame(frame) => frame,
            Out::PaneExit { pane, code } => {
                self.exits.lock().unwrap_or_else(PoisonError::into_inner).insert(pane, code);
                return;
            }
            _ => return,
        };
        self.frames.fetch_add(1, Ordering::SeqCst);
        let mut rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        let screen = rows.entry(frame.pane).or_default();
        if frame.full {
            screen.clear();
        }
        if screen.len() < usize::from(frame.rows) {
            screen.resize(usize::from(frame.rows), String::new());
        }
        for row in frame.changed {
            let at = usize::from(row.y);
            if at >= screen.len() {
                screen.resize(at + 1, String::new());
            }
            // A run holds one code point per cell; a NUL is the spacer half of a wide character.
            screen[at] = row.runs.iter().flat_map(|run| run.0.chars()).filter(|c| *c != '\0').collect();
        }
    }

    fn close_window(&self, _label: &str) {}

    fn open_window(&self, _label: &str, _place: &Place) -> Result<(), String> {
        Ok(())
    }

    fn cursor_spot(&self, _source: &str) -> CursorSpot {
        CursorSpot::Unknown
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The desktop

/// A desktop of its own: a data directory in the scratch space, the secrets in memory, no window.
struct Desktop {
    core: Arc<AppCore>,
    screens: Arc<Screens>,
    dir: PathBuf,
}

impl Desktop {
    fn new(tag: &str) -> Desktop {
        let dir = std::env::temp_dir().join(format!("hw-standin-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a scratch directory");
        let screens = Arc::new(Screens::default());
        let core = AppCore::new_with_host(dir.clone(), screens.clone(), ShellSpec::System, None, None, Arc::new(NeutralHost::new()));
        Desktop { core, screens, dir }
    }

    /// Signs in as the app does: start, show the code, poll until the person has approved it. The error is the sentence the
    /// app would show.
    fn sign_in(&self, url: &str) -> Result<(), String> {
        let started = desktop::server_sign_in_start(&self.core, url.to_owned())?;
        println!("STANDIN CODE {}", started.code);
        let begun = Instant::now();
        loop {
            let poll = desktop::server_sign_in_poll(&self.core)?;
            match poll.state {
                "approved" => return Ok(()),
                "pending" => {}
                other => return Err(format!("the sign-in ended as '{other}'")),
            }
            if begun.elapsed() > APPROVE_WITHIN {
                return Err(format!("nobody approved the code within {APPROVE_WITHIN:?}"));
            }
            std::thread::sleep(Duration::from_secs(poll.interval.clamp(1, 5)));
        }
    }

    /// The writer word of a pane that shows a session (`writing`, `watching` or `free`) and the number of the session.
    fn remote_of(&self, pane: PaneId) -> Option<(&'static str, u32)> {
        self.core.pane_connections().into_iter().find(|view| view.pane == pane).and_then(|view| view.remote).map(|r| (r.writer, r.session))
    }

    /// Makes a session and shows it in a new tab; the pane starts and attaches. Waits until it writes.
    fn new_session(&self) -> Result<(PaneId, u32), String> {
        let view = desktop::server_session_new(&self.core, WINDOW)?;
        let pane = view.focus;
        self.core.start_pane(pane, 80, 24, 8, 16)?;
        let begun = Instant::now();
        loop {
            if let Some(("writing", session)) = self.remote_of(pane) {
                return Ok((pane, session));
            }
            if begun.elapsed() > ATTACH_WITHIN {
                return Err(format!("the pane did not write within {ATTACH_WITHIN:?} (it says {:?})", self.remote_of(pane)));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Types a line and presses Enter.
    fn type_line(&self, pane: PaneId, line: &str) -> Result<(), String> {
        self.core.text(pane, line.to_owned())?;
        self.core.key(pane, DomKey { code: "Enter".into(), key: "Enter".into(), ..DomKey::default() })
    }

    /// Waits until a row of the pane's screen is exactly `line`.
    fn wait_line(&self, pane: PaneId, line: &str) -> bool {
        let begun = Instant::now();
        while begun.elapsed() < ECHO_WITHIN {
            if self.screens.has_line(pane, line) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }
}

/// What a pane says at one moment: the state of its connection, who writes, what it is busy with, whether it did not send a key,
/// whether it ended, and which of the notices of the link are on its screen.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Snap {
    /// `connecting`, `connected`, `reconnecting`, `failed`, `closed`, or `absent` when the pane is not in the list.
    state: &'static str,
    writer: &'static str,
    phase: &'static str,
    not_sent: bool,
    /// The status the pane says its session ended with: the notice line that holds a pane that ended (`[holzWave] exited with
    /// status N. Press Enter to close.`) is on its screen. The pane itself goes when Enter is pressed, and only then is there an
    /// exit event.
    held: Option<u32>,
    exit: Option<Option<u32>>,
    reconnecting_notice: bool,
    unreachable_notices: usize,
    ended_notice: bool,
    refused_notice: bool,
}

/// The fixed sentence of a session that is not on the server any more, as the link says it.
fn ended_sentence() -> &'static str {
    HubError::Word(ErrorWord::NotFound).sentence()
}

impl Snap {
    /// The status the pane ended with, once it has ended: held on the screen, or gone.
    fn ended(&self) -> Option<u32> {
        self.held.or(self.exit.flatten())
    }

    /// Whether the pane has ended, with or without a readable status.
    fn has_ended(&self) -> bool {
        self.held.is_some() || self.exit.is_some()
    }
}

impl Desktop {
    fn snap(&self, pane: PaneId) -> Snap {
        let view = self.core.pane_connections().into_iter().find(|view| view.pane == pane);
        let (state, writer, phase, not_sent) = match &view {
            Some(view) => {
                let (writer, phase, not_sent) = view.remote.as_ref().map_or(("", "", false), |r| (r.writer, r.phase, r.not_sent));
                (view.state, writer, phase, not_sent)
            }
            None => ("absent", "", "", false),
        };
        Snap {
            state,
            writer,
            phase,
            not_sent,
            held: self.screens.find_last_row(pane, |row| row.split_once("exited with status ").and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())),
            exit: self.screens.exit(pane),
            reconnecting_notice: self.screens.rows_with(pane, NOTICE_RECONNECTING) > 0,
            unreachable_notices: self.screens.rows_with(pane, NOTICE_UNREACHABLE),
            ended_notice: self.screens.rows_with(pane, ended_sentence()) > 0,
            refused_notice: self.screens.rows_with(pane, Fault::Refused.sentence()) > 0,
        }
    }

    /// Watches the pane every 50 ms, says every change of what it shows (`STANDIN NOTE`), and returns the seconds since `since`
    /// at which `done` first holds, or `None` when `limit` seconds since `since` pass first.
    fn until(&self, pane: PaneId, since: Instant, limit: f64, label: &str, done: impl Fn(&Snap) -> bool) -> Option<f64> {
        let mut last: Option<Snap> = None;
        loop {
            let now = self.snap(pane);
            if last.as_ref() != Some(&now) {
                note(&format!(
                    "{label} +{:.1}s state={} writer={} phase={} not_sent={} held={:?} exit={:?} reconnecting_notice={} unreachable_notices={} ended_notice={}",
                    since.elapsed().as_secs_f64(),
                    now.state,
                    if now.writer.is_empty() { "-" } else { now.writer },
                    if now.phase.is_empty() { "-" } else { now.phase },
                    now.not_sent,
                    now.held,
                    now.exit,
                    now.reconnecting_notice,
                    now.unreachable_notices,
                    now.ended_notice
                ));
                last = Some(now.clone());
            }
            if done(&now) {
                return Some(since.elapsed().as_secs_f64());
            }
            if since.elapsed().as_secs_f64() >= limit {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Waits until `since` is `at` seconds old.
    fn wait_until(since: Instant, at: f64) {
        let left = at - since.elapsed().as_secs_f64();
        if left > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(left));
        }
    }

    /// Presses Enter.
    fn enter(&self, pane: PaneId) -> Result<(), String> {
        self.core.key(pane, DomKey { code: "Enter".into(), key: "Enter".into(), ..DomKey::default() })
    }

    /// Waits until the server answers the list of the person's sessions, and returns it.
    fn list_when_up(&self, within: Duration) -> Option<Vec<u32>> {
        let begun = Instant::now();
        loop {
            if let Ok(rows) = desktop::server_sessions(&self.core) {
                return Some(rows.iter().map(|row| row.id).collect());
            }
            if begun.elapsed() > within {
                return None;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The rows

/// One path through every layer: the person approves the code in Chromium, the desktop signs in through Caddy, opens a session,
/// types a line and reads back what the program answered, and signs out. A `ping` step first, so that the way to the script is
/// proved too.
#[test]
#[ignore = "needs the stand-in: run sh scripts/server-standin.sh drive <row>"]
fn tracer() {
    let stand = Stand::read();
    let at = stand.step("ping");
    assert!(at > 0, "the script's clock answered nothing");

    let desk = Desktop::new("tracer");
    if let Err(sentence) = desk.sign_in(&stand.url) {
        report("tracer", false, &format!("sign-in failed: {sentence}"));
        return;
    }
    let status = desktop::server_status(&desk.core);
    if status.state != "signed_in" || !status.remote_on {
        report("tracer", false, &format!("after the approval the link says '{}' and remote sessions are {}", status.state, if status.remote_on { "on" } else { "off" }));
        return;
    }
    let (pane, session) = match desk.new_session() {
        Ok(made) => made,
        Err(sentence) => {
            report("tracer", false, &format!("no session: {sentence}"));
            return;
        }
    };
    if let Err(sentence) = desk.type_line(pane, "echo standin-ok") {
        report("tracer", false, &format!("the line could not be typed: {sentence}"));
        return;
    }
    // The command line itself also holds the words; only the answer is a row of its own.
    if !desk.wait_line(pane, "standin-ok") {
        report("tracer", false, &format!("the program's answer did not come back; the screen says: {}", desk.screens.text(pane)));
        return;
    }
    let listed = desktop::server_sessions(&desk.core).map(|rows| rows.iter().any(|row| row.id == session)).unwrap_or(false);
    let out = desktop::server_sign_out(&desk.core);
    let signed_out = out.as_ref().is_ok_and(|view| view.state == "signed_out");
    let ok = listed && signed_out;
    report(
        "tracer",
        ok,
        &format!("session={session} answer=standin-ok listed={listed} signed_out={signed_out} frames={}", desk.screens.frames.load(Ordering::SeqCst)),
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// Row: a proxy that goes silent

/// What the guide says about a network that goes silent: the pane notices within about 20 seconds and says `Reconnecting…`; a cut
/// that ends within 30 seconds loses nothing the person typed and the pane writes again without `Take over`; a cut of 90 seconds
/// loses what was typed (`Not sent`), and the pane attaches again (the right to write was free after 30 seconds of silence).
/// The proxy is paused (its connections stay open and nothing is answered), as in the earlier round.
#[test]
#[ignore = "needs the stand-in: run sh scripts/server-standin.sh drive <row>"]
fn frozen_proxy() {
    const ROW: &str = "frozen-proxy";
    let stand = Stand::read();
    let mut v = Verdict::new();
    let desk = Desktop::new("frozen");
    if let Err(sentence) = desk.sign_in(&stand.url) {
        v.differs(format!("sign-in failed: {sentence}"));
        return v.finish(ROW);
    }
    let (pane, session) = match desk.new_session() {
        Ok(made) => made,
        Err(sentence) => {
            v.differs(format!("no session: {sentence}"));
            return v.finish(ROW);
        }
    };
    v.fact("session", session);
    if desk.type_line(pane, "echo fp-ready").is_err() || !desk.wait_line(pane, "fp-ready") {
        v.differs(format!("the pane did not write before the cut; the screen says: {}", desk.screens.text(pane)));
        return v.finish(ROW);
    }

    // ---- the short cut: the network is back before the 30 seconds of the keep are over
    stand.step("pause-proxy");
    let cut = Instant::now();
    let noticed = desk.until(pane, cut, 60.0, "short", |s| s.state == "reconnecting" || s.reconnecting_notice);
    v.fact("short_reconnecting_after", secs(noticed));
    match noticed {
        Some(at) if at <= NOTICED_WITHIN => {}
        Some(at) => v.differs(format!("the short cut was noticed after {at:.1}s, the guide says within about 20s")),
        None => v.differs("the short cut was not noticed within 60s"),
    }
    let typed_at = cut.elapsed().as_secs_f64();
    let state_at_typing = desk.snap(pane);
    if let Err(sentence) = desk.type_line(pane, "echo fp-short") {
        v.differs(format!("the line typed during the short cut could not be typed: {sentence}"));
    }
    v.fact("short_typed_at", format!("{typed_at:.1}s"));
    v.fact("short_state_at_typing", state_at_typing.state);
    Desktop::wait_until(cut, SHORT_CUT_UNTIL.max(typed_at + 2.0));
    stand.step("unpause-proxy");
    let ended_at = cut.elapsed().as_secs_f64();
    v.fact("short_cut_length", format!("{ended_at:.1}s"));
    let back = Instant::now();
    let connected = desk.until(pane, back, 90.0, "short-back", |s| s.state == "connected");
    v.fact("short_connected_after", secs(connected));
    let after = desk.snap(pane);
    v.fact("short_writer_when_back", if after.writer.is_empty() { "-" } else { after.writer });
    v.fact("short_not_sent_when_back", after.not_sent);
    if connected.is_none() {
        v.differs("after the short cut the pane did not connect again within 90s");
    } else if after.writer != "writing" {
        v.differs(format!("after the short cut the pane says {} and a Take over would be needed (the guide: it writes again without it)", after.writer));
    }
    let arrived = desk.wait_line(pane, "fp-short");
    std::thread::sleep(Duration::from_secs(3));
    let arrivals = desk.screens.count_lines(pane, "fp-short");
    v.fact("short_line_arrivals", arrivals);
    if !arrived || arrivals != 1 {
        v.differs(format!("the line typed during the short cut arrived {arrivals} times, not once; the screen says: {}", desk.screens.text(pane)));
    }

    // ---- the long cut: 90 seconds, longer than every bound the guide names
    stand.step("pause-proxy");
    let cut = Instant::now();
    let noticed = desk.until(pane, cut, 60.0, "long", |s| s.state == "reconnecting" || s.reconnecting_notice);
    v.fact("long_reconnecting_after", secs(noticed));
    if !matches!(noticed, Some(at) if at <= NOTICED_WITHIN) {
        v.differs(format!("the long cut was noticed after {}, the guide says within about 20s", secs(noticed)));
    }
    v.fact("long_typed_at", format!("{:.1}s", cut.elapsed().as_secs_f64()));
    if let Err(sentence) = desk.type_line(pane, "echo fp-long") {
        v.differs(format!("the line typed during the long cut could not be typed: {sentence}"));
    }
    let failed = desk.until(pane, cut, LONG_CUT - 2.0, "long", |s| s.state == "failed" || s.unreachable_notices > 0);
    v.fact("long_unreachable_after", secs(failed));
    Desktop::wait_until(cut, LONG_CUT);
    stand.step("unpause-proxy");
    v.fact("long_cut_length", format!("{:.1}s", cut.elapsed().as_secs_f64()));
    let back = Instant::now();
    let mut enter_needed = false;
    let mut connected = desk.until(pane, back, 45.0, "long-back", |s| s.state == "connected");
    if connected.is_none() {
        // The tries ran out during the cut: the pane says so and waits for Enter.
        enter_needed = true;
        if let Err(sentence) = desk.enter(pane) {
            v.differs(format!("Enter could not be pressed: {sentence}"));
        }
        connected = desk.until(pane, back, 90.0, "long-enter", |s| s.state == "connected");
    }
    v.fact("long_enter_needed", enter_needed);
    v.fact("long_connected_after", secs(connected));
    if connected.is_none() {
        v.differs("after the long cut the pane did not attach again, with or without Enter");
        return v.finish(ROW);
    }
    std::thread::sleep(Duration::from_secs(5));
    let after = desk.snap(pane);
    let long_arrivals = desk.screens.count_lines(pane, "fp-long");
    v.fact("long_writer_when_back", if after.writer.is_empty() { "-" } else { after.writer });
    v.fact("long_not_sent", after.not_sent);
    v.fact("long_line_arrivals", long_arrivals);
    v.fact("long_unreachable_notices", after.unreachable_notices);
    if long_arrivals != 0 {
        v.differs(format!("the line typed 20s into a 90s cut arrived {long_arrivals} times (the guide: what is older than 30s is not sent)"));
    }
    if !after.not_sent {
        v.differs("after the long cut the header does not say Not sent although a typed line was dropped");
    }
    if after.writer == "writing" {
        v.differs("after a 90s cut the pane writes (the guide: the right was free after 30s of silence)");
    }
    // Whatever the label, the person can go on: take the right if it is not ours, and the next line arrives.
    if after.writer != "writing"
        && let Err(sentence) = desktop::pane_takeover(&desk.core, pane)
    {
        v.differs(format!("Take over could not be asked for: {sentence}"));
    }
    let took = desk.until(pane, Instant::now(), 20.0, "long-takeover", |s| s.writer == "writing");
    v.fact("long_writing_after_takeover", secs(took));
    if desk.type_line(pane, "echo fp-after").is_err() || !desk.wait_line(pane, "fp-after") {
        v.differs("after the long cut and Take over the next line did not arrive");
    }
    let still = desk.snap(pane);
    v.fact("long_not_sent_after_next_write", still.not_sent);
    let _ = desktop::server_sign_out(&desk.core);
    v.finish(ROW);
}

// ---------------------------------------------------------------------------------------------------------------------
// Row: a server that is gone behind the proxy

/// The proxy answers 502 (the server is stopped), 503 or 504 (a proxy that answers for a server that is not there): the pane says
/// `Reconnecting…` and then `Server unreachable. Press Enter to try again.` once, never the refusal and never the end with status
/// 255; and the start of a sign-in says unreachable for those three and the too-many sentence for 429.
#[test]
#[ignore = "needs the stand-in: run sh scripts/server-standin.sh drive <row>"]
fn server_gone() {
    const ROW: &str = "server-gone";
    let stand = Stand::read();
    let mut v = Verdict::new();
    let desk = Desktop::new("gone");
    if let Err(sentence) = desk.sign_in(&stand.url) {
        v.differs(format!("sign-in failed: {sentence}"));
        return v.finish(ROW);
    }
    // 502 is what the proxy answers when it cannot reach the server; 503 and 504 are what a proxy answers for a server that
    // does not answer. Caddy is told to answer them, and the server is stopped so that the open connection ends.
    for (status, before, after) in [("502", &[][..], &["start-server"][..]), ("503", &["answer 503"][..], &["start-server", "answer off"][..]), ("504", &["answer 504"][..], &["start-server", "answer off"][..])] {
        let made = if status == "502" { Some(()) } else { desk.list_when_up(Duration::from_secs(90)).map(|_| ()) };
        if made.is_none() {
            v.differs(format!("{status}: the server did not answer before the case"));
            break;
        }
        let (pane, session) = match desk.new_session() {
            Ok(made) => made,
            Err(sentence) => {
                v.differs(format!("{status}: no session: {sentence}"));
                break;
            }
        };
        let line = format!("echo sg-{status}");
        if desk.type_line(pane, &line).is_err() || !desk.wait_line(pane, &format!("sg-{status}")) {
            v.differs(format!("{status}: the pane did not write before the case"));
            break;
        }
        for step in before {
            stand.step(step);
        }
        stand.step("stop-server");
        let gone = Instant::now();
        let reconnecting = desk.until(pane, gone, 120.0, status, |s| s.state == "reconnecting" || s.reconnecting_notice);
        let unreachable = desk.until(pane, gone, 300.0, status, |s| s.state == "failed" || s.unreachable_notices > 0);
        v.fact(&format!("s{status}_reconnecting_after"), secs(reconnecting));
        v.fact(&format!("s{status}_unreachable_after"), secs(unreachable));
        if reconnecting.is_none() {
            v.differs(format!("{status}: the pane never said Reconnecting…"));
        }
        let snap = desk.snap(pane);
        v.fact(&format!("s{status}_state"), snap.state);
        v.fact(&format!("s{status}_unreachable_notices"), snap.unreachable_notices);
        v.fact(&format!("s{status}_refused_notice"), snap.refused_notice);
        v.fact(&format!("s{status}_ended"), format!("{:?}", snap.ended()));
        if unreachable.is_none() || snap.unreachable_notices != 1 {
            v.differs(format!("{status}: the unreachable sentence is on the screen {} times, not once", snap.unreachable_notices));
        }
        if snap.refused_notice {
            v.differs(format!("{status}: the pane says the refusal sentence"));
        }
        if snap.has_ended() || snap.state == "closed" {
            v.differs(format!("{status}: the pane ended ({:?}) instead of waiting for Enter", snap.ended()));
        }
        // Enter while the server is still gone: the try fails again and the sentence is not written again.
        let _ = desk.enter(pane);
        std::thread::sleep(Duration::from_secs(2));
        let again = desk.until(pane, Instant::now(), 120.0, status, |s| s.state == "failed");
        let after_enter = desk.snap(pane);
        v.fact(&format!("s{status}_notices_after_enter"), after_enter.unreachable_notices);
        if again.is_none() || after_enter.unreachable_notices != 1 {
            v.differs(format!("{status}: after Enter the pane says state {} and the sentence {} times", after_enter.state, after_enter.unreachable_notices));
        }
        // The server comes back. The sessions ended with it (the guide: a stop ends every session), so the pane that Enter tries
        // again says that and ends; the person's next session works.
        for step in after {
            stand.step(step);
        }
        let up = desk.list_when_up(Duration::from_secs(120));
        v.fact(&format!("s{status}_server_back"), up.is_some());
        let retried = Instant::now();
        let _ = desk.enter(pane);
        let ended = desk.until(pane, retried, 90.0, status, |s| s.has_ended() || (s.state == "connected" && s.writer == "writing"));
        let last = desk.snap(pane);
        let outcome = match (last.ended(), last.state) {
            (Some(255), _) if last.ended_notice => "ended-with-sentence-255",
            (Some(_), _) | (None, "closed") => {
                v.differs(format!("{status}: after the server came back the pane ended with {:?} and ended-sentence {}", last.ended(), last.ended_notice));
                "ended-other"
            }
            (None, "connected") => "attached-again",
            _ => "still-waiting",
        };
        v.fact(&format!("s{status}_enter_after_start"), outcome);
        v.fact(&format!("s{status}_enter_answered_after"), secs(ended));
        if ended.is_none() {
            v.differs(format!("{status}: Enter after the server came back did not end or attach the pane within 90s"));
        }
        v.fact(&format!("s{status}_old_session"), session);
    }

    // The sign-in start, through a proxy that answers every request with the status (429: the start only).
    let start = Desktop::new("gone-start");
    for (status, wanted) in [
        ("502", Fault::Unreachable.sentence().to_owned()),
        ("503", Fault::Unreachable.sentence().to_owned()),
        ("504", Fault::Unreachable.sentence().to_owned()),
        ("429", SignInError::TooMany.sentence()),
    ] {
        stand.step(&format!("answer {status}"));
        let said = match desktop::server_sign_in_start(&start.core, stand.url.clone()) {
            Ok(_) => "a code".to_owned(),
            Err(sentence) => sentence,
        };
        v.fact(&format!("start_{status}"), if said == wanted { "the-expected-sentence" } else { "OTHER" });
        if said != wanted {
            v.differs(format!("{status}: the start of a sign-in says '{said}', not '{wanted}'"));
        }
    }
    stand.step("answer off");
    match desktop::server_sign_in_start(&start.core, stand.url.clone()) {
        Ok(_) => {
            v.fact("start_after_off", "a-code");
            let _ = desktop::server_sign_in_cancel(&start.core);
        }
        Err(sentence) => v.differs(format!("with the proxy back, the start of a sign-in says '{sentence}'")),
    }
    let _ = desktop::server_sign_out(&desk.core);
    v.finish(ROW);
}

// ---------------------------------------------------------------------------------------------------------------------
// Row: a restart under load

/// The text of a line of the watching tab: `watch: <ms> ms state=<"words"|-> writer=<word>` as the people helper prints it.
fn tab_line(line: &str) -> Option<(i64, String)> {
    let rest = line.strip_prefix("watch: ")?;
    let (ms, rest) = rest.split_once(" ms state=")?;
    let (state, _) = rest.rsplit_once(" writer=")?;
    Some((ms.parse().ok()?, state.trim_matches('"').to_owned()))
}

/// Two desktops (one writes, one watches) and a browser tab (watches) on one session that prints a line every 0.2 seconds, and the
/// container is restarted: both desktops say `Reconnecting…` and then that the session is not on the server any more, with status
/// 255, no pane turns into a local shell, the lists are empty, the tab says `Session ended` without a reload, and the next session
/// has a number above every old one.
#[test]
#[ignore = "needs the stand-in: run sh scripts/server-standin.sh drive <row>"]
fn restart_under_load() {
    const ROW: &str = "restart-under-load";
    let stand = Stand::read();
    let mut v = Verdict::new();
    let a = Desktop::new("load-a");
    let b = Desktop::new("load-b");
    for (name, desk) in [("a", &a), ("b", &b)] {
        if let Err(sentence) = desk.sign_in(&stand.url) {
            v.differs(format!("sign-in of desktop {name} failed: {sentence}"));
            return v.finish(ROW);
        }
    }
    let (pane_a, session) = match a.new_session() {
        Ok(made) => made,
        Err(sentence) => {
            v.differs(format!("no session: {sentence}"));
            return v.finish(ROW);
        }
    };
    v.fact("session", session);
    // A line every 0.2 seconds, until the session ends.
    if a.type_line(pane_a, "i=0; while true; do echo tick-$i; i=$((i+1)); sleep 0.2; done").is_err() {
        v.differs("the loop could not be typed");
        return v.finish(ROW);
    }
    let ticking = |desk: &Desktop, pane: PaneId| {
        let begun = Instant::now();
        while begun.elapsed() < ECHO_WITHIN {
            if desk.screens.find_row(pane, |row| row.strip_prefix("tick-").filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).map(|_| ())).is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    };
    if !ticking(&a, pane_a) {
        v.differs(format!("the session printed no line on the writer: {}", a.screens.text(pane_a)));
        return v.finish(ROW);
    }
    // The second desktop watches the same session.
    let pane_b = match desktop::server_session_open(&b.core, WINDOW, session).and_then(|view| b.core.start_pane(view.focus, 80, 24, 8, 16).map(|()| view.focus)) {
        Ok(pane) => pane,
        Err(sentence) => {
            v.differs(format!("the second desktop could not show the session: {sentence}"));
            return v.finish(ROW);
        }
    };
    let watching = b.until(pane_b, Instant::now(), 30.0, "b-attach", |s| s.writer == "watching");
    if watching.is_none() || !ticking(&b, pane_b) {
        v.differs("the second desktop did not watch the session and see its lines");
        return v.finish(ROW);
    }
    v.fact("writer", "desktop-a");
    v.fact("watcher", "desktop-b+tab");
    let before = a.list_when_up(Duration::from_secs(10)).unwrap_or_default();
    let old_max = before.iter().copied().max().unwrap_or(session);
    v.fact("sessions_before", before.len());
    stand.step_detail(&format!("watch-start {session}"));

    let (restart_ms, _) = stand.step_detail("restart-server");
    let restarted = Instant::now();
    for (name, desk, pane) in [("a", &a, pane_a), ("b", &b, pane_b)] {
        let reconnecting = desk.until(pane, restarted, 120.0, &format!("restart-{name}"), |s| s.state == "reconnecting" || s.reconnecting_notice || s.has_ended());
        let saw_reconnecting = desk.snap(pane).reconnecting_notice;
        let ended = desk.until(pane, restarted, 180.0, &format!("restart-{name}"), |s| s.has_ended());
        let last = desk.snap(pane);
        v.fact(&format!("{name}_reconnecting_after"), secs(reconnecting));
        v.fact(&format!("{name}_ended_after"), secs(ended));
        v.fact(&format!("{name}_ended_with_status"), format!("{:?}", last.ended()));
        v.fact(&format!("{name}_reconnecting_notice"), saw_reconnecting);
        v.fact(&format!("{name}_ended_sentence"), last.ended_notice);
        let shell = desk.screens.prompt_after(pane, ended_sentence());
        v.fact(&format!("{name}_prompt_after_the_sentence"), shell);
        if last.ended() != Some(255) {
            v.differs(format!("desktop {name}: the pane ended with {:?}, not with status 255", last.ended()));
        }
        if !last.ended_notice {
            v.differs(format!("desktop {name}: the pane does not say '{}'; the screen says: {}", ended_sentence(), desk.screens.text(pane)));
        }
        if shell {
            v.differs(format!("desktop {name}: a shell prompt follows the sentence (a local shell?)"));
        }
        if reconnecting.is_none() {
            v.differs(format!("desktop {name}: the pane never said Reconnecting…"));
        }
    }
    for (name, desk) in [("a", &a), ("b", &b)] {
        match desk.list_when_up(Duration::from_secs(120)) {
            Some(list) => {
                v.fact(&format!("{name}_list_after"), list.len());
                if !list.is_empty() {
                    v.differs(format!("desktop {name}: the list holds {} sessions after the restart", list.len()));
                }
            }
            None => v.differs(format!("desktop {name}: the list could not be read within 120s of the restart")),
        }
    }
    // The tab: its own lines, never a reload.
    stand.step("watch-result");
    let log = fs::read_to_string(stand.control.join("watch.log")).unwrap_or_default();
    let lines: Vec<(i64, String)> = log.lines().filter_map(tab_line).collect();
    let states: Vec<String> = lines.iter().fold(Vec::new(), |mut seen, (_, state)| {
        if seen.last() != Some(state) {
            seen.push(state.clone());
        }
        seen
    });
    v.fact("tab_states", states.join(">"));
    match lines.iter().find(|(_, state)| state.starts_with("Session ended")) {
        Some((ms, _)) => {
            let after = i128::from(*ms) - i128::from(restart_ms);
            v.fact("tab_session_ended_after", format!("{:.1}s", after as f64 / 1000.0));
        }
        None => v.differs(format!("the tab never said Session ended; its lines: {}", log.lines().filter(|l| l.starts_with("watch:")).take(12).collect::<Vec<_>>().join(" | "))),
    }
    // The next session: a number above every old one.
    match a.new_session() {
        Ok((_, fresh)) => {
            v.fact("new_session", fresh);
            v.fact("highest_old_session", old_max);
            if fresh <= old_max {
                v.differs(format!("the new session has the number {fresh}, not above {old_max}"));
            }
        }
        Err(sentence) => v.differs(format!("no new session after the restart: {sentence}")),
    }
    let _ = desktop::server_sign_out(&a.core);
    let _ = desktop::server_sign_out(&b.core);
    v.finish(ROW);
}

// ---------------------------------------------------------------------------------------------------------------------
// Row: what this phase changed, through the proxy

/// A line typed at once, while the pane still says `Attaching…`, arrives once; a second sign-in from one data directory leaves one
/// device; the shell names its person (the user id has a name, not a placeholder).
#[test]
#[ignore = "needs the stand-in: run sh scripts/server-standin.sh drive <row>"]
fn phase_checks() {
    const ROW: &str = "phase-checks";
    let stand = Stand::read();
    let mut v = Verdict::new();
    let count = || -> usize {
        let (_, detail) = stand.step_detail("count-devices");
        detail.trim().parse().unwrap_or_else(|_| panic!("the count of devices is '{detail}'"))
    };
    let desk = Desktop::new("phase");
    let n0 = count();
    if let Err(sentence) = desk.sign_in(&stand.url) {
        v.differs(format!("sign-in failed: {sentence}"));
        return v.finish(ROW);
    }
    let n1 = count();
    v.fact("devices_before", n0);
    v.fact("devices_after_first_sign_in", n1);
    if n1 != n0 + 1 {
        v.differs(format!("the first sign-in changed the number of devices from {n0} to {n1}, not by one"));
    }

    // The shell names its person.
    let (pane, session) = match desk.new_session() {
        Ok(made) => made,
        Err(sentence) => {
            v.differs(format!("no session: {sentence}"));
            return v.finish(ROW);
        }
    };
    v.fact("session", session);
    if desk.type_line(pane, "whoami").is_err() {
        v.differs("whoami could not be typed");
        return v.finish(ROW);
    }
    let begun = Instant::now();
    let mut named = None;
    while begun.elapsed() < ECHO_WITHIN && named.is_none() {
        named = desk.screens.find_row(pane, |row| (row.len() > 1 && row.starts_with('u') && row[1..].chars().all(|c| c.is_ascii_digit())).then(|| row.to_owned()));
        std::thread::sleep(Duration::from_millis(100));
    }
    let prompt = desk.screens.find_last_row(pane, |row| (row.ends_with('$') && row.contains('@')).then(|| row.to_owned()));
    let placeholder = desk.screens.rows_with(pane, "I have no name!") > 0;
    v.fact("whoami", named.clone().unwrap_or_else(|| "nothing".to_owned()));
    v.fact("prompt", prompt.clone().unwrap_or_else(|| "none".to_owned()));
    v.fact("placeholder_in_the_shell", placeholder);
    match (&named, &prompt) {
        (Some(name), Some(prompt)) if prompt.starts_with(&format!("{name}@")) && !placeholder => {}
        _ => v.differs(format!("whoami and the prompt do not name the same person; the screen says: {}", desk.screens.text(pane))),
    }

    // A line typed at once, while the pane still says Attaching…. The attach is answered within a few milliseconds, so the row
    // tries again with a new session until a line was typed with the pane attaching before and after it.
    let mut exercised = 0;
    for trial in 1..=6 {
        let made = desktop::server_session_new(&desk.core, WINDOW).and_then(|view| desk.core.start_pane(view.focus, 80, 24, 8, 16).map(|()| view.focus));
        let pane = match made {
            Ok(pane) => pane,
            Err(sentence) => {
                v.differs(format!("trial {trial}: no session: {sentence}"));
                break;
            }
        };
        let before = desk.snap(pane);
        let marker = format!("ph-first-{trial}");
        let typed = desk.type_line(pane, &format!("echo {marker}"));
        let during = desk.snap(pane);
        if let Err(sentence) = typed {
            v.differs(format!("trial {trial}: the line could not be typed: {sentence}"));
            break;
        }
        let attaching = before.phase == "attaching" && during.phase == "attaching";
        let arrived = desk.wait_line(pane, &marker);
        std::thread::sleep(Duration::from_secs(2));
        let arrivals = desk.screens.count_lines(pane, &marker);
        note(&format!("first-attach trial {trial}: attaching_before={} attaching_after_typing={} arrivals={arrivals}", before.phase == "attaching", during.phase == "attaching"));
        if arrivals > 1 || (attaching && !arrived) {
            v.differs(format!("trial {trial}: the line typed while attaching arrived {arrivals} times"));
        }
        if attaching {
            exercised += 1;
            v.fact("first_attach_line_arrivals", arrivals);
            break;
        }
    }
    v.fact("first_attach_trials_with_the_pane_attaching", exercised);
    if exercised == 0 {
        v.differs("the pane had attached in every one of 6 tries before the line was typed: the first-attach keep was not exercised");
    }

    // A second sign-in from the same data directory: the app confirms it, and the earlier device of this installation goes.
    if let Err(sentence) = desk.sign_in(&stand.url) {
        v.differs(format!("the second sign-in failed: {sentence}"));
        return v.finish(ROW);
    }
    let mut samples = Vec::new();
    for _ in 0..5 {
        let n = count();
        samples.push(n.to_string());
        if n == n1 {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    let n2: usize = samples.last().and_then(|n| n.parse().ok()).unwrap_or(0);
    v.fact("devices_after_second_sign_in", samples.join(">"));
    if n2 != n1 {
        v.differs(format!("after the second sign-in from one data directory the person has {n2} devices, not {n1}"));
    }
    // The replaced device's token is gone and the new one works: a session on the new sign-in writes.
    match desk.new_session() {
        Ok((pane, _)) => {
            if desk.type_line(pane, "echo ph-second").is_err() || !desk.wait_line(pane, "ph-second") {
                v.differs("after the second sign-in a new session did not write");
            }
        }
        Err(sentence) => v.differs(format!("after the second sign-in no session could be made: {sentence}")),
    }
    let _ = desktop::server_sign_out(&desk.core);
    let n3 = count();
    v.fact("devices_after_sign_out", n3);
    if n3 != n0 {
        v.differs(format!("after the sign-out the person has {n3} devices, not the {n0} it had before"));
    }
    v.finish(ROW);
}
