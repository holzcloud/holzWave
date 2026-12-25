// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The supervisor driven through real in-process workers and scripted workers: one worker per person, the order and the
//! wrapping of commands and events, the bounded queue of every socket, hostile worker frames, the replay of a new socket, the
//! owner of a pane's size, the idle rule, the limits, the account observer, the wipes and the shutdown.
//!
//! See `support/sup_env.rs` for the environment.

#[path = "support/scratch.rs"]
mod scratch;
#[path = "support/sup_env.rs"]
mod sup_env;
#[path = "support/worker_env.rs"]
mod worker_env;

use std::time::{Duration, Instant};

use std::sync::Arc;

use holzwave_server::accounts::{AccountObserver, Accounts, NewAccount};
use holzwave_server::audit::Audit;
use holzwave_server::clock::ManualClock;
use holzwave_server::limits::{PENDING_CONTROLS, REMEMBERED_SIZES, SYNTHETIC_REQUEST_BASE, WORKER_QUEUE_FRAMES};
use holzwave_server::store::{Account, Role, Store, StoreError, Tx};
use holzwave_server::supervisor::idle;
use holzwave_server::supervisor::{AccountKey, AttachError, CtlError, Outbound, SubmitError, Supervisor, SupervisorSettings};
use holzwave_server::wire::{
    CmdFrame, Ctl, CtlOutcome, Evt, Frame, Key, MAX_PAYLOAD, Note, OpeningKey, Res, ResBody, SLOT_ID_BYTES, Ses, SlotKey, StoreState,
};
use holzwave_server::worker::runtime::WorkerMode;
use holzwave_server::worker::secretstore::SlotKind;
use holzwave_server::worker::sessions::SessionLimits;
use serde_json::Value;
use sup_env::{Client, PATIENCE, Reply, ScriptEnv, ScriptHandle, account, expected_init};
#[cfg(feature = "in-process-workers")]
use sup_env::{SupEnv, process_exists};

/// The id of the focused pane of a layout answer.
#[cfg(feature = "in-process-workers")]
fn focus(view: &Value) -> u64 {
    view["focus"].as_u64().expect("the view names the focused pane")
}

// ---- the tracer ---------------------------------------------------------------------------------------------------------

#[cfg(feature = "in-process-workers")]
#[tokio::test(flavor = "multi_thread")]
async fn tracer_one_person_runs_a_command_in_a_real_worker_and_gets_the_event() {
    let env = SupEnv::start().await;
    let mut client = env.client(env.account(1, 20001)).await;
    assert_eq!(env.launcher.launches(), 1, "the first attach starts one worker");

    let view = client.ok("get_layout", "{}").await;
    assert_eq!(view["workspaces"].as_array().expect("workspaces").len(), 1);
    let first = focus(&view);
    // A second pane, so that closing the first leaves a layout.
    let split = client.ok("split", r#"{"column":false}"#).await;
    assert_eq!(split["panes"].as_array().expect("panes").len(), 2);

    let started = client.call("start_pane", &format!(r#"{{"pane":{first},"cols":80,"rows":24,"cell_w":8,"cell_h":16}}"#)).await;
    assert!(matches!(started, Reply::Ok(_)), "{started:?}");
    // A frame event for that pane arrives as text of the form {"event":"frame","payload":{...}}.
    let frame = client
        .event_where("frame", Duration::from_secs(5), |payload| payload["pane"] == serde_json::json!(first))
        .await
        .expect("a frame event for the pane within five seconds");
    assert!(frame["payload"].is_object(), "{frame}");
    assert_eq!(frame["event"], "frame");

    let closed = client.call("close_pane", &format!(r#"{{"pane":{first}}}"#)).await;
    assert!(matches!(closed, Reply::Ok(_)), "{closed:?}");
    let layout = client.event_where("layout", PATIENCE, |p| p["panes"].as_array().is_some_and(|p| p.len() == 1)).await;
    assert!(layout.is_some(), "a layout event follows the close");
    // Printed for the record of the plan: the kinds, the ids and the sizes, no payload text.
    println!("tracer messages at the socket: {:#?}", client.log());
    env.supervisor.shutdown().await;
}

#[cfg(feature = "in-process-workers")]
#[tokio::test(flavor = "multi_thread")]
async fn tracer_two_people_get_two_workers_and_nothing_crosses() {
    let env = SupEnv::start().await;
    let mut one = env.client(env.account(1, 20001)).await;
    let mut two = env.client(env.account(2, 20002)).await;
    assert_eq!(env.launcher.launches(), 2, "each person has a worker of their own");

    // The same request number at both sockets gets two separate answers, each at its own socket.
    one.handle.submit(77, "split", r#"{"column":true}"#).expect("submit one");
    two.handle.submit(77, "get_layout", "{}").expect("submit two");
    let (Reply::Ok(split), Reply::Ok(layout)) = (one.wait_reply(77).await, two.wait_reply(77).await) else {
        panic!("both commands succeed")
    };
    assert_eq!(split["panes"].as_array().expect("panes").len(), 2, "person one split their window");
    assert_eq!(layout["panes"].as_array().expect("panes").len(), 1, "person two never saw the split");

    // A pane in each: the events of person one's pane never reach person two.
    let first_one = focus(&split);
    let first_two = focus(&layout);
    let args = |pane: u64| format!(r#"{{"pane":{pane},"cols":80,"rows":24,"cell_w":8,"cell_h":16}}"#);
    one.ok("start_pane", &args(first_one)).await;
    two.ok("start_pane", &args(first_two)).await;
    let seen_one = one
        .event_where("frame", Duration::from_secs(5), |p| p["pane"] == serde_json::json!(first_one))
        .await
        .expect("person one sees their frame");
    let seen_two = two
        .event_where("frame", Duration::from_secs(5), |p| p["pane"] == serde_json::json!(first_two))
        .await
        .expect("person two sees their frame");
    assert_eq!(seen_one["payload"]["pane"], serde_json::json!(first_one));
    assert_eq!(seen_two["payload"]["pane"], serde_json::json!(first_two));
    // Everything that is left in either queue belongs to its own person: no text of one names the other's pane.
    for text in one.drain_texts().await {
        assert!(!text.contains(&format!("\"pane\":{first_two},")) || first_one == first_two, "{text}");
    }
    for text in two.drain_texts().await {
        assert!(!text.contains(&format!("\"pane\":{first_one},")) || first_one == first_two, "{text}");
    }
    env.supervisor.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn init_the_frame_that_starts_a_worker_carries_the_picture_cap_of_the_settings() {
    for mib in [0, 7, 4096] {
        let settings = SupervisorSettings { max_image_mib: mib, ..SupervisorSettings::default() };
        let env = ScriptEnv::start_with(settings.clone()).await;
        let client = env.client(account(1, 20001)).await;
        let mut script = env.launcher.script(PATIENCE);
        script.wait_for("Attach", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Attach { .. })));
        assert_eq!(
            script.ctls(),
            vec![expected_init(settings.max_panes, settings.max_scrollback_lines, mib), Ctl::Attach { socket: client.id() }],
            "the first frame has the cap {mib}"
        );
        // Written out too, so that the helper above cannot agree with a wrong frame: the last field of Init is the cap.
        let Ctl::Init { max_image_mib, .. } = script.ctls()[0].clone() else { panic!("the first control is Init") };
        assert_eq!(max_image_mib, mib);
        env.supervisor.shutdown().await;
    }
    assert_eq!(SupervisorSettings::default().max_image_mib, 64, "a supervisor without a configuration allows 64 MiB");
}

/// A supervisor over a real worker whose panes run a shell that prints one picture of `bytes` bytes (the id 7). True when a
/// frame, the full one asked for after the picture was taken or refused included, carries a placement.
#[cfg(feature = "in-process-workers")]
async fn picture_placed_through_the_supervisor(max_image_mib: u32, bytes: usize) -> bool {
    let script = format!("{}; exec cat", worker_env::picture_command(bytes, 7));
    let shell = holzwave_host::state::ShellSpec::new("/bin/sh", &["-c", &script]);
    let settings = SupervisorSettings { max_image_mib, ..SupervisorSettings::default() };
    let env = SupEnv::start_with(sup_env::SupOptions { settings: Some(settings), shell: Some(shell) }).await;
    let mut client = env.client(env.account(1, 20001)).await;
    let first = focus(&client.ok("get_layout", "{}").await);
    client.ok("start_pane", &format!(r#"{{"pane":{first},"cols":80,"rows":24,"cell_w":8,"cell_h":16}}"#)).await;
    client
        .event_where("title", PATIENCE, |p| p["pane"] == serde_json::json!(first) && p["title"] == "hw-pic-done")
        .await
        .expect("the title that follows the picture");
    let frames_of_pane = |texts: Vec<String>| -> Vec<Value> {
        texts
            .iter()
            .filter_map(|text| serde_json::from_str::<Value>(text).ok())
            .filter(|v| v["event"] == "frame" && v["payload"]["pane"] == serde_json::json!(first))
            .map(|v| v["payload"].clone())
            .collect()
    };
    let mut frames = frames_of_pane(client.drain_texts().await);
    let seen = frames.iter().filter_map(|f| f["seq"].as_u64()).max().unwrap_or(0);
    client.ok("request_full", &format!(r#"{{"pane":{first}}}"#)).await;
    let full = client
        .event_where("frame", PATIENCE, |p| p["pane"] == serde_json::json!(first) && p["full"] == true && p["seq"].as_u64() > Some(seen))
        .await
        .expect("the full frame that was asked for");
    frames.push(full["payload"].clone());
    env.supervisor.shutdown().await;
    frames.iter().any(|f| f["images"].as_array().is_some_and(|list| !list.is_empty()))
}

#[cfg(feature = "in-process-workers")]
#[tokio::test(flavor = "multi_thread")]
async fn images_a_supervisor_with_a_cap_of_2_mib_starts_workers_that_refuse_a_picture_of_3_mib_and_place_one_of_1() {
    const MIB: usize = 1024 * 1024;
    assert!(picture_placed_through_the_supervisor(2, MIB).await, "1 MiB is under the cap of 2 MiB");
    // The control for the refusal: a cap of 8 MiB places the same 3 MiB picture.
    assert!(picture_placed_through_the_supervisor(8, 3 * MIB).await, "3 MiB is under the cap of 8 MiB");
    assert!(!picture_placed_through_the_supervisor(2, 3 * MIB).await, "3 MiB is over the cap of 2 MiB");
}

#[cfg(feature = "in-process-workers")]
#[tokio::test(flavor = "multi_thread")]
async fn images_a_supervisor_with_a_cap_of_0_starts_workers_without_pictures() {
    assert!(picture_placed_through_the_supervisor(8, 1024 * 1024).await, "the same picture is placed under a cap of 8 MiB");
    assert!(!picture_placed_through_the_supervisor(0, 1024 * 1024).await, "a cap of 0 keeps no picture");
}

#[tokio::test(flavor = "multi_thread")]
async fn tracer_the_first_frames_are_init_with_the_caps_then_attach_and_the_end_detaches() {
    let env = ScriptEnv::start().await;
    let client = env.client(account(1, 20001)).await;
    let mut script = env.launcher.script(PATIENCE);
    let id = client.id();
    assert_ne!(id, 0, "the socket number is never 0");
    let settings = holzwave_server::supervisor::SupervisorSettings::default();
    script.wait_for("Attach", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Attach { .. })));
    assert_eq!(
        script.ctls(),
        vec![expected_init(settings.max_panes, settings.max_scrollback_lines, settings.max_image_mib), Ctl::Attach { socket: id }],
        "Init comes first and carries the caps, Attach follows it"
    );
    assert_eq!(env.supervisor.account_stats(account(1, 20001)).sockets, 1);

    drop(client);
    script.wait_for("Detach", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Detach { socket }) if *socket == id));
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    while env.supervisor.account_stats(account(1, 20001)).sockets != 0 {
        assert!(std::time::Instant::now() < deadline, "the socket count did not return to zero within a second");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(script.ctls().iter().filter(|c| matches!(c, Ctl::Detach { .. })).count(), 1, "Detach is sent once");
    println!("tracer controls seen by the worker: {:?}", script.ctls());
}

#[tokio::test(flavor = "multi_thread")]
async fn tracer_a_command_answer_comes_back_wrapped_for_its_socket_only() {
    let env = ScriptEnv::start().await;
    let mut client = env.client(account(1, 20001)).await;
    let script = env.launcher.script(PATIENCE);
    let id = client.id();
    let mut script = script;
    client.handle.submit(7, "get_layout", "{}").expect("submit");
    let cmd = script.wait_for("the command", PATIENCE, |f| matches!(f, Frame::Cmd(_)));
    let Frame::Cmd(cmd) = cmd else { unreachable!() };
    assert_eq!((cmd.socket, cmd.request), (id, 7));
    assert_eq!(cmd.json, r#"{"cmd":"get_layout","args":{}}"#);
    script.send(Frame::Res(holzwave_server::wire::Res {
        socket: id,
        request: 7,
        body: holzwave_server::wire::ResBody::Ok(r#"{"a":1}"#.into()),
    }));
    let message = client.next_message(PATIENCE).await.expect("the answer");
    assert_eq!(message, Outbound::Text(r#"{"id":7,"ok":{"a":1}}"#.into()));
}

// ---- helpers of the scripted tests --------------------------------------------------------------------------------------

fn evt(target: u32, name: &str, text: &str) -> Frame {
    Frame::Evt(Evt { target, name: name.into(), text: text.into() })
}

fn res_ok(socket: u32, request: u64, body: &str) -> Frame {
    Frame::Res(Res { socket, request, body: ResBody::Ok(body.into()) })
}

/// A length prefix and a payload, as they go on the link.
fn raw(payload: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(payload.len()).expect("a small payload").to_be_bytes().to_vec();
    out.extend_from_slice(payload);
    out
}

/// An event frame with any bytes as its name and body.
fn raw_evt(name: &[u8], body: &[u8]) -> Vec<u8> {
    let mut payload = vec![3, 0, 0, 0, 0, u8::try_from(name.len()).expect("a short name")];
    payload.extend_from_slice(name);
    payload.extend_from_slice(body);
    raw(&payload)
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !condition() {
        assert!(Instant::now() < deadline, "waited {PATIENCE:?} for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The length of the text an event of this name and payload becomes.
fn wrapped_len(name: &str, payload: usize) -> usize {
    "{\"event\":\"".len() + name.len() + "\",\"payload\":".len() + payload + 1
}

/// A JSON payload of exactly `total` bytes that carries the number `n`.
fn payload_of(n: usize, total: usize) -> String {
    let head = format!("{{\"n\":\"{n:06}\",\"p\":\"");
    let tail = "\"}";
    format!("{head}{}{tail}", "x".repeat(total - head.len() - tail.len()))
}

/// The number a payload made by `payload_of` carries.
fn number_of(text: &str) -> usize {
    let value: Value = serde_json::from_str(text).expect("a payload is JSON");
    value["payload"]["n"].as_str().and_then(|n| n.parse().ok()).expect("the number")
}

/// A supervisor over a scripted worker with `sockets` sockets of the person 1, and the script of the worker.
struct Rig {
    env: ScriptEnv,
    script: ScriptHandle,
    clients: Vec<Client>,
}

const ONE: u32 = 20001;

async fn rig(sockets: usize) -> Rig {
    rig_with(sockets, SupervisorSettings::default()).await
}

async fn rig_with(sockets: usize, settings: SupervisorSettings) -> Rig {
    let env = ScriptEnv::start_with(settings).await;
    let mut clients = Vec::new();
    for _ in 0..sockets {
        clients.push(env.client(account(1, ONE)).await);
    }
    let script = env.launcher.script(PATIENCE);
    Rig { env, script, clients }
}

fn one() -> AccountKey {
    account(1, ONE)
}

/// The commands the script has seen, as (socket, request, command, arguments). A command whose text is not JSON (the
/// supervisor forwards unreadable arguments as they are) has the name `?` and no arguments.
fn cmds(script: &ScriptHandle) -> Vec<(u32, u64, String, Value)> {
    script
        .cmds()
        .into_iter()
        .map(|c| match serde_json::from_str::<Value>(&c.json) {
            Ok(v) => (c.socket, c.request, v["cmd"].as_str().unwrap_or("?").to_owned(), v["args"].clone()),
            Err(_) => (c.socket, c.request, "?".to_owned(), Value::Null),
        })
        .collect()
}

fn resize_args(pane: u64, cols: u32, rows: u32) -> String {
    format!(r#"{{"pane":{pane},"cols":{cols},"rows":{rows}}}"#)
}

fn key_args(pane: u64) -> String {
    format!(r#"{{"pane":{pane},"code":"KeyA","key":"a","mods":0,"repeat":false,"release":false,"composing":false}}"#)
}

// ---- order --------------------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn order_300_commands_of_one_socket_arrive_in_the_order_submitted_with_their_request_numbers() {
    let mut rig = rig(1).await;
    for i in 0..300u64 {
        rig.clients[0].handle.submit(1000 + i, "get_layout", &format!(r#"{{"i":{i}}}"#)).expect("submit");
    }
    let id = rig.clients[0].id();
    rig.script.wait_for("the last command", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 1299));
    let seen = rig.script.cmds();
    assert_eq!(seen.len(), 300);
    for (i, cmd) in seen.iter().enumerate() {
        assert_eq!((cmd.socket, cmd.request), (id, 1000 + i as u64));
        assert_eq!(cmd.json, format!(r#"{{"cmd":"get_layout","args":{{"i":{i}}}}}"#));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn order_two_sockets_interleaving_keep_each_sockets_own_order() {
    let mut rig = rig(2).await;
    let (a, b) = (rig.clients[0].id(), rig.clients[1].id());
    for i in 0..100u64 {
        rig.clients[0].handle.submit(i, "get_layout", "{}").expect("submit a");
        rig.clients[1].handle.submit(i, "get_layout", "{}").expect("submit b");
    }
    rig.script.wait_for("the last command", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 99 && c.socket == b));
    rig.script.settle(Duration::from_millis(100));
    for socket in [a, b] {
        let requests: Vec<u64> = rig.script.cmds().iter().filter(|c| c.socket == socket).map(|c| c.request).collect();
        assert_eq!(requests, (0..100).collect::<Vec<u64>>(), "socket {socket} keeps its own order");
    }
}

/// Command arguments that make one frame of exactly `frame` bytes with its length prefix.
fn args_for_frame(frame: usize) -> String {
    let json_overhead = r#"{"cmd":"get_layout","args":{"pad":""}}"#.len();
    let fixed = 4 + 1 + 4 + 8 + json_overhead;
    format!(r#"{{"pad":"{}"}}"#, "x".repeat(frame - fixed))
}

#[tokio::test(flavor = "multi_thread")]
async fn order_a_worker_that_stops_reading_gets_1024_frames_and_the_next_one_is_busy() {
    let env = ScriptEnv::start().await;
    env.launcher.set_send_buffer(8192);
    let client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    script.wait_for("Attach", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Attach { .. })));
    script.pause();
    let args = args_for_frame(4096);
    let mut accepted = 0u64;
    let refused = loop {
        match client.handle.submit(accepted, "get_layout", &args) {
            Ok(()) => accepted += 1,
            Err(e) => break e,
        }
        assert!(accepted < 2 * WORKER_QUEUE_FRAMES as u64, "the queue never answered Busy");
        if accepted.is_multiple_of(64) {
            tokio::task::yield_now().await;
        }
    };
    assert_eq!(refused, SubmitError::Busy);
    // The frames the operating system took into its buffers do not count; everything else is at most the bound.
    let slack = 128;
    assert!(accepted >= WORKER_QUEUE_FRAMES as u64 && accepted <= WORKER_QUEUE_FRAMES as u64 + slack, "{accepted} frames accepted");
    let queued = env.supervisor.account_stats(one()).worker_queue_frames;
    assert!(queued <= WORKER_QUEUE_FRAMES, "{queued} frames are queued");
    // The refused call queued nothing: when the worker reads again exactly the accepted frames arrive, in order.
    script.resume();
    let mut got = 0u64;
    while got < accepted {
        let Frame::Cmd(cmd) = script.wait_for("a command", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == got)) else { unreachable!() };
        assert_eq!(cmd.request, got);
        got += 1;
    }
    script.settle(Duration::from_millis(200));
    assert_eq!(script.cmds().len() as u64, accepted, "nothing beyond the accepted frames arrives");
}

#[tokio::test(flavor = "multi_thread")]
async fn order_a_worker_that_stops_reading_gets_32_mib_in_four_frames_and_the_fifth_is_busy() {
    let env = ScriptEnv::start().await;
    env.launcher.set_send_buffer(16 * 1024);
    let client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    script.wait_for("Attach", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Attach { .. })));
    script.pause();
    let args = args_for_frame(8 * 1024 * 1024);
    // The script is already inside its read of the next frame, so one small frame goes through before it stops.
    client.handle.submit(100, "get_layout", "{}").expect("the small frame");
    script.wait_for("the small frame", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 100));
    for i in 0..4u64 {
        client.handle.submit(i, "get_layout", &args).unwrap_or_else(|e| panic!("frame {i} of 8 MiB: {e:?}"));
    }
    assert_eq!(client.handle.submit(4, "get_layout", &args), Err(SubmitError::Busy), "the fifth frame is one past 32 MiB");
    assert_eq!(client.handle.submit(5, "get_layout", "{}"), Err(SubmitError::Busy), "even a small frame does not fit");
    script.resume();
    for i in 0..4u64 {
        script.wait_for("a big command", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == i));
    }
    script.settle(Duration::from_millis(200));
    assert_eq!(script.cmds().len(), 5, "the small frame and the four big ones arrived, the refused calls queued nothing");
    // With the queue empty again a call is accepted.
    client.handle.submit(9, "get_layout", "{}").expect("accepted after the queue drained");
}

#[tokio::test(flavor = "multi_thread")]
async fn order_a_command_name_outside_the_character_set_or_length_is_refused_and_sends_nothing() {
    let mut rig = rig(1).await;
    let long_ok = "a".repeat(64);
    let long_bad = "a".repeat(65);
    for name in ["", "A", "get-layout", "a b", "a\"}", "é", "get_layout\n", long_bad.as_str()] {
        assert_eq!(rig.clients[0].handle.submit(1, name, "{}"), Err(SubmitError::BadCommand), "{name:?}");
    }
    for (i, name) in [long_ok.as_str(), "a0_z", "x"].into_iter().enumerate() {
        rig.clients[0].handle.submit(10 + i as u64, name, "{}").expect(name);
    }
    rig.script.wait_for("the last command", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 12));
    rig.script.settle(Duration::from_millis(100));
    let requests: Vec<u64> = rig.script.cmds().iter().map(|c| c.request).collect();
    assert_eq!(requests, vec![10, 11, 12], "only the accepted names were sent");
}

#[tokio::test(flavor = "multi_thread")]
async fn order_a_request_number_in_the_range_of_the_supervisor_is_refused() {
    let mut rig = rig(1).await;
    let below = SYNTHETIC_REQUEST_BASE - 1;
    rig.clients[0].handle.submit(below, "get_layout", "{}").expect("the last number of the page's range");
    for request in [SYNTHETIC_REQUEST_BASE, SYNTHETIC_REQUEST_BASE + 1, u64::MAX] {
        assert_eq!(rig.clients[0].handle.submit(request, "get_layout", "{}"), Err(SubmitError::BadRequest), "{request}");
    }
    rig.script.wait_for("the command", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == below));
    rig.script.settle(Duration::from_millis(100));
    assert_eq!(rig.script.cmds().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn order_the_argument_text_is_passed_on_as_it_is() {
    let mut rig = rig(1).await;
    let id = rig.clients[0].id();
    for (request, args) in [(1u64, r#"{"x": 1}"#), (2, "[1, 2 ]"), (3, ""), (4, "   "), (5, "not json at all")] {
        rig.clients[0].handle.submit(request, "get_layout", args).expect("submit");
    }
    rig.script.wait_for("the last command", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 5));
    let json: Vec<(u32, u64, String)> = rig.script.cmds().into_iter().map(|c| (c.socket, c.request, c.json)).collect();
    assert_eq!(
        json,
        vec![
            (id, 1, r#"{"cmd":"get_layout","args":{"x": 1}}"#.to_owned()),
            (id, 2, r#"{"cmd":"get_layout","args":[1, 2 ]}"#.to_owned()),
            (id, 3, r#"{"cmd":"get_layout"}"#.to_owned()),
            (id, 4, r#"{"cmd":"get_layout"}"#.to_owned()),
            (id, 5, r#"{"cmd":"get_layout","args":not json at all}"#.to_owned()),
        ]
    );
}

// ---- wrapping -----------------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn wrapping_a_result_becomes_ok_text_for_its_socket_only() {
    let mut rig = rig(2).await;
    let (a, b) = (rig.clients[0].id(), rig.clients[1].id());
    rig.script.send(res_ok(a, 7, r#"{"a":1}"#));
    let text = rig.clients[0].next_message(PATIENCE).await.expect("the answer");
    assert_eq!(text, Outbound::Text(r#"{"id":7,"ok":{"a":1}}"#.into()));
    assert_eq!(rig.clients[1].next_message(Duration::from_millis(200)).await, None, "socket {b} got nothing");
}

#[tokio::test(flavor = "multi_thread")]
async fn wrapping_an_error_becomes_err_text() {
    let mut rig = rig(1).await;
    let id = rig.clients[0].id();
    rig.script.send(Frame::Res(Res { socket: id, request: 7, body: ResBody::Err(r#""nope""#.into()) }));
    let text = rig.clients[0].next_message(PATIENCE).await.expect("the answer");
    assert_eq!(text, Outbound::Text(r#"{"id":7,"err":"nope"}"#.into()));
}

#[tokio::test(flavor = "multi_thread")]
async fn wrapping_a_binary_result_is_eight_bytes_of_the_request_number_then_the_bytes() {
    let mut rig = rig(1).await;
    let id = rig.clients[0].id();
    let request = 0x0102_0304_0506_0708u64;
    rig.script.send(Frame::Res(Res { socket: id, request, body: ResBody::Binary(vec![9, 8, 7]) }));
    let bytes = rig.clients[0].binary(PATIENCE).await.expect("a binary message");
    assert_eq!(bytes, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 8, 7]);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrapping_an_event_for_target_0_reaches_every_socket_in_the_order_sent() {
    let mut rig = rig(3).await;
    for n in 0..20 {
        rig.script.send(evt(0, "layout", &format!(r#"{{"n":{n}}}"#)));
    }
    for client in &mut rig.clients {
        for n in 0..20 {
            let message = client.next_message(PATIENCE).await.expect("an event");
            assert_eq!(message, Outbound::Text(format!(r#"{{"event":"layout","payload":{{"n":{n}}}}}"#)));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn wrapping_an_event_for_a_target_reaches_that_socket_only() {
    let mut rig = rig(3).await;
    let target = rig.clients[1].id();
    rig.script.send(evt(target, "title", r#"{"pane":1,"title":"x"}"#));
    let message = rig.clients[1].next_message(PATIENCE).await.expect("the event");
    assert_eq!(message, Outbound::Text(r#"{"event":"title","payload":{"pane":1,"title":"x"}}"#.into()));
    for i in [0, 2] {
        assert_eq!(rig.clients[i].next_message(Duration::from_millis(200)).await, None, "socket {i}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn wrapping_a_message_for_a_socket_that_is_not_attached_is_dropped_and_counted() {
    let mut rig = rig(1).await;
    let id = rig.clients[0].id();
    assert_eq!(rig.env.supervisor.stats().dropped_unknown_socket, 0);
    rig.script.send(evt(id + 100, "title", "{}"));
    rig.script.send(res_ok(id + 100, 1, "null"));
    // A socket that left while its answer was on the way.
    let gone = rig.env.client(one()).await;
    let gone_id = gone.id();
    drop(gone);
    wait_until("the detach", || rig.env.supervisor.account_stats(one()).sockets == 1).await;
    rig.script.send(res_ok(gone_id, 2, "null"));
    wait_until("three drops", || rig.env.supervisor.stats().dropped_unknown_socket == 3).await;
    assert_eq!(rig.clients[0].next_message(Duration::from_millis(100)).await, None);
}

// ---- checks of what a worker sends ----------------------------------------------------------------------------------

/// Two valid events, then what `hostile` does: every socket gets the two events and then the close 1012, and the next
/// attach starts a new worker.
async fn hostile_case(what: &str, hostile: impl FnOnce(&ScriptHandle)) {
    let mut rig = rig(2).await;
    assert_eq!(rig.env.launcher.launches(), 1);
    rig.script.send(evt(0, "layout", r#"{"n":1}"#));
    rig.script.send(evt(0, "layout", r#"{"n":2}"#));
    // Wait until both are delivered, so that the order of the checks is the order of the frames.
    for client in &mut rig.clients {
        let first = client.next_message(PATIENCE).await;
        assert_eq!(first, Some(Outbound::Text(r#"{"event":"layout","payload":{"n":1}}"#.into())), "{what}");
    }
    // The worker has been told about both sockets, so that nothing is written to its link once it misbehaves.
    for id in rig.clients.iter().map(Client::id).collect::<Vec<_>>() {
        rig.script.wait_for("Attach", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Attach { socket }) if *socket == id));
    }
    hostile(&rig.script);
    for client in &mut rig.clients {
        let second = client.next_message(PATIENCE).await;
        assert_eq!(second, Some(Outbound::Text(r#"{"event":"layout","payload":{"n":2}}"#.into())), "{what}");
        assert_eq!(client.close_code(PATIENCE).await, Some(1012), "{what}: the socket closes with 1012");
    }
    assert_eq!(rig.env.launcher.launches(), 1, "{what}: nothing was started again by itself");
    wait_until("the account to have no sockets", || rig.env.supervisor.account_stats(one()).sockets == 0).await;
    assert!(!rig.env.supervisor.account_stats(one()).worker_running, "{what}: the worker is declared dead");
    wait_until("the kill", || rig.env.launcher.kills().contains(&ONE)).await;
    let again = rig.env.client(one()).await;
    assert_eq!(rig.env.launcher.launches(), 2, "{what}: the next attach starts a new worker");
    drop(again);
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_a_length_over_the_limit_ends_the_link_before_the_frame_is_read() {
    let over = u32::try_from(MAX_PAYLOAD + 1).expect("fits").to_be_bytes();
    hostile_case("a length of 16 MiB + 65", |script| script.send_raw(&over)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_a_length_of_zero_ends_the_link() {
    hostile_case("a length of zero", |script| script.send_raw(&[0, 0, 0, 0])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_an_unknown_kind_ends_the_link() {
    hostile_case("kind 9", |script| script.send_raw(&raw(&[9, 0, 0]))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_a_kind_that_only_the_supervisor_sends_ends_the_link() {
    hostile_case("a command from the worker", |script| {
        script.send(Frame::Cmd(CmdFrame { socket: 1, request: 1, json: "{}".into() }))
    })
    .await;
    hostile_case("a control from the worker", |script| script.send(Frame::Ctl(Ctl::Lock { ctl: 1 }))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_an_unknown_note_ends_the_link() {
    hostile_case("note 99", |script| script.send_raw(&raw(&[5, 99]))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_a_frame_cut_off_at_the_end_of_the_file_ends_the_link() {
    hostile_case("a truncated frame", |script| {
        script.send_raw(&[0, 0, 0, 10, 3, 0, 0]);
        script.close_link();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_an_event_name_that_is_empty_too_long_or_outside_the_set_ends_the_link() {
    let thirty_three = [b'a'; 33];
    let cases: [(&str, &[u8]); 5] = [
        ("an empty name", b""),
        ("a name of 33 bytes", &thirty_three),
        ("a capital letter", b"Layout"),
        ("a space", b"lay out"),
        ("a byte over 127", &[b'a', 0xC3, 0xA9]),
    ];
    for (what, name) in cases {
        hostile_case(what, |script| script.send_raw(&raw_evt(name, b"{}"))).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_an_event_name_of_32_bytes_is_accepted() {
    let mut rig = rig(1).await;
    let name = "a".repeat(32);
    rig.script.send(evt(0, &name, "{}"));
    let message = rig.clients[0].next_message(PATIENCE).await.expect("the event");
    assert_eq!(message, Outbound::Text(format!(r#"{{"event":"{name}","payload":{{}}}}"#)));
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_an_event_body_that_is_not_utf8_ends_the_link() {
    hostile_case("a body that is not UTF-8", |script| script.send_raw(&raw_evt(b"layout", &[b'{', 0xFF, b'}']))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_a_second_ready_ends_the_link() {
    hostile_case("a second Ready", |script| script.send(Frame::Note(Note::Ready))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_a_worker_that_never_says_ready_fails_the_attach_with_a_sentence_and_the_uid_is_killed() {
    let settings = SupervisorSettings { ready_timeout: Duration::from_millis(300), ..SupervisorSettings::default() };
    let env = ScriptEnv::start_with(settings).await;
    env.launcher.set_auto_ready(false);
    let started = Instant::now();
    let refused = env.supervisor.attach(one()).await;
    let Err(AttachError::Launch(sentence)) = refused else { panic!("the attach must fail: {:?}", refused.map(|_| ())) };
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(sentence.contains("ready"), "{sentence}");
    assert_eq!(env.launcher.kills(), vec![ONE]);
    assert!(!env.supervisor.account_stats(one()).worker_running);
    // The failed worker left nothing behind: the next attach starts another and succeeds.
    env.launcher.set_auto_ready(true);
    let _client = env.client(one()).await;
    assert_eq!(env.launcher.launches(), 2);
}

// ---- the queue of a socket ----------------------------------------------------------------------------------------------

const CAP: usize = 4 * 1024 * 1024;

async fn send_frames(script: &ScriptHandle, from: usize, to: usize, size: usize) {
    for n in from..to {
        script.send(evt(0, "frame", &payload_of(n, size - wrapped_len("frame", 0))));
        if n % 256 == 0 {
            tokio::task::yield_now().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn queues_a_socket_that_never_reads_keeps_the_first_4_mib_and_drops_the_frames_after_it() {
    let mut rig = rig(1).await;
    // 5,000 frame events of 1 KiB each; exactly 4,096 fit.
    send_frames(&rig.script, 0, 5000, 1024).await;
    wait_until("the drops", || rig.env.supervisor.stats().dropped_frames == 904).await;
    let stats = rig.env.supervisor.account_stats(one());
    assert_eq!(stats.queued_bytes, CAP, "the queue holds exactly the cap");
    assert_eq!(rig.env.supervisor.stats().overflow_closes, 0, "a socket is not closed for a dropped frame");
    // What it kept are the first 4,096, in order, and no close message.
    for n in 0..4096 {
        let Some(Outbound::Text(text)) = rig.clients[0].next_message(PATIENCE).await else { panic!("message {n}") };
        assert_eq!(number_of(&text), n);
    }
    assert_eq!(rig.clients[0].next_message(Duration::from_millis(200)).await, None);
    assert_eq!(rig.env.supervisor.account_stats(one()).queued_bytes, 0, "the bytes are released as the receiver takes them");
    assert_eq!(rig.env.supervisor.account_stats(one()).sockets, 1, "the socket is still attached");
}

#[tokio::test(flavor = "multi_thread")]
async fn queues_exactly_the_cap_fits_and_one_byte_more_does_not() {
    // 4,095 messages of 1 KiB leave exactly 1 KiB of room.
    let rig = rig(1).await;
    send_frames(&rig.script, 0, 4095, 1024).await;
    wait_until("4,095 queued", || rig.env.supervisor.account_stats(one()).queued_bytes == CAP - 1024).await;
    send_frames(&rig.script, 4095, 4096, 1024).await;
    wait_until("the cap", || rig.env.supervisor.account_stats(one()).queued_bytes == CAP).await;
    assert_eq!(rig.env.supervisor.stats().dropped_frames, 0, "a message that fills the queue exactly fits");

    let rig = self::rig(1).await;
    send_frames(&rig.script, 0, 4095, 1024).await;
    wait_until("4,095 queued", || rig.env.supervisor.account_stats(one()).queued_bytes == CAP - 1024).await;
    send_frames(&rig.script, 4095, 4096, 1025).await;
    wait_until("the drop", || rig.env.supervisor.stats().dropped_frames == 1).await;
    assert_eq!(rig.env.supervisor.account_stats(one()).queued_bytes, CAP - 1024, "a message one byte over is dropped whole");
}

#[tokio::test(flavor = "multi_thread")]
async fn queues_the_next_event_that_is_not_a_frame_and_does_not_fit_closes_that_socket_with_1013() {
    let mut rig = rig(1).await;
    send_frames(&rig.script, 0, 4096, 1024).await;
    wait_until("a full queue", || rig.env.supervisor.account_stats(one()).queued_bytes == CAP).await;
    rig.script.send(evt(0, "layout", &payload_of(7777, 100)));
    wait_until("the close", || rig.env.supervisor.stats().overflow_closes == 1).await;
    let mut taken = 0;
    let last = loop {
        match rig.clients[0].next_message(PATIENCE).await.expect("a message") {
            Outbound::Close { code, .. } => break code,
            Outbound::Text(_) => taken += 1,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!((taken, last), (4096, 1013), "the queued messages come first and the close is the last one");
    assert_eq!(rig.clients[0].next_message(Duration::from_millis(100)).await, None, "nothing follows the close");
    wait_until("the socket to leave", || rig.env.supervisor.account_stats(one()).sockets == 0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queues_a_slow_socket_does_not_delay_a_fast_one_and_the_worker_is_untouched() {
    let rig = rig(2).await;
    let Rig { env, mut script, mut clients } = rig;
    let mut slow = clients.remove(0);
    let mut fast = clients.remove(0);
    let fast_id = fast.id();
    let reader = tokio::spawn(async move {
        let mut seen = Vec::new();
        while seen.len() < 5001 {
            match fast.next_message(PATIENCE).await {
                Some(Outbound::Text(text)) => seen.push(text),
                other => panic!("the fast socket got {other:?} after {} messages", seen.len()),
            }
        }
        (fast, seen)
    });
    // 5,000 frame events and then an event that is not a frame: the slow socket drops frames and is then closed.
    send_frames(&script, 0, 5000, 1024).await;
    script.send(evt(0, "layout", &payload_of(5000, 900)));
    let (mut fast, seen) = reader.await.expect("the reader task");
    for (n, text) in seen.iter().enumerate() {
        assert_eq!(number_of(text), n, "the fast socket gets every event, in order");
    }
    // The worker's answer for the fast socket still arrives, and the worker got the fast socket's command.
    fast.handle.submit(3, "get_layout", "{}").expect("the fast socket still works");
    script.wait_for("the command", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.socket == fast_id));
    script.send(res_ok(fast_id, 3, "1"));
    assert_eq!(fast.next_message(PATIENCE).await, Some(Outbound::Text(r#"{"id":3,"ok":1}"#.into())));
    // The slow socket kept its first 4 MiB and then was closed with 1013.
    wait_until("the close of the slow socket", || env.supervisor.stats().overflow_closes == 1).await;
    let mut taken = 0;
    let code = loop {
        match slow.next_message(PATIENCE).await.expect("a message") {
            Outbound::Close { code, .. } => break code,
            _ => taken += 1,
        }
    };
    assert_eq!((taken, code), (4096, 1013));
    assert_eq!(env.launcher.launches(), 1, "the worker was never touched");
}

#[tokio::test(flavor = "multi_thread")]
async fn queues_a_message_over_the_whole_cap_is_accepted_only_when_the_queue_is_empty() {
    // Empty queue: a message of 6 MiB is accepted whole.
    let mut rig = rig(1).await;
    let big = payload_of(1, 6 * 1024 * 1024);
    rig.script.send(evt(0, "layout", &big));
    wait_until("the big message", || rig.env.supervisor.account_stats(one()).queued_bytes > 6 * 1024 * 1024).await;
    let Some(Outbound::Text(text)) = rig.clients[0].next_message(PATIENCE).await else { panic!("the big message") };
    assert_eq!(text.len(), wrapped_len("layout", big.len()));
    assert_eq!(rig.env.supervisor.stats().overflow_closes, 0);
    // A queue that holds something: the same message closes the socket.
    rig.script.send(evt(0, "layout", &payload_of(2, 100)));
    rig.script.send(evt(0, "layout", &big));
    wait_until("the close", || rig.env.supervisor.stats().overflow_closes == 1).await;
    let mut codes = Vec::new();
    while let Some(message) = rig.clients[0].next_message(Duration::from_millis(300)).await {
        match message {
            Outbound::Close { code, .. } => codes.push(code),
            Outbound::Text(t) => assert!(t.len() < 1000, "the big message was not queued"),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(codes, vec![1013]);
}

#[tokio::test(flavor = "multi_thread")]
async fn queues_bytes_are_counted_when_queued_and_released_when_taken() {
    let mut rig = rig(1).await;
    let size = 1000;
    for n in 0..10 {
        rig.script.send(evt(0, "layout", &payload_of(n, size)));
    }
    let each = wrapped_len("layout", size);
    wait_until("ten queued", || rig.env.supervisor.account_stats(one()).queued_bytes == 10 * each).await;
    for taken in 1..=10 {
        rig.clients[0].next_message(PATIENCE).await.expect("a message");
        assert_eq!(rig.env.supervisor.account_stats(one()).queued_bytes, (10 - taken) * each);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn queues_a_dropped_receiver_frees_the_socket_and_its_queue() {
    let mut rig = rig(2).await;
    let Client { handle, rx, .. } = rig.clients.remove(0);
    let gone = handle.id();
    for n in 0..10 {
        rig.script.send(evt(0, "layout", &payload_of(n, 500)));
    }
    // Both sockets have all ten events before one of them goes.
    wait_until("queued", || rig.env.supervisor.account_stats(one()).queued_bytes == 20 * wrapped_len("layout", 500)).await;
    drop(rx);
    wait_until("the socket to leave", || rig.env.supervisor.account_stats(one()).sockets == 1).await;
    rig.script.wait_for("Detach", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Detach { socket }) if *socket == gone));
    assert_eq!(handle.submit(1, "get_layout", "{}"), Err(SubmitError::Closed), "a socket that left cannot submit");
    // What is left in the account is the other socket's queue only.
    let others = rig.env.supervisor.account_stats(one()).queued_bytes;
    assert_eq!(others, 10 * wrapped_len("layout", 500));
}

// ---- replay -------------------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn replay_attach_is_the_first_control_after_ready_and_follows_the_frames_for_a_later_socket() {
    let mut rig = rig(1).await;
    let a = rig.clients[0].id();
    rig.clients[0].handle.submit(1, "get_layout", "{}").expect("submit");
    let b = rig.env.client(one()).await;
    let b_id = b.id();
    rig.script.wait_for("Attach of the second", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Attach { socket }) if *socket == b_id));
    let kinds: Vec<String> = rig
        .script
        .seen()
        .iter()
        .map(|f| match f {
            Frame::Ctl(Ctl::Init { .. }) => "init".to_owned(),
            Frame::Ctl(Ctl::Attach { socket }) => format!("attach {socket}"),
            Frame::Cmd(c) => format!("cmd {} {}", c.socket, c.request),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(kinds, vec!["init".to_owned(), format!("attach {a}"), format!("cmd {a} 1"), format!("attach {b_id}")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn replay_events_addressed_to_the_new_socket_reach_it_alone() {
    let mut rig = rig(1).await;
    let mut b = rig.env.client(one()).await;
    let b_id = b.id();
    rig.script.wait_for("Attach", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Attach { socket }) if *socket == b_id));
    for pane in 1..=3 {
        rig.script.send(evt(b_id, "title", &format!(r#"{{"pane":{pane},"title":"t{pane}"}}"#)));
        rig.script.send(evt(b_id, "cwd", &format!(r#"{{"pane":{pane},"cwd":"/home/{pane}"}}"#)));
    }
    let mut names = Vec::new();
    for _ in 0..6 {
        let Some(Outbound::Text(text)) = b.next_message(PATIENCE).await else { panic!("a replay event") };
        let v: Value = serde_json::from_str(&text).expect("JSON");
        names.push(v["event"].as_str().expect("name").to_owned());
    }
    assert_eq!(names, ["title", "cwd", "title", "cwd", "title", "cwd"]);
    assert_eq!(rig.clients[0].next_message(Duration::from_millis(200)).await, None, "the first socket saw none of it");
}

#[tokio::test(flavor = "multi_thread")]
async fn replay_comes_before_the_later_events_for_everybody_and_after_none_of_the_earlier_ones() {
    let mut rig = rig(1).await;
    rig.script.send(evt(0, "layout", r#"{"n":1}"#));
    let first = rig.clients[0].next_message(PATIENCE).await.expect("the first event reaches the first socket");
    assert_eq!(first, Outbound::Text(r#"{"event":"layout","payload":{"n":1}}"#.into()));
    let mut b = rig.env.client(one()).await;
    let b_id = b.id();
    rig.script.wait_for("Attach", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Attach { socket }) if *socket == b_id));
    rig.script.send(evt(b_id, "title", r#"{"pane":1,"title":"replayed"}"#));
    rig.script.send(evt(0, "layout", r#"{"n":2}"#));
    let seen: Vec<String> = {
        let mut out = Vec::new();
        for _ in 0..2 {
            let Some(Outbound::Text(text)) = b.next_message(PATIENCE).await else { panic!("an event") };
            out.push(text);
        }
        out
    };
    assert_eq!(
        seen,
        vec![
            r#"{"event":"title","payload":{"pane":1,"title":"replayed"}}"#.to_owned(),
            r#"{"event":"layout","payload":{"n":2}}"#.to_owned()
        ],
        "the replay first, then the later event, and not the earlier one"
    );
    assert_eq!(b.next_message(Duration::from_millis(200)).await, None);
    let second = rig.clients[0].next_message(PATIENCE).await;
    assert_eq!(second, Some(Outbound::Text(r#"{"event":"layout","payload":{"n":2}}"#.into())), "the first socket sees n=2 too");
}

// ---- the owner of a pane's size ---------------------------------------------------------------------------------------

/// What the script has seen of the commands of the size rule, as (socket, request is synthetic, command, pane, cols, rows).
fn size_cmds(script: &ScriptHandle) -> Vec<(u32, bool, String, u64, u64, u64)> {
    cmds(script)
        .into_iter()
        .map(|(socket, request, name, args)| {
            (
                socket,
                request >= SYNTHETIC_REQUEST_BASE,
                name,
                args["pane"].as_u64().unwrap_or(0),
                args["cols"].as_u64().unwrap_or(0),
                args["rows"].as_u64().unwrap_or(0),
            )
        })
        .collect()
}

async fn start_pane_by(rig: &mut Rig, client: usize, pane: u64) {
    let request = 9000 + pane;
    rig.clients[client].handle.submit(request, "start_pane", &resize_args(pane, 80, 24)).expect("submit");
    rig.script.wait_for("start_pane", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == request));
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_a_resize_from_the_owner_reaches_the_worker_and_one_from_another_socket_is_answered_null() {
    let mut rig = rig(2).await;
    let (a, b) = (rig.clients[0].id(), rig.clients[1].id());
    start_pane_by(&mut rig, 0, 5).await;
    rig.clients[0].handle.submit(1, "resize", &resize_args(5, 100, 30)).expect("a resizes");
    rig.clients[1].handle.submit(2, "resize", &resize_args(5, 90, 20)).expect("b resizes");
    // B's resize is answered at once with null and never reaches the worker.
    assert_eq!(rig.clients[1].wait_reply(2).await, Reply::Ok(Value::Null));
    rig.script.wait_for("a's resize", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 1));
    rig.script.settle(Duration::from_millis(150));
    assert_eq!(
        size_cmds(&rig.script),
        vec![(a, false, "start_pane".to_owned(), 5, 80, 24), (a, false, "resize".to_owned(), 5, 100, 30)],
        "the worker saw start_pane and a's resize, and nothing from b ({b})"
    );
    println!("owner frames the worker saw: {:?}", size_cmds(&rig.script));
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_input_from_another_socket_moves_the_pane_and_sends_its_remembered_size_first() {
    let mut rig = rig(2).await;
    let (a, b) = (rig.clients[0].id(), rig.clients[1].id());
    start_pane_by(&mut rig, 0, 5).await;
    rig.clients[1].handle.submit(2, "resize", &resize_args(5, 90, 20)).expect("b resizes");
    assert_eq!(rig.clients[1].wait_reply(2).await, Reply::Ok(Value::Null));
    // B types: the supervisor makes B's size the pane's size, then the key follows.
    rig.clients[1].handle.submit(3, "key", &key_args(5)).expect("b types");
    rig.script.wait_for("b's key", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 3));
    let seen = cmds(&rig.script);
    let tail: Vec<(u32, bool, &str)> = seen
        .iter()
        .skip(1)
        .map(|(socket, request, name, _)| (*socket, *request >= SYNTHETIC_REQUEST_BASE, name.as_str()))
        .collect();
    assert_eq!(tail, vec![(b, true, "resize"), (b, false, "key")], "the synthetic resize comes before the key");
    let (_, _, _, args) = &seen[1];
    assert_eq!((args["pane"].as_u64(), args["cols"].as_u64(), args["rows"].as_u64()), (Some(5), Some(90), Some(20)));
    // A is no longer the owner: its resize is the one that is answered null now, and B's goes through.
    rig.clients[0].handle.submit(4, "resize", &resize_args(5, 111, 41)).expect("a resizes");
    assert_eq!(rig.clients[0].wait_reply(4).await, Reply::Ok(Value::Null));
    rig.clients[1].handle.submit(5, "resize", &resize_args(5, 91, 21)).expect("b resizes");
    rig.script.wait_for("b's resize", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 5));
    rig.script.settle(Duration::from_millis(100));
    let resizes: Vec<(u32, u64)> =
        size_cmds(&rig.script).into_iter().filter(|c| c.2 == "resize" && !c.1).map(|c| (c.0, c.4)).collect();
    assert_eq!(resizes, vec![(b, 91)], "only b's own resize went through; a's did not ({a})");
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_the_answer_to_the_supervisors_own_resize_is_dropped_by_its_request_number() {
    let mut rig = rig(2).await;
    let b = rig.clients[1].id();
    start_pane_by(&mut rig, 0, 5).await;
    rig.clients[1].handle.submit(2, "resize", &resize_args(5, 90, 20)).expect("b resizes");
    assert_eq!(rig.clients[1].wait_reply(2).await, Reply::Ok(Value::Null));
    rig.clients[1].handle.submit(3, "key", &key_args(5)).expect("b types");
    rig.script.wait_for("b's key", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 3));
    let synthetic = rig.script.cmds().into_iter().find(|c| c.request >= SYNTHETIC_REQUEST_BASE).expect("a synthetic resize");
    assert_eq!(synthetic.socket, b);
    let before = rig.env.supervisor.stats();
    rig.script.send(res_ok(synthetic.socket, synthetic.request, "null"));
    rig.script.send(res_ok(b, 3, "null"));
    // The answer to the key arrives; the answer to the synthetic resize does not.
    assert_eq!(rig.clients[1].next_message(PATIENCE).await, Some(Outbound::Text(r#"{"id":3,"ok":null}"#.into())));
    assert_eq!(rig.clients[1].next_message(Duration::from_millis(200)).await, None);
    let after = rig.env.supervisor.stats();
    assert_eq!(after.dropped_synthetic, before.dropped_synthetic + 1);
    assert_eq!(after.dropped_unknown_socket, before.dropped_unknown_socket, "it is not counted as a socket that left");
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_text_paste_send_edit_and_mouse_each_move_the_owner_and_wheel_and_scroll_do_not() {
    let mut rig = rig(2).await;
    let b = rig.clients[1].id();
    let inputs: [(&str, String, bool); 7] = [
        ("text", r#"{"pane":P,"text":"x"}"#.to_owned(), true),
        ("paste", r#"{"pane":P,"text":"x","allow_unsafe":false}"#.to_owned(), true),
        ("send_edit", r#"{"pane":P,"action":"delete_word"}"#.to_owned(), true),
        ("mouse", r#"{"pane":P,"action":"press","button":"left","x":1.0,"y":2.0,"mods":0}"#.to_owned(), true),
        ("key", key_args(0).replace("\"pane\":0", "\"pane\":P"), true),
        ("wheel", r#"{"pane":P,"rows":-1,"x":1.0,"y":2.0,"mods":0}"#.to_owned(), false),
        ("scroll", r#"{"pane":P,"rows":-1}"#.to_owned(), false),
    ];
    for (i, (name, template, moves)) in inputs.iter().enumerate() {
        let pane = 10 + i as u64;
        start_pane_by(&mut rig, 0, pane).await;
        let request = 100 + i as u64 * 10;
        rig.clients[1].handle.submit(request, "resize", &resize_args(pane, 70 + i as u32, 20)).expect("b resizes");
        assert_eq!(rig.clients[1].wait_reply(request).await, Reply::Ok(Value::Null), "{name}");
        rig.clients[1].handle.submit(request + 1, name, &template.replace('P', &pane.to_string())).expect("b sends input");
        rig.script.wait_for(name, PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == request + 1));
        let synthetic: Vec<_> = size_cmds(&rig.script)
            .into_iter()
            .filter(|c| c.1 && c.3 == pane)
            .collect();
        if *moves {
            assert_eq!(synthetic, vec![(b, true, "resize".to_owned(), pane, 70 + i as u64, 20)], "{name} moves the owner");
        } else {
            assert!(synthetic.is_empty(), "{name} does not move the owner: {synthetic:?}");
            // B's next resize is still answered null: A still owns the pane.
            rig.clients[1].handle.submit(request + 2, "resize", &resize_args(pane, 1, 1)).expect("b resizes");
            assert_eq!(rig.clients[1].wait_reply(request + 2).await, Reply::Ok(Value::Null), "{name}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_when_the_owner_leaves_the_socket_with_the_latest_remembered_size_takes_over() {
    let mut rig = rig(3).await;
    let c = rig.clients[2].id();
    start_pane_by(&mut rig, 0, 5).await;
    rig.clients[1].handle.submit(1, "resize", &resize_args(5, 60, 10)).expect("b resizes");
    rig.clients[2].handle.submit(2, "resize", &resize_args(5, 70, 11)).expect("c resizes");
    assert_eq!(rig.clients[1].wait_reply(1).await, Reply::Ok(Value::Null));
    assert_eq!(rig.clients[2].wait_reply(2).await, Reply::Ok(Value::Null));
    let a = rig.clients.remove(0);
    drop(a);
    // C's size was remembered last, so C takes over and its size is applied.
    rig.script.wait_for("the takeover", PATIENCE, |f| matches!(f, Frame::Cmd(cmd) if cmd.request >= SYNTHETIC_REQUEST_BASE));
    let synthetic: Vec<_> = size_cmds(&rig.script).into_iter().filter(|x| x.1).collect();
    assert_eq!(synthetic, vec![(c, true, "resize".to_owned(), 5, 70, 11)]);
    // From now on C's resize goes through and B's does not.
    rig.clients[1].handle.submit(3, "resize", &resize_args(5, 71, 12)).expect("c resizes");
    rig.clients[0].handle.submit(4, "resize", &resize_args(5, 61, 11)).expect("b resizes");
    assert_eq!(rig.clients[0].wait_reply(4).await, Reply::Ok(Value::Null));
    rig.script.wait_for("c's resize", PATIENCE, |f| matches!(f, Frame::Cmd(cmd) if cmd.request == 3));
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_a_resize_for_a_pane_with_no_owner_claims_it() {
    let mut rig = rig(2).await;
    let b = rig.clients[1].id();
    rig.clients[1].handle.submit(1, "resize", &resize_args(9, 50, 15)).expect("b resizes");
    rig.script.wait_for("b's resize", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 1));
    rig.clients[0].handle.submit(2, "resize", &resize_args(9, 80, 24)).expect("a resizes");
    assert_eq!(rig.clients[0].wait_reply(2).await, Reply::Ok(Value::Null), "b claimed the pane");
    let seen = size_cmds(&rig.script);
    assert_eq!(seen, vec![(b, false, "resize".to_owned(), 9, 50, 15)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_a_second_start_of_a_pane_moves_it_and_applies_the_size_of_the_new_owner() {
    let mut rig = rig(2).await;
    let b = rig.clients[1].id();
    start_pane_by(&mut rig, 0, 7).await;
    rig.clients[1].handle.submit(2, "start_pane", &resize_args(7, 100, 30)).expect("b starts the pane");
    rig.script.wait_for("b's start", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 2));
    rig.script.settle(Duration::from_millis(150));
    let tail: Vec<_> = size_cmds(&rig.script).into_iter().skip(1).collect();
    assert_eq!(
        tail,
        vec![(b, false, "start_pane".to_owned(), 7, 100, 30), (b, true, "resize".to_owned(), 7, 100, 30)],
        "the start goes through and then the size of the new owner is applied"
    );
    rig.clients[0].handle.submit(3, "resize", &resize_args(7, 1, 1)).expect("a resizes");
    assert_eq!(rig.clients[0].wait_reply(3).await, Reply::Ok(Value::Null));
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_the_remembered_sizes_are_bounded_and_the_oldest_is_forgotten_first() {
    let mut rig = rig(2).await;
    let b = rig.clients[1].id();
    let panes = REMEMBERED_SIZES as u64 + 88;
    for pane in 1..=panes {
        rig.clients[0].handle.submit(pane, "start_pane", &resize_args(pane, 80, 24)).expect("a starts");
    }
    for pane in 1..=panes {
        let request = 10_000 + pane;
        rig.clients[1].handle.submit(request, "resize", &resize_args(pane, 60, 20)).expect("b resizes");
        assert_eq!(rig.clients[1].wait_reply(request).await, Reply::Ok(Value::Null));
    }
    let stats = rig.env.supervisor.account_stats(one());
    assert_eq!(stats.remembered_sizes, REMEMBERED_SIZES, "the table does not grow past its bound");
    assert_eq!(stats.owned_panes as u64, panes);
    // The oldest remembered size is gone: B taking pane 1 sends no resize; B taking the last pane sends one.
    rig.clients[1].handle.submit(20_001, "key", &key_args(1)).expect("b types in pane 1");
    rig.clients[1].handle.submit(20_002, "key", &key_args(panes)).expect("b types in the last pane");
    rig.script.wait_for("the last key", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 20_002));
    let synthetic: Vec<_> = size_cmds(&rig.script).into_iter().filter(|c| c.1).collect();
    assert_eq!(synthetic, vec![(b, true, "resize".to_owned(), panes, 60, 20)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_arguments_that_cannot_be_read_are_forwarded_unchanged_and_move_nothing() {
    let mut rig = rig(2).await;
    start_pane_by(&mut rig, 0, 5).await;
    let odd: [(&str, &str); 6] = [
        ("resize", "not json"),
        ("resize", "{}"),
        ("resize", r#"{"pane":5,"cols":"80","rows":24}"#),
        ("resize", r#"{"pane":5,"rows":24}"#),
        ("key", r#"{"pane":"five"}"#),
        ("text", r#"{"text":"x"}"#),
    ];
    for (i, (name, args)) in odd.iter().enumerate() {
        rig.clients[1].handle.submit(i as u64 + 1, name, args).expect("b submits");
    }
    rig.script.wait_for("the last", PATIENCE, |f| matches!(f, Frame::Cmd(c) if c.request == 6));
    let forwarded: Vec<(u64, String)> = rig
        .script
        .cmds()
        .into_iter()
        .filter(|c| c.request <= 6)
        .map(|c| (c.request, c.json))
        .collect();
    assert_eq!(forwarded.len(), 6, "all six went to the worker");
    assert!(forwarded[2].1.ends_with(r#""args":{"pane":5,"cols":"80","rows":24}}"#), "{:?}", forwarded[2]);
    // Nobody moved: no synthetic resize, A still owns pane 5 and B's resize is still answered null.
    assert!(size_cmds(&rig.script).iter().all(|c| !c.1));
    rig.clients[1].handle.submit(7, "resize", &resize_args(5, 90, 20)).expect("b resizes");
    assert_eq!(rig.clients[1].wait_reply(7).await, Reply::Ok(Value::Null));
}

// ---- several sockets ------------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn several_the_ninth_attach_is_refused_before_anything_is_queued() {
    let mut rig = rig(8).await;
    assert_eq!(rig.env.supervisor.account_stats(one()).sockets, 8);
    rig.script.settle(Duration::from_millis(100));
    let frames_before = rig.script.seen().len();
    let refused = rig.env.supervisor.attach(one()).await;
    assert!(matches!(refused, Err(AttachError::TooManySockets)), "{:?}", refused.map(|_| ()));
    assert_eq!(AttachError::TooManySockets.to_string(), "too many connections");
    rig.script.settle(Duration::from_millis(200));
    assert_eq!(rig.script.seen().len(), frames_before, "nothing was sent to the worker for the ninth socket");
    assert_eq!(rig.env.supervisor.account_stats(one()).sockets, 8, "the eight others are unchanged");
    // The eight keep working.
    for (i, client) in rig.clients.iter_mut().enumerate() {
        client.handle.submit(i as u64 + 1, "get_layout", "{}").expect("an old socket still submits");
    }
    // After one leaves a new one is accepted.
    drop(rig.clients.remove(0));
    wait_until("a free place", || rig.env.supervisor.account_stats(one()).sockets == 7).await;
    assert!(rig.env.supervisor.attach(one()).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn several_closing_a_handle_sends_detach_once() {
    let mut rig = rig(2).await;
    let Client { handle, rx, .. } = rig.clients.remove(1);
    let id = handle.id();
    handle.close();
    wait_until("the detach", || rig.env.supervisor.account_stats(one()).sockets == 1).await;
    drop(rx);
    rig.script.wait_for("Detach", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Detach { socket }) if *socket == id));
    rig.script.settle(Duration::from_millis(200));
    let detaches = rig.script.ctls().iter().filter(|c| matches!(c, Ctl::Detach { socket } if *socket == id)).count();
    assert_eq!(detaches, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn several_eight_sockets_read_2000_events_in_order_with_random_delays() {
    let rig = rig(8).await;
    let Rig { env, script, clients } = rig;
    let mut readers = Vec::new();
    for (index, mut client) in clients.into_iter().enumerate() {
        readers.push(tokio::spawn(async move {
            let mut state = 0x9E37_79B9_7F4A_7C15u64 ^ (index as u64 + 1);
            let mut seen = Vec::new();
            while seen.len() < 2000 {
                // A small xorshift: about one message in four waits a little.
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                if state.is_multiple_of(4) {
                    tokio::time::sleep(Duration::from_micros(state % 2000)).await;
                }
                match client.next_message(PATIENCE).await {
                    Some(Outbound::Text(text)) => seen.push(text),
                    other => panic!("socket {index} got {other:?} after {} messages", seen.len()),
                }
            }
            seen
        }));
    }
    for n in 0..2000 {
        let name = if n % 10 == 0 { "layout" } else { "frame" };
        script.send(evt(0, name, &payload_of(n, 700)));
        if n % 100 == 0 {
            tokio::task::yield_now().await;
        }
    }
    for (index, reader) in readers.into_iter().enumerate() {
        let seen = reader.await.expect("the reader task");
        let numbers: Vec<usize> = seen.iter().map(|t| number_of(t)).collect();
        assert!(numbers.windows(2).all(|w| w[0] < w[1]), "socket {index} saw the events out of order");
        // Any gap is a frame event.
        let missing: Vec<usize> = (0..2000).filter(|n| !numbers.contains(n)).collect();
        assert!(missing.iter().all(|n| n % 10 != 0), "socket {index} lost a layout event");
    }
    assert_eq!(env.supervisor.stats().overflow_closes, 0);
}

// ---- the idle rule ------------------------------------------------------------------------------------------------------

const IDLE: i64 = 86_400;

/// Settings whose waits are short, so that a worker that does not answer costs a fraction of a second.
fn quick_settings() -> SupervisorSettings {
    SupervisorSettings {
        shutdown_timeout: Duration::from_millis(300),
        control_timeout: Duration::from_millis(300),
        wipe_timeout: Duration::from_millis(600),
        ..SupervisorSettings::default()
    }
}

/// Runs `sweep` on a task of its own, so that the test thread can play the worker meanwhile.
fn sweeping(supervisor: &Supervisor) -> tokio::task::JoinHandle<usize> {
    let supervisor = supervisor.clone();
    tokio::spawn(async move { supervisor.sweep().await })
}

#[test]
fn idle_the_rule_is_a_pure_function_with_the_boundary_at_the_timeout() {
    let timeout = Duration::from_secs(86_400);
    let table = [
        (0i64, 86_399i64, false, "one second before"),
        (0, 86_400, true, "at the limit"),
        (0, 86_401, true, "one second after"),
        (1_000, 1_000, false, "no time passed"),
        (1_000, 999, false, "a clock that went back"),
        (-5, 86_395, true, "times before the epoch"),
    ];
    for (since, now, expected, what) in table {
        assert_eq!(idle::expired(since, now, timeout), expected, "{what}");
    }
    assert!(idle::expired(0, 1, Duration::ZERO), "a timeout of zero ends at once");
    assert!(!idle::expired(i64::MAX - 1, i64::MIN, timeout), "no overflow");
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_a_worker_ends_one_second_after_the_boundary_and_a_clean_close_needs_no_kill() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    drop(client);
    wait_until("the socket to leave", || env.supervisor.account_stats(one()).sockets == 0).await;
    env.clock.advance(IDLE - 1);
    assert_eq!(env.supervisor.sweep().await, 0, "86,399 seconds do not end the worker");
    assert!(env.supervisor.account_stats(one()).worker_running);
    env.clock.advance(1);
    let sweep = sweeping(&env.supervisor);
    script.wait_for("Shutdown", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Shutdown)));
    script.close();
    assert_eq!(sweep.await.expect("joined"), 1, "86,400 seconds end it");
    assert!(!env.supervisor.account_stats(one()).worker_running);
    assert!(env.launcher.kills().is_empty(), "a worker that closed its link in time is not killed");
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_a_worker_that_was_ensured_with_no_socket_starts_its_idle_time_at_ready() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    env.supervisor.ensure(one()).await.expect("a worker");
    let mut script = env.launcher.script(PATIENCE);
    assert!(env.supervisor.account_stats(one()).worker_running);
    env.clock.advance(IDLE - 1);
    assert_eq!(env.supervisor.sweep().await, 0);
    env.clock.advance(1);
    let sweep = sweeping(&env.supervisor);
    script.wait_for("Shutdown", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Shutdown)));
    script.close();
    assert_eq!(sweep.await.expect("joined"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_an_attach_at_the_last_second_resets_the_time_and_a_detach_starts_a_new_period() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let first = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    drop(first);
    wait_until("the socket to leave", || env.supervisor.account_stats(one()).sockets == 0).await;
    env.clock.advance(IDLE - 1);
    let second = env.client(one()).await;
    env.clock.advance(IDLE * 2);
    assert_eq!(env.supervisor.sweep().await, 0, "a worker with a socket is never idle");
    drop(second);
    wait_until("the socket to leave", || env.supervisor.account_stats(one()).sockets == 0).await;
    env.clock.advance(IDLE - 1);
    assert_eq!(env.supervisor.sweep().await, 0, "the period starts again at the second detach");
    env.clock.advance(1);
    let sweep = sweeping(&env.supervisor);
    script.wait_for("Shutdown", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Shutdown)));
    script.close();
    assert_eq!(sweep.await.expect("joined"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_two_accounts_with_different_last_socket_times_are_swept_independently() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let a = env.client(account(1, 20001)).await;
    let mut script_a = env.launcher.script(PATIENCE);
    drop(a);
    wait_until("a to leave", || env.supervisor.account_stats(account(1, 20001)).sockets == 0).await;
    env.clock.advance(1000);
    let b = env.client(account(2, 20002)).await;
    let mut script_b = env.launcher.script(PATIENCE);
    drop(b);
    wait_until("b to leave", || env.supervisor.account_stats(account(2, 20002)).sockets == 0).await;
    env.clock.advance(IDLE - 1000);
    let sweep = sweeping(&env.supervisor);
    script_a.wait_for("Shutdown for a", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Shutdown)));
    script_a.close();
    assert_eq!(sweep.await.expect("joined"), 1, "only a is at the limit");
    assert!(env.supervisor.account_stats(account(2, 20002)).worker_running, "b has 1,000 seconds left");
    assert!(!script_b.ctls().contains(&Ctl::Shutdown));
    env.clock.advance(1000);
    let sweep = sweeping(&env.supervisor);
    script_b.wait_for("Shutdown for b", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Shutdown)));
    script_b.close();
    assert_eq!(sweep.await.expect("joined"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_sweep_does_nothing_for_an_account_whose_worker_ended_already() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let client = env.client(one()).await;
    let script = env.launcher.script(PATIENCE);
    drop(client);
    wait_until("the socket to leave", || env.supervisor.account_stats(one()).sockets == 0).await;
    script.close();
    wait_until("the worker to end", || !env.supervisor.account_stats(one()).worker_running).await;
    env.clock.advance(IDLE * 3);
    assert_eq!(env.supervisor.sweep().await, 0);
    assert_eq!(env.launcher.launches(), 1, "nothing started again");
    assert!(env.launcher.kills().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_a_worker_that_does_not_close_is_killed_by_uid_after_the_bound() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    drop(client);
    wait_until("the socket to leave", || env.supervisor.account_stats(one()).sockets == 0).await;
    env.clock.advance(IDLE);
    let started = Instant::now();
    assert_eq!(env.supervisor.sweep().await, 1);
    assert!(started.elapsed() >= Duration::from_millis(250), "the supervisor waited for the bound: {:?}", started.elapsed());
    script.wait_for("Shutdown", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Shutdown)));
    assert_eq!(env.launcher.kills(), vec![ONE], "the uid of the account, once");
    assert!(!env.supervisor.account_stats(one()).worker_running);
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_the_sweeper_task_ends_idle_workers_by_itself_and_stops_at_shutdown() {
    let settings = SupervisorSettings { sweep_interval: Duration::from_millis(40), ..quick_settings() };
    let env = ScriptEnv::start_with(settings).await;
    let sweeper = env.supervisor.start_sweeper();
    let client = env.client(one()).await;
    let _script = env.launcher.script(PATIENCE);
    drop(client);
    wait_until("the socket to leave", || env.supervisor.account_stats(one()).sockets == 0).await;
    env.clock.advance(IDLE);
    wait_until("the sweeper to end the worker", || !env.supervisor.account_stats(one()).worker_running).await;
    env.supervisor.shutdown().await;
    tokio::time::timeout(PATIENCE, sweeper).await.expect("the sweeper stops with the shutdown").expect("joined");
}

// ---- limits -------------------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn limits_eight_attaches_at_once_start_one_worker_and_all_get_sockets() {
    let env = ScriptEnv::start().await;
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let supervisor = env.supervisor.clone();
            tokio::spawn(async move { supervisor.attach(one()).await })
        })
        .collect();
    let mut sockets = Vec::new();
    for task in tasks {
        sockets.push(task.await.expect("joined").expect("every attach succeeds"));
    }
    assert_eq!(env.launcher.launches(), 1, "one worker for eight attaches");
    assert_eq!(env.supervisor.account_stats(one()).sockets, 8);
    let ids: std::collections::BTreeSet<u32> = sockets.iter().map(|(handle, _)| handle.id()).collect();
    assert_eq!(ids.len(), 8, "eight different socket numbers");
}

#[tokio::test(flavor = "multi_thread")]
async fn limits_after_one_socket_leaves_a_ninth_is_accepted_and_the_others_keep_working() {
    let mut rig = rig(8).await;
    assert_eq!(rig.env.supervisor.attach(one()).await.err(), Some(AttachError::TooManySockets));
    assert_eq!(AttachError::TooManySockets.to_string(), "too many connections");
    let leaving = rig.clients.remove(3);
    drop(leaving);
    wait_until("the socket to leave", || rig.env.supervisor.account_stats(one()).sockets == 7).await;
    let again = rig.env.client(one()).await;
    assert_eq!(rig.env.supervisor.account_stats(one()).sockets, 8);
    rig.clients.push(again);
    for client in &rig.clients {
        client.handle.submit(5, "get_layout", "{}").expect("a socket that stayed still works");
    }
}

#[cfg(feature = "in-process-workers")]
#[tokio::test(flavor = "multi_thread")]
async fn limits_with_a_pane_cap_of_three_the_fourth_pane_is_refused_with_the_cores_sentence() {
    let settings = SupervisorSettings { max_panes: 3, ..SupervisorSettings::default() };
    let env = SupEnv::start_with(sup_env::SupOptions { settings: Some(settings), ..Default::default() }).await;
    let mut client = env.client(env.account(1, 20001)).await;
    client.ok("split", r#"{"column":false}"#).await;
    client.ok("split", r#"{"column":true}"#).await;
    let refused = client.call("split", r#"{"column":false}"#).await;
    let Reply::Err(text) = refused else { panic!("the fourth pane is refused: {refused:?}") };
    assert!(text.to_string().contains("this server allows 3 panes per person; close one to open another"), "{text}");
    let layout = client.ok("get_layout", "{}").await;
    assert_eq!(layout["panes"].as_array().expect("panes").len(), 3, "the layout still has three panes");
    env.supervisor.shutdown().await;
}

// ---- the account observer -----------------------------------------------------------------------------------------------

/// Three accounts in a real accounts service on a scratch store: an administrator and two members.
struct People {
    _scratch: scratch::Scratch,
    accounts: Accounts,
    root: Account,
    first: Account,
    second: Account,
}

fn enrolled(_: &Tx<'_>, _: &Account) -> Result<(), StoreError> {
    Ok(())
}

fn people(observer: Arc<dyn AccountObserver>) -> People {
    let scratch = scratch::Scratch::new("sup-people");
    let clock = Arc::new(ManualClock::new(1_772_353_800));
    let store = Arc::new(Store::open(scratch.path()).expect("the store"));
    let audit = Arc::new(Audit::open(scratch.path(), clock.clone()).expect("the audit log"));
    let accounts = Accounts::new(store, clock, audit, 20000..=29999).with_observer(observer);
    let issued = accounts.bootstrap_issue().expect("a bootstrap token");
    let root = accounts
        .redeem_bootstrap(issued.token.expose(), &NewAccount { username: "root", display_name: "Root", handle: None }, None, enrolled)
        .expect("the first administrator");
    let member = |name: &str| {
        let invite = accounts.invite_create(root.id, None, None, Role::Member).expect("an invitation");
        accounts
            .redeem_invite(invite.token.expose(), &NewAccount { username: name, display_name: name, handle: None }, None, enrolled)
            .expect("a member")
    };
    let first = member("bob");
    let second = member("carol");
    People { _scratch: scratch, accounts, root, first, second }
}

fn key_of(account: &Account) -> AccountKey {
    AccountKey { id: account.id, uid: account.uid }
}

#[tokio::test(flavor = "multi_thread")]
async fn observer_disable_closes_the_sockets_with_4401_ends_the_worker_and_leaves_the_other_person_alone() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let people = people(Arc::new(env.supervisor.clone()));
    let (bob, carol) = (key_of(&people.first), key_of(&people.second));
    let mut bob_a = env.client(bob).await;
    let mut bob_b = env.client(bob).await;
    let mut script_bob = env.launcher.script(PATIENCE);
    let mut carol_a = env.client(carol).await;
    let script_carol = env.launcher.script(PATIENCE);

    people.accounts.disable(people.root.id, None, people.first.id).expect("disable");
    assert_eq!(bob_a.close_code(PATIENCE).await, Some(4401));
    assert_eq!(bob_b.close_code(PATIENCE).await, Some(4401));
    script_bob.wait_for("Shutdown", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Shutdown)));
    wait_until("kill_uid after the bound", || env.launcher.kills() == vec![bob.uid]).await;
    assert!(!env.supervisor.account_stats(bob).worker_running);

    assert!(env.supervisor.account_stats(carol).worker_running, "the other account keeps its worker");
    assert_eq!(env.supervisor.account_stats(carol).sockets, 1);
    assert!(carol_a.next_message(Duration::from_millis(100)).await.is_none(), "and its socket hears nothing");
    assert!(!script_carol.ctls().contains(&Ctl::Shutdown));
    assert_eq!(env.launcher.kills(), vec![bob.uid], "no other uid was killed");
}

#[cfg(feature = "in-process-workers")]
#[tokio::test(flavor = "multi_thread")]
async fn observer_delete_does_the_same_and_a_real_worker_leaves_its_home_where_it_is() {
    let env = SupEnv::start_with(sup_env::SupOptions { settings: Some(quick_settings()), ..Default::default() }).await;
    let people = people(Arc::new(env.supervisor.clone()));
    let (bob, carol) = (key_of(&people.first), key_of(&people.second));
    let mut bob_client = env.client(bob).await;
    let mut carol_client = env.client(carol).await;
    let home = env.launcher.home(bob.uid);
    std::fs::write(home.join("keepsake.txt"), b"still here").expect("a file in the home");

    people.accounts.delete(people.root.id, None, people.first.id).expect("delete");
    assert_eq!(bob_client.close_code(PATIENCE).await, Some(4401));
    wait_until("the worker to end", || !env.supervisor.account_stats(bob).worker_running).await;
    wait_until("kill_uid", || env.launcher.kills().contains(&bob.uid)).await;
    assert_eq!(std::fs::read(home.join("keepsake.txt")).expect("the home was not touched"), b"still here");
    assert!(env.supervisor.account_stats(carol).worker_running);
    assert!(matches!(carol_client.call("get_layout", "{}").await, Reply::Ok(_)), "the other person's worker answers");
    assert!(!env.launcher.kills().contains(&carol.uid));
    env.supervisor.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn observer_disable_without_a_worker_starts_nothing_and_still_kills_the_user_id() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let people = people(Arc::new(env.supervisor.clone()));
    // Carol has no worker: a program she detached from a pane may still run under her user id.
    people.accounts.disable(people.root.id, None, people.second.id).expect("disable");
    wait_until("kill_uid", || env.launcher.kills() == vec![people.second.uid]).await;
    people.accounts.enable(people.root.id, None, people.second.id).expect("enable");
    assert_eq!(env.launcher.launches(), 0, "nothing was started");
    assert_eq!(env.supervisor.stats().workers, 0);
    let _client = env.client(key_of(&people.second)).await;
    assert_eq!(env.launcher.launches(), 1, "she gets a worker when she signs in again");
}

#[tokio::test(flavor = "multi_thread")]
async fn observer_disable_after_the_worker_ended_still_kills_the_user_id() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let people = people(Arc::new(env.supervisor.clone()));
    let bob = key_of(&people.first);
    let _client = env.client(bob).await;
    env.launcher.script(PATIENCE).close();
    wait_until("the worker to be gone", || !env.supervisor.account_stats(bob).worker_running).await;
    assert!(env.launcher.kills().is_empty(), "a worker that ends by itself is not a reason to kill");
    people.accounts.disable(people.root.id, None, people.first.id).expect("disable");
    wait_until("kill_uid", || env.launcher.kills() == vec![bob.uid]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn observer_an_ended_account_gets_no_worker_until_it_is_enabled() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let people = people(Arc::new(env.supervisor.clone()));
    let bob = key_of(&people.first);
    people.accounts.disable(people.root.id, None, people.first.id).expect("disable");
    // An attach that was admitted just before the disable arrives just after it.
    let late = env.supervisor.attach(bob).await;
    assert!(matches!(late, Err(AttachError::Launch(_))), "no worker for a disabled account");
    assert_eq!(env.launcher.launches(), 0);
    people.accounts.enable(people.root.id, None, people.first.id).expect("enable");
    let _client = env.client(bob).await;
    assert_eq!(env.launcher.launches(), 1);
}

// ---- the wipes ------------------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn wipe_secrets_with_a_running_worker_sends_reset_secrets_and_answers_when_done_arrives() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let _client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    let wipe = tokio::spawn({
        let supervisor = env.supervisor.clone();
        async move { supervisor.wipe_secrets(one()).await }
    });
    let Frame::Ctl(Ctl::ResetSecrets { ctl }) = script.wait_for("ResetSecrets", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::ResetSecrets { .. })))
    else {
        unreachable!()
    };
    script.send(Frame::Note(Note::CtlDone { ctl, outcome: CtlOutcome::Done }));
    wipe.await.expect("joined").expect("the secrets are wiped");
    assert_eq!(env.launcher.launches(), 1, "the running worker did it");
}

#[tokio::test(flavor = "multi_thread")]
async fn wipe_secrets_with_a_running_worker_that_fails_is_an_error_with_a_sentence() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let _client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    let wipe = tokio::spawn({
        let supervisor = env.supervisor.clone();
        async move { supervisor.wipe_secrets(one()).await }
    });
    let Frame::Ctl(Ctl::ResetSecrets { ctl }) = script.wait_for("ResetSecrets", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::ResetSecrets { .. })))
    else {
        unreachable!()
    };
    script.send(Frame::Note(Note::CtlDone { ctl, outcome: CtlOutcome::Failed }));
    let error = wipe.await.expect("joined").expect_err("a failed wipe");
    assert_eq!(error.to_string(), "the secret store could not be removed");
}

#[tokio::test(flavor = "multi_thread")]
async fn wipe_without_a_worker_launches_in_wipe_mode_and_the_exit_status_decides() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    for (status, modes, ok) in [(0, WorkerMode::WipeSecrets, true), (1, WorkerMode::WipeSecrets, false), (0, WorkerMode::WipeHome, true), (7, WorkerMode::WipeHome, false)] {
        let key = account(1, ONE);
        let wipe = tokio::spawn({
            let supervisor = env.supervisor.clone();
            async move {
                match modes {
                    WorkerMode::WipeSecrets => supervisor.wipe_secrets(key).await,
                    _ => supervisor.wipe_home(key).await,
                }
            }
        });
        let script = env.launcher.script(PATIENCE);
        assert_eq!(script.mode, modes);
        assert_eq!(script.uid, ONE);
        script.exit(status);
        let result = wipe.await.expect("joined");
        assert_eq!(result.is_ok(), ok, "status {status}: {result:?}");
        if let Err(error) = result {
            assert!(error.to_string().contains("did not finish"), "{error}");
        }
    }
    assert_eq!(env.supervisor.stats().workers, 0, "a wipe worker is no serving worker");
}

#[cfg(feature = "in-process-workers")]
#[tokio::test(flavor = "multi_thread")]
async fn wipe_with_the_in_process_launcher_calls_the_workers_own_wipe_functions() {
    let env = SupEnv::start().await;
    let key = env.account(1, 20001);
    // A wipe of a home that has no worker: the launcher makes the home, the wipe empties it.
    env.supervisor.wipe_home(key).await.expect("a wipe of an empty home");
    let home = env.launcher.home(20001);
    std::fs::write(home.join("old.txt"), b"x").expect("a file");
    env.supervisor.wipe_home(key).await.expect("the home is emptied");
    assert!(!home.join("old.txt").exists(), "the file is gone");
    env.supervisor.wipe_secrets(key).await.expect("no store, nothing to remove");
    let requests = env.launcher.requests();
    assert_eq!(requests.iter().filter(|(_, mode)| *mode == WorkerMode::WipeHome).count(), 2);
    assert_eq!(requests.iter().filter(|(_, mode)| *mode == WorkerMode::WipeSecrets).count(), 1);
}

// ---- the shutdown -------------------------------------------------------------------------------------------------------

#[cfg(feature = "in-process-workers")]
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_closes_every_socket_with_1001_ends_every_worker_and_leaves_no_shell_running() {
    let env = SupEnv::start().await;
    let layout = [(1, 20001, 2usize), (2, 20002, 2), (3, 20003, 1)];
    let mut clients = Vec::new();
    for (id, uid, sockets) in layout {
        for n in 0..sockets {
            let mut client = env.client(env.account(id, uid)).await;
            if n == 0 {
                let view = client.ok("get_layout", "{}").await;
                let pane = focus(&view);
                client.ok("start_pane", &format!(r#"{{"pane":{pane},"cols":80,"rows":24,"cell_w":8,"cell_h":16}}"#)).await;
            }
            clients.push(client);
        }
    }
    wait_until("three shells", || env.shell_pids().len() >= 3).await;
    let pids = env.shell_pids();
    assert!(pids.iter().all(|pid| process_exists(*pid)), "the shells run before the shutdown");

    env.supervisor.shutdown().await;
    for client in &mut clients {
        let mut last = None;
        while let Some(message) = client.next_message(Duration::from_secs(3)).await {
            last = Some(message);
        }
        assert!(matches!(last, Some(Outbound::Close { code: 1001, .. })), "the last message is the close: {last:?}");
    }
    assert_eq!(env.supervisor.stats().workers, 0);
    wait_until("the shells to be gone", || pids.iter().all(|pid| !process_exists(*pid))).await;
    assert_eq!(env.supervisor.attach(env.account(1, 20001)).await.err(), Some(AttachError::ShuttingDown));
    let started = Instant::now();
    env.supervisor.shutdown().await;
    assert!(started.elapsed() < Duration::from_millis(500), "a second shutdown is a no-op");
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_kills_a_worker_that_never_closes_after_the_bound() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let mut client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    let started = Instant::now();
    env.supervisor.shutdown().await;
    assert!(started.elapsed() >= Duration::from_millis(250), "it waited for the bound: {:?}", started.elapsed());
    script.wait_for("Shutdown", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Shutdown)));
    assert_eq!(env.launcher.kills(), vec![ONE]);
    let mut last = None;
    while let Some(message) = client.next_message(Duration::from_millis(300)).await {
        last = Some(message);
    }
    assert!(matches!(last, Some(Outbound::Close { code: 1001, .. })), "{last:?}");
}

// ---- control frames -----------------------------------------------------------------------------------------------------

fn slot_id() -> [u8; SLOT_ID_BYTES] {
    [9; SLOT_ID_BYTES]
}

fn key(byte: u8) -> Key {
    Key::from_bytes(&[byte; 32])
}

#[tokio::test(flavor = "multi_thread")]
async fn control_the_six_worker_controls_reach_the_worker_with_a_number_and_return_its_answer() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let _client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    let controls = vec![
        Ctl::Unlock { ctl: 1, kind: SlotKind::Password, key: key(1) },
        Ctl::Lock { ctl: 1 },
        Ctl::ResetSecrets { ctl: 1 },
        Ctl::Provision { ctl: 1, slots: vec![SlotKey { kind: SlotKind::Password, id: slot_id(), key: key(2) }] },
        Ctl::SetSlot { ctl: 1, slot: SlotKey { kind: SlotKind::Recovery, id: slot_id(), key: key(3) }, opening: Some(OpeningKey { kind: SlotKind::Password, key: key(4) }) },
        Ctl::RemoveSlot { ctl: 1, kind: SlotKind::Recovery, id: slot_id() },
    ];
    let outcomes = [CtlOutcome::Done, CtlOutcome::Locked, CtlOutcome::Refused, CtlOutcome::Failed, CtlOutcome::Absent, CtlOutcome::Done];
    let mut seen_numbers = Vec::new();
    for (control, outcome) in controls.into_iter().zip(outcomes) {
        let name = format!("{control:?}");
        let call = tokio::spawn({
            let supervisor = env.supervisor.clone();
            async move { supervisor.ctl(one(), control).await }
        });
        let frame = script.wait_for(&name, PATIENCE, |f| matches!(f, Frame::Ctl(c) if !matches!(c, Ctl::Init { .. } | Ctl::Attach { .. }) && !seen_numbers_contains(&seen_numbers, c)));
        let Frame::Ctl(arrived) = frame else { unreachable!() };
        let number = ctl_number(&arrived).expect("a control with a number");
        assert_ne!(number, 1, "{name}: the supervisor chooses the number, not the caller");
        seen_numbers.push(number);
        script.send(Frame::Note(Note::CtlDone { ctl: number, outcome }));
        assert_eq!(call.await.expect("joined"), Ok(outcome), "{name}");
    }
    let distinct: std::collections::BTreeSet<u64> = seen_numbers.iter().copied().collect();
    assert_eq!(distinct.len(), 6, "every control has a number of its own");
}

fn ctl_number(control: &Ctl) -> Option<u64> {
    match control {
        Ctl::Unlock { ctl, .. }
        | Ctl::Lock { ctl }
        | Ctl::ResetSecrets { ctl }
        | Ctl::Provision { ctl, .. }
        | Ctl::SetSlot { ctl, .. }
        | Ctl::RemoveSlot { ctl, .. } => Some(*ctl),
        _ => None,
    }
}

fn seen_numbers_contains(seen: &[u64], control: &Ctl) -> bool {
    ctl_number(control).is_some_and(|n| seen.contains(&n))
}

#[tokio::test(flavor = "multi_thread")]
async fn control_the_four_frames_the_supervisor_owns_are_refused_with_a_sentence_and_nothing_is_sent() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let _client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    let settings = SupervisorSettings::default();
    for control in [
        Ctl::Init {
            version: 1,
            max_panes: 0,
            max_scrollback_lines: 0,
            max_image_mib: 64,
            sessions: SessionLimits::DEFAULT,
        },
        Ctl::Attach { socket: 99 },
        Ctl::Detach { socket: 1 },
        Ctl::Shutdown,
    ] {
        let name = format!("{control:?}");
        let error = env.supervisor.ctl(one(), control).await.expect_err("refused");
        assert!(matches!(error, CtlError::Refused(sentence) if !sentence.is_empty()), "{name}: {error:?}");
        assert!(!error.to_string().is_empty());
    }
    script.settle(Duration::from_millis(200));
    assert_eq!(
        script.ctls(),
        vec![expected_init(settings.max_panes, settings.max_scrollback_lines, settings.max_image_mib), Ctl::Attach { socket: 1 }],
        "only what the supervisor itself sent"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn control_a_control_that_gets_no_answer_times_out_and_the_worker_keeps_running() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let _client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    let started = Instant::now();
    let error = env.supervisor.ctl(one(), Ctl::Lock { ctl: 0 }).await.expect_err("no answer");
    assert_eq!(error, CtlError::Timeout);
    assert!(started.elapsed() >= Duration::from_millis(250) && started.elapsed() < Duration::from_secs(5));
    assert!(env.supervisor.account_stats(one()).worker_running, "a slow control does not end the worker");
    // The late answer finds nobody waiting: it is dropped and counted.
    let Frame::Ctl(Ctl::Lock { ctl }) = script.wait_for("Lock", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Lock { .. }))) else { unreachable!() };
    script.send(Frame::Note(Note::CtlDone { ctl, outcome: CtlOutcome::Done }));
    wait_until("the late answer to be counted", || env.supervisor.stats().dropped_ctl_done == 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn control_an_answer_with_a_number_nobody_waits_for_is_dropped_and_counted() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let _client = env.client(one()).await;
    let script = env.launcher.script(PATIENCE);
    script.send(Frame::Note(Note::CtlDone { ctl: 424_242, outcome: CtlOutcome::Done }));
    wait_until("the answer to be counted", || env.supervisor.stats().dropped_ctl_done == 1).await;
    assert!(env.supervisor.account_stats(one()).worker_running, "and the worker goes on");
}

#[tokio::test(flavor = "multi_thread")]
async fn control_lock_with_no_worker_is_done_without_starting_one() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    assert_eq!(env.supervisor.ctl(one(), Ctl::Lock { ctl: 0 }).await, Ok(CtlOutcome::Done));
    assert_eq!(env.launcher.launches(), 0);
    assert_eq!(env.supervisor.store_state(one()), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn control_the_store_state_notes_update_the_state_and_the_watch_channel() {
    let env = ScriptEnv::start_with(quick_settings()).await;
    let _client = env.client(one()).await;
    let script = env.launcher.script(PATIENCE);
    let mut watcher = env.supervisor.watch_store_state(one());
    assert_eq!(env.supervisor.store_state(one()), None, "nothing is known before the worker says");
    script.send(Frame::Note(Note::StoreState(StoreState::Locked)));
    tokio::time::timeout(PATIENCE, watcher.wait_for(|s| *s == Some(StoreState::Locked))).await.expect("in time").expect("open");
    assert_eq!(env.supervisor.store_state(one()), Some(StoreState::Locked));
    script.send(Frame::Note(Note::StoreState(StoreState::Unlocked)));
    tokio::time::timeout(PATIENCE, watcher.wait_for(|s| *s == Some(StoreState::Unlocked))).await.expect("in time").expect("open");
    assert_eq!(env.supervisor.store_state(one()), Some(StoreState::Unlocked));
    // The person's state is theirs: another account's is untouched.
    assert_eq!(env.supervisor.store_state(account(2, 20002)), None);
}

// ---- the canary -------------------------------------------------------------------------------------------------------

const CANARY: &str = "CANARY-7d41f0c9-secret";
const CANARY_CHILD: &str = "HOLZWAVE_CANARY_CHILD";

/// The scenario itself. It runs in a child process of the test binary, so that its standard error can be read whole.
#[tokio::test(flavor = "multi_thread")]
async fn canary_scenario_in_the_child_process() {
    if std::env::var_os(CANARY_CHILD).is_none() {
        return;
    }
    let env = ScriptEnv::start_with(quick_settings()).await;
    let mut texts = Vec::<String>::new();
    let mut client = env.client(one()).await;
    let mut script = env.launcher.script(PATIENCE);
    // A canary in a command argument, a rejected command name and a refused control, and a key in a control frame.
    client.handle.submit(1, "get_layout", &format!(r#"{{"note":"{CANARY}"}}"#)).expect("submit");
    texts.push(format!("{:?}", client.handle.submit(2, &format!("bad name {CANARY}"), "{}")));
    texts.push(format!("{:?}", env.supervisor.ctl(one(), Ctl::Attach { socket: 1 }).await));
    texts.push(format!("{:?}", Ctl::Unlock { ctl: 1, kind: SlotKind::Password, key: Key::from_bytes(&[0xC7; 32]) }));
    let call = tokio::spawn({
        let supervisor = env.supervisor.clone();
        async move {
            supervisor.ctl(one(), Ctl::Unlock { ctl: 1, kind: SlotKind::Password, key: Key::from_bytes(&[0xC7; 32]) }).await
        }
    });
    script.wait_for("Unlock", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Unlock { .. })));
    // A frame event with the canary in its body reaches the socket; it must not reach the log.
    script.send(Frame::Evt(Evt { target: 0, name: "layout".into(), text: format!(r#"{{"note":"{CANARY}"}}"#) }));
    let delivered = client.next_event("layout", PATIENCE).await.expect("the event arrives at the socket");
    assert!(delivered.to_string().contains(CANARY));
    // A hostile frame with the canary in its event name ends the link and is logged by kind only.
    script.send_raw(&raw_evt(CANARY.to_ascii_lowercase().as_bytes(), b"{}"));
    assert_eq!(client.close_code(PATIENCE).await, Some(1012));
    texts.push(format!("{:?}", call.await.expect("joined")));
    texts.push(format!("{:?}", env.supervisor.stats()));
    for text in texts {
        println!("ERRORTEXT {}", text.replace('\n', " "));
    }
}

#[test]
fn canary_no_argument_key_event_body_or_hostile_frame_reaches_a_log_line_or_an_error_text() {
    if std::env::var_os(CANARY_CHILD).is_some() {
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("this test binary"))
        .args(["--exact", "canary_scenario_in_the_child_process", "--nocapture", "--test-threads=1"])
        .env(CANARY_CHILD, "1")
        .output()
        .expect("the child process");
    let (out, err) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "the scenario failed:\n{out}\n{err}");
    assert!(out.contains("ERRORTEXT"), "the scenario ran: {out}");
    assert!(err.contains("supervisor.worker_fault"), "the hostile frame was logged, so the log is the real one: {err:?}");
    let error_texts: String = out.lines().filter(|l| l.starts_with("ERRORTEXT")).collect::<Vec<_>>().join("\n");
    for (what, text) in [("the log", err.as_ref()), ("the error texts", error_texts.as_str())] {
        let lower = text.to_ascii_lowercase();
        assert!(!lower.contains(&CANARY.to_ascii_lowercase()), "the canary is in {what}: {text}");
        assert!(!lower.contains("c7c7c7c7"), "key bytes are in {what}: {text}");
    }
}

// ---- the queue of a device socket ----------------------------------------------------------------------------------------

/// The most sessions whose lost stream a socket's queue remembers (`LOST_MOST` of the queue).
const LOST_MOST: usize = 1024;

#[tokio::test(flavor = "multi_thread")]
async fn queues_a_worker_that_names_ever_new_sessions_cannot_grow_a_device_socket_without_bound() {
    let cap = 4096;
    let settings = SupervisorSettings { socket_queue_bytes: cap, ..SupervisorSettings::default() };
    let env = ScriptEnv::start_with(settings).await;
    let (handle, rx) = env.supervisor.attach_device(one()).await.expect("a device socket");
    let socket = handle.id();
    let script = env.launcher.script(PATIENCE);
    // Nothing reads the socket. Chunks for one session fill the stream's share, then every chunk names another session.
    for seq in 0..4 {
        script.send(Frame::Ses(Ses::Live { socket, session: 1, seq, bytes: vec![0; 1000] }));
    }
    for _round in 0..4 {
        for session in 2..(LOST_MOST as u32 + 200) {
            script.send(Frame::Ses(Ses::Live { socket, session, seq: 1, bytes: vec![0; 1000] }));
        }
    }
    let mut client = Client::new(handle, rx);
    // An event after the flood shows that the supervisor has read all of it.
    script.send(Frame::Note(Note::StoreState(StoreState::Locked)));
    wait_until("the flood to be read", || env.supervisor.store_state(one()).is_some()).await;
    let queued = env.supervisor.account_stats(one()).queued_bytes;
    assert!(queued <= cap + LOST_MOST * 32, "{queued} bytes wait for a socket with a queue of {cap}");
    assert_eq!(client.close_code(PATIENCE).await, Some(1013), "a socket that lost more streams than it remembers is closed");
}

// ---- a caller that gives up ------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn several_a_start_whose_caller_gives_up_still_ends_with_the_worker_in_the_table() {
    let env = ScriptEnv::start().await;
    env.launcher.set_auto_ready(false);
    let given_up = tokio::time::timeout(Duration::from_millis(200), env.supervisor.ensure(one())).await;
    assert!(given_up.is_err(), "the caller gives up before the worker is ready");
    let script = env.launcher.script(PATIENCE);
    script.send(Frame::Note(Note::Ready));
    wait_until("the worker to be in the table", || env.supervisor.account_stats(one()).worker_running).await;
    env.launcher.set_auto_ready(true);
    let _client = env.client(one()).await;
    assert_eq!(env.launcher.launches(), 1, "the next attach uses the worker that was started");
}

#[tokio::test(flavor = "multi_thread")]
async fn several_a_control_whose_caller_gives_up_leaves_no_waiter_behind() {
    let env = ScriptEnv::start().await;
    env.supervisor.ensure(one()).await.expect("a worker");
    let script = env.launcher.script(PATIENCE);
    for _ in 0..PENDING_CONTROLS {
        let asked = env.supervisor.ctl(one(), Ctl::Lock { ctl: 0 });
        assert!(tokio::time::timeout(Duration::from_millis(2), asked).await.is_err(), "nothing answers");
    }
    let next = tokio::time::timeout(Duration::from_millis(200), env.supervisor.ctl(one(), Ctl::Lock { ctl: 0 })).await;
    assert!(next.is_err(), "the next control is sent and waits, it is not refused: {next:?}");
    drop(script);
}
