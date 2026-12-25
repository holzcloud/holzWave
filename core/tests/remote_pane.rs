// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! A pane that shows a session on a server, with the real engine, against a scripted server on a loopback socket.
//!
//! - the states of the connection (reconnecting with its count, failed with a way to try again, signed out), the notices on
//!   the screen and what is typed while the connection is down;
//! - the clean re-attach: after a resync, a reconnect and a request for older lines the pane holds exactly what a new pane
//!   holds when it is attached at that moment, to the byte of its own snapshot;
//! - the end of a session, with its status, and the words of the design record;
//! - the writer view, the takeover, the grid rule (the writer's size is the session's, a watcher follows) and older lines
//!   that keep the viewport where it was;
//! - a hostile server ends the attachment with a fixed sentence and nothing else.
#![cfg(feature = "ghostty")]
#![cfg(unix)]

#[path = "support/fake_device.rs"]
mod fake_device;
mod kitty_support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fake_device::{Conn, FakeDevice, Got, PATIENCE, SERVER_WORDS};
use holzwave_core::GhosttyEngine;
use holzwave_core::conn::{ConnState, RemoteState};
use holzwave_core::engine::{DomKey, TerminalEngine};
use holzwave_core::pane::{PaneEvent, PaneHandle, PaneSpec, RemoteTarget};
use holzwave_core::remote::hub::{Hub, HubOptions};
use holzwave_core::remote::link::{
    EXIT_GAVE_UP, INPUT_DROPPED_FOR, NOTICE_ATTACHING, NOTICE_LOADING_OLDER, NOTICE_RECONNECTING, NOTICE_RESYNCING, NOTICE_UNREACHABLE, notice,
    notice_ended,
};
use holzwave_core::remote::proto::{Event, Op, Request, WriterView};
use holzwave_core::server_link::Fault;
use holzwave_core::ssh::Reconnect;
use holzwave_core::textread::TextRegion;

const BOUND: usize = 4 * 1024 * 1024;

#[derive(Clone, Default)]
struct Probe {
    events: Arc<Mutex<Vec<PaneEvent>>>,
}

impl Probe {
    fn sink(&self) -> impl FnMut(PaneEvent) + Send + 'static {
        let events = self.events.clone();
        move |event| {
            if !matches!(event, PaneEvent::Frame(_)) {
                events.lock().unwrap().push(event);
            }
        }
    }

    fn changes(&self) -> usize {
        self.events.lock().unwrap().iter().filter(|e| **e == PaneEvent::ConnChanged).count()
    }

    fn held(&self) -> Vec<Option<u32>> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| if let PaneEvent::Held { code } = e { Some(*code) } else { None })
            .collect()
    }

    /// Waits for the pane to be held, closes it and returns the codes of its `Exited` events.
    fn end(&self, pane: &PaneHandle) -> Vec<Option<u32>> {
        wait_for("the pane to be held", || !self.held().is_empty());
        assert!(self.exits().is_empty(), "a held pane has not ended yet");
        pane.close();
        assert!(pane.join(PATIENCE), "closing a held pane ends it");
        self.exits()
    }

    fn exits(&self) -> Vec<Option<u32>> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| if let PaneEvent::Exited { code } = e { Some(*code) } else { None })
            .collect()
    }
}

fn hub_with(device: &FakeDevice, tune: impl FnOnce(&mut HubOptions)) -> Hub {
    let mut options = HubOptions::default();
    tune(&mut options);
    Hub::new(device.endpoint.clone(), options)
}

fn fast() -> impl FnOnce(&mut HubOptions) {
    |o| o.reconnect = Reconnect { attempts: 3, delay: Duration::from_millis(30) }
}

fn start_pane(hub: &Hub, session: u32, size: (u16, u16), tail: Option<u32>) -> (PaneHandle, Probe) {
    let mut spec = PaneSpec::new("remote", size.0, size.1);
    spec.exit_poll = None;
    // The pane is held when its session ends, so that the last screen and the notice can be read.
    spec.linger = Some(Duration::from_secs(3600));
    spec.remote = Some(RemoteTarget { session, tail, attach: Arc::new(hub.clone()) });
    let probe = Probe::default();
    let pane = PaneHandle::spawn_ghostty(1, spec, probe.sink()).expect("the pane starts");
    (pane, probe)
}

fn screen(pane: &PaneHandle) -> String {
    pane.read_text(TextRegion::LastRows(200), 1 << 20).ok().flatten().map(|r| r.text).unwrap_or_default()
}

fn viewport(pane: &PaneHandle) -> String {
    pane.read_text(TextRegion::Screen, 1 << 20).ok().flatten().map(|r| r.text).unwrap_or_default()
}

fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !check() {
        assert!(Instant::now() < deadline, "{what} did not happen in time");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_text(pane: &PaneHandle, needle: &str) {
    wait_for(&format!("the screen showing {needle:?}"), || screen(pane).contains(needle));
}

fn wait_state(pane: &PaneHandle, want: impl Fn(&ConnState) -> bool) {
    wait_for("the state", || want(&pane.conn_state()));
}

fn count(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}

/// Whether the view says that a key was typed and not sent.
fn not_sent(pane: &PaneHandle) -> bool {
    pane.remote_view().expect("a remote pane has a view").not_sent
}

fn dropped(pane: &PaneHandle) -> u64 {
    pane.remote_view().expect("a remote pane has a view").dropped_input
}

fn enter(pane: &PaneHandle) {
    pane.key(DomKey { code: "Enter".into(), key: "Enter".into(), ..DomKey::default() }).expect("a key");
}

/// The state of a session on a server, as a program there made it: a terminal of its own that the scripted server snapshots.
struct Session {
    engine: GhosttyEngine,
    /// The number the next live chunk has.
    next_seq: u32,
}

impl Session {
    fn new(cols: u16, rows: u16) -> Session {
        Session { engine: GhosttyEngine::new(cols, rows, 10_000).expect("engine"), next_seq: 0 }
    }

    fn print(&mut self, text: &str) {
        self.engine.feed(text.as_bytes());
    }

    fn lines(&mut self, from: u32, to: u32) {
        for n in from..to {
            self.print(&format!("line {n}\r\n"));
        }
    }

    /// Answers an attach the way the server does: the grid, the writer view, whether older lines exist, and the snapshot of the
    /// tail that was asked for (`default_tail` when it was not) in chunks.
    fn serve(&mut self, conn: &mut Conn, request: &Request, writer: WriterView, default_tail: u32) -> u32 {
        let Op::Attach { session, tail, .. } = request.op else { panic!("an attach was expected, got {request:?}") };
        let wanted = tail.unwrap_or(default_tail) as usize;
        let history = self.engine.scrollback_rows();
        let rows = wanted.min(history);
        let snapshot = self.engine.snapshot_vt(rows, BOUND).expect("snapshot");
        let (cols, grid_rows) = self.engine.size().expect("size");
        conn.attached(request.id, session, cols, grid_rows, writer, history > rows, snapshot.len() as u32);
        let mut seq = 0;
        for chunk in snapshot.chunks(16 * 1024) {
            conn.snapshot(session, seq, chunk);
            seq += 1;
        }
        self.next_seq = seq;
        wanted as u32
    }

    /// Answers an attach by the fake's model of the server's rule for the right to write (see `Conn::answer_attach`): the writer
    /// view follows the token the pane presented, not a view the test chooses. Returns the view it said.
    fn serve_by_token(&mut self, conn: &mut Conn, request: &Request, default_tail: u32) -> WriterView {
        let Op::Attach { session, tail, .. } = request.op else { panic!("an attach was expected, got {request:?}") };
        let wanted = tail.unwrap_or(default_tail) as usize;
        let rows = wanted.min(self.engine.scrollback_rows());
        let snapshot = self.engine.snapshot_vt(rows, BOUND).expect("snapshot");
        let (cols, grid_rows) = self.engine.size().expect("size");
        let writer = conn.answer_attach(request, cols, grid_rows, snapshot.len() as u32);
        let mut seq = 0;
        for chunk in snapshot.chunks(16 * 1024) {
            conn.snapshot(session, seq, chunk);
            seq += 1;
        }
        self.next_seq = seq;
        writer
    }

    fn live(&mut self, conn: &mut Conn, session: u32, text: &str) {
        self.print(text);
        conn.live(session, self.next_seq, text.as_bytes());
        self.next_seq += 1;
    }

    /// The snapshot a new pane would be given for `tail` rows now.
    fn fresh(&mut self, tail: usize) -> Vec<u8> {
        let rows = tail.min(self.engine.scrollback_rows());
        self.engine.snapshot_vt(rows, BOUND).expect("snapshot")
    }
}

/// What the pane's own engine would snapshot, with `tail` rows.
fn pane_snapshot(pane: &PaneHandle, tail: usize) -> (Vec<u8>, (u16, u16), usize) {
    let tap = pane.attach_tap(tail, BOUND, 1 << 20).expect("tap");
    let out = (tap.snapshot.clone(), tap.size, tap.history_rows);
    pane.detach_tap(tap.id);
    out
}

/// A pane attached to a scripted server with `session` as its content; returns when the pane shows it.
fn attached_pane(
    device: &FakeDevice,
    hub: &Hub,
    id: u32,
    session: &mut Session,
    writer: WriterView,
    tail: Option<u32>,
    marker: &str,
) -> (PaneHandle, Probe, Conn) {
    let size = session.engine.size().expect("size");
    let (pane, probe) = start_pane(hub, id, size, tail);
    let mut conn = device.accept();
    let request = conn.request();
    session.serve(&mut conn, &request, writer, 100);
    wait_text(&pane, marker);
    (pane, probe, conn)
}

// ---------------------------------------------------------------------------------------------------------------------
// The connection: states, notices, reconnect
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn a_dropped_socket_shows_reconnecting_once_with_the_count_and_heals_with_a_fresh_token() {
    let device = FakeDevice::start();
    // The defaults: five tries, three seconds apart, as an SSH pane has.
    let hub = hub_with(&device, |_| {});
    let mut session = Session::new(80, 24);
    session.print("first screen$ ");
    let (pane, probe, conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "first screen$");
    assert_eq!(pane.conn_state(), ConnState::Connected);

    conn.cut();
    wait_state(&pane, |s| matches!(s, ConnState::Reconnecting { .. }));
    assert_eq!(pane.conn_state(), ConnState::Reconnecting { attempt: 1, of: 5, in_secs: 3 });
    wait_text(&pane, NOTICE_RECONNECTING);
    assert_eq!(count(&screen(&pane), NOTICE_RECONNECTING), 1, "once, not once per try");

    // After the pause the hub connects again with another token and attaches the pane again.
    session.print("\r\nafter the gap$ ");
    let mut conn = device.accept();
    let request = conn.request();
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&pane, "after the gap$");
    wait_state(&pane, |s| *s == ConnState::Connected);
    let screen_now = screen(&pane);
    assert!(!screen_now.contains(NOTICE_RECONNECTING), "the fresh attach replaced the screen: {screen_now:?}");
    let seen = device.seen();
    assert_eq!(seen.len(), 2);
    assert_ne!(seen[0].authorization, seen[1].authorization, "a fresh token for every connection");
    assert!(probe.exits().is_empty(), "the pane stayed open all the time");
}

#[test]
fn when_the_tries_are_used_the_pane_fails_waits_for_enter_counts_what_is_typed_as_not_sent_and_a_close_ends_the_wait() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("prompt$ ");
    let (pane, probe, conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "prompt$");
    conn.cut();
    // The server is there and does not speak: every try fails.
    device.drop_connections_for(Duration::from_millis(500));
    wait_state(&pane, |s| *s == ConnState::Failed);
    wait_text(&pane, NOTICE_UNREACHABLE);
    let text = screen(&pane);
    assert_eq!(count(&text, NOTICE_RECONNECTING), 1, "one Reconnecting line for the whole loss: {text:?}");
    assert_eq!(count(&text, NOTICE_UNREACHABLE), 1);

    assert!(!not_sent(&pane), "nothing was typed yet");

    // Typed bytes are not sent and not kept; they are counted, and the view says so.
    pane.text("abc".into()).unwrap();
    wait_for("the state", || not_sent(&pane));
    assert_eq!(dropped(&pane), 3);
    assert!(device.accept_within(Duration::from_millis(400)).is_none(), "nothing happens by itself after the tries");
    assert_eq!(pane.conn_state(), ConnState::Failed);

    // Enter is one fresh try, and the other bytes of its buffer are counted like any typed bytes. The server still does not
    // speak: failed again, and the line that says so is not written a second time.
    pane.text("xy\r".into()).unwrap();
    wait_for("the count", || dropped(&pane) == 5);
    device.drop_connections_for(Duration::from_millis(600));
    wait_state(&pane, |s| *s == ConnState::Failed);
    assert_eq!(count(&screen(&pane), NOTICE_UNREACHABLE), 1, "once per failure, not once per try");
    assert_eq!(dropped(&pane), 5, "the two bytes beside the Enter were counted, the Enter was not");
    // Another Enter, alone in its buffer, drops nothing; this time the server answers: what was typed meanwhile never arrived.
    enter(&pane);
    let mut conn = device.accept();
    let request = conn.request();
    session.print("back$ ");
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&pane, "back$");
    assert!(!screen(&pane).contains("abc"), "typed bytes are not kept while the connection is down");
    assert!(!screen(&pane).contains("Not sent"), "the state is the header's, never a line on the screen");
    let got = conn.drain(Duration::from_millis(200));
    assert!(!got.iter().any(|g| matches!(g, Got::Input { .. })), "{got:?}");
    assert_eq!(dropped(&pane), 5, "an Enter that starts the try drops nothing");
    assert!(not_sent(&pane), "the state outlives the reconnect: this pane has not sent a key since");

    // Failed again, then a close ends the wait.
    conn.cut();
    device.drop_connections_for(Duration::from_millis(500));
    wait_state(&pane, |s| *s == ConnState::Failed);
    pane.close();
    assert!(pane.join(PATIENCE), "closing the pane ends the wait");
    assert_eq!(probe.exits().len(), 1);
}

#[test]
fn a_network_that_goes_silent_shows_reconnecting_within_the_bound_then_unreachable_and_what_was_kept_for_it_says_not_sent_when_no_try_is_left() {
    let device = FakeDevice::start();
    let silence = Duration::from_millis(300);
    let hub = hub_with(&device, |o| {
        o.silence = silence;
        o.reconnect = Reconnect { attempts: 3, delay: Duration::from_millis(30) };
    });
    let mut session = Session::new(80, 24);
    session.print("prompt$ ");
    let (pane, probe, silent) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "prompt$");
    assert_eq!(pane.conn_state(), ConnState::Connected);
    assert_eq!(pane.remote_view().unwrap().writer, WriterView::Writing);

    // The link freezes: the TCP connection stays open and nothing passes either way. No error and no close ever comes.
    let started = Instant::now();
    wait_state(&pane, |s| matches!(s, ConnState::Reconnecting { .. }));
    let waited = started.elapsed();
    assert!(waited <= silence + Duration::from_millis(700), "the silence was noticed after {waited:?}");
    // The header's label follows the state of the connection: while it is made again the pane no longer says it writes.
    assert!(matches!(pane.conn_state(), ConnState::Reconnecting { attempt: 1, of: 3, .. }), "{:?}", pane.conn_state());
    wait_text(&pane, NOTICE_RECONNECTING);
    // Typed after the bound, while the pane reconnects: this pane wrote, so the hub keeps it for the connection that may come back.
    // That is not a lost key yet: the view says nothing. (The hub's thread is making a try that blocks on the upgrade, so it
    // handles the key as soon as the tries below fail; the test cannot watch it being kept.)
    assert!(!not_sent(&pane));
    pane.text("late".into()).unwrap();
    assert!(!not_sent(&pane), "a kept key is not a lost key");
    assert_eq!(dropped(&pane), 0);

    // The server is there and does not speak: every try fails, and the pane waits for Enter. No try is left for what was kept: it
    // is dropped and the view says so.
    device.drop_connections_for(Duration::from_millis(500));
    wait_state(&pane, |s| *s == ConnState::Failed);
    wait_text(&pane, NOTICE_UNREACHABLE);
    wait_for("the state", || not_sent(&pane));
    assert_eq!(dropped(&pane), 4, "\"late\" was counted when it was given up");
    wait_for("nothing kept", || hub.stats().kept_input_bytes == 0);
    let text = screen(&pane);
    assert_eq!(count(&text, NOTICE_RECONNECTING), 1, "one Reconnecting line for the whole loss: {text:?}");
    assert_eq!(count(&text, NOTICE_UNREACHABLE), 1, "{text:?}");
    assert!(probe.held().is_empty() && probe.exits().is_empty(), "the pane did not end");
    pane.text("later".into()).unwrap();
    assert_eq!(pane.conn_state(), ConnState::Failed);

    // Enter is one fresh try and the server answers: nothing typed after the bound reaches it.
    enter(&pane);
    let mut conn = device.accept();
    let request = conn.request();
    session.print("back$ ");
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&pane, "back$");
    wait_state(&pane, |s| *s == ConnState::Connected);
    assert!(!screen(&pane).contains("late"), "what was given up is not sent when the connection is back");
    assert_eq!(dropped(&pane), 9, "\"late\" and \"later\"");
    assert!(not_sent(&pane), "attached again, the state stays until this pane sends a key");
    assert!(probe.exits().is_empty(), "the pane stayed open all the time");
    // The first typed byte the pane sends while it writes ends the state; nothing typed before it arrived (the silence bound of
    // this hub is short and the scripted server says nothing, so the connection is used at once).
    conn.ping();
    pane.text("ls\r".into()).unwrap();
    assert_eq!(conn.drain(Duration::from_millis(200)), vec![Got::Input { session: 4, bytes: b"ls\r".to_vec() }]);
    wait_for("the state to end", || !not_sent(&pane));
    drop(silent);
    pane.close();
    assert!(pane.join(PATIENCE));
}

#[test]
fn the_unreachable_line_is_written_once_per_failure_however_often_enter_tries_again_and_once_more_after_a_new_failure() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("prompt$ ");
    let (pane, _probe, conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "prompt$");
    conn.cut();
    device.drop_connections_for(Duration::from_millis(500));
    wait_state(&pane, |s| *s == ConnState::Failed);
    wait_text(&pane, NOTICE_UNREACHABLE);
    assert_eq!(count(&screen(&pane), NOTICE_UNREACHABLE), 1);

    // Three Enters, each a try that fails again: the pane is in the connecting state while the try lasts (nothing answers it
    // until the scripted server drops it), and the screen holds the line once.
    for round in 1..=3 {
        enter(&pane);
        wait_state(&pane, |s| *s == ConnState::Connecting);
        device.drop_connections_for(Duration::from_millis(400));
        wait_state(&pane, |s| *s == ConnState::Failed);
        let text = screen(&pane);
        assert_eq!(count(&text, NOTICE_UNREACHABLE), 1, "try {round} wrote the line again: {text:?}");
        assert_eq!(count(&text, NOTICE_RECONNECTING), 1, "{text:?}");
    }

    // The server is back: Enter attaches the pane again. That ends the failure, so a new one writes the line once more.
    enter(&pane);
    let mut conn = device.accept();
    let request = conn.request();
    session.print("back$ ");
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&pane, "back$");
    wait_state(&pane, |s| *s == ConnState::Connected);
    assert_eq!(count(&screen(&pane), NOTICE_UNREACHABLE), 0, "the fresh attach replaced the screen");
    conn.cut();
    device.drop_connections_for(Duration::from_millis(500));
    wait_state(&pane, |s| *s == ConnState::Failed);
    wait_text(&pane, NOTICE_UNREACHABLE);
    assert_eq!(count(&screen(&pane), NOTICE_UNREACHABLE), 1, "a new failure writes it once");
    pane.close();
    assert!(pane.join(PATIENCE));
}

#[test]
fn a_server_gone_behind_a_proxy_that_answers_502_is_unreachable_the_pane_waits_for_enter_and_never_ends() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("prompt$ ");
    let (pane, probe, conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "prompt$");
    conn.cut();
    // The proxy is there and its server is gone: every try is answered 502.
    device.refuse_for(502, Duration::from_millis(500));
    wait_state(&pane, |s| *s == ConnState::Failed);
    wait_text(&pane, NOTICE_UNREACHABLE);
    let text = screen(&pane);
    assert_eq!(count(&text, NOTICE_RECONNECTING), 1, "one Reconnecting line for the whole loss: {text:?}");
    assert_eq!(count(&text, NOTICE_UNREACHABLE), 1, "{text:?}");
    assert!(!text.contains(Fault::Refused.sentence()), "a proxy's 502 is not a refusal: {text:?}");
    assert!(!text.contains(SERVER_WORDS), "nothing the proxy wrote is shown: {text:?}");
    // The pane is still there and waits: it was neither held nor ended, so no status was given.
    assert!(probe.held().is_empty() && probe.exits().is_empty(), "the pane did not end");
    assert_eq!(pane.conn_state(), ConnState::Failed);

    // The server is back: Enter attaches the pane again and the session's text appears.
    enter(&pane);
    let mut conn = device.accept();
    let request = conn.request();
    session.print("back after the restart$ ");
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&pane, "back after the restart$");
    wait_state(&pane, |s| *s == ConnState::Connected);
    assert!(probe.exits().is_empty(), "the pane stayed open all the time");
    pane.close();
    assert!(pane.join(PATIENCE));
}

#[test]
fn a_token_the_server_no_longer_takes_is_not_tried_again_the_pane_says_so_at_once_and_enter_attaches_after_a_new_sign_in() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("prompt$ ");
    let (pane, probe, conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "prompt$");
    conn.close(holzwave_core::remote::proto::CLOSE_REVOKED);
    wait_state(&pane, |s| *s == ConnState::Failed);
    wait_text(&pane, Fault::SignedOut.sentence());
    assert!(device.accept_within(Duration::from_millis(500)).is_none(), "4401 is never retried");
    assert!(probe.exits().is_empty(), "the pane is still there to read");

    // The person signs in again, then presses Enter: one attach, with a token the endpoint hands out now.
    enter(&pane);
    let mut conn = device.accept();
    let request = conn.request();
    session.print("signed in again$ ");
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&pane, "signed in again$");
    wait_state(&pane, |s| *s == ConnState::Connected);
    assert_eq!(device.endpoint.handed().len(), 2);
}

#[test]
fn a_refused_token_at_the_first_connect_is_signed_out_and_an_unknown_session_ends_the_pane_with_its_sentence() {
    // A token the server refuses.
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let (pane, probe) = start_pane(&hub, 4, (80, 24), None);
    device.refuse(401);
    wait_state(&pane, |s| *s == ConnState::Failed);
    wait_text(&pane, Fault::SignedOut.sentence());
    assert!(probe.exits().is_empty());
    pane.close();
    assert!(pane.join(PATIENCE));

    // A session the server does not know.
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let (pane, probe) = start_pane(&hub, 4, (80, 24), None);
    let mut conn = device.accept();
    let request = conn.request();
    conn.error(request.id, holzwave_core::remote::proto::ErrorWord::NotFound);
    wait_text(&pane, "That session is not on the server any more.");
    assert_eq!(probe.end(&pane), vec![Some(EXIT_GAVE_UP)]);
    assert_eq!(probe.held(), vec![Some(EXIT_GAVE_UP)]);
    assert_eq!(pane.conn_state(), ConnState::Closed);
}

// ---------------------------------------------------------------------------------------------------------------------
// The clean re-attach
// ---------------------------------------------------------------------------------------------------------------------

/// A session with a history, styled text, a program that cleared the screen, a title and a cursor that is not at home.
fn rich_session() -> Session {
    let mut session = Session::new(80, 24);
    session.lines(0, 300);
    session.print("\x1b[2J\x1b[H\x1b[31;1mcleared and redrawn\x1b[0m\r\n");
    session.lines(300, 330);
    session.print("\x1b[?2004h\x1b[10;5H\x1b]0;a title\x07marker-end");
    session
}

#[test]
fn after_a_resync_a_reconnect_and_older_lines_the_pane_holds_what_a_new_pane_would_hold() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = rich_session();
    let (pane, _probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, Some(100), "marker-end");
    assert_eq!(pane_snapshot(&pane, 1000).0, session.fresh(100), "the first attach");

    // Output the pane has already shown before the server asks for a fresh start.
    session.live(&mut conn, 4, "\r\nsome live output");
    wait_text(&pane, "some live output");

    // 1. A resync: the server says the pane was too slow. The answer is delayed so that the state can be read.
    conn.event(Event::Resync { session: 4 });
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 4, tail: Some(100), resume: None }, "the tail the pane last used");
    wait_for("the resyncing state", || pane.remote_view().is_some_and(|v| v.state == RemoteState::Resyncing));
    wait_text(&pane, NOTICE_RESYNCING);
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_for("the state to end", || pane.remote_view().is_some_and(|v| v.state == RemoteState::None));
    // The state ends with the answer, before the pane has read the snapshot that follows it: wait for the new content.
    wait_for("the fresh screen", || {
        let text = screen(&pane);
        text.contains("marker-end") && !text.contains(NOTICE_RESYNCING)
    });
    assert_eq!(pane_snapshot(&pane, 1000).0, session.fresh(100), "after a resync");
    assert!(!screen(&pane).contains(NOTICE_RESYNCING));

    // 2. A reconnect, after a program wrote more.
    session.print("\r\nwritten while the socket was away");
    conn.cut();
    let mut conn = device.accept();
    let request = conn.request();
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&pane, "written while the socket was away");
    wait_state(&pane, |s| *s == ConnState::Connected);
    assert_eq!(pane_snapshot(&pane, 1000).0, session.fresh(100), "after a reconnect");

    // 3. Older lines: a longer tail, and the pane then holds what a new pane with that tail holds.
    let before = pane_snapshot(&pane, 1000).2;
    pane.load_older().unwrap();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 4, tail: Some(200), resume: None }, "the tail doubles");
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_for("older lines", || pane_snapshot(&pane, 1000).2 > before);
    wait_for("the state to end", || pane.remote_view().is_some_and(|v| v.state == RemoteState::None));
    assert_eq!(pane_snapshot(&pane, 1000).0, session.fresh(200), "after older lines");
}

#[test]
fn a_session_that_ends_keeps_its_last_screen_and_the_notice_and_ends_the_pane_once_with_its_status() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("running$ ");
    let (pane, probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "running$");
    conn.event(Event::Exited { session: 4, code: Some(3) });
    wait_text(&pane, "Session ended · exit 3");
    let text = screen(&pane);
    assert!(text.contains("running$"), "the last screen stays: {text:?}");
    assert_eq!(probe.end(&pane), vec![Some(3)], "one Exited, with the status of the program");
    assert_eq!(probe.held(), vec![Some(3)]);
    assert_eq!(pane.conn_state(), ConnState::Closed);
    // The pane told the server it left: the place is given back.
    let request = conn.request();
    assert_eq!(request.op, Op::Detach { session: 4 });
}

#[test]
fn the_words_of_every_notice_are_the_words_of_the_design_record_and_a_notice_is_plain_text() {
    let design = include_str!("../../docs/design.md");
    // The table of the states: the line on the screen is the fourth cell of each row after the header.
    let at = design.find("| State | Dot | Header context | Line on the screen | Writer label |").expect("the table of the states of a pane");
    let table: Vec<&str> = design[at..].lines().skip(2).take(6).collect();
    let cells: Vec<String> = table
        .iter()
        .map(|row| row.split('|').nth(4).expect("a fourth cell").trim().trim_matches('`').to_owned())
        .collect();
    assert_eq!(cells[0], NOTICE_ATTACHING);
    assert_eq!(cells[1], NOTICE_LOADING_OLDER);
    assert_eq!(cells[2], NOTICE_RESYNCING);
    assert_eq!(cells[3], notice_ended(Some(7)).replace('7', "N"));
    assert_eq!(cells[4], NOTICE_RECONNECTING);
    assert_eq!(cells[5], NOTICE_UNREACHABLE);

    // Plain text: control characters become spaces, so no sequence of a server can ride in a notice.
    let line = String::from_utf8(notice("a\x1b[31mb\x07\x1b]0;x\x07c\r\nd")).unwrap();
    assert_eq!(line.matches('\x1b').count(), 2, "only the two of the colour that wraps it: {line:?}");
    assert!(!line.contains('\x07'));
    assert!(line.starts_with("\r\n\x1b[33m") && line.ends_with("\x1b[0m\r\n"));
}

// ---------------------------------------------------------------------------------------------------------------------
// The writer view, the grid rule and older lines
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn the_view_is_none_for_a_local_pane_and_follows_the_events_of_the_server_in_order_with_the_bytes() {
    let local = PaneHandle::spawn_ghostty(2, PaneSpec::new("/bin/sh", 80, 24).args(["-c", "sleep 5"]), |_| {}).expect("a local pane");
    assert!(local.remote_view().is_none());
    assert!(local.takeover().is_err() && local.load_older().is_err());
    local.close();

    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
    let first = pane.remote_view().expect("a remote pane has a view");
    assert_eq!((first.session, first.writer, first.state), (4, WriterView::Free, RemoteState::Attaching));
    let mut conn = device.accept();
    let request = conn.request();
    let mut session = Session::new(100, 30);
    session.lines(0, 100);
    session.serve(&mut conn, &request, WriterView::Watching, 20);
    wait_for("the attach", || pane.remote_view().is_some_and(|v| v.state == RemoteState::None));
    let view = pane.remote_view().unwrap();
    assert_eq!((view.writer, view.cols, view.rows, view.more), (WriterView::Watching, 100, 30, true));
    conn.event(Event::Writer { session: 4, state: WriterView::Free, epoch: 1 });
    wait_for("free", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Free));
    conn.event(Event::Writer { session: 4, state: WriterView::Writing, epoch: 1 });
    wait_for("writing", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Writing));
}

#[test]
fn input_the_server_dropped_is_said_in_the_view_for_a_few_seconds_and_never_on_the_screen() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("busy$ ");
    let (pane, _probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "busy$");
    let before = screen(&pane);
    conn.event(Event::Dropped { session: 4 });
    wait_for("the dropped state", || pane.remote_view().is_some_and(|v| v.state == RemoteState::InputDropped));
    assert_eq!(pane.remote_view().unwrap().writer, WriterView::Writing, "the writer view stays");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(screen(&pane), before, "the screen stays the session's: the notice is the header's");
    // An event about another session changes nothing here.
    conn.event(Event::Dropped { session: 5 });
    // The state ends by itself a few seconds after the last word of the server.
    let deadline = Instant::now() + INPUT_DROPPED_FOR + Duration::from_secs(5);
    while pane.remote_view().is_some_and(|v| v.state == RemoteState::InputDropped) {
        assert!(Instant::now() < deadline, "the dropped state never ended");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(pane.remote_view().unwrap().state, RemoteState::None);
}

#[test]
fn every_change_of_what_the_header_shows_is_announced_and_the_same_value_is_not() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("busy$ ");
    let (pane, probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "busy$");
    wait_for("the attach is announced", || probe.changes() > 0);
    let settled = || {
        std::thread::sleep(Duration::from_millis(300));
        probe.changes()
    };
    let before = settled();
    conn.event(Event::Writer { session: 4, state: WriterView::Writing, epoch: 1 });
    assert_eq!(settled(), before, "the writer it already is");
    conn.event(Event::Writer { session: 4, state: WriterView::Free, epoch: 1 });
    wait_for("the writer change", || probe.changes() > before);

    let before = settled();
    conn.event(Event::Dropped { session: 4 });
    wait_for("the dropped state is announced", || probe.changes() > before);
    let said = settled();
    // It ends by time, with no further word of the server, and the end is announced too.
    let deadline = Instant::now() + INPUT_DROPPED_FOR + Duration::from_secs(5);
    while probe.changes() == said {
        assert!(Instant::now() < deadline, "the end of the dropped state was never announced");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(pane.remote_view().unwrap().state, RemoteState::None);

    let before = settled();
    drop(conn);
    wait_state(&pane, |state| matches!(state, ConnState::Reconnecting { .. }));
    wait_for("the lost connection is announced", || probe.changes() > before);
    pane.close();
}

#[test]
fn a_writing_pane_whose_connection_drops_and_is_accepted_again_with_its_token_is_writing_and_sends_what_is_typed() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("writer$ ");
    // The tile is the session's size: nothing to resize after an attach.
    let (pane, probe) = start_pane(&hub, 4, (80, 24), None);
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Writing);
    wait_text(&pane, "writer$");
    wait_for("writing", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Writing && v.state == RemoteState::None));
    pane.text("a".into()).unwrap();
    assert_eq!(conn.drain(Duration::from_millis(300)), vec![Got::Input { session: 4, bytes: b"a".to_vec() }]);

    // The connection is cut and made again: the hub presents the token of the answer before, and the right is kept.
    conn.cut();
    wait_state(&pane, |s| matches!(s, ConnState::Reconnecting { .. }));
    session.print("\r\nafter the gap$ ");
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(request.op, Op::Attach { session: 4, tail: None, resume: Some(device.issued()[0].clone()) });
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Writing);
    wait_text(&pane, "after the gap$");
    wait_state(&pane, |s| *s == ConnState::Connected);
    let view = pane.remote_view().unwrap();
    assert_eq!((view.writer, view.state), (WriterView::Writing, RemoteState::None), "{view:?}");
    // The size is the same, so none is sent again; what is typed after the gap is sent, with no takeover before it.
    assert!(conn.request_within(Duration::from_millis(300)).is_none(), "no size and no takeover was sent");
    pane.text("b".into()).unwrap();
    assert_eq!(conn.drain(Duration::from_millis(300)), vec![Got::Input { session: 4, bytes: b"b".to_vec() }]);
    assert_eq!(dropped(&pane), 0);
    assert!(!not_sent(&pane));
    assert!(probe.exits().is_empty());
}

#[test]
fn a_resumed_writer_sends_the_size_of_its_tile_again_only_when_it_is_not_the_sessions() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("created small$ ");
    // The tile is bigger than the session, and the scripted server never changes the session's size.
    let (pane, _probe) = start_pane(&hub, 4, (100, 30), None);
    let mut conn = device.accept();
    let request = conn.request();
    session.serve_by_token(&mut conn, &request, 100);
    let request = conn.request();
    assert_eq!(request.op, Op::Resize { session: 4, cols: 100, rows: 30 });
    wait_text(&pane, "created small$");

    conn.cut();
    let mut conn = device.accept();
    let request = conn.request();
    assert!(matches!(&request.op, Op::Attach { resume: Some(_), .. }));
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Writing);
    let request = conn.request();
    assert_eq!(request.op, Op::Resize { session: 4, cols: 100, rows: 30 }, "the tile still differs, so its size is sent again");
    wait_for("writing", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Writing));
}

#[test]
fn with_a_wrong_or_no_token_the_fake_says_free_and_the_pane_says_free_drops_what_is_typed_and_waits_for_a_takeover() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("writer$ ");
    let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Writing);
    wait_text(&pane, "writer$");

    // A wrong token: another device wrote while the connection was away, so the token of this one is no longer the writer's.
    conn.cut();
    device.set_writing(false);
    session.print("\r\nafter the gap$ ");
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Free);
    wait_text(&pane, "after the gap$");
    wait_for("free", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Free && v.state == RemoteState::None));
    pane.text("lost\r".into()).unwrap();
    wait_for("the count", || dropped(&pane) >= 5);
    assert!(not_sent(&pane), "typed while nobody writes leaves the state");
    assert!(conn.drain(Duration::from_millis(300)).is_empty(), "nothing was sent");

    // Taking over brings the right back, as before.
    pane.takeover().unwrap();
    let request = conn.request();
    assert_eq!(request.op, Op::Takeover { session: 4 });
    conn.answer(request.id, holzwave_core::remote::proto::Answer::Done);
    conn.event(Event::Writer { session: 4, state: WriterView::Writing, epoch: 2 });
    wait_for("writing", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Writing));

    // No token: a pane that is opened anew for the session is a new attachment, which has none to present and so is not the writer.
    pane.close();
    assert!(pane.join(Duration::from_secs(10)));
    let (second, _probe) = start_pane(&hub, 4, (80, 24), None);
    let request = conn.request_within(Duration::from_secs(3)).expect("the first pane detached");
    assert_eq!(request.op, Op::Detach { session: 4 });
    device.set_writing(true);
    let request = conn.request();
    assert_eq!(request.op, Op::Attach { session: 4, tail: None, resume: None }, "a new attachment presents no token");
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Free);
    wait_for("free", || second.remote_view().is_some_and(|v| v.writer == WriterView::Free));
}

#[test]
fn a_watcher_drops_what_is_typed_before_it_is_sent_and_counts_it_and_a_writer_sends_it() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("watching$ ");
    let (pane, _probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Watching, None, "watching$");
    assert!(!not_sent(&pane));
    pane.text("rm -rf /\r".into()).unwrap();
    wait_for("the count", || pane.remote_view().is_some_and(|v| v.dropped_input >= 9));
    assert_eq!(pane.remote_view().unwrap().dropped_input, 9);
    assert!(not_sent(&pane), "a watcher's typed bytes leave the state as well as the count");
    assert!(conn.drain(Duration::from_millis(300)).is_empty(), "nothing was sent");
    assert_eq!(hub.stats().input_frames, 0);

    conn.event(Event::Writer { session: 4, state: WriterView::Writing, epoch: 1 });
    wait_for("writing", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Writing));
    assert!(not_sent(&pane), "becoming the writer sends nothing: the state stays until a key is sent");
    pane.text("ls\r".into()).unwrap();
    let got = conn.drain(Duration::from_millis(500));
    assert_eq!(got, vec![Got::Input { session: 4, bytes: b"ls\r".to_vec() }]);
    wait_for("the state to end", || !not_sent(&pane));
    assert_eq!(dropped(&pane), 9, "a sent byte is not a dropped one");
}

#[test]
fn keys_typed_while_the_first_attach_is_on_its_way_are_kept_by_the_link_and_sent_once_in_order_when_the_pane_writes() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
    assert!(!not_sent(&pane), "a pane that never dropped anything says nothing");
    wait_text(&pane, NOTICE_ATTACHING);
    let before = screen(&pane);
    pane.text("early".into()).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(!not_sent(&pane), "what is kept is not lost: the header says nothing");
    assert_eq!(dropped(&pane), 0, "nothing is dropped while it waits");
    assert_eq!(pane.remote_view().unwrap().state, RemoteState::Attaching, "the phase is still the attach");
    assert_eq!(hub.stats().kept_input_bytes, 0, "the link keeps it, not the hub: a first attach has no right to come back to");
    assert_eq!(hub.stats().input_frames, 0, "nothing reached the hub before the attach was answered");
    assert_eq!(screen(&pane), before, "a kept key puts nothing on the screen");

    // The session is there and this pane writes: what was kept is sent once, and what is typed afterwards comes after it.
    let mut session = Session::new(80, 24);
    session.print("ready$ ");
    let mut conn = device.accept();
    let request = conn.request();
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&pane, "ready$");
    wait_state(&pane, |s| *s == ConnState::Connected);
    assert_eq!(conn.drain(Duration::from_millis(400)), vec![Got::Input { session: 4, bytes: b"early".to_vec() }]);
    pane.text("ls\r".into()).unwrap();
    assert_eq!(conn.drain(Duration::from_millis(500)), vec![Got::Input { session: 4, bytes: b"ls\r".to_vec() }]);
    assert!(!not_sent(&pane));
    assert_eq!(dropped(&pane), 0);
    assert!(!screen(&pane).contains("early"), "the pane does not echo: only the session does");

    // A pane that writes from the start and never drops has no state at all.
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut other = Session::new(80, 24);
    other.print("quiet$ ");
    let (quiet, _probe, mut conn) = attached_pane(&device, &hub, 5, &mut other, WriterView::Writing, None, "quiet$");
    quiet.text("pwd\r".into()).unwrap();
    assert_eq!(conn.drain(Duration::from_millis(500)), vec![Got::Input { session: 5, bytes: b"pwd\r".to_vec() }]);
    assert!(!not_sent(&quiet));
    assert_eq!(dropped(&quiet), 0);
}

#[test]
fn keys_kept_during_the_first_attach_are_not_sent_when_the_pane_comes_back_watching_or_free_and_the_pane_says_not_sent() {
    for writer in [WriterView::Watching, WriterView::Free] {
        let device = FakeDevice::start();
        let hub = hub_with(&device, fast());
        let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
        wait_text(&pane, NOTICE_ATTACHING);
        pane.text("secret".into()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!not_sent(&pane), "{writer:?}: it is kept until the answer");

        let mut session = Session::new(80, 24);
        session.print("ready$ ");
        let mut conn = device.accept();
        let request = conn.request();
        session.serve(&mut conn, &request, writer, 100);
        wait_text(&pane, "ready$");
        wait_for("the state", || not_sent(&pane));
        assert_eq!(dropped(&pane), 6, "{writer:?}");
        let got = conn.drain(Duration::from_millis(300));
        assert!(!got.iter().any(|g| matches!(g, Got::Input { .. })), "{writer:?}: {got:?}");
        assert!(!screen(&pane).contains("secret") && !screen(&pane).contains("Not sent"), "the header says it, the screen does not");
        assert_eq!(hub.stats().input_frames, 0);

        // Nothing stays behind: the pane that takes over and types sends only what is typed then.
        conn.event(Event::Writer { session: 4, state: WriterView::Writing, epoch: 1 });
        wait_for("writing", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Writing));
        pane.text("ls\r".into()).unwrap();
        assert_eq!(conn.drain(Duration::from_millis(500)), vec![Got::Input { session: 4, bytes: b"ls\r".to_vec() }], "{writer:?}");
        wait_for("the state to end", || !not_sent(&pane));
    }
}

/// What the scripted server received as typed bytes, joined in the order it got them.
fn typed(got: &[Got]) -> Vec<u8> {
    got.iter()
        .filter_map(|g| if let Got::Input { bytes, .. } = g { Some(bytes.clone()) } else { None })
        .flatten()
        .collect()
}

#[test]
fn the_first_attach_keeps_four_kib_and_a_write_that_does_not_fit_whole_is_refused_and_the_keep_stays_full_until_the_attach() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
    wait_text(&pane, NOTICE_ATTACHING);
    // 4096 bytes, in pieces, fit exactly.
    pane.text("a".repeat(1000)).unwrap();
    pane.text("b".repeat(3000)).unwrap();
    pane.text("c".repeat(96)).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(!not_sent(&pane), "it all fits");
    assert_eq!(dropped(&pane), 0);
    // One more byte does not fit: it is refused and counted, the header says so, and the keep is full: a later small write is
    // refused too, so that what is sent is the start of what was typed and never what came after a part that was left out.
    pane.text("d".into()).unwrap();
    wait_for("the state", || not_sent(&pane));
    assert_eq!(dropped(&pane), 1);
    pane.text("e\r".into()).unwrap();
    wait_for("the count", || dropped(&pane) == 3);
    assert_eq!(hub.stats().kept_input_bytes, 0, "the link keeps it, not the hub");

    let mut session = Session::new(80, 24);
    session.print("ready$ ");
    let mut conn = device.accept();
    let request = conn.request();
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&pane, "ready$");
    let got = conn.drain(Duration::from_millis(500));
    let mut want = "a".repeat(1000).into_bytes();
    want.extend("b".repeat(3000).bytes());
    want.extend("c".repeat(96).bytes());
    assert_eq!(typed(&got), want, "exactly the 4096 kept bytes, in order, and none of what was refused");
    assert_eq!(dropped(&pane), 3);
    assert!(not_sent(&pane), "part of what was typed was not sent, and the state stays until a key is sent");

    // A key typed now goes through the hub and ends the state.
    pane.text("ls\r".into()).unwrap();
    assert_eq!(typed(&conn.drain(Duration::from_millis(500))), b"ls\r");
    wait_for("the state to end", || !not_sent(&pane));

    // One write of 4097 bytes is refused whole: the start of a paste is never sent without its end.
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
    wait_text(&pane, NOTICE_ATTACHING);
    pane.text("x".repeat(4097)).unwrap();
    wait_for("the state", || not_sent(&pane));
    assert_eq!(dropped(&pane), 4097);
    let mut conn = device.accept();
    let request = conn.request();
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_state(&pane, |s| *s == ConnState::Connected);
    assert!(typed(&conn.drain(Duration::from_millis(300))).is_empty(), "nothing of it was sent");
}

#[test]
fn when_the_tries_of_the_first_attach_are_used_the_kept_keys_are_wiped_and_the_pane_says_not_sent_and_nothing_old_is_sent_later() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, |o| o.reconnect = Reconnect { attempts: 3, delay: Duration::from_millis(300) });
    // The server is there and does not speak: every try fails, for a while.
    let quiet = std::thread::scope(|scope| {
        let window = scope.spawn(|| device.drop_connections_for(Duration::from_millis(1400)));
        let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
        wait_text(&pane, NOTICE_ATTACHING);
        pane.text("secret".into()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!matches!(pane.conn_state(), ConnState::Failed), "the tries are not used yet");
        assert!(!not_sent(&pane), "it is kept while a try may still come");
        wait_state(&pane, |s| *s == ConnState::Failed);
        wait_for("the state", || not_sent(&pane));
        assert_eq!(dropped(&pane), 6, "the kept bytes are counted when they are wiped");
        window.join().unwrap();
        pane
    });

    // Enter is one fresh try; the server answers and writes: nothing old is sent, only what is typed now.
    enter(&quiet);
    let mut session = Session::new(80, 24);
    session.print("back$ ");
    let mut conn = device.accept();
    let request = conn.request();
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&quiet, "back$");
    wait_state(&quiet, |s| *s == ConnState::Connected);
    assert!(typed(&conn.drain(Duration::from_millis(300))).is_empty(), "the wiped keys never come back");
    quiet.text("ls\r".into()).unwrap();
    assert_eq!(typed(&conn.drain(Duration::from_millis(500))), b"ls\r");
}

#[test]
fn a_session_that_is_not_there_or_a_token_the_server_refuses_wipes_the_keys_kept_during_the_first_attach() {
    // The session is not there: the pane ends with its sentence.
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let (pane, probe) = start_pane(&hub, 4, (80, 24), None);
    wait_text(&pane, NOTICE_ATTACHING);
    pane.text("secret".into()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!not_sent(&pane));
    let mut conn = device.accept();
    let request = conn.request();
    conn.error(request.id, holzwave_core::remote::proto::ErrorWord::NotFound);
    wait_text(&pane, "That session is not on the server any more.");
    wait_for("the state", || not_sent(&pane));
    assert_eq!(dropped(&pane), 6);
    assert!(typed(&conn.drain(Duration::from_millis(300))).is_empty());
    assert_eq!(probe.end(&pane), vec![Some(EXIT_GAVE_UP)]);

    // The server refuses the token of the first connection: the pane waits for a new sign-in, and Enter attaches again; what was
    // typed before is not sent to that session.
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
    wait_text(&pane, NOTICE_ATTACHING);
    pane.text("secret".into()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!not_sent(&pane), "the upgrade is pending: it is kept");
    device.refuse(401);
    wait_state(&pane, |s| *s == ConnState::Failed);
    wait_text(&pane, Fault::SignedOut.sentence());
    wait_for("the state", || not_sent(&pane));
    assert_eq!(dropped(&pane), 6);
    enter(&pane);
    let mut session = Session::new(80, 24);
    session.print("signed in again$ ");
    let mut conn = device.accept();
    let request = conn.request();
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_text(&pane, "signed in again$");
    wait_state(&pane, |s| *s == ConnState::Connected);
    assert!(typed(&conn.drain(Duration::from_millis(300))).is_empty(), "nothing typed before the sign-in ended reaches the new session");
}

#[test]
fn closing_the_pane_before_the_first_attach_is_answered_drops_the_kept_keys_without_a_word_and_sends_nothing() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
    wait_text(&pane, NOTICE_ATTACHING);
    let mut conn = device.accept();
    let _request = conn.request();
    pane.text("secret".into()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    pane.close();
    assert!(pane.join(PATIENCE), "the pane ends");
    assert!(typed(&conn.drain(Duration::from_millis(300))).is_empty(), "nothing reached the server");
    assert!(!screen(&pane).contains("secret") && !screen(&pane).contains("Not sent"), "no word on the screen");
}

#[test]
fn keys_typed_by_a_second_thread_while_the_attach_is_answered_arrive_once_and_in_the_order_typed() {
    for round in 0..8 {
        let device = FakeDevice::start();
        let hub = hub_with(&device, fast());
        let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
        wait_text(&pane, NOTICE_ATTACHING);
        let mut conn = device.accept();
        let request = conn.request();
        // 200 numbered keys, each a write of its own, typed from a second thread while the attach is answered.
        let typist = {
            let pane = pane.clone();
            std::thread::spawn(move || {
                for n in 0..200u32 {
                    pane.text(format!("{:03};", n)).unwrap();
                    if n % 16 == 0 {
                        std::thread::yield_now();
                    }
                }
            })
        };
        std::thread::sleep(Duration::from_millis(round * 3));
        let mut session = Session::new(80, 24);
        session.print("ready$ ");
        session.serve(&mut conn, &request, WriterView::Writing, 100);
        typist.join().unwrap();
        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        let want: Vec<u8> = (0..200u32).flat_map(|n| format!("{n:03};").into_bytes()).collect();
        while got.len() < want.len() && Instant::now() < deadline {
            got.extend(typed(&conn.drain(Duration::from_millis(100))));
        }
        got.extend(typed(&conn.drain(Duration::from_millis(200))));
        assert_eq!(got, want, "round {round}: every key arrived once, in the order typed");
        assert!(!not_sent(&pane), "round {round}");
        assert_eq!(dropped(&pane), 0);
    }
}

#[test]
fn keys_typed_while_reconnecting_after_writing_are_kept_and_sent_once_after_a_resumed_attach_that_says_writing_with_the_same_epoch() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("writer$ ");
    let (pane, probe) = start_pane(&hub, 4, (80, 24), None);
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Writing);
    wait_text(&pane, "writer$");
    wait_for("writing", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Writing && v.state == RemoteState::None));
    pane.text("a".into()).unwrap();
    assert_eq!(conn.drain(Duration::from_millis(300)), vec![Got::Input { session: 4, bytes: b"a".to_vec() }]);

    // The connection is cut. What is typed while the pane says Reconnecting is kept and not counted as lost.
    conn.cut();
    wait_state(&pane, |s| matches!(s, ConnState::Reconnecting { .. }));
    pane.text("b".into()).unwrap();
    pane.text("c\r".into()).unwrap();
    // The hub's thread is making its next try, which blocks on the upgrade: the test accepts it, and the hub handles the keys
    // while the attach waits for its answer.
    let mut conn = device.accept();
    let request = conn.request();
    wait_for("the hub to keep both", || hub.stats().kept_input_bytes == 3);
    assert!(!not_sent(&pane));
    assert_eq!(dropped(&pane), 0);

    // The same writer is back, under the same epoch: both keys are sent, in order, and once. The first frame was applied before the
    // cut (the fake acknowledged it), so the replay starts at the second number.
    assert_eq!(request.op, Op::Attach { session: 4, tail: None, resume: Some(device.issued()[0].clone()) });
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Writing);
    let got = conn.drain(Duration::from_millis(400));
    let sent: Vec<&Got> = got.iter().filter(|g| matches!(g, Got::Input { .. })).collect();
    assert_eq!(
        sent,
        vec![&Got::Input { session: 4, bytes: b"b".to_vec() }, &Got::Input { session: 4, bytes: b"c\r".to_vec() }],
        "{got:?}"
    );
    assert_eq!(device.frames(), vec![(4, 1, 1), (4, 1, 2), (4, 1, 3)], "each number reached the server once");
    wait_for("the acks", || hub.stats().kept_input_bytes == 0);
    assert!(!not_sent(&pane), "nothing was lost");
    assert_eq!(dropped(&pane), 0);
    assert_eq!(hub.stats().input_resent, 2);
    assert!(probe.exits().is_empty());
}

#[test]
fn keys_kept_for_a_reconnect_are_not_sent_when_the_right_is_gone_when_the_connection_is_back_and_the_pane_says_not_sent() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("writer$ ");
    let (pane, _probe) = start_pane(&hub, 4, (80, 24), None);
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Writing);
    wait_text(&pane, "writer$");
    wait_for("writing", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Writing && v.state == RemoteState::None));

    conn.cut();
    wait_state(&pane, |s| matches!(s, ConnState::Reconnecting { .. }));
    pane.text("secret\r".into()).unwrap();
    // Another device wrote while the connection was away: the answer says Free, so what was kept must not be typed into a session
    // somebody else may be using. It is dropped, never sent, and the header says so.
    device.set_writing(false);
    let mut conn = device.accept();
    let request = conn.request();
    wait_for("the hub to keep it", || hub.stats().kept_input_bytes == 7);
    assert!(!not_sent(&pane));
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Free);
    wait_for("the state", || not_sent(&pane));
    assert_eq!(dropped(&pane), 7);
    assert_eq!(hub.stats().kept_input_bytes, 0);
    assert!(!conn.drain(Duration::from_millis(300)).iter().any(|g| matches!(g, Got::Input { .. })), "nothing was sent");
    assert!(!screen(&pane).contains("secret") && !screen(&pane).contains("Not sent"), "the header says it, the screen does not");
}

#[test]
fn text_typed_while_the_link_is_silent_reaches_the_session_once_after_the_hub_notices_and_the_same_writer_is_back() {
    let device = FakeDevice::start();
    // The beat is answered within a fifth of a second or the link is taken for broken; the tries are quick.
    let hub = hub_with(&device, |o| {
        o.beat = Duration::from_millis(100);
        o.beat_timeout = Duration::from_millis(200);
        o.reconnect = Reconnect { attempts: 5, delay: Duration::from_millis(50) };
    });
    let mut session = Session::new(80, 24);
    session.print("writer$ ");
    let (pane, probe) = start_pane(&hub, 4, (80, 24), None);
    let mut silent = device.accept();
    let request = silent.request();
    assert_eq!(session.serve_by_token(&mut silent, &request, 100), WriterView::Writing);
    wait_text(&pane, "writer$");
    wait_for("writing", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Writing && v.state == RemoteState::None));

    // From here the scripted server reads nothing and answers nothing: no ack, no answer to the beat, and the connection stays
    // open, as a network that went silent does. What is typed meanwhile goes into the dead link and is not acknowledged.
    pane.text("ls -l\r".into()).unwrap();
    wait_for("the hub to hold it", || hub.stats().kept_input_bytes == 6);
    wait_state(&pane, |s| matches!(s, ConnState::Reconnecting { .. }));
    assert!(!not_sent(&pane), "the hub still holds it: nothing is lost yet");
    assert_eq!(hub.stats().kept_input_bytes, 6);

    // The connection is made again and the server never saw the frame: it says that it writes under the same epoch and expects
    // number 1, so the frame is sent again, once, and the pane has nothing to say.
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(request.op, Op::Attach { session: 4, tail: None, resume: Some(device.issued()[0].clone()) });
    assert_eq!(session.serve_by_token(&mut conn, &request, 100), WriterView::Writing);
    // (The scripted server answers no beat, so this connection is taken for broken in a fraction of a second: the frame is read at
    // once, and what follows is a third connection that nobody accepts.)
    let got = conn.drain(Duration::from_millis(250));
    assert_eq!(got.iter().filter(|g| matches!(g, Got::Input { .. })).collect::<Vec<_>>(), vec![&Got::Input { session: 4, bytes: b"ls -l\r".to_vec() }], "{got:?}");
    assert_eq!(device.frames(), vec![(4, 1, 1)], "the server saw the number once");
    wait_for("the ack", || hub.stats().kept_input_bytes == 0);
    assert!(!not_sent(&pane));
    assert_eq!(dropped(&pane), 0);
    assert!(probe.exits().is_empty());
    drop(silent);
}

#[test]
fn a_remote_pane_never_answers_the_programs_queries_because_the_sessions_engine_on_the_server_does() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("asking$ ");
    let (pane, _probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "asking$");
    // Cursor position, primary and secondary device attributes, the colour of the text, the kitty keyboard flags and the
    // version: every one of them a query a local pane's engine answers.
    session.live(&mut conn, 4, "\x1b[6n\x1b[c\x1b[>c\x1b]10;?\x1b\\\x1b[?u\x1b[>0q");
    session.live(&mut conn, 4, "asked$ ");
    wait_text(&pane, "asked$");
    assert!(conn.drain(Duration::from_millis(300)).is_empty(), "a pane that writes sent an answer to the program");
    assert_eq!(hub.stats().input_frames, 0);
    // What is typed is still sent.
    pane.text("ls\r".into()).unwrap();
    assert_eq!(conn.drain(Duration::from_millis(500)), vec![Got::Input { session: 4, bytes: b"ls\r".to_vec() }]);

    // A pane that watches does not count the answers it never sends as dropped typing.
    conn.event(Event::Writer { session: 4, state: WriterView::Watching, epoch: 1 });
    wait_for("watching", || pane.remote_view().is_some_and(|v| v.writer == WriterView::Watching));
    session.live(&mut conn, 4, "\x1b[6n\x1b[c watched$ ");
    wait_text(&pane, "watched$");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(pane.remote_view().unwrap().dropped_input, 0);
    assert!(conn.drain(Duration::from_millis(300)).is_empty());
}

#[test]
fn the_writers_size_is_the_sessions_a_watcher_follows_and_taking_over_sends_the_new_writers_size_once() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    // The session is 120 by 40; this pane's tile is smaller. It watches.
    let mut session = Session::new(120, 40);
    session.print("big session$ ");
    let (pane, _probe) = start_pane(&hub, 4, (50, 10), None);
    let mut conn = device.accept();
    let request = conn.request();
    session.serve(&mut conn, &request, WriterView::Watching, 100);
    wait_text(&pane, "big session$");
    // The engine follows the session's grid, not the tile.
    assert_eq!(pane_snapshot(&pane, 0).1, (120, 40));
    assert_eq!(pane.remote_view().map(|v| (v.cols, v.rows)), Some((120, 40)));

    // A watcher's own tile resize changes neither its engine nor the session.
    pane.resize(60, 12, (8, 16)).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(pane_snapshot(&pane, 0).1, (120, 40));
    assert!(conn.drain(Duration::from_millis(200)).is_empty(), "no resize was asked of the server");

    // The session changes size (the writer elsewhere resized): the watcher follows.
    conn.event(Event::Size { session: 4, cols: 90, rows: 30 });
    wait_for("the watcher to follow", || pane_snapshot(&pane, 0).1 == (90, 30));

    // Taking over: the server is asked, and when the right moves the pane sends its own tile size once.
    pane.takeover().unwrap();
    let request = conn.request();
    assert_eq!(request.op, Op::Takeover { session: 4 });
    conn.answer(request.id, holzwave_core::remote::proto::Answer::Done);
    conn.event(Event::Writer { session: 4, state: WriterView::Writing, epoch: 1 });
    let request = conn.request();
    assert_eq!(request.op, Op::Resize { session: 4, cols: 60, rows: 12 }, "the recorded tile, once");
    conn.answer(request.id, holzwave_core::remote::proto::Answer::Done);
    conn.event(Event::Size { session: 4, cols: 60, rows: 12 });
    wait_for("the engine to follow the new size", || pane_snapshot(&pane, 0).1 == (60, 12));
    assert!(conn.request_within(Duration::from_millis(300)).is_none(), "the size is sent once");

    // As the writer, a resize of the tile is sent.
    pane.resize(70, 20, (8, 16)).unwrap();
    let request = conn.request();
    assert_eq!(request.op, Op::Resize { session: 4, cols: 70, rows: 20 });
    conn.answer(request.id, holzwave_core::remote::proto::Answer::Done);
    conn.event(Event::Size { session: 4, cols: 70, rows: 20 });
    wait_for("the engine", || pane_snapshot(&pane, 0).1 == (70, 20));
    // The size the server confirms is not sent back.
    assert!(conn.request_within(Duration::from_millis(300)).is_none());
}

#[test]
fn a_size_that_changes_while_output_is_still_queued_is_applied_after_that_output_as_on_the_server() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(120, 40);
    session.print("wide$ ");
    let (pane, _probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Watching, None, "wide$");
    // A flood the pane is still feeding when the size changes, and at its end text placed where only the old width has room.
    for n in 0..40 {
        let chunk: String = (0..200).map(|i| format!("{n:02} filler line {i:04} of the flood at the old size\r\n")).collect();
        session.live(&mut conn, 4, &chunk);
    }
    session.live(&mut conn, 4, "\x1b[5;100Hfar-right\x1b[20;1Hthe end");
    conn.event(Event::Size { session: 4, cols: 80, rows: 40 });
    session.engine.resize(80, 40, (0, 0)).expect("the session's engine resizes");
    wait_for("the engine to follow", || pane_snapshot(&pane, 0).1 == (80, 40));
    wait_text(&pane, "the end");
    assert_eq!(pane_snapshot(&pane, 0).0, session.fresh(0), "the pane's screen is the session's");
}

#[test]
fn a_pane_that_writes_with_a_tile_that_is_not_the_sessions_size_sends_its_size_when_it_attaches() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("created small$ ");
    let (pane, _probe) = start_pane(&hub, 4, (100, 30), None);
    let mut conn = device.accept();
    let request = conn.request();
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    let request = conn.request();
    assert_eq!(request.op, Op::Resize { session: 4, cols: 100, rows: 30 });
    wait_text(&pane, "created small$");
}

#[test]
fn older_lines_double_the_tail_keep_the_viewport_where_it_was_and_stop_when_the_server_has_no_more() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.lines(0, 600);
    session.print("end of output");
    let (pane, _probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Watching, Some(100), "end of output");
    assert!(pane.remote_view().unwrap().more);

    // The person has scrolled up; the viewport shows other lines than the last ones.
    pane.scroll(-40).unwrap();
    wait_for("the viewport to move", || !viewport(&pane).contains("end of output"));
    let before = viewport(&pane);
    assert!(before.contains("line "), "{before:?}");

    pane.load_older().unwrap();
    // A second call while the request is on its way does nothing.
    pane.load_older().unwrap();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 4, tail: Some(200), resume: None });
    wait_for("the loading state", || pane.remote_view().is_some_and(|v| v.state == RemoteState::LoadingOlder));
    wait_text(&pane, NOTICE_LOADING_OLDER);
    session.serve(&mut conn, &request, WriterView::Watching, 100);
    wait_for("more history", || pane_snapshot(&pane, 1000).2 >= 200);
    wait_for("the state to end", || pane.remote_view().is_some_and(|v| v.state == RemoteState::None));
    assert!(conn.request_within(Duration::from_millis(300)).is_none(), "only one request was made");
    // The same lines are in view as before: the distance from the bottom did not change.
    wait_for("the viewport to be put back", || viewport(&pane) == before);

    // Ask until the server says there is nothing older: the view says so, and a further call does nothing.
    let mut tail = 200;
    while pane.remote_view().unwrap().more {
        pane.load_older().unwrap();
        let request = conn.request();
        tail *= 2;
        assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 4, tail: Some(tail), resume: None });
        session.serve(&mut conn, &request, WriterView::Watching, 100);
        wait_for("the state to end", || pane.remote_view().is_some_and(|v| v.state == RemoteState::None));
    }
    assert!(tail >= 800, "{tail}");
    pane.load_older().unwrap();
    assert!(conn.request_within(Duration::from_millis(300)).is_none(), "nothing older: a call does nothing");
}

#[test]
fn older_lines_that_a_lost_connection_cut_off_are_not_said_to_load_and_can_be_asked_for_again() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = rich_session();
    let (pane, _probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, Some(100), "marker-end");
    pane.load_older().unwrap();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 4, tail: Some(200), resume: None });
    wait_for("loading older", || pane.remote_view().is_some_and(|v| v.state == RemoteState::LoadingOlder));
    // The connection goes before the answer.
    conn.cut();
    wait_state(&pane, |s| matches!(s, ConnState::Reconnecting { .. }));
    assert_ne!(pane.remote_view().unwrap().state, RemoteState::LoadingOlder, "nothing is loading while the connection is down");
    // The reconnect attaches with the longer tail; afterwards older lines can be asked for again.
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 4, tail: Some(200), resume: None });
    session.serve(&mut conn, &request, WriterView::Writing, 100);
    wait_state(&pane, |s| *s == ConnState::Connected);
    wait_for("the state to end", || pane.remote_view().is_some_and(|v| v.state == RemoteState::None));
    pane.load_older().unwrap();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 4, tail: Some(400), resume: None });
}

#[test]
fn closing_a_remote_pane_detaches_and_never_ends_the_session() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("watching$ ");
    let (pane, probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Watching, None, "watching$");
    pane.notice("still a pane").unwrap();
    wait_text(&pane, "still a pane");
    pane.close();
    assert!(pane.join(PATIENCE));
    assert_eq!(probe.exits().len(), 1);
    let request = conn.request();
    assert_eq!(request.op, Op::Detach { session: 4 }, "the pane left");
    let got = conn.drain(Duration::from_millis(300));
    assert!(!got.iter().any(|g| matches!(g, Got::Request(Request { op: Op::End { .. }, .. }))), "{got:?}");
}

#[test]
fn a_hostile_server_ends_the_attachment_with_the_fixed_sentence_and_nothing_else() {
    for (cols, rows, snapshot) in [(0u16, 24u16, 0u32), (65535, 24, 0), (80, 65535, 0), (80, 24, u32::MAX)] {
        let device = FakeDevice::start();
        let hub = hub_with(&device, fast());
        let (pane, probe) = start_pane(&hub, 4, (80, 24), None);
        let mut conn = device.accept();
        let request = conn.request();
        conn.attached(request.id, 4, cols, rows, WriterView::Writing, false, snapshot);
        wait_text(&pane, Fault::Protocol.sentence());
        let text = screen(&pane);
        assert_eq!(probe.end(&pane), vec![Some(EXIT_GAVE_UP)]);
        assert!(!text.contains("hello") && text.lines().count() < 10, "{text:?}");
    }
}

/// Everything a program could use to make this computer act: queries an engine answers, a write and a read of the clipboard,
/// pictures that name a file, a temporary file and shared memory, a title with characters that reorder text, and a directory.
fn hostile_bytes(file: &std::path::Path, temporary: &std::path::Path) -> Vec<u8> {
    let mut bytes = b"\x1b[6n\x1b[c\x1b[>c\x1b[?u\x1b[>0q\x1b]10;?\x1b\\\x1b]11;?\x07".to_vec();
    bytes.extend_from_slice(b"\x1b]52;c;aHctY2xpcGJvYXJk\x07\x1b]52;c;?\x07\x1b]52;p;?\x1b\\");
    for (medium, name) in [("f", file.display().to_string()), ("t", temporary.display().to_string()), ("s", "/hw-hostile".to_owned())] {
        bytes.extend(kitty_support::apc(&format!("a=T,t={medium},f=32,s=1,v=1,i=9"), name.as_bytes()));
    }
    bytes.extend_from_slice("\x1b]0;safe\u{202e}evil\u{2066}\x07\x1b]7;file://localhost/etc\x07".as_bytes());
    bytes
}

#[test]
fn a_hostile_snapshot_and_output_get_no_answer_open_no_file_and_leave_a_clean_title() {
    let folder = std::env::temp_dir().join(format!("hw-hostile-pane-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("picture.rgba");
    // An engine that read a temporary file of this name would remove it.
    let temporary = folder.join("tty-graphics-protocol-hw.rgba");
    for path in [&file, &temporary] {
        std::fs::write(path, [1u8, 2, 3, 4]).unwrap();
    }
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let (pane, probe) = start_pane(&hub, 4, (80, 24), None);
    let mut conn = device.accept();
    let request = conn.request();
    let mut snapshot = hostile_bytes(&file, &temporary);
    snapshot.extend_from_slice(b"snapshot$ ");
    conn.attached(request.id, 4, 80, 24, WriterView::Writing, false, snapshot.len() as u32);
    conn.snapshot(4, 0, &snapshot);
    wait_text(&pane, "snapshot$");
    let mut live = hostile_bytes(&file, &temporary);
    live.extend_from_slice(b"\r\nlive$ ");
    conn.live(4, 1, &live);
    wait_text(&pane, "live$");

    assert!(conn.drain(Duration::from_millis(500)).is_empty(), "something went back to the server");
    assert_eq!(hub.stats().input_frames, 0);
    for path in [&file, &temporary] {
        assert_eq!(std::fs::read(path).expect("the file is still there"), [1, 2, 3, 4]);
    }
    assert!(!screen(&pane).contains("hw-clipboard"), "the clipboard text is not shown either");
    wait_for("a title", || probe.events.lock().unwrap().iter().any(|e| matches!(e, PaneEvent::Title(_))));
    for event in probe.events.lock().unwrap().iter() {
        match event {
            PaneEvent::Title(title) => assert!(!title.chars().any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')), "{title:?}"),
            // The directory is the server's word for the pane's header. The host keeps it from becoming one of this computer
            // (host/src/state.rs, the tests of a session pane).
            PaneEvent::Exited { .. } | PaneEvent::Held { .. } | PaneEvent::Failed(_) => panic!("the pane ended: {event:?}"),
            _ => {}
        }
    }
    pane.close();
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_hostile_server_that_repeats_the_token_and_what_was_typed_gets_them_onto_no_screen_and_into_no_event() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, fast());
    let mut session = Session::new(80, 24);
    session.print("ready$ ");
    let (pane, probe, mut conn) = attached_pane(&device, &hub, 4, &mut session, WriterView::Writing, None, "ready$");
    pane.text("hunter2-typed".into()).unwrap();
    assert_eq!(conn.drain(Duration::from_millis(300)), vec![Got::Input { session: 4, bytes: b"hunter2-typed".to_vec() }]);
    let token = device.endpoint.handed().pop().expect("a token was handed out");
    // Not a message of the vocabulary: the connection ends with a fixed sentence.
    conn.text(&format!(r#"{{"error":"{token} hunter2-typed {SERVER_WORDS}"}}"#));
    wait_text(&pane, Fault::Protocol.sentence());
    let seen = format!("{} {:?} {:?}", screen(&pane), probe.events.lock().unwrap(), pane.remote_view());
    for secret in [token.as_str(), "hunter2", SERVER_WORDS] {
        assert!(!seen.contains(secret), "{secret} came back");
    }
    pane.close();
}
