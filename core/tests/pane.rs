// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The pane actor, headless: a real shell on a real PTY, a real engine and a sink that records what the shell would
//! have received. No Tauri, no window.
//!
//! Every wait is bounded and every pane is closed at the end of its test (and by the handle's `Drop` when an
//! assertion fails first), so no child outlives the test binary.
#![cfg(feature = "ghostty")]
// These tests start `/bin/sh`, `/bin/bash` or `/bin/cat`, which a Windows host does not have. Plan 04's
// `core/tests/conpty.rs` is their Windows counterpart.
#![cfg(unix)]

mod common;

use std::process::Command;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use common::{scratch_dir, wait_until};
use holzwave_core::engine::{
    CopyOp, CopyState, DomKey, EngineEvent, EngineTheme, KeyEvent, Mods, PasteOutcome, Screen, SearchOp, SearchState, SelectMode,
    SelectOp, TerminalEngine, Update,
};
use holzwave_core::conn::{Link, NullLink};
use holzwave_core::pane::{
    EditAction, MIN_TAP_QUEUE_BYTES, PaneEvent, PaneHandle, PaneSink, PaneSpec, REPLY_BACKLOG, RemoteAttach,
    RemoteTarget, TITLE_GAP, TapMsg,
};
use holzwave_core::textread::TextRegion;
use holzwave_core::queue::OUTPUT_LIMIT;
use holzwave_core::wire::{FrameMsg, RowMsg};
use holzwave_core::Color;

const WAIT: Duration = Duration::from_secs(5);

/// One event with the moment it reached the sink and the thread that ran the sink.
type Logged = (Instant, ThreadId, PaneEvent);

/// Collects everything a pane sends to its sink.
#[derive(Clone, Default)]
struct Probe {
    log: Arc<Mutex<Vec<Logged>>>,
}

impl Probe {
    fn sink(&self) -> impl FnMut(PaneEvent) + Send + 'static {
        let log = self.log.clone();
        move |event| log.lock().unwrap().push((Instant::now(), thread::current().id(), event))
    }

    fn logged(&self) -> Vec<Logged> {
        self.log.lock().unwrap().clone()
    }

    fn events(&self) -> Vec<PaneEvent> {
        self.logged().into_iter().map(|(_, _, e)| e).collect()
    }

    fn frames(&self) -> Vec<FrameMsg> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                PaneEvent::Frame(f) => Some(f),
                _ => None,
            })
            .collect()
    }

    /// Whether any frame carried a changed row with this text.
    fn has_text(&self, needle: &str) -> bool {
        self.frames().iter().any(|f| f.changed.iter().any(|r| row_text(r).contains(needle)))
    }

    fn exits(&self) -> Vec<Option<u32>> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                PaneEvent::Exited { code } => Some(code),
                _ => None,
            })
            .collect()
    }

    fn failures(&self) -> Vec<String> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                PaneEvent::Failed(m) => Some(m),
                _ => None,
            })
            .collect()
    }
}

/// The text of a wire row: one code point per cell, the spacer marker left out.
fn row_text(row: &RowMsg) -> String {
    row.runs.iter().flat_map(|run| run.0.chars()).filter(|c| *c != '\0').collect()
}

/// The facts of a plain key press.
fn key(code: &str, key: &str) -> DomKey {
    DomKey { code: code.into(), key: key.into(), mods: Mods::NONE, ..DomKey::default() }
}

fn spec_sh(script: &str) -> PaneSpec {
    PaneSpec::new("/bin/sh", 80, 24).args(["-c", script])
}

fn spawn(spec: PaneSpec, probe: &Probe) -> PaneHandle {
    PaneHandle::spawn_ghostty(1, spec, probe.sink()).expect("the pane starts")
}

/// Whether a process with this id still exists. A zombie counts, which is why this proves the child was reaped.
fn process_exists(pid: u32) -> bool {
    Command::new("/bin/sh")
        .args(["-c", "kill -0 \"$1\" 2>/dev/null", "sh", &pid.to_string()])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[test]
fn the_output_of_a_real_shell_becomes_a_frame_event_with_its_text() {
    let probe = Probe::default();
    let pane = spawn(spec_sh("printf hello; sleep 3"), &probe);
    assert!(pane.pid().is_some(), "spawn reports the pid of the shell");

    assert!(
        wait_until(WAIT, || probe.has_text("hello")),
        "no frame with the text arrived: {:?}",
        probe.events()
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_notice_is_the_first_output_of_the_pane_and_never_reaches_the_shell() {
    let probe = Probe::default();
    let notice = "holzWave: the shell setting \"/nope\" was not found; /bin/sh is used instead";
    let spec = PaneSpec { notice: Some(format!("{notice}\x1b[2J")), ..spec_sh("printf shell-output; sleep 3") };
    let pane = spawn(spec, &probe);

    assert!(wait_until(WAIT, || probe.has_text("shell-output")), "{:?}", probe.events());
    let rows = |needle: &str| {
        probe
            .frames()
            .iter()
            .flat_map(|f| f.changed.iter().map(|r| (f.seq, r.y, row_text(r))))
            .filter(|(_, _, text)| text.contains(needle))
            .collect::<Vec<_>>()
    };
    assert!(!rows("was not found").is_empty(), "the notice is on the screen: {:?}", probe.events());
    // The escape sequence was made harmless: it is text, so the screen was not cleared.
    assert!(rows("shell-output").iter().all(|(_, y, _)| *y >= 1), "the shell prints below the notice");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn the_notice_of_the_spec_is_drawn_in_the_warn_colour_and_the_shell_output_is_not() {
    let probe = Probe::default();
    let spec = PaneSpec { notice: Some("holzWave: this pane runs inside the Flatpak sandbox.".into()), ..spec_sh("printf shell-output; sleep 3") };
    let pane = spawn(spec, &probe);

    assert!(wait_until(WAIT, || probe.has_text("shell-output")), "{:?}", probe.events());
    // The colour of the run that holds `needle` in the last frame that has it.
    let fg_of = |needle: &str| {
        probe
            .frames()
            .iter()
            .flat_map(|f| f.changed.iter())
            .flat_map(|r| r.runs.iter())
            .filter(|run| run.0.contains(needle))
            .map(|run| run.2)
            .next_back()
    };
    let notice = fg_of("Flatpak sandbox").expect("the notice is on the screen");
    let shell = fg_of("shell-output").expect("the shell output is on the screen");
    assert_ne!(notice, shell, "the notice has its own colour and the colour ends before the shell's output");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn the_pane_shows_a_notice_line_that_never_reaches_the_shell() {
    let probe = Probe::default();
    // The shell reads one line and prints it: whatever the pane wrongly gave the shell would be in that line.
    let pane = spawn(spec_sh("read x; printf \"got:%s\" \"$x\"; sleep 3"), &probe);
    pane.notice("wsh 1.2.3 was installed on Host\x1b[2J\x07\r\nnext").expect("the notice is accepted");
    assert!(wait_until(WAIT, || probe.has_text("was installed on Host")), "{:?}", probe.events());
    // The control characters became spaces: the screen was not cleared and the text stays on one line.
    assert!(probe.has_text("next"));
    let line = probe.frames().iter().flat_map(|f| f.changed.iter().map(row_text)).find(|t| t.contains("was installed on Host")).unwrap();
    assert!(line.contains("[2J") && line.contains("next"), "the sequence is text on one line: {line:?}");
    pane.text("q\n".into()).expect("the shell is still there");
    assert!(wait_until(WAIT, || probe.has_text("got:q")), "{:?}", probe.events());
    assert!(!probe.has_text("got:wsh"), "the notice is not shell input");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn committed_text_reaches_the_shell_whatever_its_length() {
    let probe = Probe::default();
    let pane = spawn(PaneSpec::new("/bin/cat", 80, 24), &probe);
    // An IME commit or a dead-key result is whole text as input, not a paste. The encoder's first buffer is small: text of
    // more than 16 bytes, and text in a script that takes three bytes a character, must not be dropped.
    let texts = ["hello world", "ab cd ef gh ij kl", "printf 'Z=[%s]\\n' 99", "日本語のテキストを入力します", &"x".repeat(300)];
    for (n, text) in texts.iter().enumerate() {
        pane.text((*text).into()).expect("the text is accepted");
        pane.key(key("Enter", "Enter")).expect("Enter");
        let wanted: String = text.chars().take(70).collect();
        assert!(wait_until(WAIT, || probe.has_text(&wanted)), "text {n} ({} bytes) came back as echo: {:?}", text.len(), probe.events());
    }
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_notice_is_bounded() {
    let probe = Probe::default();
    let pane = spawn(spec_sh("sleep 3"), &probe);
    pane.notice(&"a".repeat(5000)).unwrap();
    assert!(wait_until(WAIT, || probe.has_text("aaaa")), "{:?}", probe.events());
    thread::sleep(Duration::from_millis(100));
    // 512 bytes at most, on rows of 80 columns: no more than seven rows hold any of it.
    let shown: usize = probe.frames().iter().flat_map(|f| f.changed.iter().map(row_text)).map(|t| t.matches('a').count()).max().unwrap_or(0);
    assert!(shown <= 80, "a row holds at most one line's width: {shown}");
    let rows = probe.frames().iter().flat_map(|f| f.changed.iter()).filter(|r| row_text(r).contains('a')).map(|r| r.y).collect::<std::collections::BTreeSet<_>>();
    assert!(rows.len() <= 7, "512 characters take at most seven rows of 80: {rows:?}");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_key_becomes_echoed_output() {
    let probe = Probe::default();
    let pane = spawn(PaneSpec::new("/bin/cat", 80, 24), &probe);

    pane.key(key("KeyX", "x")).expect("the key is accepted");

    assert!(wait_until(WAIT, || probe.has_text("x")), "the tty echo never arrived: {:?}", probe.events());
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn close_ends_a_sighup_ignoring_shell_with_exactly_one_exited_event() {
    let probe = Probe::default();
    let pane = spawn(spec_sh("trap '' HUP; echo ready; exec sleep 1000"), &probe);
    let pid = pane.pid().expect("pid");
    assert!(wait_until(WAIT, || probe.has_text("ready")), "the trap is not installed yet");
    assert!(process_exists(pid));

    pane.close();

    assert!(
        wait_until(Duration::from_secs(3), || !probe.exits().is_empty()),
        "no Exited within 3 seconds: {:?}",
        probe.events()
    );
    assert!(!process_exists(pid), "pid {pid} still exists after Exited: not ended or not reaped");
    // Nothing follows: not a second Exited, not another frame.
    let count = probe.events().len();
    thread::sleep(Duration::from_millis(400));
    assert_eq!(probe.exits().len(), 1, "exactly one Exited: {:?}", probe.events());
    assert_eq!(probe.events().len(), count, "an event arrived after Exited");
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_shell_that_exits_by_itself_reports_its_code_and_then_goes_silent() {
    let probe = Probe::default();
    let pane = spawn(spec_sh("exit 3"), &probe);

    assert!(wait_until(WAIT, || !probe.exits().is_empty()), "no Exited: {:?}", probe.events());
    assert_eq!(probe.exits(), vec![Some(3)]);
    let count = probe.events().len();
    thread::sleep(Duration::from_millis(400));
    assert_eq!(probe.events().len(), count, "an event arrived after Exited");
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn output_written_right_before_the_shell_exits_is_in_a_frame_that_precedes_exited() {
    // Running it a few times: the order is what is under test, and a race would show up as a missing frame.
    for round in 0..5 {
        let probe = Probe::default();
        let pane = spawn(spec_sh("printf done"), &probe);

        assert!(wait_until(WAIT, || !probe.exits().is_empty()), "round {round}: no Exited: {:?}", probe.events());
        let events = probe.events();
        let exited = events.iter().position(|e| matches!(e, PaneEvent::Exited { .. })).unwrap();
        let framed = events.iter().position(|e| match e {
            PaneEvent::Frame(f) => f.changed.iter().any(|r| row_text(r).contains("done")),
            _ => false,
        });
        match framed {
            Some(i) => assert!(i < exited, "round {round}: the frame came after Exited: {events:?}"),
            None => panic!("round {round}: the last output never reached a frame: {events:?}"),
        }
        assert!(pane.join(Duration::from_secs(3)));
    }
}

// ---- exit poll ---------------------------------------------------------------------------------------------------
//
// The case the poll exists for, a shell that ended while its output did not, cannot be made with a real Unix child:
// when the shell, the controlling process of its PTY, exits, the kernel hangs the PTY up and the reader sees the end
// whatever else holds the slave (tried on macOS with a surviving and with a `setsid` child). Those tests are unit
// tests in `core/src/pane.rs`, with the end of the output held back. What stays here is what a real shell proves.

/// The pane asks the child every 20 ms whether it has exited (the default on Unix is not to ask at all).
fn polling(spec: PaneSpec) -> PaneSpec {
    PaneSpec { exit_poll: Some(Duration::from_millis(20)), ..spec }
}

#[test]
fn the_exit_poll_does_not_end_a_running_pane() {
    let probe = Probe::default();
    let pane = spawn(polling(PaneSpec::new("/bin/cat", 80, 24)), &probe);
    thread::sleep(Duration::from_millis(500));
    assert!(probe.exits().is_empty(), "a running shell was reported as exited: {:?}", probe.events());

    pane.key(key("KeyX", "x")).expect("the key is accepted");
    assert!(wait_until(WAIT, || probe.has_text("x")), "the pane stopped working: {:?}", probe.events());
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_shell_that_exits_with_the_poll_on_gives_one_exited_and_its_last_output_first() {
    // The end of the output and the poll race here; whichever wins, the result is the same.
    for round in 0..5 {
        let probe = Probe::default();
        let pane = spawn(polling(spec_sh("printf last-words; exit 3")), &probe);

        assert!(wait_until(WAIT, || !probe.exits().is_empty()), "round {round}: no Exited: {:?}", probe.events());
        thread::sleep(Duration::from_millis(200));
        let events = probe.events();
        assert_eq!(probe.exits(), vec![Some(3)], "round {round}: {events:?}");
        let last = events.last();
        assert!(matches!(last, Some(PaneEvent::Exited { .. })), "round {round}: Exited is not last: {events:?}");
        assert!(probe.has_text("last-words"), "round {round}: the last output never reached a frame");
        assert!(pane.join(Duration::from_secs(3)));
    }
}

#[test]
fn a_closed_pane_gives_exactly_one_exited_with_or_without_the_poll() {
    for poll in [None, Some(Duration::from_millis(20))] {
        let probe = Probe::default();
        let pane = spawn(PaneSpec { exit_poll: poll, ..PaneSpec::new("/bin/cat", 80, 24) }, &probe);
        thread::sleep(Duration::from_millis(100));
        pane.close();
        pane.close();
        assert!(wait_until(WAIT, || !probe.exits().is_empty()), "{poll:?}: no Exited: {:?}", probe.events());
        thread::sleep(Duration::from_millis(300));
        assert_eq!(probe.exits().len(), 1, "{poll:?}: {:?}", probe.events());
        assert!(pane.join(Duration::from_secs(3)));
    }
}

#[test]
fn a_failing_spawn_returns_an_error_and_reports_failed_exactly_once() {
    let probe = Probe::default();
    let result = PaneHandle::spawn_ghostty(
        1,
        PaneSpec::new("/nonexistent/holzwave-no-such-program", 80, 24),
        probe.sink(),
    );

    assert!(result.is_err(), "spawn must report the failure to its caller");
    // The sink has already seen it when spawn returns: the failure is reported before the error is.
    let failures = probe.failures();
    assert_eq!(failures.len(), 1, "exactly one Failed: {:?}", probe.events());
    assert!(!failures[0].is_empty());
    thread::sleep(Duration::from_millis(200));
    assert_eq!(probe.failures().len(), 1);
    assert!(probe.exits().is_empty(), "a pane that never started did not exit");
}

#[test]
fn the_sink_runs_on_the_engine_thread_and_the_handle_can_be_used_from_any_thread() {
    fn assert_clone_send_sync<T: Clone + Send + Sync + 'static>() {}
    assert_clone_send_sync::<PaneHandle>();

    let probe = Probe::default();
    let pane = spawn(PaneSpec::new("/bin/cat", 80, 24), &probe);
    let from_elsewhere = pane.clone();
    thread::spawn(move || from_elsewhere.key(key("KeyQ", "q")).expect("key from another thread"))
        .join()
        .unwrap();

    assert!(wait_until(WAIT, || probe.has_text("q")), "{:?}", probe.events());
    let threads: std::collections::HashSet<ThreadId> = probe.logged().iter().map(|(_, t, _)| *t).collect();
    assert_eq!(threads.len(), 1, "every event comes from one thread");
    assert!(!threads.contains(&thread::current().id()), "the sink must not run on the caller's thread");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_title_the_program_sets_arrives_as_a_title_event() {
    let probe = Probe::default();
    // OSC 2 terminated by BEL; the engine sanitises and queues it, the actor forwards it.
    let pane = spawn(spec_sh("printf '\\033]2;build done\\007'; sleep 3"), &probe);

    let titles = || {
        probe
            .events()
            .into_iter()
            .filter_map(|e| match e {
                PaneEvent::Title(t) => Some(t),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(wait_until(WAIT, || !titles().is_empty()), "no Title event: {:?}", probe.events());
    assert_eq!(titles(), vec!["build done".to_string()]);
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_bell_the_program_rings_arrives_as_a_bell_event() {
    let probe = Probe::default();
    // One BEL (printed as an octal escape so no control byte sits in the source), then the shell waits.
    let pane = spawn(spec_sh("printf '\\007'; sleep 3"), &probe);

    let bells = || probe.events().into_iter().filter(|e| matches!(e, PaneEvent::Bell)).count();
    assert!(wait_until(WAIT, || bells() > 0), "no Bell event: {:?}", probe.events());
    thread::sleep(Duration::from_millis(200));
    assert_eq!(bells(), 1, "exactly one Bell: {:?}", probe.events());
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_command_end_the_program_marks_arrives_as_a_command_end_event() {
    let probe = Probe::default();
    // `ESC ] 133 ; D ; 3 ESC \` twice in a row (printed as octal escapes), then the shell waits.
    let pane = spawn(spec_sh("printf '\\033]133;D;3\\033\\\\'; printf '\\033]133;D;3\\033\\\\'; sleep 3"), &probe);

    let ends = || {
        probe
            .events()
            .into_iter()
            .filter_map(|e| match e {
                PaneEvent::CommandEnd { exit } => Some(exit),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(wait_until(WAIT, || !ends().is_empty()), "no CommandEnd event: {:?}", probe.events());
    thread::sleep(Duration::from_millis(200));
    assert_eq!(ends(), vec![Some(3)], "exactly one, the second is folded or held back by the gate: {:?}", probe.events());
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn the_cell_size_of_the_spec_is_in_the_first_size_report() {
    let probe = Probe::default();
    // CSI 16 t asks for the cell size. The reply is tty input and the tty echoes it (ESC as ^[) into the output, so
    // it is visible in a frame. Nothing resizes the pane first: the spec's size must already be known to the engine.
    let spec = PaneSpec { cell_px: (9, 18), ..spec_sh("printf '\\033[16t'; sleep 3") };
    let pane = spawn(spec, &probe);

    assert!(
        wait_until(WAIT, || probe.has_text("[6;18;9t")),
        "the size report did not say 18 x 9: {:?}",
        probe.frames().iter().flat_map(|f| f.changed.iter().map(row_text)).collect::<Vec<_>>()
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn frames_are_paced_to_the_interval_and_none_are_sent_while_nothing_changes() {
    let probe = Probe::default();
    let interval = Duration::from_millis(60);
    let spec = PaneSpec {
        frame_interval: interval,
        ..spec_sh("i=0; while [ $i -lt 60 ]; do echo line $i; i=$((i+1)); sleep 0.01; done; sleep 5")
    };
    let pane = spawn(spec, &probe);
    assert!(wait_until(WAIT, || probe.has_text("line 59")), "the output never arrived: {:?}", probe.events());

    let times: Vec<Instant> = probe
        .logged()
        .into_iter()
        .filter(|(_, _, e)| matches!(e, PaneEvent::Frame(_)))
        .map(|(t, _, _)| t)
        .collect();
    assert!(times.len() >= 3, "too few frames to say anything about pacing: {}", times.len());
    for pair in times.windows(2) {
        let gap = pair[1].duration_since(pair[0]);
        assert!(gap >= interval, "two frames {gap:?} apart, the interval is {interval:?}");
    }

    // The shell is now asleep: nothing changes and nothing is sent.
    thread::sleep(Duration::from_millis(300));
    let settled = probe.frames().len();
    thread::sleep(Duration::from_millis(700));
    assert_eq!(probe.frames().len(), settled, "frames were sent while nothing changed");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

// ---- replies, paste, backpressure and the no-deadlock property (task 2) ---------------------------------------

/// The size of one read of the reader thread: the queue never holds more than its limit plus one chunk.
const CHUNK: usize = 64 * 1024;

/// The time a slow consumer needs for `CHUNK` bytes: 16 MB/s.
const SLOW_CONSUMER: Duration = Duration::from_millis(4);

impl Probe {
    /// The sequence number of the last frame, 0 when there was none.
    fn last_seq(&self) -> u64 {
        self.frames().last().map_or(0, |f| f.seq)
    }

    fn exited(&self) -> bool {
        !self.exits().is_empty()
    }
}

fn at_bottom(frame: &FrameMsg) -> bool {
    let (offset, total, len) = frame.scrollbar;
    offset + len >= total
}

fn shift(code: &str, key: &str) -> DomKey {
    DomKey { code: code.into(), key: key.into(), mods: Mods::SHIFT, ..DomKey::default() }
}

/// What a [`CountingEngine`] saw, shared with the test that built it.
#[derive(Default)]
struct Spy {
    fed: AtomicUsize,
    /// Bit `n` is set once the capital letter `A + n` was fed.
    upper: AtomicU32,
    resizes: Mutex<Vec<(u16, u16)>>,
    /// The engine calls of the routing tests, as text, in order.
    calls: Mutex<Vec<String>>,
    /// How many titles the engine has set.
    titles: AtomicUsize,
    /// How many of the next `update` calls fail. Each failing call takes one.
    fail_updates: AtomicUsize,
}

impl Spy {
    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }

    /// The recorded calls whose text starts with one of `prefixes`.
    fn calls(&self, prefixes: &[&str]) -> Vec<String> {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|c| prefixes.iter().any(|p| c.starts_with(p))).cloned().collect()
    }

    /// Whether this capital letter was fed at some point.
    fn saw(&self, letter: u8) -> bool {
        assert!(letter.is_ascii_uppercase());
        self.upper.load(Ordering::Relaxed) & (1 << (letter - b'A')) != 0
    }
}

/// A terminal engine that does nothing but count what it is fed.
///
/// The volume tests need it: in a debug build the libghostty library itself is built without optimisation and parses
/// about 100 KB/s, so a 100 MiB flood would take a quarter of an hour. What these tests prove is the actor's
/// behaviour (the queue bound, input priority, no deadlock) against a real child on a real PTY; which engine sits
/// behind the trait does not matter for that, and the actor is meant to be testable with any `TerminalEngine`.
struct CountingEngine {
    spy: Arc<Spy>,
    size: (u16, u16),
    /// How long feeding `CHUNK` bytes takes: a consumer with a fixed throughput that the producer outruns.
    feed_delay: Duration,
    replies: Vec<u8>,
    reset: bool,
    script: Script,
    titles: Vec<EngineEvent>,
}

/// What a [`CountingEngine`] does besides counting. The default is nothing.
#[derive(Default)]
struct Script {
    /// The answer to every chunk of output, as if each had held a query.
    reply: Vec<u8>,
    /// The first resize waits until something arrives here: an engine thread that is busy.
    first_resize: Option<Receiver<()>>,
    /// How many different titles every chunk of output sets.
    titles: usize,
    /// Output that holds this byte makes the engine panic.
    panic_on: Option<u8>,
    /// What a resize leaves in the replies, as an engine does for a program that asked to be told the size.
    size_report: Vec<u8>,
}

impl CountingEngine {
    fn new(spy: Arc<Spy>, feed_delay: Duration) -> Self {
        Self { spy, size: (80, 24), feed_delay, replies: Vec::new(), reset: true, script: Script::default(), titles: Vec::new() }
    }
}

impl TerminalEngine for CountingEngine {
    fn feed(&mut self, bytes: &[u8]) {
        assert!(!self.script.panic_on.is_some_and(|byte| bytes.contains(&byte)), "scripted engine panic");
        self.spy.fed.fetch_add(bytes.len(), Ordering::Relaxed);
        let mut seen = 0u32;
        for b in bytes.iter().filter(|b| b.is_ascii_uppercase()) {
            seen |= 1 << (b - b'A');
        }
        self.spy.upper.fetch_or(seen, Ordering::Relaxed);
        self.replies.extend_from_slice(&self.script.reply);
        for _ in 0..self.script.titles {
            let n = self.spy.titles.fetch_add(1, Ordering::Relaxed) + 1;
            self.titles.push(EngineEvent::Title(format!("title {n}")));
        }
        if !self.feed_delay.is_zero() {
            thread::sleep(self.feed_delay.mul_f64(bytes.len() as f64 / CHUNK as f64));
        }
    }

    fn resize(&mut self, cols: u16, rows: u16, _cell_px: (u32, u32)) -> holzwave_core::Result<()> {
        self.spy.resizes.lock().unwrap().push((cols, rows));
        self.replies.extend_from_slice(&self.script.size_report);
        if let Some(release) = self.script.first_resize.take() {
            let _ = release.recv_timeout(WAIT);
        }
        self.size = (cols, rows);
        self.reset = true;
        Ok(())
    }

    fn size(&self) -> holzwave_core::Result<(u16, u16)> {
        Ok(self.size)
    }

    fn scroll(&mut self, _rows: isize) {}

    fn scroll_to_bottom(&mut self) {
        self.spy.record("scroll_to_bottom".into());
    }

    fn screen(&mut self) -> holzwave_core::Result<Screen> {
        Ok(Screen::default())
    }

    fn set_option_as_alt(&mut self, on: bool) {
        self.spy.record(format!("option_as_alt {on}"));
    }

    fn encode_key(&mut self, event: &KeyEvent) -> holzwave_core::Result<Vec<u8>> {
        if event.code == "Enter" {
            return Ok(b"\r".to_vec());
        }
        Ok(event.text.clone().unwrap_or_default().into_bytes())
    }

    fn encode_text(&mut self, text: &str) -> holzwave_core::Result<Vec<u8>> {
        Ok(text.as_bytes().to_vec())
    }

    fn paste(&mut self, text: &str, _allow_unsafe: bool) -> holzwave_core::Result<PasteOutcome> {
        // Like the real engine: the pasted bytes come out through `take_replies`.
        self.replies.extend_from_slice(text.replace('\n', "\r").as_bytes());
        Ok(PasteOutcome::Written)
    }

    fn paste_cue(&mut self) -> holzwave_core::Result<PasteOutcome> {
        self.spy.record("paste_cue".into());
        self.replies.extend_from_slice(b"<cue>");
        Ok(PasteOutcome::Written)
    }

    fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    fn take_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.titles)
    }

    fn update(&mut self) -> holzwave_core::Result<Update> {
        let failing = self.spy.fail_updates.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
        if failing.is_ok() {
            return Err(holzwave_core::Error::Engine("scripted update failure".into()));
        }
        let reset = std::mem::take(&mut self.reset);
        Ok(Update { full: reset, reset, cols: self.size.0, rows: self.size.1, ..Update::default() })
    }

    fn request_full(&mut self) {
        self.reset = true;
    }

    fn set_theme(&mut self, _theme: &EngineTheme) -> holzwave_core::Result<()> {
        self.spy.record("set_theme".into());
        Ok(())
    }

    fn select(&mut self, op: SelectOp) -> holzwave_core::Result<()> {
        self.spy.record(format!("select {op:?}"));
        Ok(())
    }

    fn selection_text(&mut self) -> holzwave_core::Result<Option<String>> {
        self.spy.record("selection_text".into());
        Ok(Some("scripted selection".into()))
    }

    fn search(&mut self, op: SearchOp) -> holzwave_core::Result<SearchState> {
        self.spy.record(format!("search {op:?}"));
        Ok(SearchState { total: 7, current: Some(2) })
    }

    fn copy_mode(&mut self, op: CopyOp) -> holzwave_core::Result<CopyState> {
        self.spy.record(format!("copy_mode {op:?}"));
        Ok(CopyState {
            active: !matches!(op, CopyOp::Exit | CopyOp::Yank),
            selecting: matches!(op, CopyOp::ToggleSelection),
            yanked: matches!(op, CopyOp::Yank).then(|| "yanked text".to_string()),
        })
    }
}

fn spawn_counting(spec: PaneSpec, probe: &Probe, feed_delay: Duration) -> (PaneHandle, Arc<Spy>) {
    let spy = Arc::new(Spy::default());
    let engine_spy = spy.clone();
    let pane = PaneHandle::spawn(1, spec, move |_| Ok(CountingEngine::new(engine_spy, feed_delay)), probe.sink())
        .expect("the pane starts");
    (pane, spy)
}

/// [`spawn_counting`] for an engine that follows a script.
fn spawn_scripted(spec: PaneSpec, probe: &Probe, script: Script) -> (PaneHandle, Arc<Spy>) {
    let spy = Arc::new(Spy::default());
    let engine_spy = spy.clone();
    let make = move |_: &PaneSpec| Ok(CountingEngine { script, ..CountingEngine::new(engine_spy, Duration::ZERO) });
    let pane = PaneHandle::spawn(1, spec, make, probe.sink()).expect("the pane starts");
    (pane, spy)
}

#[test]
fn a_program_that_never_reads_its_input_keeps_the_waiting_replies_within_their_bound() {
    const REPLY: usize = 1024;
    let probe = Probe::default();
    // The program writes without end and never reads; every chunk of its output is answered with a kibibyte.
    let script = Script { reply: vec![b'r'; REPLY], ..Script::default() };
    let (pane, _spy) = spawn_scripted(spec_sh("stty raw -echo; exec yes"), &probe, script);

    assert!(wait_until(WAIT, || pane.raw_backlog() >= REPLY_BACKLOG), "the backlog never filled: {}", pane.raw_backlog());
    thread::sleep(Duration::from_millis(500));
    assert!(pane.raw_backlog() < REPLY_BACKLOG + REPLY, "{} bytes wait", pane.raw_backlog());
    let answer = pane.selection_text().expect("the actor still answers while the writer is blocked");
    assert_eq!(answer.as_deref(), Some("scripted selection"));
    pane.close();
    assert!(pane.join(Duration::from_secs(3)), "a blocked writer does not hold the pane open");
}

#[test]
fn query_replies_travel_from_the_engine_to_the_child_without_the_test_touching_them() {
    let probe = Probe::default();
    // Echo is off, so the only thing `cat -v` can show is what the engine wrote back: the answer to the cursor
    // position query, with ESC made visible as ^[. "ready" comes after the query in the output, so once it is on the
    // screen the reply is already queued ahead of anything typed afterwards.
    let pane = spawn(spec_sh("stty -echo; printf '\\033[6n'; printf ready; exec cat -v"), &probe);
    assert!(wait_until(WAIT, || probe.has_text("ready")), "the child never got going");

    // The answer waits in the tty until the line ends.
    pane.key(key("Enter", "Enter")).expect("enter");

    assert!(wait_until(WAIT, || probe.has_text("^[[1;1R")), "the reply never reached the child");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_paste_with_a_newline_is_rejected_without_bracketed_mode_and_writes_nothing() {
    let probe = Probe::default();
    let pane = spawn(PaneSpec::new("/bin/cat", 80, 24), &probe);

    let outcome = pane.paste("first\nsecond".into(), false).expect("the paste is answered");
    assert_eq!(outcome, PasteOutcome::Rejected);
    thread::sleep(Duration::from_millis(400));
    assert!(!probe.has_text("first"), "a rejected paste wrote bytes: {:?}", probe.events().len());

    let outcome = pane.paste("first\nsecond".into(), true).expect("the paste is answered");
    assert_eq!(outcome, PasteOutcome::Written);
    assert!(wait_until(WAIT, || probe.has_text("first") && probe.has_text("second")), "cat did not echo both lines");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn pasted_text_is_not_replayed_into_the_replies_of_a_later_query() {
    let probe = Probe::default();
    // Echo off. The child reads one line, then asks for the cursor position, then shows what arrives. If the paste
    // bytes stayed in the engine's reply buffer, the answer to the query would carry them: `cat -v` would print
    // "go" again.
    let pane = spawn(
        spec_sh("stty -echo; printf ready; read -r go; printf '\\033[6n'; printf next; exec cat -v"),
        &probe,
    );
    assert!(wait_until(WAIT, || probe.has_text("ready")), "the child is not ready");

    assert_eq!(pane.paste("go\n".into(), true).expect("paste"), PasteOutcome::Written);
    // "next" follows the query in the child's output, so once it is shown the answer is queued ahead of the Enter.
    assert!(wait_until(WAIT, || probe.has_text("next")), "the child did not read the paste");
    pane.key(key("Enter", "Enter")).expect("enter");

    // The cursor was after "ready", column 6 of row 1, when the query came.
    assert!(wait_until(WAIT, || probe.has_text("^[[1;6R")), "the answer never arrived");
    assert!(!probe.has_text("go"), "the paste came back as a reply");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_paste_over_sixteen_mebibytes_is_refused_at_the_handle() {
    let probe = Probe::default();
    let pane = spawn(PaneSpec::new("/bin/cat", 80, 24), &probe);

    let result = pane.paste("a".repeat((16 << 20) + 1), true);

    let error = result.expect_err("too large a paste must be an error and not reach the engine");
    assert_eq!(error.to_string(), holzwave_core::pane::PASTE_TOO_LARGE);
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_100_mib_flood_keeps_the_queue_within_its_bound_and_ends_the_pane_cleanly() {
    let probe = Probe::default();
    // The consumer manages 16 MB/s, the child produces much faster, so the queue has to push back.
    let (pane, spy) = spawn_counting(
        spec_sh("head -c 104857600 /dev/zero | tr '\\0' a"),
        &probe,
        SLOW_CONSUMER,
    );

    assert!(wait_until(Duration::from_secs(120), || probe.exited()), "the flood did not finish");

    let high = pane.queue_high_water();
    assert!(high <= OUTPUT_LIMIT + CHUNK, "{high} queued bytes at once, the bound is {}", OUTPUT_LIMIT + CHUNK);
    assert!(high >= OUTPUT_LIMIT / 2, "the queue never filled ({high}): the backpressure was not exercised");
    assert_eq!(spy.fed.load(Ordering::Relaxed), 104_857_600, "bytes were lost on the way");
    assert_eq!(probe.exits(), vec![Some(0)]);
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn input_resize_and_close_get_through_a_flood() {
    let probe = Probe::default();
    // Endless output from a background job, so the flood is certainly still running whenever the pane is asked for
    // something, while the shell itself waits for one line of input and then reports it.
    let (pane, spy) = spawn_counting(
        spec_sh("stty -echo; yes aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa & read -r line; printf 'GOT-%s' \"$line\"; sleep 30"),
        &probe,
        SLOW_CONSUMER,
    );
    assert!(wait_until(WAIT, || spy.fed.load(Ordering::Relaxed) > 4 * OUTPUT_LIMIT), "the flood never got going");

    pane.resize(100, 30, (0, 0)).expect("resize");
    assert!(
        wait_until(Duration::from_secs(2), || probe.frames().iter().any(|f| (f.cols, f.rows) == (100, 30))),
        "the resize starved behind the flood"
    );

    let before = probe.last_seq();
    pane.request_full().expect("request_full");
    assert!(
        wait_until(Duration::from_secs(2), || probe.frames().iter().any(|f| f.seq > before && f.full)),
        "the full-frame request starved behind the flood"
    );

    // The line reaches the shell through the flood: it comes back as "GOT-Z" in the output.
    pane.key(shift("KeyZ", "Z")).expect("key");
    pane.key(key("Enter", "Enter")).expect("enter");
    assert!(wait_until(Duration::from_secs(2), || spy.saw(b'Z')), "a key starved behind the flood");
    let high = pane.queue_high_water();
    assert!(high <= OUTPUT_LIMIT + CHUNK, "{high} queued bytes at once");
    assert!(high >= OUTPUT_LIMIT / 2, "the queue never filled ({high})");

    let started = Instant::now();
    pane.close();
    assert!(wait_until(Duration::from_secs(3), || probe.exited()), "close starved behind the flood");
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(probe.exits().len(), 1);
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_4_mib_paste_into_cat_does_not_deadlock() {
    let probe = Probe::default();
    // Echo is off: the tty would otherwise echo every pasted line on top of what cat copies, and a terminal drops
    // echo when its output queue is full, which would make the end of this test depend on that.
    let (pane, spy) = spawn_counting(spec_sh("stty -echo; exec cat"), &probe, SLOW_CONSUMER);

    // 65 536 lines of 63 characters and a newline: short lines, because a terminal in canonical mode cuts long ones.
    // Lower case and digits only, so the capital Q typed afterwards can only come from the key.
    let line = format!("{}\n", "abcdefghijklmnopqrstuvwxyz0123456789".repeat(2).get(..63).unwrap());
    let text = line.repeat(65_536);
    assert_eq!(text.len(), 4 << 20);
    assert_eq!(pane.paste(text, true).expect("paste"), PasteOutcome::Written);

    // The key and its Enter queue up behind the paste; cat copies the line once the paste is through.
    pane.key(shift("KeyQ", "Q")).expect("key");
    pane.key(key("Enter", "Enter")).expect("enter");
    assert!(
        wait_until(Duration::from_secs(20), || spy.saw(b'Q')),
        "a key after the paste never echoed: the pane is stuck ({} bytes fed)",
        spy.fed.load(Ordering::Relaxed)
    );
    let high = pane.queue_high_water();
    assert!(high <= OUTPUT_LIMIT + CHUNK, "{high} queued bytes at once");
    pane.close();
    assert!(pane.join(Duration::from_secs(5)));
}

#[test]
fn typing_while_scrolled_back_returns_the_viewport_to_the_bottom() {
    let probe = Probe::default();
    let pane = spawn(
        spec_sh("i=0; while [ $i -lt 100 ]; do echo line $i; i=$((i+1)); done; exec cat"),
        &probe,
    );
    assert!(wait_until(WAIT, || probe.has_text("line 99")), "the output never arrived");
    assert!(wait_until(WAIT, || probe.frames().last().is_some_and(at_bottom)));

    pane.scroll(-30).expect("scroll");
    assert!(
        wait_until(WAIT, || probe.frames().last().is_some_and(|f| !at_bottom(f))),
        "scrolling back did not move the viewport"
    );

    let before = probe.last_seq();
    pane.key(key("KeyA", "a")).expect("key");
    assert!(
        wait_until(WAIT, || probe.frames().iter().any(|f| f.seq > before && at_bottom(f))),
        "typing did not return to the live screen"
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_nonsense_size_is_clamped_before_it_reaches_the_engine() {
    let probe = Probe::default();
    let (pane, spy) = spawn_counting(PaneSpec::new("/bin/cat", 80, 24), &probe, Duration::ZERO);

    pane.resize(0, 0, (0, 0)).expect("resize");
    pane.resize(u16::MAX, u16::MAX, (u32::MAX, u32::MAX)).expect("resize");

    assert!(wait_until(WAIT, || spy.resizes.lock().unwrap().len() == 2), "the resizes were not applied");
    assert_eq!(*spy.resizes.lock().unwrap(), vec![(2, 1), (1000, 1000)]);
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

// ---- the remaining controls, working-directory events (task 3) -----------------------------------------------

impl Probe {
    fn cwds(&self) -> Vec<String> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                PaneEvent::Cwd(c) => Some(c),
                _ => None,
            })
            .collect()
    }
}

/// A scratch directory and its canonical form: the shell's working directory is reported with symlinks resolved
/// (`/var` is `/private/var` on macOS).
fn canonical(dir: &std::path::Path) -> String {
    std::fs::canonicalize(dir).expect("canonical").to_string_lossy().into_owned()
}

#[test]
fn a_selection_made_through_the_handle_is_readable_and_typing_clears_it() {
    let probe = Probe::default();
    let pane = spawn(spec_sh("printf 'hello world'; exec cat"), &probe);
    assert!(wait_until(WAIT, || probe.has_text("hello world")), "the output never arrived");

    pane.select(SelectOp::Begin { x: 0, y: 0, mode: SelectMode::Cell }).expect("begin");
    pane.select(SelectOp::Extend { x: 4, y: 0 }).expect("extend");

    assert_eq!(pane.selection_text().expect("answer"), Some("hello".to_string()));
    assert!(
        wait_until(WAIT, || probe.frames().last().is_some_and(|f| f.selection == vec![(0, 0, 4)])),
        "the selection is not in the frame header"
    );

    pane.key(key("KeyX", "x")).expect("key");
    assert!(
        wait_until(WAIT, || probe.frames().last().is_some_and(|f| f.selection.is_empty())),
        "typing left the selection in place"
    );
    assert_eq!(pane.selection_text().expect("answer"), None);
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_theme_set_through_the_handle_is_a_full_frame_with_the_new_default_colours() {
    let probe = Probe::default();
    let pane = spawn(PaneSpec::new("/bin/cat", 80, 24), &probe);
    assert!(wait_until(WAIT, || !probe.frames().is_empty()));

    let mut ansi = [Color::default(); 16];
    for (i, c) in ansi.iter_mut().enumerate() {
        *c = Color { r: (i * 16) as u8, g: (255 - i * 16) as u8, b: 0x40 };
    }
    let theme = EngineTheme {
        fg: Color { r: 0xaa, g: 0xbb, b: 0xcc },
        bg: Color { r: 0x10, g: 0x20, b: 0x30 },
        cursor: Color { r: 0xff, g: 0, b: 0 },
        ansi,
    };
    let before = probe.last_seq();
    pane.set_theme(theme).expect("set_theme");

    assert!(
        wait_until(WAIT, || probe
            .frames()
            .iter()
            .any(|f| f.seq > before && f.full && f.fg == 0x00aa_bbcc && f.bg == 0x0010_2030)),
        "no full frame with the new colours: {:?}",
        probe.frames().last().map(|f| (f.full, f.fg, f.bg))
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn option_as_alt_changes_how_alt_f_is_encoded_in_a_following_key() {
    let probe = Probe::default();
    // Echo off: `cat -v` shows exactly the bytes the pane sent, ESC as ^[ and bytes above 127 as M-.
    let pane = spawn(spec_sh("stty -echo; printf ready; exec cat -v"), &probe);
    assert!(wait_until(WAIT, || probe.has_text("ready")));
    // The text Option+F produces on macOS with the default layout; off macOS a real Alt+F produces plain `f`.
    let produced = if cfg!(target_os = "macos") { "\u{0192}" } else { "f" };
    let alt_f = DomKey { code: "KeyF".into(), key: produced.into(), mods: Mods::ALT, ..DomKey::default() };

    if cfg!(target_os = "macos") {
        // Option composes characters on macOS unless it is meant as Alt: the composed character is sent.
        pane.key(alt_f.clone()).expect("key");
        pane.key(key("Enter", "Enter")).expect("enter");
        assert!(wait_until(WAIT, || probe.has_text("M-")), "the composed character never arrived");
        assert!(!probe.has_text("^[f"), "Option+f was sent as Alt+f although option-as-alt is off");
    }

    pane.set_option_as_alt(true).expect("set_option_as_alt");
    pane.key(alt_f).expect("key");
    pane.key(key("Enter", "Enter")).expect("enter");

    assert!(wait_until(WAIT, || probe.has_text("^[f")), "Alt+f was not sent as ESC f after the switch");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn scroll_to_bottom_returns_the_viewport_to_the_live_screen() {
    let probe = Probe::default();
    let pane = spawn(
        spec_sh("i=0; while [ $i -lt 100 ]; do echo line $i; i=$((i+1)); done; exec cat"),
        &probe,
    );
    assert!(wait_until(WAIT, || probe.has_text("line 99")));
    pane.scroll(-30).expect("scroll");
    assert!(wait_until(WAIT, || probe.frames().last().is_some_and(|f| !at_bottom(f))));

    let before = probe.last_seq();
    pane.scroll_to_bottom().expect("scroll_to_bottom");

    assert!(wait_until(WAIT, || probe.frames().iter().any(|f| f.seq > before && at_bottom(f))));
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn search_and_copy_mode_are_routed_to_the_engine_and_return_its_state() {
    let probe = Probe::default();
    // A mock engine that returns scripted states: the test does not depend on which capabilities the real engine
    // implements, nor on the trait's `Unsupported` defaults, which later plans replace.
    let (pane, spy) = spawn_counting(PaneSpec::new("/bin/cat", 80, 24), &probe, Duration::ZERO);

    let found = pane.search(SearchOp::Set("needle".into())).expect("search");
    assert_eq!(found, SearchState { total: 7, current: Some(2) });
    assert_eq!(pane.search(SearchOp::Next).expect("search"), SearchState { total: 7, current: Some(2) });
    let entered = pane.copy_mode(CopyOp::Enter).expect("copy mode");
    assert_eq!(entered, CopyState { active: true, selecting: false, yanked: None });
    let yanked = pane.copy_mode(CopyOp::Yank).expect("copy mode");
    assert_eq!(yanked.yanked.as_deref(), Some("yanked text"));
    assert_eq!(pane.selection_text().expect("selection"), Some("scripted selection".to_string()));

    assert_eq!(
        spy.calls(&["search", "copy_mode", "selection_text"]),
        vec![
            "search Set(\"needle\")",
            "search Next",
            "copy_mode Enter",
            "copy_mode Yank",
            "selection_text"
        ]
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn an_update_that_fails_costs_one_frame_and_not_the_pane() {
    // An error from the engine's update is written to stderr and the frame is skipped; the next change
    // sends a frame as before, and the pane keeps answering.
    let probe = Probe::default();
    let spy = Arc::new(Spy::default());
    spy.fail_updates.store(1, Ordering::Relaxed);
    let engine_spy = spy.clone();
    let pane = PaneHandle::spawn(
        1,
        PaneSpec::new("/bin/cat", 80, 24),
        move |_| Ok(CountingEngine::new(engine_spy, Duration::ZERO)),
        probe.sink(),
    )
    .expect("the pane starts");

    pane.request_full().expect("request_full");
    assert!(wait_until(WAIT, || spy.fail_updates.load(Ordering::Relaxed) == 0), "the update never ran");
    // A second request is handled after the first one, so the failure is behind us when its frame arrives.
    pane.request_full().expect("request_full");
    assert!(wait_until(WAIT, || !probe.frames().is_empty()), "no frame after a failed update");
    assert!(probe.exits().is_empty() && probe.failures().is_empty(), "the pane survived: {:?}", probe.events());
    assert_eq!(pane.search(SearchOp::Next).expect("the pane answers"), SearchState { total: 7, current: Some(2) });
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn typing_text_and_a_paste_clear_the_selection_before_they_act() {
    let probe = Probe::default();
    let (pane, spy) = spawn_counting(PaneSpec::new("/bin/cat", 80, 24), &probe, Duration::ZERO);
    let begin = SelectOp::Begin { x: 1, y: 2, mode: SelectMode::Word };

    for step in 0..3 {
        pane.select(begin).expect("select");
        match step {
            0 => pane.key(key("KeyA", "a")).expect("key"),
            1 => pane.text("\u{e9}".into()).expect("text"),
            _ => assert_eq!(pane.paste("pasted".into(), false).expect("paste"), PasteOutcome::Written),
        }
        // `paste` answers after it ran; the other two are asynchronous.
        assert!(
            wait_until(WAIT, || spy.calls(&["select"]).len() == 2 * (step + 1)),
            "step {step}: {:?}",
            spy.calls(&["select"])
        );
    }

    let begin_text = "select Begin { x: 1, y: 2, mode: Word }".to_string();
    let clear = "select Clear".to_string();
    assert_eq!(
        spy.calls(&["select"]),
        vec![begin_text.clone(), clear.clone(), begin_text.clone(), clear.clone(), begin_text, clear]
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn the_paste_cue_clears_the_selection_and_returns_to_the_live_screen_like_a_paste() {
    let probe = Probe::default();
    let (pane, spy) = spawn_counting(PaneSpec::new("/bin/cat", 80, 24), &probe, Duration::ZERO);
    pane.select(SelectOp::Begin { x: 1, y: 2, mode: SelectMode::Word }).expect("select");

    assert_eq!(pane.paste_cue().expect("the cue is answered"), PasteOutcome::Written);

    assert_eq!(
        spy.calls(&["select", "paste_cue", "scroll_to_bottom"]),
        vec!["select Begin { x: 1, y: 2, mode: Word }", "paste_cue", "select Clear", "scroll_to_bottom"],
        "the selection is cleared and the view scrolled once the cue was written, as for a paste"
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn the_cue_bytes_reach_the_child_in_order_after_earlier_input_only_when_bracketed_paste_is_on() {
    let probe = Probe::default();
    // The child asks for bracketed paste (the engine sees it as output), then shows what it is sent. Echo is off and `cat
    // -v` makes the escape visible as ^[.
    let pane = spawn(spec_sh("stty -echo; printf '\\033[?2004h'; printf ready; exec cat -v"), &probe);
    assert!(wait_until(WAIT, || probe.has_text("ready")), "the child never got going");

    pane.key(key("KeyA", "a")).expect("key");
    assert_eq!(pane.paste_cue().expect("the cue is answered"), PasteOutcome::Written);
    pane.key(key("KeyB", "b")).expect("key");
    pane.key(key("Enter", "Enter")).expect("enter");

    assert!(
        wait_until(WAIT, || probe.has_text("a^[[200~^[[201~b")),
        "the child did not read a, the empty bracketed paste and b in order"
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));

    // Without mode 2004 the cue is silent: nothing is written for it.
    let probe = Probe::default();
    let pane = spawn(spec_sh("stty -echo; printf ready; exec cat -v"), &probe);
    assert!(wait_until(WAIT, || probe.has_text("ready")), "the child never got going");
    pane.key(key("KeyA", "a")).expect("key");
    assert_eq!(pane.paste_cue().expect("the cue is answered"), PasteOutcome::Empty);
    pane.key(key("KeyB", "b")).expect("key");
    pane.key(key("Enter", "Enter")).expect("enter");
    assert!(wait_until(WAIT, || probe.has_text("ab")), "the child did not read a and b");
    assert!(!probe.has_text("200~"), "the cue reached a program that did not ask for bracketed paste");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_pane_reports_its_starting_directory_once_its_output_goes_idle() {
    let probe = Probe::default();
    let dir = scratch_dir("pane-cwd");
    let pane = spawn(spec_sh("printf hi; sleep 6").cwd(&dir), &probe);

    assert!(
        wait_until(WAIT, || probe.cwds() == vec![canonical(&dir)]),
        "no Cwd for the starting directory: {:?}",
        probe.cwds()
    );
    // Nothing changes, so nothing more is reported.
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(probe.cwds(), vec![canonical(&dir)]);
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn with_the_lookup_off_the_process_is_not_asked_for_its_directory() {
    // Host-spawn mode (a Flatpak): the process in the sandbox is not the shell, its directory means nothing. The shell
    // here does change directory, and nothing is reported from the process.
    let probe = Probe::default();
    let (first, second) = (scratch_dir("pane-nolookup-a"), scratch_dir("pane-nolookup-b"));
    let script = format!("printf a; sleep 0.5; cd '{}'; printf b; sleep 3", canonical(&second));
    let mut spec = spec_sh(&script).cwd(&first);
    spec.cwd_lookup = false;
    let pane = spawn(spec, &probe);

    thread::sleep(Duration::from_millis(2500));
    assert_eq!(probe.cwds(), Vec::<String>::new(), "a lookup ran although it is off");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
    let _ = std::fs::remove_dir_all(first);
    let _ = std::fs::remove_dir_all(second);
}

#[test]
fn with_the_lookup_off_the_directory_comes_from_osc_7_only() {
    let probe = Probe::default();
    let dir = scratch_dir("pane-nolookup-osc7");
    let script = format!("printf '\\033]7;file://localhost{}\\007'; sleep 6", canonical(&dir));
    let mut spec = spec_sh(&script);
    spec.cwd_lookup = false;
    let pane = spawn(spec, &probe);

    assert!(
        wait_until(WAIT, || probe.cwds() == vec![canonical(&dir)]),
        "the announced directory was not reported: {:?}",
        probe.cwds()
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_new_directory_is_reported_after_the_shell_changes_it() {
    let probe = Probe::default();
    let (first, second) = (scratch_dir("pane-cwd-a"), scratch_dir("pane-cwd-b"));
    let script = format!("printf a; sleep 1.5; cd '{}'; printf b; sleep 8", canonical(&second));
    let pane = spawn(spec_sh(&script).cwd(&first), &probe);

    assert!(
        wait_until(Duration::from_secs(8), || probe.cwds() == vec![canonical(&first), canonical(&second)]),
        "the change was not reported: {:?}",
        probe.cwds()
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
    let _ = std::fs::remove_dir_all(first);
    let _ = std::fs::remove_dir_all(second);
}

#[test]
fn the_directory_is_looked_up_at_most_once_per_second() {
    let probe = Probe::default();
    let root = scratch_dir("pane-cwd-many");
    let dirs: Vec<String> = (0..12)
        .map(|i| {
            let d = root.join(format!("d{i}"));
            std::fs::create_dir(&d).expect("dir");
            canonical(&d)
        })
        .collect();
    // A directory change and some output every quarter second: each one is idle for longer than the 150 ms
    // coalescing, so without the one-per-second limit every change would be looked up and reported.
    let mut script = String::new();
    for d in &dirs {
        script.push_str(&format!("cd '{d}'; printf x; sleep 0.25; "));
    }
    script.push_str("sleep 8");
    let pane = spawn(spec_sh(&script).cwd(&root), &probe);

    let last = dirs.last().unwrap().clone();
    assert!(
        wait_until(Duration::from_secs(10), || probe.cwds().last() == Some(&last)),
        "the final directory was never reported: {:?}",
        probe.cwds()
    );
    let reported = probe.cwds();
    // About 3.2 s of changes: lookups at 0.15 s, then at least a second apart.
    assert!(reported.len() <= 5, "{} lookups in about 3 seconds: {reported:?}", reported.len());
    assert!(reported.len() >= 2, "{reported:?}");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_key_that_changes_nothing_does_not_make_its_own_echo_wait_for_the_frame_interval() {
    let probe = Probe::default();
    // A long interval, so that a delay of one interval cannot be mistaken for scheduling noise.
    let interval = Duration::from_millis(400);
    let pane = spawn(PaneSpec { frame_interval: interval, ..PaneSpec::new("/bin/cat", 80, 24) }, &probe);
    assert!(wait_until(WAIT, || !probe.frames().is_empty()), "no first frame");
    thread::sleep(interval + Duration::from_millis(100));

    // The key itself changes nothing on screen (the viewport is at the bottom) and the echo follows a fraction of a
    // millisecond later. Looking at the engine for the key must not use up the interval for that echo.
    pane.key(key("KeyX", "x")).expect("key");

    assert!(
        wait_until(Duration::from_millis(150), || probe.has_text("x")),
        "the echo waited for the pacing interval"
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn each_edit_action_writes_exactly_its_fixed_bytes() {
    let probe = Probe::default();
    // The tty is raw and silent, so the shell sees the bytes as they arrive and `od` prints them as hex.
    let pane = spawn(spec_sh("stty raw -echo; printf READY; head -c 9 | od -An -tx1 -v; sleep 3"), &probe);
    // The bytes are sent once the tty is raw: before that they would meet the line discipline in canonical mode.
    assert!(wait_until(WAIT, || probe.has_text("READY")), "the shell never became ready");
    for action in [
        EditAction::WordBack,
        EditAction::WordForward,
        EditAction::LineStart,
        EditAction::LineEnd,
        EditAction::DeleteWordBack,
        EditAction::DeleteToLineStart,
    ] {
        pane.edit(action).expect("edit");
    }
    assert!(
        wait_until(WAIT, || {
            // od pads its columns differently on macOS and Linux: compare the bytes, not the spacing.
            probe.frames().iter().any(|f| {
                f.changed.iter().any(|r| row_text(r).split_whitespace().collect::<Vec<_>>().join(" ").contains("1b 62 1b 66 01 05 1b 7f 15"))
            })
        }),
        "the bytes did not arrive as ESC b, ESC f, ^A, ^E, ESC DEL, ^U: {:?}",
        probe.frames().iter().flat_map(|f| f.changed.iter().map(row_text)).filter(|t| !t.is_empty()).collect::<Vec<_>>()
    );
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn the_fixed_bytes_of_the_edit_actions() {
    assert_eq!(EditAction::WordBack.bytes(), b"\x1bb");
    assert_eq!(EditAction::WordForward.bytes(), b"\x1bf");
    assert_eq!(EditAction::LineStart.bytes(), b"\x01");
    assert_eq!(EditAction::LineEnd.bytes(), b"\x05");
    assert_eq!(EditAction::DeleteWordBack.bytes(), b"\x1b\x7f");
    assert_eq!(EditAction::DeleteToLineStart.bytes(), b"\x15");
}

/// A pane that waits for the page to acknowledge each frame, with a watchdog far beyond what a test takes.
fn crediting(spec: PaneSpec) -> PaneSpec {
    PaneSpec { frame_credit: true, ack_watchdog: Duration::from_secs(60), ..spec }
}

#[test]
fn with_the_frame_credit_one_frame_is_on_its_way_and_the_acknowledgement_releases_the_newest_screen() {
    let probe = Probe::default();
    // Two hundred lines with a pause between them, so that the output arrives in many pieces over many frame intervals.
    // The title that follows says that all of it has been fed to the engine.
    let script = "read go; i=0; while [ $i -lt 200 ]; do i=$((i+1)); echo line-$i; sleep 0.002; done; \
                  printf '\\033]2;all-fed\\007'; sleep 8";
    let pane = spawn(crediting(spec_sh(script)), &probe);
    assert!(wait_until(WAIT, || !probe.frames().is_empty()), "no first frame");

    pane.key(key("Enter", "Enter")).expect("key");
    let fed = |probe: &Probe| probe.events().iter().any(|e| matches!(e, PaneEvent::Title(t) if t == "all-fed"));
    assert!(wait_until(WAIT, || fed(&probe)), "the shell never finished printing");
    thread::sleep(Duration::from_millis(100));
    let sent = probe.frames();
    assert_eq!(sent.len(), 1, "an unacknowledged pane sent more than one frame");

    pane.frame_ack(sent[0].seq).expect("ack");
    assert!(wait_until(WAIT, || probe.frames().len() == 2), "the acknowledgement released no frame");
    thread::sleep(Duration::from_millis(100));
    let sent = probe.frames();
    assert_eq!(sent.len(), 2, "one acknowledgement released more than one frame");
    assert_eq!(sent[1].seq, sent[0].seq + 1, "a frame that was not sent used a sequence number");
    assert!(sent[1].changed.iter().any(|r| row_text(r).contains("line-200")), "the released frame is not the newest screen");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn with_the_frame_credit_a_key_into_an_idle_pane_shows_its_echo_at_once() {
    let probe = Probe::default();
    let interval = Duration::from_millis(400);
    let pane = spawn(crediting(PaneSpec { frame_interval: interval, ..PaneSpec::new("/bin/cat", 80, 24) }), &probe);
    assert!(wait_until(WAIT, || !probe.frames().is_empty()), "no first frame");
    pane.frame_ack(probe.frames()[0].seq).expect("ack");
    thread::sleep(interval + Duration::from_millis(100));

    pane.key(key("KeyX", "x")).expect("key");

    assert!(wait_until(Duration::from_millis(150), || probe.has_text("x")), "the echo was held");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_pane_that_waits_for_an_acknowledgement_sleeps() {
    let probe = Probe::default();
    let pane = spawn(crediting(PaneSpec::new("/bin/cat", 80, 24)), &probe);
    assert!(wait_until(WAIT, || !probe.frames().is_empty()), "no first frame");
    // A changed screen that cannot be sent must not be a reason to wake again and again.
    pane.key(key("KeyX", "x")).expect("key");
    thread::sleep(Duration::from_millis(500));
    assert!(pane.timer_wakes() < 20, "the waiting pane woke {} times", pane.timer_wakes());
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn with_the_frame_credit_the_last_output_of_an_ending_pane_is_still_sent() {
    let probe = Probe::default();
    let pane = spawn(crediting(spec_sh("sleep 0.3; printf last-words")), &probe);

    assert!(wait_until(WAIT, || !probe.exits().is_empty()), "the pane never ended: {:?}", probe.events());
    assert!(probe.has_text("last-words"), "the last output waited for an acknowledgement and was lost");
    assert!(pane.join(Duration::from_secs(3)));
}

/// A `cat` pane with the credit whose first frame is not acknowledged and whose screen has changed since.
fn waiting_cat(probe: &Probe) -> PaneHandle {
    let pane = spawn(crediting(PaneSpec::new("/bin/cat", 80, 24)), probe);
    assert!(wait_until(WAIT, || !probe.frames().is_empty()), "no first frame");
    pane.key(key("KeyX", "x")).expect("key");
    thread::sleep(Duration::from_millis(200));
    assert_eq!(probe.frames().len(), 1, "the changed screen was sent without an acknowledgement");
    pane
}

#[test]
fn with_a_frame_on_its_way_a_request_for_a_full_frame_is_answered_at_once() {
    let probe = Probe::default();
    let pane = waiting_cat(&probe);

    pane.request_full().expect("full");

    assert!(wait_until(WAIT, || probe.frames().len() == 2), "the request waited for the lost acknowledgement");
    let frame = &probe.frames()[1];
    assert!(frame.full, "the frame is not a full one");
    assert_eq!(frame.seq, 2);
    assert!(frame.changed.iter().any(|r| row_text(r).contains('x')), "the full frame is not the newest screen");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn with_a_frame_on_its_way_a_new_grid_brings_a_full_frame_and_the_same_grid_brings_nothing() {
    let probe = Probe::default();
    let pane = waiting_cat(&probe);

    pane.resize(80, 24, (0, 0)).expect("resize");
    thread::sleep(Duration::from_millis(200));
    assert_eq!(probe.frames().len(), 1, "a resize that changes nothing gave up the frame on its way");
    pane.resize(100, 30, (0, 0)).expect("resize");

    assert!(wait_until(WAIT, || probe.frames().len() == 2), "the resize waited for the acknowledgement");
    let frame = &probe.frames()[1];
    assert!(frame.full, "the frame is not a full one");
    assert_eq!((frame.cols, frame.rows), (100, 30));
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn an_acknowledgement_of_an_older_frame_changes_nothing() {
    let probe = Probe::default();
    let pane = waiting_cat(&probe);
    pane.request_full().expect("full");
    assert!(wait_until(WAIT, || probe.frames().len() == 2), "no second frame");
    pane.key(key("KeyY", "y")).expect("key");

    // The first frame's acknowledgement arrives late: the second one is still on its way.
    pane.frame_ack(1).expect("ack");
    thread::sleep(Duration::from_millis(200));
    assert_eq!(probe.frames().len(), 2, "an old acknowledgement released a frame");

    pane.frame_ack(2).expect("ack");
    assert!(wait_until(WAIT, || probe.frames().len() == 3), "the right acknowledgement released nothing");
    assert!(!probe.frames()[2].full);
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_lost_acknowledgement_does_not_freeze_a_pane() {
    let probe = Probe::default();
    let watchdog = Duration::from_millis(400);
    let spec = PaneSpec { ack_watchdog: watchdog, ..crediting(PaneSpec::new("/bin/cat", 80, 24)) };
    let pane = spawn(spec, &probe);
    assert!(wait_until(WAIT, || !probe.frames().is_empty()), "no first frame");

    pane.key(key("KeyX", "x")).expect("key");

    assert!(wait_until(WAIT, || probe.frames().len() >= 2), "the pane is frozen");
    let sent: Vec<(Instant, FrameMsg)> = probe
        .logged()
        .into_iter()
        .filter_map(|(at, _, e)| match e {
            PaneEvent::Frame(f) => Some((at, f)),
            _ => None,
        })
        .collect();
    assert!(sent[1].1.full, "the frame after a lost one is not a full one");
    assert_eq!(sent[1].1.seq, 2);
    assert!(sent[1].1.changed.iter().any(|r| row_text(r).contains('x')));
    let held = sent[1].0.duration_since(sent[0].0);
    assert!(held >= watchdog - Duration::from_millis(50), "the frame did not wait for the watchdog: {held:?}");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn an_idle_pane_sends_nothing_when_the_watchdog_expires_and_its_next_frame_is_full() {
    let probe = Probe::default();
    let watchdog = Duration::from_millis(200);
    let spec = PaneSpec { ack_watchdog: watchdog, ..crediting(PaneSpec::new("/bin/cat", 80, 24)) };
    let pane = spawn(spec, &probe);
    assert!(wait_until(WAIT, || !probe.frames().is_empty()), "no first frame");

    thread::sleep(watchdog * 3);
    assert_eq!(probe.frames().len(), 1, "an unchanged screen was sent again");
    assert!(pane.timer_wakes() < 10, "the watchdog woke the pane {} times", pane.timer_wakes());

    pane.key(key("KeyX", "x")).expect("key");
    assert!(wait_until(WAIT, || probe.frames().len() >= 2), "the pane is frozen");
    assert!(probe.frames()[1].full);
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn the_notice_of_a_held_pane_arrives_although_no_frame_is_acknowledged() {
    let probe = Probe::default();
    let spec = PaneSpec {
        linger: Some(Duration::from_secs(60)),
        ack_watchdog: Duration::from_millis(300),
        ..crediting(spec_sh("exit 1"))
    };
    let pane = spawn(spec, &probe);

    assert!(wait_until(WAIT, || probe.has_text("exited with status 1")), "the notice never arrived: {:?}", probe.events());
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

// ---- a session on a server: the size it names comes from the network --------------------------------------

/// A session on a server with nothing behind it, whose sink the test keeps and calls as the link would.
#[derive(Clone, Default)]
struct Held(Arc<Mutex<Option<PaneSink>>>);

impl RemoteAttach for Held {
    fn link(&self, _: u32, _: Option<u32>, _: (u16, u16), sink: PaneSink) -> holzwave_core::Result<Box<dyn Link>> {
        *self.0.lock().unwrap() = Some(sink);
        Ok(Box::new(NullLink::new()))
    }

    fn host(&self) -> String {
        "server.example".into()
    }
}

impl Held {
    fn sink(&self) -> PaneSink {
        self.0.lock().unwrap().clone().expect("the pane asked for its link")
    }

    /// The spec of a pane that shows a session of this server.
    fn spec(&self) -> PaneSpec {
        let target = RemoteTarget { session: 1, tail: None, attach: Arc::new(self.clone()) };
        PaneSpec { remote: Some(target), ..PaneSpec::new("unused", 80, 24) }
    }
}

#[test]
fn only_the_newest_size_of_a_session_waits_for_a_busy_pane() {
    let probe = Probe::default();
    let session = Held::default();
    let (release, first_resize) = mpsc::channel();
    let script = Script { first_resize: Some(first_resize), ..Script::default() };
    let (pane, spy) = spawn_scripted(session.spec(), &probe, script);
    let sink = session.sink();
    sink.grid(90, 30);
    assert!(wait_until(WAIT, || !spy.resizes.lock().unwrap().is_empty()), "the engine never got the size");

    // The engine thread is inside that resize while the server goes on naming sizes.
    for n in 0..10_000u16 {
        sink.grid(100 + n % 2, 30);
    }
    release.send(()).expect("the engine waits");
    pane.selection_text().expect("answered after every size before it");

    let resizes = spy.resizes.lock().unwrap().clone();
    assert_eq!(resizes, [(90, 30), (101, 30)], "{} sizes were queued", resizes.len());
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_new_size_of_a_session_waits_for_the_acknowledgement_of_the_frame_on_its_way() {
    let probe = Probe::default();
    let session = Held::default();
    let spec = PaneSpec { ack_watchdog: Duration::from_secs(60), ..crediting(session.spec()) };
    let (pane, spy) = spawn_scripted(spec, &probe, Script::default());
    let sink = session.sink();
    assert!(wait_until(WAIT, || probe.frames().len() == 1), "no first frame");

    for (n, cols) in [90, 100, 110, 120].into_iter().enumerate() {
        sink.grid(cols, 30);
        assert!(wait_until(WAIT, || spy.resizes.lock().unwrap().len() == n + 1), "size {cols} was not applied");
        thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(probe.frames().len(), 1, "a server that names sizes does not set the pace of the frames");

    pane.frame_ack(1).expect("ack");
    assert!(wait_until(WAIT, || probe.frames().len() == 2), "the acknowledgement releases the next frame");
    let next = probe.frames().remove(1);
    assert!(next.full);
    assert_eq!((next.cols, next.rows), (120, 30));
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

// ---- what a program can send the page without end ------------------------------------------------------------

impl Probe {
    fn titles(&self) -> Vec<String> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                PaneEvent::Title(title) => Some(title),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn a_program_that_sets_titles_without_end_reaches_the_page_at_a_bounded_pace() {
    let probe = Probe::default();
    let script = Script { titles: 64, ..Script::default() };
    let spec = spec_sh("i=0; while [ $i -lt 100 ]; do printf x; sleep 0.005; i=$((i+1)); done; sleep 30");
    let started = Instant::now();
    let (pane, spy) = spawn_scripted(spec, &probe, script);
    assert!(wait_until(WAIT, || spy.fed.load(Ordering::Relaxed) == 100), "the program did not finish writing");
    let newest = format!("title {}", spy.titles.load(Ordering::Relaxed));
    assert!(wait_until(WAIT, || probe.titles().last() == Some(&newest)), "the newest title never arrived");

    let most = usize::try_from(started.elapsed().as_millis() / TITLE_GAP.as_millis()).unwrap() + 2;
    let told = probe.titles().len();
    assert!(told <= most, "{told} titles in {:?}, at most {most} expected", started.elapsed());
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn the_last_title_of_a_program_arrives_before_the_pane_ends() {
    let probe = Probe::default();
    let script = Script { titles: 1, ..Script::default() };
    let (pane, spy) = spawn_scripted(spec_sh("printf x; sleep 0.01; printf x"), &probe, script);
    assert!(wait_until(WAIT, || probe.exited()), "the pane did not end");
    let newest = format!("title {}", spy.titles.load(Ordering::Relaxed));
    let events = probe.events();
    let at = events.iter().position(|e| *e == PaneEvent::Title(newest.clone()));
    let exit = events.iter().position(|e| matches!(e, PaneEvent::Exited { .. }));
    assert!(at.is_some() && at < exit, "{newest} is missing or late: {:?}", probe.titles());
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_tap_that_is_not_read_keeps_small_pieces_of_output_together() {
    let probe = Probe::default();
    let pane = spawn(PaneSpec { headless: true, ..spec_sh("sleep 30") }, &probe);
    let tap = pane.attach_tap(0, 1 << 20, MIN_TAP_QUEUE_BYTES).expect("tap");
    // Each notice is fed on its own, like a program that writes a few bytes at a time.
    for _ in 0..1000 {
        pane.notice("x").expect("notice");
    }
    pane.read_text(TextRegion::LastRows(1), 100).expect("answered after every notice before it");

    let mut pieces = Vec::new();
    while let Some(TapMsg::Bytes(bytes)) = tap.rx.recv(Duration::ZERO) {
        pieces.push(bytes);
    }
    let bytes: usize = pieces.iter().map(Vec::len).sum();
    assert!(bytes >= 1000 * 10, "every byte is there: {bytes}");
    assert!(pieces.iter().all(|piece| piece.len() <= MIN_TAP_QUEUE_BYTES), "a piece is at most one read");
    assert!(pieces.len() <= 2, "{bytes} bytes wait in {} pieces", pieces.len());
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

// ---- a panic on a thread of the pane ----------------------------------------------------------------------

/// A link whose reader or writer panics the first time it is used.
struct Panicking {
    reading: bool,
}

struct Explodes;

impl std::io::Read for Explodes {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        panic!("scripted reader panic")
    }
}

impl std::io::Write for Explodes {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        panic!("scripted writer panic")
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Link for Panicking {
    fn take_reader(&mut self) -> Option<Box<dyn std::io::Read + Send>> {
        if self.reading { Some(Box::new(Explodes)) } else { NullLink::new().take_reader() }
    }

    fn take_writer(&mut self) -> Option<Box<dyn std::io::Write + Send>> {
        Some(Box::new(Explodes))
    }

    fn process_id(&self) -> Option<u32> {
        None
    }

    fn resize_px(&self, _: u16, _: u16, _: u32, _: u32) -> holzwave_core::Result<()> {
        Ok(())
    }

    fn try_wait(&mut self) -> holzwave_core::Result<Option<u32>> {
        Ok(None)
    }

    fn close(self: Box<Self>) -> holzwave_core::Result<u32> {
        Ok(0)
    }
}

/// A link that never ends its output, for the case where only the writer fails.
struct Endless(Panicking, Option<mpsc::Sender<()>>);

struct Waits(Receiver<()>);

impl std::io::Read for Waits {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        let _ = self.0.recv();
        Ok(0)
    }
}

impl Link for Endless {
    fn take_reader(&mut self) -> Option<Box<dyn std::io::Read + Send>> {
        let (end, waits) = mpsc::channel();
        self.1 = Some(end);
        Some(Box::new(Waits(waits)))
    }

    fn take_writer(&mut self) -> Option<Box<dyn std::io::Write + Send>> {
        self.0.take_writer()
    }

    fn process_id(&self) -> Option<u32> {
        None
    }

    fn resize_px(&self, _: u16, _: u16, _: u32, _: u32) -> holzwave_core::Result<()> {
        Ok(())
    }

    fn try_wait(&mut self) -> holzwave_core::Result<Option<u32>> {
        Ok(None)
    }

    fn close(self: Box<Self>) -> holzwave_core::Result<u32> {
        Ok(0)
    }
}

struct Attach(bool);

impl RemoteAttach for Attach {
    fn link(&self, _: u32, _: Option<u32>, _: (u16, u16), _: PaneSink) -> holzwave_core::Result<Box<dyn Link>> {
        Ok(if self.0 {
            Box::new(Panicking { reading: true })
        } else {
            Box::new(Endless(Panicking { reading: false }, None))
        })
    }

    fn host(&self) -> String {
        "server.example".into()
    }
}

fn panicking_link(reading: bool) -> PaneSpec {
    let target = RemoteTarget { session: 1, tail: None, attach: Arc::new(Attach(reading)) };
    PaneSpec { remote: Some(target), ..PaneSpec::new("unused", 80, 24) }
}

#[test]
fn a_panic_of_the_engine_ends_the_pane_and_its_program() {
    let probe = Probe::default();
    let script = Script { panic_on: Some(b'P'), ..Script::default() };
    let (pane, _spy) = spawn_scripted(spec_sh("sleep 0.1; printf P; exec sleep 30"), &probe, script);
    let pid = pane.pid().expect("a process");

    assert!(wait_until(WAIT, || probe.exited()), "the pane still looks alive: {:?}", probe.events());
    assert!(pane.join(Duration::from_secs(3)));
    assert_eq!(probe.exits().len(), 1);
    assert!(!process_exists(pid), "the program was left running");
    assert!(pane.text("x".into()).is_err(), "an ended pane takes no input");
}

#[test]
fn a_panic_of_the_reader_ends_the_pane() {
    let probe = Probe::default();
    let (pane, _spy) = spawn_scripted(panicking_link(true), &probe, Script::default());
    assert!(wait_until(WAIT, || probe.exited()), "the pane still looks alive: {:?}", probe.events());
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_panic_of_the_writer_ends_the_pane() {
    let probe = Probe::default();
    let (pane, _spy) = spawn_scripted(panicking_link(false), &probe, Script::default());
    pane.text("x".into()).expect("accepted");
    assert!(wait_until(WAIT, || probe.exited()), "the pane still looks alive and drops what is typed");
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_debug_print_of_a_spec_names_the_variables_and_never_their_values() {
    // A launch copies the secrets of a tool into the environment of the spec.
    let spec = PaneSpec { env: vec![("SERVICE_KEY".into(), "value-4c9e".into())], ..PaneSpec::new("sh", 80, 24) };
    let shown = format!("{spec:?} {spec:#?}");
    assert!(shown.contains("SERVICE_KEY"), "{shown}");
    assert!(!shown.contains("value-4c9e"), "{shown}");
}

#[test]
fn the_size_report_a_program_asked_for_reaches_it_when_the_pane_is_resized() {
    let probe = Probe::default();
    // Mode 2048: the terminal tells the program each new size as input. The program prints every report it reads and
    // nothing else, so nothing but the report can bring it.
    let script = "stty raw -echo; printf '\\033[?2048h'; while IFS= read -r -d t r; do printf 'got<%s>\\r\\n' \"${r#?}\"; done";
    let pane = spawn(PaneSpec::new("/bin/bash", 80, 24).args(["-c", script]), &probe);
    assert!(wait_until(WAIT, || probe.has_text("got<[48;24;80;")), "no report when the mode was set: {:?}", probe.events());

    pane.resize(100, 30, (0, 0)).expect("resize");

    assert!(wait_until(WAIT, || probe.has_text("got<[48;30;100;")), "the report of the new size never arrived");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

/// A session on a server whose link keeps what is written to it.
#[derive(Clone, Default)]
struct Written {
    sink: Held,
    bytes: Arc<Mutex<Vec<u8>>>,
}

struct Keeps(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Keeps {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct KeepingLink(NullLink, Arc<Mutex<Vec<u8>>>);

impl Link for KeepingLink {
    fn take_reader(&mut self) -> Option<Box<dyn std::io::Read + Send>> {
        self.0.take_reader()
    }

    fn take_writer(&mut self) -> Option<Box<dyn std::io::Write + Send>> {
        Some(Box::new(Keeps(self.1.clone())))
    }

    fn process_id(&self) -> Option<u32> {
        None
    }

    fn resize_px(&self, _: u16, _: u16, _: u32, _: u32) -> holzwave_core::Result<()> {
        Ok(())
    }

    fn try_wait(&mut self) -> holzwave_core::Result<Option<u32>> {
        Ok(None)
    }

    fn close(self: Box<Self>) -> holzwave_core::Result<u32> {
        Box::new(self.0).close()
    }
}

impl RemoteAttach for Written {
    fn link(&self, s: u32, t: Option<u32>, size: (u16, u16), sink: PaneSink) -> holzwave_core::Result<Box<dyn Link>> {
        self.sink.link(s, t, size, sink)?;
        Ok(Box::new(KeepingLink(NullLink::new(), self.bytes.clone())))
    }

    fn host(&self) -> String {
        "server.example".into()
    }
}

#[test]
fn a_size_report_of_a_mirrored_session_is_not_sent_along_with_a_paste() {
    let probe = Probe::default();
    let session = Written::default();
    let target = RemoteTarget { session: 1, tail: None, attach: Arc::new(session.clone()) };
    let spec = PaneSpec { remote: Some(target), ..PaneSpec::new("unused", 80, 24) };
    let script = Script { size_report: b"size report".to_vec(), ..Script::default() };
    let (pane, spy) = spawn_scripted(spec, &probe, script);
    session.sink.sink().grid(90, 30);
    assert!(wait_until(WAIT, || !spy.resizes.lock().unwrap().is_empty()), "the engine never got the size");

    assert_eq!(pane.paste("typed".into(), true).expect("paste"), PasteOutcome::Written);

    assert!(wait_until(WAIT, || !session.bytes.lock().unwrap().is_empty()), "nothing was written");
    thread::sleep(Duration::from_millis(50));
    assert_eq!(String::from_utf8_lossy(&session.bytes.lock().unwrap()), "typed");
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_paste_cue_into_a_held_pane_says_that_nothing_was_pasted() {
    let probe = Probe::default();
    // The program turned on bracketed paste, where a cue is bytes for it, and then failed.
    let spec = PaneSpec { linger: Some(Duration::from_secs(60)), ..spec_sh("printf '\\033[?2004h'; exit 3") };
    let pane = spawn(spec, &probe);
    assert!(wait_until(WAIT, || probe.events().contains(&PaneEvent::Held { code: Some(3) })), "{:?}", probe.events());

    let error = pane.paste_cue().expect_err("nobody is there to be told");

    assert_eq!(error.to_string(), holzwave_core::pane::PASTE_CLOSED);
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}

#[test]
fn a_title_that_another_follows_at_once_still_reaches_the_page_before_it() {
    let probe = Probe::default();
    let pane = spawn(spec_sh("printf '\\033]2;one\\007\\033]2;two\\007'; sleep 30"), &probe);

    assert!(wait_until(WAIT, || probe.titles().len() >= 2), "{:?}", probe.titles());

    assert_eq!(probe.titles(), ["one", "two"]);
    pane.close();
    assert!(pane.join(Duration::from_secs(3)));
}
