// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! A device as the tests of the device socket see it: a token minted through the store, a bearer upgrade request, and a client on
//! top of the hand-written WebSocket client of `ws_env.rs` that files what the server says (answers, events, the two kinds of
//! binary chunk) so that a test can ask for the one thing it wants.
//!
//! Tests pull it in with `#[path = "support/device_socket.rs"] mod device_socket;` next to `edge`, `edge_tls` and `ws_env`.
#![allow(dead_code)]
#![cfg(feature = "in-process-workers")]

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use holzwave_core::remote::proto::{Answer, Chunk, ErrorWord, Event, Input, Op, Reply, Request as Call, ResumeToken, Stream};
use holzwave_server::clock::Clock as _;
use holzwave_server::device::DeviceToken;
use holzwave_server::http::features::Feature;
use holzwave_server::store::NewDevice;
use holzwave_server::supervisor::SupervisorSettings;
use holzwave_server::worker::sessions::SessionLimits;

use crate::edge::ORIGIN;
use crate::edge_tls::{Reply as Http, Request};
use crate::ws_env::{BINARY, Got, Incoming, PATIENCE, Person, WsClient, WsEnv, WsOptions};

/// A device the store holds, with the token it signs in with.
pub struct Minted {
    /// The token in its written form.
    pub token: String,
    /// The id of the device row.
    pub id: i64,
}

/// An environment with the real gate (the routes of the devices are mounted) and the remote switch on.
pub async fn env_with(options: WsOptions) -> WsEnv {
    let env = WsEnv::start_with(WsOptions { real_gate: true, ..options }).await;
    remote(&env, true);
    env
}

/// The default environment of these tests.
pub async fn env() -> WsEnv {
    env_with(WsOptions::default()).await
}

/// Settings of the supervisor with a writer timeout of `ms` milliseconds, so that a test never waits for the real one.
pub fn writer_timeout(ms: u32) -> SupervisorSettings {
    SupervisorSettings {
        sessions: SessionLimits { writer_timeout_ms: ms, ..SessionLimits::DEFAULT },
        ..SupervisorSettings::default()
    }
}

/// Turns the remote switch of the application the router serves.
pub fn remote(env: &WsEnv, on: bool) {
    env.state.app.features.set(Feature::Remote, on).expect("the switch is written");
}

/// Turns the sync switch.
pub fn sync(env: &WsEnv, on: bool) {
    env.state.app.features.set(Feature::Sync, on).expect("the switch is written");
}

/// Makes a device of `person` through the store; its token lives `lifetime` seconds from now on the clock of the application.
pub fn mint_for(env: &WsEnv, person: &Person, name: &str, lifetime: i64) -> Minted {
    let token = DeviceToken::generate().expect("a token");
    let now = env.test.clock.unix();
    let device = env
        .test
        .store
        .write(|tx| {
            tx.device_create(&NewDevice {
                token_hash: token.hash(),
                account_id: person.key.id,
                name,
                platform: "linux",
                now,
                expires_at: now + lifetime,
                addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
                install_hash: None,
            })
        })
        .expect("a device");
    Minted { token: token.expose().to_owned(), id: device.id }
}

/// Makes a device of `person` that names the installation whose value hashes to `install`; its token lives `lifetime` seconds
/// from now and, being unconfirmed, no longer however it is used.
pub fn mint_installed_for(env: &WsEnv, person: &Person, name: &str, install: [u8; 32], lifetime: i64) -> Minted {
    let token = DeviceToken::generate().expect("a token");
    let now = env.test.clock.unix();
    let device = env
        .test
        .store
        .write(|tx| {
            tx.device_create(&NewDevice {
                token_hash: token.hash(),
                account_id: person.key.id,
                name,
                platform: "linux",
                now,
                expires_at: now + lifetime,
                addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
                install_hash: Some(install),
            })
        })
        .expect("a device");
    Minted { token: token.expose().to_owned(), id: device.id }
}

/// An unconfirmed device that lives a day.
pub fn mint_installed(env: &WsEnv, person: &Person, name: &str, install: [u8; 32]) -> Minted {
    mint_installed_for(env, person, name, install, 86_400)
}

/// The request of a device that says it has kept its token.
pub fn kept_request(token: &str) -> Request {
    Request::new("POST", "/api/device/me/kept").header("Authorization", &format!("Bearer {token}"))
}

/// A device that lives for a day.
pub fn mint(env: &WsEnv, person: &Person, name: &str) -> Minted {
    mint_for(env, person, name, 86_400)
}

/// The upgrade request of a device: the right Host, no Origin (a native client sends none), and the bearer header when given.
pub fn upgrade(bearer: Option<&str>) -> Request {
    let mut request = Request::new("GET", "/ws/device")
        .header("Upgrade", "websocket")
        .header("Connection", "Upgrade")
        .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
        .header("Sec-WebSocket-Version", "13");
    if let Some(token) = bearer {
        request = request.header("Authorization", &format!("Bearer {token}"));
    }
    request
}

/// The plain answer to an upgrade that was not switched.
pub async fn refused(env: &WsEnv, request: Request) -> Http {
    match env.try_connect_request(request).await {
        Ok(_) => panic!("the upgrade was switched, and it must not be"),
        Err(reply) => reply,
    }
}

/// The request of a person who revokes one of their own devices, as the page sends it.
pub fn revoke_request(person: &Person, id: i64) -> Request {
    Request::new("DELETE", &format!("/api/me/devices/{id}"))
        .header("Origin", ORIGIN)
        .header("Content-Type", "application/json")
        .cookie(&person.signed.cookie)
        .header("X-CSRF-Token", &person.signed.csrf)
}

/// Revokes a device through the route of the person; the answer must be 204.
pub async fn revoke(env: &WsEnv, person: &Person, id: i64) {
    let reply = env.plain(revoke_request(person, id)).await;
    assert_eq!(reply.status, 204, "the revocation: {}", reply.text());
}

/// A connected device socket and what it has been told so far.
pub struct Device {
    pub ws: WsClient,
    next: u64,
    answers: HashMap<u64, Reply>,
    /// Every event, in the order they came.
    pub events: Vec<Event>,
    /// The bytes of the snapshot chunks, by session.
    pub snapshot: HashMap<u32, Vec<u8>>,
    /// The bytes of the live chunks, by session.
    pub live: HashMap<u32, Vec<u8>>,
    /// The sequence numbers of every chunk, by session, in the order they came.
    pub seqs: HashMap<u32, Vec<u32>>,
    /// The close message, once the server sent one.
    pub closed: Option<(Option<u16>, String)>,
    /// Whether the connection ended.
    pub ended: bool,
    /// The messages that were not understood (there must be none).
    pub strange: Vec<String>,
    /// Every acknowledgement of input, in the order they came, as (session, number, gap). They are kept apart from `events`.
    pub acks: Vec<(u32, u32, bool)>,
    /// The epoch of the lease for each session as the last attach answer or writer event said it.
    epochs: HashMap<u32, u32>,
    /// The number of the next input frame for each session, from the attach answer and counted up by `type_into`.
    nexts: HashMap<u32, u32>,
}

impl Device {
    /// Opens a socket with the token; the upgrade must be switched.
    pub async fn connect(env: &WsEnv, token: &str) -> Device {
        match env.try_connect_request(upgrade(Some(token))).await {
            Ok(ws) => Device::wrap(ws),
            Err(reply) => panic!("the upgrade was answered with {}: {}", reply.status, reply.text()),
        }
    }

    pub fn wrap(ws: WsClient) -> Device {
        Device {
            ws,
            next: 1,
            answers: HashMap::new(),
            events: Vec::new(),
            snapshot: HashMap::new(),
            live: HashMap::new(),
            seqs: HashMap::new(),
            closed: None,
            ended: false,
            strange: Vec::new(),
            acks: Vec::new(),
            epochs: HashMap::new(),
            nexts: HashMap::new(),
        }
    }

    /// Reads one message within `within` and files it. False when nothing came (or the connection ended).
    pub async fn pump(&mut self, within: Duration) -> bool {
        match self.ws.read(within).await {
            Got::Message(Incoming::Text(text)) => {
                match Reply::parse(&text) {
                    Ok(Reply::Answer { id, result }) => {
                        // An answer comes once: a second one for the same number is something to report.
                        if self.answers.insert(id, Reply::Answer { id, result }).is_some() {
                            self.strange.push(format!("a second answer to request {id}"));
                        }
                    }
                    Ok(Reply::Event(Event::Ack { session, seq, gap })) => self.acks.push((session, seq, gap)),
                    Ok(Reply::Event(event)) => {
                        if let Event::Writer { session, epoch, .. } = event {
                            self.epochs.insert(session, epoch);
                        }
                        self.events.push(event);
                    }
                    Err(_) => self.strange.push(text),
                }
                true
            }
            Got::Message(Incoming::Binary(bytes)) => {
                match Chunk::parse(&bytes) {
                    Ok(chunk) => {
                        let table = if chunk.stream == Stream::Snapshot { &mut self.snapshot } else { &mut self.live };
                        table.entry(chunk.session).or_default().extend_from_slice(chunk.bytes);
                        self.seqs.entry(chunk.session).or_default().push(chunk.seq);
                    }
                    Err(_) => self.strange.push(format!("a binary frame of {} bytes", bytes.len())),
                }
                true
            }
            Got::Message(Incoming::Ping(_) | Incoming::Pong(_)) => true,
            Got::Message(Incoming::Close(code, reason)) => {
                self.closed = Some((code, reason));
                true
            }
            Got::Quiet => false,
            Got::Ended => {
                self.ended = true;
                false
            }
        }
    }

    /// Reads until `check` holds, at most `within`; panics with `what` when it never did.
    pub async fn until(&mut self, what: &str, within: Duration, check: impl Fn(&Device) -> bool) {
        let deadline = tokio::time::Instant::now() + within;
        while !check(self) {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!left.is_zero(), "{what} did not happen in time");
            if !self.pump(left.min(Duration::from_millis(200))).await && self.ended {
                assert!(check(self), "{what} did not happen before the connection ended");
                return;
            }
        }
    }

    /// Whether `check` holds within `within`.
    pub async fn eventually(&mut self, within: Duration, check: impl Fn(&Device) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + within;
        while !check(self) {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() || self.closed.is_some() || self.ended {
                return check(self);
            }
            self.pump(left.min(Duration::from_millis(100))).await;
        }
        true
    }

    /// Sends a request and returns its number.
    pub async fn send(&mut self, op: Op) -> u64 {
        let id = self.next;
        self.next += 1;
        self.ws.send_text(&Call { id, op }.encode()).await;
        id
    }

    /// How many answers wait that no test has asked for.
    pub fn unclaimed(&self) -> usize {
        self.answers.len()
    }

    /// The answer to request `id`.
    pub async fn answer(&mut self, id: u64) -> Result<Answer, ErrorWord> {
        self.until("an answer", PATIENCE, |d| d.answers.contains_key(&id)).await;
        match self.answers.remove(&id) {
            Some(Reply::Answer { result, .. }) => {
                if let Ok(Answer::Attached { session, epoch, next, .. }) = &result {
                    self.epochs.insert(*session, *epoch);
                    self.nexts.insert(*session, *next);
                }
                result
            }
            _ => unreachable!("an answer was filed"),
        }
    }

    /// Sends a request and waits for its answer.
    pub async fn ask(&mut self, op: Op) -> Result<Answer, ErrorWord> {
        let id = self.send(op).await;
        self.answer(id).await
    }

    /// Sends a request that must succeed.
    pub async fn ok(&mut self, op: Op) -> Answer {
        let name = op.name();
        match self.ask(op).await {
            Ok(answer) => answer,
            Err(error) => panic!("{name} failed: {error}"),
        }
    }

    /// Sends a request that must fail, and returns the word.
    pub async fn err(&mut self, op: Op) -> ErrorWord {
        let name = op.name();
        match self.ask(op).await {
            Ok(answer) => panic!("{name} succeeded: {answer:?}"),
            Err(error) => error,
        }
    }

    /// Starts a session of 80 by 24 and returns its number.
    pub async fn new_session(&mut self) -> u32 {
        match self.ok(Op::New { cols: 80, rows: 24 }).await {
            Answer::Created { session, .. } => session,
            other => panic!("not a created session: {other:?}"),
        }
    }

    /// Attaches and returns the size of the snapshot the server announced.
    pub async fn attach(&mut self, session: u32, tail: Option<u32>) -> Answer {
        self.ok(Op::Attach { session, tail, resume: None }).await
    }

    /// An attach that names the token of an earlier attach, answered: `Answer::Attached` with a new token.
    pub async fn attach_with(&mut self, session: u32, tail: Option<u32>, resume: Option<ResumeToken>) -> Answer {
        self.ok(Op::Attach { session, tail, resume }).await
    }

    /// Sends input for a session as a numbered binary frame, under the epoch this socket last heard of and the next number the
    /// attach answer gave (counted up with every frame). The socket must have attached to the session.
    pub async fn type_into(&mut self, session: u32, bytes: &[u8]) {
        let epoch = *self.epochs.get(&session).unwrap_or_else(|| panic!("attach to session {session} before typing into it"));
        let seq = self.nexts.get(&session).copied().unwrap_or(1);
        self.nexts.insert(session, seq + 1);
        self.type_numbered(session, epoch, seq, bytes).await;
    }

    /// Sends input for a session as the frame of exactly this epoch and number.
    pub async fn type_numbered(&mut self, session: u32, epoch: u32, seq: u32, bytes: &[u8]) {
        let frame = holzwave_core::remote::proto::encode_input(session, epoch, seq, bytes).expect("an input frame");
        self.ws.send_frame(0x80 | BINARY, &frame).await;
    }

    /// The epoch this socket last heard of for a session, from an attach answer or a writer event.
    pub fn epoch_of(&self, session: u32) -> Option<u32> {
        self.epochs.get(&session).copied()
    }

    /// The numbers of the acknowledgements of a session so far, in order, as (number, gap).
    pub fn acks_of(&self, session: u32) -> Vec<(u32, bool)> {
        self.acks.iter().filter(|(s, _, _)| *s == session).map(|(_, seq, gap)| (*seq, *gap)).collect()
    }

    /// Sends a binary frame as it is.
    pub async fn send_binary(&mut self, bytes: &[u8]) {
        self.ws.send_frame(0x80 | BINARY, bytes).await;
    }

    /// Sends a text message as it is.
    pub async fn send_text(&mut self, text: &str) {
        self.ws.send_text(text).await;
    }

    /// The live bytes of a session so far, as text.
    pub fn live_text(&self, session: u32) -> String {
        String::from_utf8_lossy(self.live.get(&session).map_or(&[][..], Vec::as_slice)).into_owned()
    }

    /// Whether the end of the live bytes of a session (the last 8 KiB and the length of the needle) holds `needle`. It looks at
    /// the end only, so a test of a large output does not look at everything it has read at every step.
    pub fn live_recent_has(&self, session: u32, needle: &str) -> bool {
        let bytes = self.live.get(&session).map_or(&[][..], Vec::as_slice);
        let from = bytes.len().saturating_sub(needle.len() + 8 * 1024);
        let (first, rest) = (needle.as_bytes()[0], needle.as_bytes());
        let tail = &bytes[from..];
        let mut at = 0;
        while let Some(found) = tail[at..].iter().position(|b| *b == first) {
            at += found;
            if tail[at..].starts_with(rest) {
                return true;
            }
            at += 1;
        }
        false
    }

    /// The snapshot bytes of a session so far, as text.
    pub fn snapshot_text(&self, session: u32) -> String {
        String::from_utf8_lossy(self.snapshot.get(&session).map_or(&[][..], Vec::as_slice)).into_owned()
    }

    /// Waits until the live bytes of a session hold `needle`.
    pub async fn until_live(&mut self, session: u32, needle: &str, within: Duration) {
        let what = format!("{needle} in the live bytes");
        self.until(&what, within, |d| d.live_text(session).contains(needle)).await;
    }

    /// The writer events of a session so far, as words.
    pub fn writer_words(&self, session: u32) -> Vec<&'static str> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Writer { session: s, state, .. } if *s == session => Some(state.word()),
                _ => None,
            })
            .collect()
    }

    /// The epochs the writer events of a session carried so far, in order.
    pub fn writer_epochs(&self, session: u32) -> Vec<u32> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Writer { session: s, epoch, .. } if *s == session => Some(*epoch),
                _ => None,
            })
            .collect()
    }

    /// Waits for the close message; its code and reason.
    pub async fn close_code(&mut self, within: Duration) -> Option<(u16, String)> {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            if let Some((Some(code), reason)) = &self.closed {
                return Some((*code, reason.clone()));
            }
            if self.ended {
                return None;
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return None;
            }
            self.pump(left).await;
        }
    }

    /// Reads to the end of the connection; true when the server closed it within `within`.
    pub async fn ends_within(&mut self, within: Duration) -> bool {
        self.ws.ends_within(within).await
    }
}

/// A numbered input frame of the vocabulary, for tests of the drop rule.
pub fn input_frame(session: u32, epoch: u32, seq: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![holzwave_core::remote::proto::TAG_INPUT];
    out.extend_from_slice(&session.to_be_bytes());
    out.extend_from_slice(&epoch.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(bytes);
    assert!(Input::parse(&out).is_ok());
    out
}
