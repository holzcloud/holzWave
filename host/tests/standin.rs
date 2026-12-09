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
        assert!(name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == ' '), "a step name is lower case words");
        let answer = self.control.join("answer");
        let _ = fs::remove_file(&answer);
        println!("STANDIN STEP {name}");
        let started = Instant::now();
        loop {
            if let Ok(text) = fs::read_to_string(&answer) {
                let mut words = text.split_whitespace();
                match (words.next(), words.next().and_then(|ms| ms.parse::<u64>().ok())) {
                    (Some("ok"), Some(at)) => return at,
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

// ---------------------------------------------------------------------------------------------------------------------
// The screen of a pane, as the frames the core sends say

/// A sink that keeps the text of every pane's screen, row by row. Nothing else of what the core sends is kept.
#[derive(Default)]
struct Screens {
    rows: Mutex<HashMap<u64, Vec<String>>>,
    frames: AtomicUsize,
}

impl Screens {
    /// Whether some row of the pane's screen is exactly `text` (blanks at the end of a row do not count).
    fn has_line(&self, pane: PaneId, text: &str) -> bool {
        let rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        rows.get(&pane).is_some_and(|lines| lines.iter().any(|line| line.trim_end() == text))
    }

    /// The rows of the pane, for a message that says what was on the screen instead.
    fn text(&self, pane: PaneId) -> String {
        let rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        rows.get(&pane).map(|lines| lines.iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("|")).unwrap_or_default()
    }
}

impl Sink for Screens {
    fn send(&self, _target: Target, out: Out) {
        let Out::Frame(frame) = out else { return };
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
