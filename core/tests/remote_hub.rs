// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The hub of a device (`holzwave_core::remote::hub`) against a scripted server on a loopback socket. No pane and no engine:
//! what is proved is the socket, the table of answers, the subscriptions and the bounds.
//!
//! - the upgrade carries the token and no identity, and every message the client sends is one of the vocabulary;
//! - the calls (`list`, `new_session`, `end`) answer typed values, an answer that never comes is a timeout after the bound,
//!   an error word is a fixed fault, and an answer that breaks the vocabulary is a protocol fault;
//! - an attach delivers the grid, then the snapshot chunks the answer promised in order, then the live chunks in order;
//! - a server that breaks a rule (a snapshot that is too long, a number that is not the next one, a size outside the clamps,
//!   a length that is far too large, a frame with an unknown tag) ends that stream or the connection with a fixed fault,
//!   allocates nothing beyond the bounds and never makes the client panic;
//! - a client that does not read is attached again from a fresh snapshot and its queue never passes its bound;
//! - the beat, the reconnect with a fresh token and the final faults;
//! - a connection that stays open and passes nothing is dropped after the silence bound, and pings alone keep it;
//! - typed input is numbered, kept until the server acknowledges it and sent again once when the same writer is back: its bounds
//!   (64 KiB, 30 seconds), the acknowledgements and the reports of a gap, and the rule that only the same epoch and a writing
//!   view replay.

#[path = "support/fake_device.rs"]
mod fake_device;

use std::time::{Duration, Instant};

use fake_device::{FakeDevice, Got, PATIENCE, SERVER_WORDS};
use holzwave_core::remote::hub::{Cause, Hub, HubError, HubOptions, SubEvent, Subscription};
use holzwave_core::remote::proto::{self, Answer, ErrorWord, Event, MAX_ATTACHED, MAX_CHUNK, MAX_LISTED, Op, Request, SessionEntry, WriterView};
use holzwave_core::server_link::Fault;
use holzwave_core::ssh::Reconnect;

fn hub_with(device: &FakeDevice, tune: impl FnOnce(&mut HubOptions)) -> Hub {
    let mut options = HubOptions::default();
    tune(&mut options);
    Hub::new(device.endpoint.clone(), options)
}

fn plain_hub(device: &FakeDevice) -> Hub {
    hub_with(device, |_| {})
}

/// The events of a subscription until `done` says enough, or the time is up. Fails the test on a timeout.
fn events_until(sub: &Subscription, done: impl Fn(&[SubEvent]) -> bool) -> Vec<SubEvent> {
    let deadline = Instant::now() + PATIENCE;
    let mut seen = Vec::new();
    while !done(&seen) {
        assert!(Instant::now() < deadline, "the events did not come in time, got {seen:?}");
        if let Some(event) = sub.recv(Duration::from_millis(50)) {
            seen.push(event);
        }
    }
    seen
}

/// Everything a subscription has for the next `wait`.
fn events_for(sub: &Subscription, wait: Duration) -> Vec<SubEvent> {
    let deadline = Instant::now() + wait;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        if let Some(event) = sub.recv(Duration::from_millis(10)) {
            seen.push(event);
        }
    }
    seen
}

fn is_lost(events: &[SubEvent]) -> bool {
    events.iter().any(|e| matches!(e, SubEvent::Lost(_)))
}

/// Attaches `session` and plays the server's half of a plain attach: the answer, then `snapshot` as one chunk.
fn attach_plain(device: &FakeDevice, hub: &Hub, session: u32, snapshot: &[u8]) -> (Subscription, fake_device::Conn) {
    let sub = hub.attach(session, None);
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(request.op, Op::Attach { session, tail: None, resume: None });
    conn.attached(request.id, session, 80, 24, WriterView::Writing, false, snapshot.len() as u32);
    if !snapshot.is_empty() {
        conn.snapshot(session, 0, snapshot);
    }
    let first = events_until(&sub, |e| e.len() >= if snapshot.is_empty() { 1 } else { 2 });
    assert!(matches!(first[0], SubEvent::Attached { .. }), "{first:?}");
    (sub, conn)
}

// ---------------------------------------------------------------------------------------------------------------------
// The socket and the calls
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn the_socket_opens_with_the_token_in_the_header_and_no_identity_besides() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let h = hub.clone();
    let connecting = std::thread::spawn(move || h.connect());
    let _conn = device.accept();
    connecting.join().unwrap().expect("connected");
    let seen = device.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/ws/device");
    assert!(!seen[0].has_origin, "a native client sends no Origin");
    let handed = device.endpoint.handed();
    assert_eq!(seen[0].authorization.as_deref(), Some(format!("Bearer {}", handed[0]).as_str()));
    assert_eq!(hub.stats().connects, 1);
}

#[test]
fn list_new_session_and_end_answer_typed_values_and_send_exactly_the_vocabulary() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (h1, h2, h3) = (hub.clone(), hub.clone(), hub.clone());
    let entry = SessionEntry { id: 4, title: "t".into(), cwd: "/x".into(), cols: 80, rows: 24, started: 5, attached: 1, writer_held: true };

    let call = std::thread::spawn(move || h1.list());
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(request.op, Op::List);
    conn.answer(request.id, Answer::List(vec![entry.clone()]));
    assert_eq!(call.join().unwrap(), Ok(vec![entry]));

    let call = std::thread::spawn(move || h2.new_session(100, 30));
    let request = conn.request();
    assert_eq!(request.op, Op::New { cols: 100, rows: 30 });
    conn.answer(request.id, Answer::Created { session: 9, writer: WriterView::Writing });
    assert_eq!(call.join().unwrap(), Ok((9, WriterView::Writing)));

    let call = std::thread::spawn(move || h3.end(9));
    let request = conn.request();
    assert_eq!(request.op, Op::End { session: 9 });
    conn.answer(request.id, Answer::Done);
    assert_eq!(call.join().unwrap(), Ok(()));

    // Nothing else was said: three requests on one connection.
    assert_eq!(hub.stats().connects, 1);
    let more = conn.drain(Duration::from_millis(200));
    assert!(more.is_empty(), "{more:?}");
}

#[test]
fn an_answer_that_never_comes_is_a_timeout_after_the_bound() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, |o| o.call_timeout = Duration::from_millis(300));
    let h = hub.clone();
    let started = Instant::now();
    let call = std::thread::spawn(move || h.list());
    let mut conn = device.accept();
    let _request = conn.request();
    assert_eq!(call.join().unwrap(), Err(HubError::Timeout));
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(300) && waited < Duration::from_secs(5), "{waited:?}");
    // The connection is still good: a later answer to something else works.
    let h = hub.clone();
    let call = std::thread::spawn(move || h.list());
    let request = conn.request();
    conn.answer(request.id, Answer::List(vec![]));
    assert_eq!(call.join().unwrap(), Ok(vec![]));
}

#[test]
fn every_error_word_of_the_server_is_a_fixed_fault_that_echoes_nothing() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let h = hub.clone();
    let first = std::thread::spawn(move || h.list());
    let mut conn = device.accept();
    let request = conn.request();
    conn.error(request.id, ErrorWord::NotFound);
    assert_eq!(first.join().unwrap(), Err(HubError::Word(ErrorWord::NotFound)));
    let mut sentences = std::collections::HashSet::new();
    for word in ErrorWord::ALL {
        let h = hub.clone();
        let call = std::thread::spawn(move || h.end(3));
        let request = conn.request();
        conn.error(request.id, word);
        let error = call.join().unwrap().unwrap_err();
        assert_eq!(error, HubError::Word(word));
        assert!(!error.sentence().contains('_') && error.sentence() != word.word(), "the sentence is not the wire word: {error}");
        assert!(sentences.insert(error.sentence()), "every word has its own sentence");
    }
}

#[test]
fn an_answer_with_a_member_over_its_bound_is_a_protocol_fault() {
    for text in [
        // A list longer than a list may be.
        {
            let entry = r#"{"id":1,"title":"","cwd":"","cols":80,"rows":24,"started":0,"attached":0,"writer_held":false}"#;
            format!(r#"{{"id":1,"ok":{{"sessions":[{}]}}}}"#, vec![entry; MAX_LISTED + 1].join(","))
        },
        // A member the vocabulary does not have.
        r#"{"id":1,"ok":{"sessions":[],"extra":1}}"#.to_owned(),
        // An error word that is not one of the six, with text of the server's own.
        r#"{"id":1,"err":"the server says hello"}"#.to_owned(),
        "not json at all".to_owned(),
    ] {
        let device = FakeDevice::start();
        let hub = plain_hub(&device);
        let h = hub.clone();
        let call = std::thread::spawn(move || h.list());
        let mut conn = device.accept();
        let _request = conn.request();
        conn.text(&text);
        let error = call.join().unwrap().unwrap_err();
        assert_eq!(error, HubError::Fault(Fault::Protocol), "{}", &text[..text.len().min(40)]);
        assert!(!error.to_string().contains("hello"));
        assert_eq!(hub.stats().protocol_faults, 1);
    }
}

#[test]
fn a_refused_upgrade_is_one_fixed_fault_by_its_status_and_is_not_tried_again() {
    for (status, fault) in [(401u16, Fault::SignedOut), (404, Fault::Off), (403, Fault::Refused)] {
        let device = FakeDevice::start();
        let hub = plain_hub(&device);
        let h = hub.clone();
        let call = std::thread::spawn(move || h.list());
        device.refuse(status);
        assert_eq!(call.join().unwrap(), Err(HubError::Fault(fault)));
        // A subscription ends with it, at once, and nobody connects again.
        let sub = hub.attach(1, None);
        device.refuse(status);
        let events = events_until(&sub, is_lost);
        assert_eq!(events.last(), Some(&SubEvent::Lost(HubError::Fault(fault))));
        assert!(device.accept_within(Duration::from_millis(400)).is_none(), "a refused token is never retried");
        // Only a 401 tells the keeper of the token that the server refused it, once per refusal.
        assert_eq!(device.endpoint.refusals(), if status == 401 { 2 } else { 0 }, "{status}");
    }
}

#[test]
fn an_upgrade_a_proxy_answers_502_503_504_or_429_is_unreachable_and_tried_again() {
    for status in [502u16, 503, 504, 429] {
        let device = FakeDevice::start();
        let hub = hub_with(&device, |o| o.reconnect = Reconnect { attempts: 3, delay: Duration::from_millis(30) });
        // A call whose upgrade is answered with the status: the server cannot be reached right now.
        let h = hub.clone();
        let call = std::thread::spawn(move || h.list());
        device.refuse_for(status, Duration::from_millis(300));
        let error = call.join().unwrap().expect_err("the upgrade was not accepted");
        assert_eq!(error, HubError::Fault(Fault::Unreachable), "{status}");
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains(SERVER_WORDS), "{status}: {shown}");

        // An attached subscription whose connection is cut and whose every try is answered with it: the tries, then the
        // wait for a retry, never the end of the subscription.
        let (sub, conn) = attach_plain(&device, &hub, 3, b"");
        conn.cut();
        device.refuse_for(status, Duration::from_millis(600));
        let events = events_until(&sub, |e| e.contains(&SubEvent::GaveUp) || is_lost(e));
        assert!(!is_lost(&events), "{status}: {events:?}");
        let tries = events.iter().filter(|e| matches!(e, SubEvent::Reconnecting { .. })).count();
        assert_eq!(tries, 3, "{status}: {events:?}");
        assert_eq!(events.last(), Some(&SubEvent::GaveUp), "{status}");
        assert_eq!(device.endpoint.refusals(), 0, "{status}: the token was not refused");

        // The server is back: one retry attaches the stream again.
        sub.handle().retry().unwrap();
        let mut conn = device.accept();
        let request = conn.request();
        // The token of the attach before the failed tries is still held and presented.
        assert!(matches!(request.op, Op::Attach { session: 3, tail: None, resume: Some(_) }), "{status}: {request:?}");
        conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, 0);
        let events = events_until(&sub, |e| !e.is_empty());
        assert!(matches!(events[0], SubEvent::Attached { again: true, .. }), "{status}: {events:?}");
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Attach, snapshot and live
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn an_attach_delivers_the_grid_then_the_snapshot_chunks_in_order_then_the_live_chunks_in_order() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let sub = hub.attach(7, Some(300));
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(request.op, Op::Attach { session: 7, tail: Some(300), resume: None });
    // Chunks that arrive before the answer belong to an older stream: they are dropped.
    conn.snapshot(7, 0, b"stale");
    conn.attached(request.id, 7, 100, 30, WriterView::Watching, true, 9);
    conn.snapshot(7, 0, b"abc");
    conn.snapshot(7, 1, b"defghi");
    conn.live(7, 2, b"live-1");
    conn.live(7, 3, b"live-2");
    let events = events_until(&sub, |e| e.len() >= 5);
    assert_eq!(
        events,
        vec![
            SubEvent::Attached { cols: 100, rows: 30, writer: WriterView::Watching, more: true, snapshot: 9, again: false, epoch: 1 },
            SubEvent::Snapshot(b"abc".to_vec()),
            SubEvent::Snapshot(b"defghi".to_vec()),
            SubEvent::Live(b"live-1".to_vec()),
            SubEvent::Live(b"live-2".to_vec()),
        ]
    );
    assert_eq!(hub.stats().dropped_chunks, 1);
}

#[test]
fn a_snapshot_that_is_longer_than_promised_ends_that_stream_and_the_connection_goes_on() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"abcd");
    // The answer promised four bytes and all four came: the next snapshot chunk is more than was promised.
    conn.snapshot(3, 1, b"more");
    let events = events_until(&sub, is_lost);
    assert_eq!(events.last(), Some(&SubEvent::Lost(HubError::Fault(Fault::Protocol))));
    // The server is told the stream is gone, and the socket still works.
    let request = conn.request();
    assert_eq!(request.op, Op::Detach { session: 3 });
    let h = hub.clone();
    let call = std::thread::spawn(move || h.list());
    let request = conn.request();
    conn.answer(request.id, Answer::List(vec![]));
    assert_eq!(call.join().unwrap(), Ok(vec![]));
}

#[test]
fn a_sequence_number_that_repeats_goes_backwards_or_skips_ends_the_stream() {
    for bad in [1u32, 0, 5] {
        let device = FakeDevice::start();
        let hub = plain_hub(&device);
        let (sub, mut conn) = attach_plain(&device, &hub, 3, b"snap");
        conn.live(3, 1, b"one");
        conn.live(3, bad, b"bad");
        let events = events_until(&sub, is_lost);
        // The first live chunk had the next number; the second did not, whatever it was.
        let expected_live = bad != 1;
        if expected_live {
            assert!(events.contains(&SubEvent::Live(b"one".to_vec())), "{events:?}");
        }
        assert_eq!(events.last(), Some(&SubEvent::Lost(HubError::Fault(Fault::Protocol))), "{bad}: {events:?}");
        assert!(!events.contains(&SubEvent::Live(b"bad".to_vec())), "a chunk out of order is never delivered");
    }
}

#[test]
fn a_chunk_for_a_session_nobody_attached_is_dropped_and_counted_and_a_frame_with_an_unknown_tag_ends_the_connection() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"snap");
    conn.live(99, 0, b"nobody");
    conn.live(3, 1, b"still fine");
    let events = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Live(_))));
    assert_eq!(events, vec![SubEvent::Live(b"still fine".to_vec())]);
    assert_eq!(hub.stats().dropped_chunks, 1);
    assert_eq!(hub.stats().protocol_faults, 0);
    // A tag that is none of the three.
    let mut frame = proto::encode_chunk(proto::Stream::Live, 3, 2, b"x").unwrap();
    frame[0] = 0x7f;
    conn.raw_binary(&frame);
    let events = events_until(&sub, is_lost);
    assert_eq!(events.last(), Some(&SubEvent::Lost(HubError::Fault(Fault::Protocol))));
    assert_eq!(hub.stats().protocol_faults, 1);
    // A frame too short for its head, and one that is not even a frame.
    for bytes in [&[0x02u8, 0, 0][..], &[][..], &[0x01u8; 3][..]] {
        let device = FakeDevice::start();
        let hub = plain_hub(&device);
        let (sub, mut conn) = attach_plain(&device, &hub, 3, b"snap");
        conn.raw_binary(bytes);
        let events = events_until(&sub, is_lost);
        assert_eq!(events.last(), Some(&SubEvent::Lost(HubError::Fault(Fault::Protocol))), "{bytes:?}");
    }
}

#[test]
fn a_size_outside_the_clamps_or_a_huge_promise_ends_the_attachment_with_the_fixed_sentence_and_no_allocation() {
    // The grid of the answer: nothing, one column, and far beyond a pane; then a snapshot that promises 4 GiB.
    for (cols, rows, snapshot) in [(0u16, 24u16, 0u32), (1, 24, 0), (65535, 24, 0), (80, 0, 0), (80, 65535, 0), (80, 24, u32::MAX), (80, 24, 17 * 1024 * 1024)] {
        let device = FakeDevice::start();
        let hub = plain_hub(&device);
        let sub = hub.attach(5, None);
        let mut conn = device.accept();
        let request = conn.request();
        conn.attached(request.id, 5, cols, rows, WriterView::Writing, false, snapshot);
        let events = events_until(&sub, is_lost);
        assert_eq!(events, vec![SubEvent::Lost(HubError::Fault(Fault::Protocol))], "{cols}x{rows} {snapshot}");
        assert_eq!(
            HubError::Fault(Fault::Protocol).sentence(),
            "The server sent something holzWave does not accept."
        );
        // Nothing was queued for the subscription beyond its one event.
        assert!(hub.stats().queue_high_water <= 256, "{:?}", hub.stats());
        assert_eq!(hub.stats().bytes_delivered, 0);
    }
    // A size event outside the clamps ends the attachment too.
    for (cols, rows) in [(0u16, 24u16), (65535, 24), (80, 0), (80, 1001)] {
        let device = FakeDevice::start();
        let hub = plain_hub(&device);
        let (sub, mut conn) = attach_plain(&device, &hub, 5, b"");
        conn.event(Event::Size { session: 5, cols, rows });
        let events = events_until(&sub, is_lost);
        assert_eq!(events.last(), Some(&SubEvent::Lost(HubError::Fault(Fault::Protocol))), "{cols}x{rows}");
    }
}

#[test]
fn a_text_far_over_its_bound_is_refused_before_it_is_read_and_ends_the_connection() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"snap");
    // 3 MiB of text: over the message bound of the client, which refuses it on the frame header.
    conn.text_lossy(&"x".repeat(3 * 1024 * 1024));
    let events = events_until(&sub, is_lost);
    assert!(matches!(events.last(), Some(SubEvent::Lost(HubError::Fault(_)))), "{events:?}");
}

#[test]
fn a_hostile_server_that_never_finishes_a_message_does_not_hold_the_connection_past_a_sign_out() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"snap");
    // The first fragment of a text message and then empty continuations without a pause and without an end. They add nothing to
    // the message, so no bound on its size is ever reached.
    let flood = std::thread::spawn(move || {
        let fragments = [0u8; 2 * 32 * 1024];
        let end = Instant::now() + Duration::from_secs(8);
        let mut reading = conn.raw_stream(&[0x01, 0x00]);
        while reading && Instant::now() < end {
            reading = conn.raw_stream(&fragments);
        }
    });
    std::thread::sleep(Duration::from_millis(300));
    let asked = Instant::now();
    hub.disconnect();
    let events = events_until(&sub, is_lost);
    assert_eq!(events.last(), Some(&SubEvent::Lost(HubError::Fault(Fault::SignedOut))));
    assert!(asked.elapsed() < Duration::from_secs(3), "the sign-out waited {:?} for the server to stop", asked.elapsed());
    flood.join().unwrap();
}

#[test]
fn a_reader_that_does_not_keep_up_is_attached_again_and_its_queue_never_passes_its_bound() {
    let device = FakeDevice::start();
    let bound = 64 * 1024;
    let hub = hub_with(&device, |o| o.sub_queue_bytes = bound);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"snap");
    // 40 chunks of 32 KiB: far more than the bound, and nobody reads the subscription meanwhile.
    let chunk = vec![b'z'; 32 * 1024];
    for seq in 1..=40 {
        conn.live(3, seq, &chunk);
    }
    // The hub asks for a fresh attach instead of buffering.
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 3, tail: None, resume: None });
    let stats = hub.stats();
    assert!(stats.overflows >= 1, "{stats:?}");
    assert!(stats.queue_high_water <= bound as u64, "the queue passed its bound: {stats:?}");
    // Reading what is left shows the announcement of the fresh start and no more than the bound of bytes.
    conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, 4);
    conn.snapshot(3, 0, b"snap");
    let events = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Attached { again: true, .. })) && e.iter().any(|e| matches!(e, SubEvent::Snapshot(_))));
    assert!(events.contains(&SubEvent::Reattaching(Cause::Resync)));
    let live: usize = events.iter().map(|e| if let SubEvent::Live(b) = e { b.len() } else { 0 }).sum();
    assert!(live <= bound, "{live} bytes of live output held for a bound of {bound}");
}

#[test]
fn a_hostile_server_cannot_fill_more_than_one_bound_over_all_panes_and_a_pane_that_reads_still_gets_its_bytes() {
    let device = FakeDevice::start();
    let (one, all) = (256 * 1024, 256 * 1024);
    let hub = hub_with(&device, |o| {
        o.sub_queue_bytes = one;
        o.hub_queue_bytes = all;
    });
    let (read, mut conn) = attach_plain(&device, &hub, 1, b"");
    let mut stalled = Vec::new();
    for session in 2..=8 {
        stalled.push(hub.attach(session, None));
        let request = conn.request();
        conn.attached(request.id, session, 80, 24, WriterView::Writing, false, 0);
    }
    // Seven panes that are never read, each sent far more than its own bound.
    let chunk = vec![b'z'; 32 * 1024];
    for seq in 0..10 {
        for session in 2..=8 {
            conn.live(session, seq, &chunk);
        }
    }
    let deadline = Instant::now() + PATIENCE;
    while hub.stats().overflows < 7 {
        assert!(Instant::now() < deadline, "{:?}", hub.stats());
        std::thread::sleep(Duration::from_millis(5));
    }
    // The stated bound: the hub's, and for each pane its share and one chunk past it.
    let most = all + 8 * (all / 96 + chunk.len() + 64);
    let stats = hub.stats();
    assert!(stats.all_queued_high_water <= most as u64, "{} bytes held over all panes, the bound is {most}", stats.all_queued_high_water);
    // The pane that reads is not punished for the others.
    conn.live(1, 0, b"still here");
    let events = events_until(&read, |e| e.iter().any(|e| matches!(e, SubEvent::Live(_))));
    assert_eq!(events.last(), Some(&SubEvent::Live(b"still here".to_vec())));
    drop(stalled);
}

#[test]
fn a_subscription_that_never_catches_up_is_ended_as_too_slow_after_a_few_fresh_starts() {
    let device = FakeDevice::start();
    let bound = 64 * 1024;
    let hub = hub_with(&device, |o| o.sub_queue_bytes = bound);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"");
    let chunk = vec![b'z'; 32 * 1024];
    let mut seq = 0;
    let mut ended = false;
    for _ in 0..12 {
        for _ in 0..6 {
            conn.live(3, seq, &chunk);
            seq += 1;
        }
        let Some(request) = conn.request_within(Duration::from_millis(600)) else {
            ended = true;
            break;
        };
        conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, 0);
        seq = 0;
    }
    assert!(ended, "the hub went on attaching a reader that never reads");
    let events = events_until(&sub, is_lost);
    assert_eq!(events.last(), Some(&SubEvent::Lost(HubError::Slow)));
}

#[test]
fn the_beat_is_sent_while_something_is_attached_and_never_when_nothing_is() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, |o| o.beat = Duration::from_millis(80));
    // A call with no subscription: no beat.
    let h = hub.clone();
    let call = std::thread::spawn(move || h.list());
    let mut conn = device.accept();
    let request = conn.request();
    conn.answer(request.id, Answer::List(vec![]));
    call.join().unwrap().unwrap();
    assert!(conn.drain(Duration::from_millis(400)).is_empty(), "no beat without an attachment");
    assert_eq!(hub.stats().beats, 0);
    // With one: beats for every session of the socket.
    let sub = hub.attach(2, None);
    let request = conn.request();
    conn.attached(request.id, 2, 80, 24, WriterView::Writing, false, 0);
    let got = conn.drain(Duration::from_millis(500));
    let beats = got.iter().filter(|g| matches!(g, Got::Request(Request { op: Op::Beat { session: None }, .. }))).count();
    assert!(beats >= 3, "{got:?}");
    drop(sub);
}

#[test]
fn input_is_sent_while_this_client_writes_and_dropped_before_it_is_sent_when_it_does_not() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"x");
    let handle = sub.handle();
    handle.input(b"ls\r").unwrap();
    let got = conn.drain(Duration::from_millis(300));
    assert_eq!(got, vec![Got::Input { session: 3, bytes: b"ls\r".to_vec() }]);
    // Another client takes the right: the hub's view follows the server's event, and the next input is dropped unsent.
    conn.event(Event::Writer { session: 3, state: WriterView::Watching, epoch: 1 });
    let events = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Writer(_))));
    assert_eq!(events, vec![SubEvent::Writer(WriterView::Watching)]);
    handle.input(b"rm -rf\r").unwrap();
    assert!(conn.drain(Duration::from_millis(300)).is_empty(), "nothing was sent");
    assert_eq!(hub.stats().dropped_input_bytes, 7);
    let told = events_until(&sub, |e| !e.is_empty());
    assert_eq!(told, vec![SubEvent::NotSent { bytes: 7 }], "a key that is dropped is never dropped unseen");
    // The hub keeps what it sent until the server acknowledges it, and never more than 64 KiB: one write of more than that is
    // sent as far as the buffer takes it and the rest is refused, with the pane told how much was not sent.
    conn.event(Event::Writer { session: 3, state: WriterView::Writing, epoch: 1 });
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Writer(WriterView::Writing))));
    let big = vec![b'a'; proto::MAX_INPUT + 5];
    handle.input(&big).unwrap();
    let got = conn.drain(Duration::from_millis(500));
    let sizes: Vec<usize> = got.iter().map(|g| if let Got::Input { bytes, .. } = g { bytes.len() } else { 0 }).collect();
    assert_eq!(sizes, vec![proto::MAX_INPUT]);
    let told = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::NotSent { .. })));
    assert!(told.contains(&SubEvent::NotSent { bytes: 5 }), "{told:?}");
    assert_eq!(hub.stats().dropped_input_bytes, 7 + 5);
}

#[test]
fn a_session_is_shown_once_per_device_and_a_socket_has_a_most_of_sessions() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (_first, _conn) = attach_plain(&device, &hub, 3, b"");
    let second = hub.attach(3, None);
    let events = events_until(&second, is_lost);
    assert_eq!(events, vec![SubEvent::Lost(HubError::AlreadyAttached)]);
    let mut subs = Vec::new();
    for session in 100..(100 + MAX_ATTACHED as u32) {
        subs.push(hub.attach(session, None));
    }
    // The first of these fits next to session 3 up to the most; the last do not.
    let last = subs.pop().unwrap();
    let events = events_until(&last, is_lost);
    assert_eq!(events, vec![SubEvent::Lost(HubError::Busy)]);
}

#[test]
fn the_exit_of_a_session_is_told_once_and_the_place_is_given_back() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"x");
    conn.event(Event::Exited { session: 3, code: Some(7) });
    let events = events_until(&sub, |e| !e.is_empty());
    assert_eq!(events, vec![SubEvent::Exited(Some(7))]);
    let request = conn.request();
    assert_eq!(request.op, Op::Detach { session: 3 });
}

#[test]
fn a_subscription_nobody_reads_any_more_is_detached_on_the_server_too() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"");
    // The reader went away without a word; the next chunk finds nobody.
    drop(sub);
    conn.live(3, 0, b"to nobody");
    let request = conn.request();
    assert_eq!(request.op, Op::Detach { session: 3 }, "the server must not keep the attachment alive under the beat");
}

#[test]
fn a_detach_is_sent_even_when_as_many_requests_wait_as_may() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, |o| o.call_timeout = Duration::from_secs(3));
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"");
    let calls: Vec<_> = (0..proto::MAX_PENDING)
        .map(|_| {
            let h = hub.clone();
            std::thread::spawn(move || h.list())
        })
        .collect();
    for _ in 0..proto::MAX_PENDING {
        assert_eq!(conn.request().op, Op::List);
    }
    sub.handle().detach();
    assert_eq!(conn.request().op, Op::Detach { session: 3 });
    for call in calls {
        assert_eq!(call.join().unwrap(), Err(HubError::Timeout));
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Reconnect
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn a_lost_connection_is_made_again_with_a_fresh_token_and_every_subscription_is_attached_again_with_its_tail() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, |o| o.reconnect = Reconnect { attempts: 5, delay: Duration::from_millis(100) });
    let sub = hub.attach(3, Some(200));
    let mut conn = device.accept();
    let request = conn.request();
    conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, 0);
    events_until(&sub, |e| !e.is_empty());
    conn.cut();
    let events = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Reconnecting { .. })));
    assert_eq!(events, vec![SubEvent::Reconnecting { attempt: 1, of: 5, in_secs: 0 }]);
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 3, tail: Some(200), resume: None }, "the tail the last attach used");
    conn.attached(request.id, 3, 90, 25, WriterView::Free, false, 0);
    let events = events_until(&sub, |e| !e.is_empty());
    assert_eq!(events, vec![SubEvent::Attached { cols: 90, rows: 25, writer: WriterView::Free, more: false, snapshot: 0, again: true, epoch: 1 }]);
    // The second connection carried another token than the first.
    let seen = device.seen();
    assert_eq!(seen.len(), 2);
    assert_ne!(seen[0].authorization, seen[1].authorization);
    assert_eq!(device.endpoint.handed().len(), 2);
}

/// The attach the hub is expected to send with `token` (the one of the answer before it), and no other.
fn attach_with(session: u32, tail: Option<u32>, token: &proto::ResumeToken) -> Op {
    Op::Attach { session, tail, resume: Some(token.clone()) }
}

#[test]
fn every_attach_after_the_first_carries_the_token_of_the_answer_before_it_and_a_new_attach_after_a_detach_carries_none() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, |o| o.reconnect = Reconnect { attempts: 5, delay: Duration::from_millis(50) });
    let sub = hub.attach(3, Some(100));
    let mut conn = device.accept();

    // The first attach of a subscription has nothing to present.
    let request = conn.request();
    assert_eq!(request.op, Op::Attach { session: 3, tail: Some(100), resume: None });
    assert_eq!(conn.answer_attach(&request, 80, 24, 0), WriterView::Writing);
    events_until(&sub, |e| !e.is_empty());

    // A fresh start the person asked for (older lines) presents the token of the first answer.
    sub.handle().reattach(Some(200), Cause::Older).unwrap();
    let request = conn.request();
    assert_eq!(request.op, attach_with(3, Some(200), &device.issued()[0]), "older lines present the first token");
    assert_eq!(conn.answer_attach(&request, 80, 24, 0), WriterView::Writing);
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Attached { again: true, .. })));

    // A fresh start the reader needed (a resync) presents the second one, never the first again.
    sub.handle().reattach(Some(200), Cause::Resync).unwrap();
    let request = conn.request();
    assert_eq!(request.op, attach_with(3, Some(200), &device.issued()[1]), "a resync presents the second token");
    assert_eq!(conn.answer_attach(&request, 80, 24, 0), WriterView::Writing);
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Attached { again: true, .. })));

    // A lost connection that is made again presents the third.
    conn.cut();
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(request.op, attach_with(3, Some(200), &device.issued()[2]), "a reconnect presents the third token");
    assert_eq!(conn.answer_attach(&request, 80, 24, 0), WriterView::Writing, "the right is kept for the token of the writer");
    let events = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Attached { .. })));
    assert!(
        events.iter().any(|e| matches!(e, SubEvent::Attached { writer: WriterView::Writing, again: true, epoch: 1, .. })),
        "{events:?}"
    );

    // A second reconnect after a connection that never answered the attach presents the token it still has: the fourth.
    sub.handle().reattach(None, Cause::Resync).unwrap();
    let request = conn.request();
    assert_eq!(request.op, attach_with(3, None, &device.issued()[3]));
    conn.cut();
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(request.op, attach_with(3, None, &device.issued()[3]), "no answer came, so the token is still the fourth");
    conn.answer_attach(&request, 80, 24, 0);
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Attached { .. })));

    // Leaving the session ends the subscription and its token with it: the next attach of the session is a first attach.
    sub.handle().detach();
    assert_eq!(conn.request().op, Op::Detach { session: 3 });
    let again = hub.attach(3, Some(100));
    let request = conn.request();
    assert_eq!(request.op, Op::Attach { session: 3, tail: Some(100), resume: None }, "a new subscription carries no token");
    conn.answer_attach(&request, 80, 24, 0);
    events_until(&again, |e| e.iter().any(|e| matches!(e, SubEvent::Attached { again: false, .. })));
    // Every attach the fake answered: none, then the token of the answer before it each time, and none again for the new one.
    let issued = device.issued();
    let presented = device.presented();
    assert_eq!(presented.len(), 6);
    assert_eq!(presented[0], None);
    for (k, token) in presented[1..5].iter().enumerate() {
        assert_eq!(token.as_ref(), Some(&issued[k]), "attach {}", k + 1);
    }
    assert_eq!(presented[5], None);
}

#[test]
fn a_reconnect_with_a_wrong_or_no_token_is_free_and_the_view_of_the_subscription_says_so() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, |o| o.reconnect = Reconnect { attempts: 5, delay: Duration::from_millis(50) });
    let sub = hub.attach(3, None);
    let mut conn = device.accept();
    let request = conn.request();
    conn.answer_attach(&request, 80, 24, 0);
    events_until(&sub, |e| !e.is_empty());
    // Another device took the right while the connection was away: the token alone does not bring it back.
    conn.cut();
    device.set_writing(false);
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(request.op, attach_with(3, None, &device.issued()[0]));
    assert_eq!(conn.answer_attach(&request, 80, 24, 0), WriterView::Free);
    let events = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Attached { .. })));
    assert!(events.iter().any(|e| matches!(e, SubEvent::Attached { writer: WriterView::Free, again: true, .. })), "{events:?}");
}

#[test]
fn nothing_a_hub_a_subscription_or_its_handle_prints_holds_a_resume_token() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let sub = hub.attach(3, None);
    let mut conn = device.accept();
    let request = conn.request();
    conn.answer_attach(&request, 80, 24, 4);
    conn.snapshot(3, 0, b"snap");
    let mut everything = String::new();
    for event in events_until(&sub, |e| e.len() >= 2) {
        everything.push_str(&format!("{event:?}"));
    }
    // A second answer replaces the first token: both are looked for, whatever the hub still holds.
    sub.handle().reattach(None, Cause::Resync).unwrap();
    let request = conn.request();
    assert!(matches!(&request.op, Op::Attach { resume: Some(_), .. }));
    everything.push_str(&format!("{request:?}"));
    conn.answer_attach(&request, 80, 24, 0);
    for event in events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Attached { .. }))) {
        everything.push_str(&format!("{event:?}"));
    }
    everything.push_str(&format!("{hub:?} {:?} {:?}", sub.handle(), hub.stats()));
    let issued = device.issued();
    assert_eq!(issued.len(), 2);
    for token in &issued {
        let hex = token.to_hex();
        assert!(!everything.contains(hex.as_str()), "a token's hex is in a printed value: {everything}");
    }
    assert!(everything.contains("ResumeToken(..)"), "the request prints the marker: {everything}");
}

#[test]
fn the_state_says_five_tries_three_seconds_apart_and_then_gives_up_and_waits_for_a_retry() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let sub = hub.attach(3, None);
    let mut conn = device.accept();
    let request = conn.request();
    conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, 0);
    events_until(&sub, |e| !e.is_empty());
    conn.cut();
    // The defaults are the numbers of an SSH pane: five tries, three seconds apart.
    let events = events_until(&sub, |e| !e.is_empty());
    assert_eq!(events, vec![SubEvent::Reconnecting { attempt: 1, of: 5, in_secs: 3 }]);
    drop(sub);

    // With short delays the tries run out, and then one retry is one more try.
    let device = FakeDevice::start();
    let hub = hub_with(&device, |o| o.reconnect = Reconnect { attempts: 3, delay: Duration::from_millis(30) });
    let sub = hub.attach(3, None);
    let mut conn = device.accept();
    let request = conn.request();
    conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, 0);
    events_until(&sub, |e| !e.is_empty());
    conn.cut();
    // The server is there and does not speak: every try fails the upgrade.
    device.drop_connections_for(Duration::from_millis(600));
    let events = events_until(&sub, |e| e.contains(&SubEvent::GaveUp));
    let tries: Vec<_> = events.iter().filter(|e| matches!(e, SubEvent::Reconnecting { .. })).collect();
    assert_eq!(tries.len(), 3, "{events:?}");
    assert_eq!(events.last(), Some(&SubEvent::GaveUp));
    // Nothing more happens by itself.
    assert!(device.accept_within(Duration::from_millis(300)).is_none());
    // One retry is one fresh try: it connects, and the stream is attached again.
    sub.handle().retry().unwrap();
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 3, tail: None, resume: None });
    conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, 0);
    let events = events_until(&sub, |e| !e.is_empty());
    assert!(matches!(events[0], SubEvent::Attached { again: true, .. }), "{events:?}");
}

/// A hub whose tries are used, with `sub` attached to session 3 and told `GaveUp`.
fn gave_up(device: &FakeDevice) -> (Hub, Subscription) {
    let hub = hub_with(device, |o| o.reconnect = Reconnect { attempts: 2, delay: Duration::from_millis(30) });
    let (sub, conn) = attach_plain(device, &hub, 3, b"");
    conn.cut();
    device.drop_connections_for(Duration::from_millis(400));
    events_until(&sub, |e| e.contains(&SubEvent::GaveUp));
    (hub, sub)
}

#[test]
fn after_the_tries_are_used_a_call_tries_once_and_on_success_the_waiting_pane_is_attached_again() {
    let device = FakeDevice::start();
    let (hub, sub) = gave_up(&device);

    // While the server still does not speak, a call makes one try and fails; the pane is told nothing new.
    let h = hub.clone();
    let call = std::thread::spawn(move || h.list());
    device.drop_connections_for(Duration::from_millis(300));
    assert_eq!(call.join().unwrap(), Err(HubError::Fault(Fault::Unreachable)));
    assert!(events_for(&sub, Duration::from_millis(200)).is_empty(), "the pane already says the tries are used");
    assert!(device.accept_within(Duration::from_millis(200)).is_none(), "no loop of tries started");

    // The server is back: the next call connects, and the waiting pane is attached again without its Enter.
    let h = hub.clone();
    let call = std::thread::spawn(move || h.list());
    let mut conn = device.accept();
    let attach = conn.request();
    assert_eq!(fake_device::untokened(&attach.op), Op::Attach { session: 3, tail: None, resume: None });
    let list = conn.request();
    assert_eq!(list.op, Op::List);
    conn.attached(attach.id, 3, 80, 24, WriterView::Writing, false, 0);
    conn.answer(list.id, Answer::List(Vec::new()));
    assert_eq!(call.join().unwrap(), Ok(Vec::new()));
    let events = events_until(&sub, |e| !e.is_empty());
    assert!(matches!(events[0], SubEvent::Attached { again: true, .. }), "{events:?}");
}

#[test]
fn after_the_tries_are_used_and_the_last_pane_is_gone_list_new_and_end_connect_again() {
    let device = FakeDevice::start();
    let (hub, sub) = gave_up(&device);
    sub.handle().close();
    // The server comes back; no pane is left to press Enter, and the calls still reach it.
    let h = hub.clone();
    let call = std::thread::spawn(move || h.new_session(80, 24));
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(request.op, Op::New { cols: 80, rows: 24 });
    conn.answer(request.id, Answer::Created { session: 9, writer: WriterView::Writing });
    assert_eq!(call.join().unwrap(), Ok((9, WriterView::Writing)));
}

#[test]
fn after_the_tries_are_used_a_new_attach_tries_once_and_only_the_new_pane_is_told_when_it_fails() {
    let device = FakeDevice::start();
    let (hub, sub) = gave_up(&device);

    let h = hub.clone();
    let second = std::thread::spawn(move || {
        let sub = h.attach(4, None);
        let events = events_until(&sub, |e| !e.is_empty());
        (sub, events)
    });
    device.drop_connections_for(Duration::from_millis(300));
    let (second, events) = second.join().unwrap();
    assert_eq!(events, vec![SubEvent::GaveUp]);
    assert!(events_for(&sub, Duration::from_millis(200)).is_empty());

    // The next new pane finds the server: both are attached.
    let third = hub.attach(5, None);
    let mut conn = device.accept();
    let mut sessions: Vec<u32> = (0..3)
        .map(|_| {
            let request = conn.request();
            let Op::Attach { session, .. } = request.op else { panic!("an attach was expected, got {request:?}") };
            conn.attached(request.id, session, 80, 24, WriterView::Writing, false, 0);
            session
        })
        .collect();
    sessions.sort_unstable();
    assert_eq!(sessions, vec![3, 4, 5]);
    for sub in [&sub, &second, &third] {
        let events = events_until(sub, |e| !e.is_empty());
        assert!(matches!(events[0], SubEvent::Attached { .. }), "{events:?}");
    }
}

#[test]
fn a_close_code_of_a_revoked_token_is_final_and_is_not_tried_again_but_a_busy_server_is_tried_again() {
    let device = FakeDevice::start();
    let hub = hub_with(&device, |o| o.reconnect = Reconnect { attempts: 3, delay: Duration::from_millis(30) });
    let (sub, conn) = attach_plain(&device, &hub, 3, b"");
    conn.close(proto::CLOSE_REVOKED);
    let events = events_until(&sub, is_lost);
    assert_eq!(events.last(), Some(&SubEvent::Lost(HubError::Fault(Fault::SignedOut))));
    assert!(device.accept_within(Duration::from_millis(400)).is_none(), "4401 is never retried");
    assert_eq!(device.endpoint.refusals(), 1, "the keeper of the token is told");

    let device = FakeDevice::start();
    let hub = hub_with(&device, |o| o.reconnect = Reconnect { attempts: 3, delay: Duration::from_millis(30) });
    let (sub, conn) = attach_plain(&device, &hub, 3, b"");
    conn.close(proto::CLOSE_BUSY);
    let events = events_until(&sub, |e| !e.is_empty());
    assert!(matches!(events[0], SubEvent::Reconnecting { attempt: 1, .. }), "{events:?}");
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 3, tail: None, resume: None });
}

/// The silence bound of the tests below, and how much later than the bound the hub may notice it.
const SILENCE: Duration = Duration::from_millis(300);
const MARGIN: Duration = Duration::from_millis(700);

fn silent_hub(device: &FakeDevice) -> Hub {
    hub_with(device, |o| {
        o.silence = SILENCE;
        o.reconnect = Reconnect { attempts: 3, delay: Duration::from_millis(30) };
    })
}

/// The time until the first `Reconnecting` of `sub`, with the events that came before it.
fn time_to_reconnecting(sub: &Subscription) -> (Duration, Vec<SubEvent>) {
    let started = Instant::now();
    let events = events_until(sub, |e| e.iter().any(|e| matches!(e, SubEvent::Reconnecting { .. })));
    (started.elapsed(), events)
}

#[test]
fn a_connection_that_stays_open_and_passes_nothing_is_dropped_after_the_silence_bound_and_made_again() {
    let device = FakeDevice::start();
    let hub = silent_hub(&device);
    let (sub, silent) = attach_plain(&device, &hub, 3, b"snap");
    // The peer keeps the TCP connection open and neither sends nor reads anything: a proxy that froze.
    let (waited, events) = time_to_reconnecting(&sub);
    assert!(matches!(events.last(), Some(SubEvent::Reconnecting { attempt: 1, of: 3, .. })), "{events:?}");
    assert!(!is_lost(&events), "a silent link is not a final fault: {events:?}");
    assert!(waited <= SILENCE + MARGIN, "the silence was noticed after {waited:?}");
    // The next try finds the server, and the stream is attached again from a fresh snapshot.
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 3, tail: None, resume: None });
    conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, 0);
    let events = events_until(&sub, |e| !e.is_empty());
    assert!(matches!(events[0], SubEvent::Attached { again: true, .. }), "{events:?}");
    assert_eq!(hub.stats().connects, 2);
    drop(silent);
}

#[test]
fn pings_alone_keep_a_quiet_connection_and_when_they_stop_the_silence_is_noticed_within_the_bound() {
    let device = FakeDevice::start();
    let hub = silent_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"");
    // Only pings, far more often than the bound, for three times the bound: the connection is healthy.
    let until = Instant::now() + SILENCE * 3;
    let mut quiet = Vec::new();
    while Instant::now() < until {
        conn.ping();
        quiet.extend(events_for(&sub, Duration::from_millis(50)));
    }
    assert!(quiet.is_empty(), "a connection that hears pings was dropped: {quiet:?}");
    assert_eq!(hub.stats().connects, 1);
    // The pings stop: the link is dropped within the bound.
    let (waited, events) = time_to_reconnecting(&sub);
    assert!(matches!(events.last(), Some(SubEvent::Reconnecting { attempt: 1, .. })), "{events:?}");
    assert!(waited <= SILENCE + MARGIN, "the silence was noticed after {waited:?}");
    drop(conn);
}

/// The beat of the tests below, how long the server has to answer it, and the silence bound that is far beyond both: only the
/// unanswered beat can end the link here.
const BEAT: Duration = Duration::from_millis(200);
const BEAT_TIMEOUT: Duration = Duration::from_millis(300);

fn beating_hub(device: &FakeDevice) -> Hub {
    hub_with(device, |o| {
        o.beat = BEAT;
        o.beat_timeout = BEAT_TIMEOUT;
        o.call_timeout = BEAT_TIMEOUT;
        o.silence = Duration::from_secs(3600);
        o.reconnect = Reconnect { attempts: 3, delay: Duration::from_millis(30) };
    })
}

#[test]
fn a_beat_the_server_never_answers_ends_the_link_within_the_beat_and_its_timeout_while_pings_keep_arriving() {
    let device = FakeDevice::start();
    let hub = beating_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"");
    // The server keeps pinging, so the connection is never silent, and answers no text request at all.
    let started = Instant::now();
    let deadline = started + PATIENCE;
    let mut events = Vec::new();
    while !events.iter().any(|e| matches!(e, SubEvent::Reconnecting { .. })) {
        assert!(Instant::now() < deadline, "the unanswered beat did not end the link, got {events:?}");
        conn.ping();
        events.extend(events_for(&sub, Duration::from_millis(20)));
    }
    let waited = started.elapsed();
    assert!(matches!(events.last(), Some(SubEvent::Reconnecting { attempt: 1, of: 3, .. })), "{events:?}");
    assert!(!is_lost(&events), "a link that did not answer is not a final fault: {events:?}");
    assert!(waited <= BEAT + BEAT_TIMEOUT + MARGIN, "the unanswered beat was noticed after {waited:?}");
    assert!(hub.stats().beats >= 1);
    // The next try finds the server and attaches the stream again.
    drop(conn);
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 3, tail: None, resume: None });
    conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, 0);
    let events = events_until(&sub, |e| !e.is_empty());
    assert!(matches!(events[0], SubEvent::Attached { again: true, .. }), "{events:?}");
    assert_eq!(hub.stats().connects, 2);
}

#[test]
fn a_server_that_answers_every_beat_keeps_the_connection_and_a_late_answer_of_a_resize_never_drops_it() {
    let device = FakeDevice::start();
    let hub = beating_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"");
    sub.handle().resize(100, 30).expect("the writer may resize");
    // Five beat intervals, every beat answered at once; the resize is answered only after its own deadline has passed.
    let until = Instant::now() + BEAT * 5;
    let mut events = Vec::new();
    let mut resize = None;
    let mut answered = 0;
    while Instant::now() < until {
        match conn.next(Duration::from_millis(20)) {
            Got::Request(Request { id, op: Op::Beat { .. } }) => {
                conn.answer(id, Answer::Done);
                answered += 1;
            }
            Got::Request(Request { id, op: Op::Resize { cols: 100, rows: 30, .. } }) => resize = Some(id),
            _ => {}
        }
        events.extend(events_for(&sub, Duration::from_millis(1)));
    }
    assert!(answered >= 4, "only {answered} beats came in five intervals");
    let resize = resize.expect("the resize was sent");
    conn.answer(resize, Answer::Done);
    events.extend(events_for(&sub, BEAT));
    assert!(events.is_empty(), "a healthy connection was dropped: {events:?}");
    assert_eq!(hub.stats().connects, 1);
}

#[test]
fn a_call_waiting_on_a_connection_that_went_silent_ends_as_unreachable_and_never_hangs() {
    let device = FakeDevice::start();
    // The call's own deadline is far beyond the silence bound, so only the silence can end it early.
    let hub = hub_with(&device, |o| {
        o.silence = SILENCE;
        o.call_timeout = Duration::from_secs(5);
    });
    let h = hub.clone();
    let started = Instant::now();
    let call = std::thread::spawn(move || h.list());
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(request.op, Op::List);
    // No answer, and nothing else either.
    assert_eq!(call.join().unwrap(), Err(HubError::Fault(Fault::Unreachable)));
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(3), "the call waited {waited:?}");
    // The hub is down, not stuck: the next call connects again.
    let h = hub.clone();
    let call = std::thread::spawn(move || h.list());
    let mut again = device.accept();
    let request = again.request();
    again.answer(request.id, Answer::List(vec![]));
    assert_eq!(call.join().unwrap(), Ok(vec![]));
    drop(conn);
}

#[test]
fn disconnect_ends_every_subscription_as_signed_out_and_a_new_attach_connects_again() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"");
    hub.disconnect();
    let events = events_until(&sub, is_lost);
    assert_eq!(events.last(), Some(&SubEvent::Lost(HubError::Fault(Fault::SignedOut))));
    // The session was not ended: the client only left.
    let got = conn.drain(Duration::from_millis(300));
    assert!(!got.iter().any(|g| matches!(g, Got::Request(Request { op: Op::End { .. }, .. }))), "{got:?}");
    let again = hub.attach(3, None);
    let mut conn = device.accept();
    let request = conn.request();
    assert_eq!(fake_device::untokened(&request.op), Op::Attach { session: 3, tail: None, resume: None });
    conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, 0);
    let events = events_until(&again, |e| !e.is_empty());
    assert!(matches!(events[0], SubEvent::Attached { again: false, .. }));
    assert_eq!(device.endpoint.handed().len(), 2, "a fresh token for the new connection");
}

#[test]
fn a_signed_out_endpoint_is_a_final_fault_without_any_connection() {
    let device = FakeDevice::start();
    device.endpoint.sign_out(true);
    let hub = plain_hub(&device);
    let sub = hub.attach(3, None);
    let events = events_until(&sub, is_lost);
    assert_eq!(events, vec![SubEvent::Lost(HubError::Fault(Fault::SignedOut))]);
    assert!(device.accept_within(Duration::from_millis(200)).is_none());
    assert_eq!(hub.list(), Err(HubError::Fault(Fault::SignedOut)));
    assert_eq!(device.endpoint.refusals(), 0, "no server refused anything");
}

#[test]
fn nothing_that_a_hub_prints_or_says_holds_a_token() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, conn) = attach_plain(&device, &hub, 3, b"");
    let token = device.endpoint.handed()[0].clone();
    conn.cut();
    let mut everything = format!("{hub:?} {:?}", sub.handle());
    for event in events_for(&sub, Duration::from_millis(300)) {
        everything.push_str(&format!("{event:?}"));
    }
    for error in [
        HubError::Timeout,
        HubError::Busy,
        HubError::Slow,
        HubError::Closed,
        HubError::Disconnected,
        HubError::AlreadyAttached,
        HubError::Fault(Fault::SignedOut),
    ] {
        everything.push_str(error.sentence());
    }
    assert!(!everything.contains(&token[4..]), "{everything}");
    assert!(!everything.contains("hwd_"), "{everything}");
}

#[test]
fn a_chunk_is_never_more_than_the_vocabulary_allows_and_the_stats_count_what_was_delivered() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let sub = hub.attach(3, None);
    let mut conn = device.accept();
    let request = conn.request();
    let total = MAX_CHUNK as u32 * 2;
    conn.attached(request.id, 3, 80, 24, WriterView::Writing, false, total);
    let big = vec![b'q'; MAX_CHUNK];
    conn.snapshot(3, 0, &big);
    conn.snapshot(3, 1, &big);
    let events = events_until(&sub, |e| e.len() >= 3);
    let bytes: usize = events.iter().map(|e| if let SubEvent::Snapshot(b) = e { b.len() } else { 0 }).sum();
    assert_eq!(bytes, total as usize);
    assert_eq!(hub.stats().bytes_delivered, u64::from(total));
}

// ---------------------------------------------------------------------------------------------------------------------
// Typed input: numbered, kept until acknowledged, replayed once when the same writer is back
// ---------------------------------------------------------------------------------------------------------------------

/// Waits until the hub holds exactly `bytes` of typed input.
fn wait_kept(hub: &Hub, bytes: u64) {
    let deadline = Instant::now() + PATIENCE;
    while hub.stats().kept_input_bytes != bytes {
        assert!(Instant::now() < deadline, "the hub holds {} bytes, not {bytes}", hub.stats().kept_input_bytes);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The typed bytes of the input frames among `got`, in order.
fn typed(got: &[Got]) -> Vec<Vec<u8>> {
    got.iter().filter_map(|g| if let Got::Input { bytes, .. } = g { Some(bytes.clone()) } else { None }).collect()
}

fn reconnecting_hub(device: &FakeDevice, tune: impl FnOnce(&mut HubOptions)) -> Hub {
    hub_with(device, |o| {
        o.reconnect = Reconnect { attempts: 20, delay: Duration::from_millis(100) };
        tune(o);
    })
}

/// A hub whose writer typed frames 1 to 6 without being acknowledged, and was told by the server that the first was applied: it
/// keeps 2 to 6 ("b" to "f"), and then the connection is cut and the subscription says that it reconnects.
fn kept_two_to_six(device: &FakeDevice, hub: &Hub) -> Subscription {
    let (sub, mut conn) = attach_plain(device, hub, 3, b"");
    conn.set_acks(false);
    let handle = sub.handle();
    for key in [b"a", b"b", b"c", b"d", b"e", b"f"] {
        handle.input(key).unwrap();
    }
    assert_eq!(typed(&conn.drain(Duration::from_millis(300))).len(), 6, "all six frames reached the server, none was acknowledged");
    wait_kept(hub, 6);
    conn.ack(3, 1, false);
    wait_kept(hub, 5);
    conn.cut();
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Reconnecting { .. })));
    sub
}

#[test]
fn seventy_kib_typed_while_reconnecting_keeps_64_kib_and_the_rest_says_not_sent_and_is_never_sent() {
    let device = FakeDevice::start();
    let hub = reconnecting_hub(&device, |_| {});
    let (sub, conn) = attach_plain(&device, &hub, 3, b"");
    let handle = sub.handle();
    conn.cut();
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Reconnecting { .. })));

    // The hub's thread is making its next try (it blocks on the upgrade), so the test accepts it first; the keys are handled
    // while the attach waits for its answer.
    let seventy = 70 * 1024;
    handle.input(&vec![b'a'; seventy]).unwrap();
    let mut conn = device.accept();
    let request = conn.request();
    wait_kept(&hub, 64 * 1024);
    let told = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::NotSent { .. })));
    assert!(told.contains(&SubEvent::NotSent { bytes: seventy - 64 * 1024 }), "{told:?}");
    // The buffer is full: a later key is refused too, so that what is sent is always a start of what was typed.
    handle.input(b"z").unwrap();
    let told = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::NotSent { .. })));
    assert!(told.contains(&SubEvent::NotSent { bytes: 1 }), "{told:?}");
    assert_eq!(hub.stats().kept_input_bytes, 64 * 1024, "the bound holds");
    assert_eq!(hub.stats().dropped_input_bytes, (seventy - 64 * 1024 + 1) as u64);

    // The same writer is back under the same epoch, and the server applied nothing: exactly the 64 KiB that fit are sent, once.
    conn.attached_as(request.id, 3, 80, 24, WriterView::Writing, false, 0, 1, 1);
    let got = conn.drain(Duration::from_millis(500));
    let sizes: Vec<usize> = typed(&got).iter().map(Vec::len).collect();
    assert_eq!(sizes, vec![64 * 1024], "{got:?}");
}

#[test]
fn a_frame_kept_for_longer_than_the_age_bound_is_dropped_says_not_sent_and_is_never_sent() {
    let device = FakeDevice::start();
    // The tries are a second and a half apart, so that the connection is not back before the bound passes.
    let hub = hub_with(&device, |o| {
        o.reconnect = Reconnect { attempts: 5, delay: Duration::from_millis(1500) };
        o.input_keep_age = Duration::from_millis(100);
    });
    let (sub, conn) = attach_plain(&device, &hub, 3, b"");
    let handle = sub.handle();
    conn.cut();
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Reconnecting { .. })));
    handle.input(b"old").unwrap();
    wait_kept(&hub, 3);
    // The hub looks at the age at least once a second while it waits for its next try.
    let told = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::NotSent { .. })));
    assert!(told.contains(&SubEvent::NotSent { bytes: 3 }), "{told:?}");
    wait_kept(&hub, 0);
    // The writer is back, but what was too old is not sent.
    let mut conn = device.accept();
    let request = conn.request();
    conn.attached_as(request.id, 3, 80, 24, WriterView::Writing, false, 0, 1, 1);
    assert!(typed(&conn.drain(Duration::from_millis(400))).is_empty(), "a frame past the bound is never sent");
    // And the subscription goes on: what is typed now is numbered after what the server expects and is sent.
    handle.input(b"new").unwrap();
    assert_eq!(typed(&conn.drain(Duration::from_millis(400))), vec![b"new".to_vec()]);
}

#[test]
fn acks_trim_what_is_kept_and_a_gap_report_sends_the_frames_after_it_again_once_for_each_report() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"");
    let handle = sub.handle();

    // The fake acknowledges what it applies: what is kept is held until it reads the frame, and goes with its acknowledgement.
    handle.input(b"abc").unwrap();
    wait_kept(&hub, 3);
    assert_eq!(typed(&conn.drain(Duration::from_millis(300))), vec![b"abc".to_vec()]);
    wait_kept(&hub, 0);

    // Frames 2 to 5 ("1" to "4") reach the server, which acknowledges none of them by itself.
    conn.set_acks(false);
    for key in [b"1", b"2", b"3", b"4"] {
        handle.input(key).unwrap();
    }
    assert_eq!(typed(&conn.drain(Duration::from_millis(300))).len(), 4);
    wait_kept(&hub, 4);
    // An acknowledgement of frame 3 frees frames 2 and 3 (a cumulative one), and a repeat of it frees nothing more.
    conn.ack(3, 3, false);
    wait_kept(&hub, 2);
    conn.ack(3, 3, false);
    assert_eq!(hub.stats().input_resent, 0);

    // The server says that it applied up to 3 and got a later frame: what is kept after 3 (frames 4 and 5, "3" and "4") is sent
    // again, in order, once for this report.
    conn.ack(3, 3, true);
    let again = typed(&conn.drain(Duration::from_millis(400)));
    assert_eq!(again, vec![b"3".to_vec(), b"4".to_vec()], "the frames after the reported number go out again, once");
    assert_eq!(hub.stats().input_resent, 2);
    // A second report of the same number sends the same frames once more; nothing sends them in a loop.
    conn.ack(3, 3, true);
    assert_eq!(typed(&conn.drain(Duration::from_millis(400))), vec![b"3".to_vec(), b"4".to_vec()]);
    assert_eq!(hub.stats().input_resent, 4);
    assert!(typed(&conn.drain(Duration::from_millis(400))).is_empty(), "no report, no resend");
    conn.ack(3, 5, false);
    wait_kept(&hub, 0);
    assert_eq!(device.frames().iter().filter(|f| f.2 == 5).count(), 3, "the fifth frame was sent three times in all: once, and once for each report");
}

#[test]
fn a_resumed_answer_that_says_writing_under_the_same_epoch_sends_only_the_frames_from_its_next_number_in_order() {
    let device = FakeDevice::start();
    let hub = reconnecting_hub(&device, |_| {});
    let sub = kept_two_to_six(&device, &hub);
    let mut conn = device.accept();
    let request = conn.request();
    // The server applied up to 3 before the cut: its next number is 4.
    conn.attached_as(request.id, 3, 80, 24, WriterView::Writing, false, 0, 1, 4);
    let got = conn.drain(Duration::from_millis(500));
    assert_eq!(typed(&got), vec![b"d".to_vec(), b"e".to_vec(), b"f".to_vec()], "frames 2 and 3 were applied, 4 to 6 are sent: {got:?}");
    let last: Vec<u32> = device.frames().iter().rev().take(3).map(|f| f.2).collect();
    assert_eq!(last, vec![6, 5, 4], "in order, each under the epoch of the answer");
    assert!(device.frames().iter().rev().take(3).all(|f| f.1 == 1));
    // The count goes on after what is kept.
    sub.handle().input(b"g").unwrap();
    assert_eq!(typed(&conn.drain(Duration::from_millis(300))), vec![b"g".to_vec()]);
    assert_eq!(device.frames().last(), Some(&(3, 1, 7)));
    assert_eq!(hub.stats().input_resent, 3);
}

#[test]
fn an_answer_with_another_epoch_or_a_watching_view_sends_nothing_and_says_not_sent() {
    // Another epoch: the right moved and came back to this device, which the server's own check drops anyway; the hub does not send.
    let device = FakeDevice::start();
    let hub = reconnecting_hub(&device, |_| {});
    let sub = kept_two_to_six(&device, &hub);
    let mut conn = device.accept();
    let request = conn.request();
    conn.attached_as(request.id, 3, 80, 24, WriterView::Writing, false, 0, 2, 4);
    let told = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::NotSent { .. })));
    assert!(told.contains(&SubEvent::NotSent { bytes: 5 }), "{told:?}");
    assert!(typed(&conn.drain(Duration::from_millis(400))).is_empty(), "nothing is sent under another epoch");
    assert_eq!(hub.stats().kept_input_bytes, 0);
    // The subscription writes under the new epoch from the number the answer names.
    sub.handle().input(b"z").unwrap();
    assert_eq!(typed(&conn.drain(Duration::from_millis(300))), vec![b"z".to_vec()]);
    assert_eq!(device.frames().last(), Some(&(3, 2, 4)));

    // Watching: the same epoch, but this client no longer writes.
    let device = FakeDevice::start();
    let hub = reconnecting_hub(&device, |_| {});
    let sub = kept_two_to_six(&device, &hub);
    let mut conn = device.accept();
    let request = conn.request();
    conn.attached_as(request.id, 3, 80, 24, WriterView::Watching, false, 0, 1, 4);
    let told = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::NotSent { .. })));
    assert!(told.contains(&SubEvent::NotSent { bytes: 5 }), "{told:?}");
    assert!(typed(&conn.drain(Duration::from_millis(400))).is_empty());
    assert_eq!(hub.stats().kept_input_bytes, 0);
}

#[test]
fn a_report_that_the_right_moved_drops_what_is_kept_and_a_first_attach_keeps_nothing() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let (sub, mut conn) = attach_plain(&device, &hub, 3, b"");
    conn.set_acks(false);
    let handle = sub.handle();
    handle.input(b"q").unwrap();
    wait_kept(&hub, 1);
    // Someone else took the right: the server drops what was written under the old epoch, so the hub keeps none of it.
    conn.event(Event::Writer { session: 3, state: WriterView::Watching, epoch: 2 });
    let told = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::NotSent { .. })));
    assert!(told.contains(&SubEvent::NotSent { bytes: 1 }), "{told:?}");
    wait_kept(&hub, 0);
    // The same device takes it back, under a third epoch: what was typed under the first is not sent under it.
    conn.event(Event::Writer { session: 3, state: WriterView::Writing, epoch: 3 });
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Writer(WriterView::Writing))));
    handle.input(b"r").unwrap();
    wait_kept(&hub, 1);
    conn.event(Event::Writer { session: 3, state: WriterView::Writing, epoch: 4 });
    events_until(&sub, |e| e.iter().filter(|e| matches!(e, SubEvent::NotSent { .. })).count() >= 1);
    wait_kept(&hub, 0);

    // A first attach has no earlier right to come back to: what is typed before its answer is refused at once.
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let sub = hub.attach(5, None);
    let handle = sub.handle();
    let mut conn = device.accept();
    let request = conn.request();
    handle.input(b"early").unwrap();
    let told = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::NotSent { .. })));
    assert!(told.contains(&SubEvent::NotSent { bytes: 5 }), "{told:?}");
    assert_eq!(hub.stats().kept_input_bytes, 0);
    conn.attached(request.id, 5, 80, 24, WriterView::Writing, false, 0);
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Attached { .. })));
    assert!(typed(&conn.drain(Duration::from_millis(300))).is_empty(), "nothing typed before the answer is sent");
}

#[test]
fn the_hub_numbers_its_frames_from_the_next_of_the_answer_under_the_epoch_of_the_answer_and_a_gap_with_nothing_kept_moves_the_count() {
    let device = FakeDevice::start();
    let hub = plain_hub(&device);
    let sub = hub.attach(3, None);
    let mut conn = device.accept();
    let request = conn.request();
    conn.attached_as(request.id, 3, 80, 24, WriterView::Writing, false, 0, 7, 5);
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Attached { .. })));
    let handle = sub.handle();
    handle.input(b"x").unwrap();
    handle.input(b"y").unwrap();
    assert_eq!(typed(&conn.drain(Duration::from_millis(400))).len(), 2);
    assert_eq!(device.frames(), vec![(3, 7, 5), (3, 7, 6)], "the count starts at the answer's next, under the answer's epoch");
    wait_kept(&hub, 0);
    // The server says that it is at 20 and got a frame after it; nothing is kept, so the count goes to where the server is.
    conn.ack(3, 20, true);
    std::thread::sleep(Duration::from_millis(100));
    handle.input(b"z").unwrap();
    assert_eq!(typed(&conn.drain(Duration::from_millis(400))), vec![b"z".to_vec()]);
    assert_eq!(device.frames().last(), Some(&(3, 7, 21)));
}

#[test]
fn no_try_left_drops_what_was_kept_and_says_not_sent_and_a_subscription_that_ends_says_it_too() {
    let device = FakeDevice::start();
    // The only try is 400 ms away, so the hub is idle and handles the key before it.
    let hub = hub_with(&device, |o| o.reconnect = Reconnect { attempts: 1, delay: Duration::from_millis(400) });
    let (sub, conn) = attach_plain(&device, &hub, 3, b"");
    let handle = sub.handle();
    conn.cut();
    events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::Reconnecting { .. })));
    handle.input(b"kept").unwrap();
    wait_kept(&hub, 4);
    // The only try fails.
    device.drop_connections_for(Duration::from_millis(1200));
    let told = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::GaveUp)));
    assert!(told.contains(&SubEvent::NotSent { bytes: 4 }), "{told:?}");
    wait_kept(&hub, 0);
    // Nothing is kept once no try is left: a key typed now is refused at once.
    handle.input(b"more").unwrap();
    let told = events_until(&sub, |e| e.iter().any(|e| matches!(e, SubEvent::NotSent { .. })));
    assert!(told.contains(&SubEvent::NotSent { bytes: 4 }), "{told:?}");
}
