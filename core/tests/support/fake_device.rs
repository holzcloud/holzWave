// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! A scripted server for the tests of the client of the device socket: a listener on a loopback port that upgrades what
//! connects (with tungstenite's server side and the vocabulary of `proto`, so it can say exactly the bytes a test wants),
//! records what the upgrade request carried, and hands the test the connection. The test thread is the server: it reads the
//! requests of the client, answers or does not, and sends events and chunks, or hostile bytes, in the order it chooses.
//!
//! Tests pull it in with `#[path = "support/fake_device.rs"] mod fake_device;`.
#![allow(dead_code, clippy::result_large_err, clippy::too_many_arguments)]

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use holzwave_core::remote::hub::Endpoint;
use holzwave_core::remote::proto::{self, Answer, ErrorWord, Event, Input, Op, Reply, Request, ResumeToken, Stream, WriterView};
use holzwave_core::server_link::{Fault, Origin, Token};
use tungstenite::handshake::server::{ErrorResponse, Request as HttpRequest, Response};
use tungstenite::{Message, WebSocket, http};

/// How long a helper waits for the client before it fails the test.
pub const PATIENCE: Duration = Duration::from_secs(15);

/// What the peer writes in the body of a refused upgrade: it must never come back in an error, a notice or a sentence.
pub const SERVER_WORDS: &str = "server-words-that-must-not-be-echoed";

/// What the peer saw of one upgrade request.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub authorization: Option<String>,
    pub has_origin: bool,
    pub path: String,
}

/// An endpoint that points at a [`FakeDevice`] and hands out a different token every time it is asked.
pub struct FakeEndpoint {
    origin: Mutex<Option<Origin>>,
    counter: AtomicU64,
    handed: Mutex<Vec<String>>,
    /// When set, the endpoint says that the person is signed out.
    signed_out: Mutex<bool>,
    /// How often the hub said that the server refused the token.
    refusals: AtomicU64,
}

impl FakeEndpoint {
    /// The tokens handed out so far, in the form they were written.
    pub fn handed(&self) -> Vec<String> {
        self.handed.lock().unwrap().clone()
    }

    pub fn sign_out(&self, out: bool) {
        *self.signed_out.lock().unwrap() = out;
    }

    /// How often the hub said that the server refused the token.
    pub fn refusals(&self) -> u64 {
        self.refusals.load(Ordering::SeqCst)
    }
}

impl Endpoint for FakeEndpoint {
    fn origin(&self) -> Option<Origin> {
        if *self.signed_out.lock().unwrap() { None } else { self.origin.lock().unwrap().clone() }
    }

    fn token(&self) -> Result<Token, Fault> {
        let n = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
        let text = format!("hwd_{n:0>43}");
        self.handed.lock().unwrap().push(text.clone());
        Token::parse(&text)
    }

    fn refused(&self) {
        self.refusals.fetch_add(1, Ordering::SeqCst);
    }
}

/// The fake's model of the server's rule for the right to write, shared by every connection of one [`FakeDevice`]: one session
/// whose writer is the device, a token given with every attach answer, and what every attach presented.
#[derive(Default)]
struct Lease {
    /// Whether the device holds the right (the fake starts with the device holding it, as the app that made the session does).
    writing: bool,
    /// The token of the last answer: the only one that is good for a resume.
    current: Option<ResumeToken>,
    /// Every token that was handed out, in order.
    issued: Vec<ResumeToken>,
    /// What every attach carried, in order.
    presented: Vec<Option<ResumeToken>>,
    /// The epoch of the lease the fake models (1 until a test says otherwise): a frame under another epoch is dropped.
    epoch: u32,
    /// The number of the next input frame the fake expects: 1 for a new attachment, kept for a resumed one.
    next: u32,
    /// Whether the gap before `next` was told already (it is told once, until a frame is applied).
    gap_told: bool,
    /// Every input frame that came, in order: the session, the epoch and the number.
    frames: Vec<(u32, u32, u32)>,
}

/// A listener that plays a server.
pub struct FakeDevice {
    listener: TcpListener,
    pub addr: SocketAddr,
    pub endpoint: Arc<FakeEndpoint>,
    seen: Arc<Mutex<Vec<Seen>>>,
    lease: Arc<Mutex<Lease>>,
}

impl FakeDevice {
    pub fn start() -> FakeDevice {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
        listener.set_nonblocking(true).expect("non-blocking accept");
        let addr = listener.local_addr().expect("local address");
        let origin = Origin::parse(&format!("http://{addr}")).expect("a loopback origin");
        let endpoint = Arc::new(FakeEndpoint {
            origin: Mutex::new(Some(origin)),
            counter: AtomicU64::new(0),
            handed: Mutex::new(Vec::new()),
            signed_out: Mutex::new(false),
            refusals: AtomicU64::new(0),
        });
        let lease = Lease { writing: true, epoch: 1, next: 1, ..Lease::default() };
        FakeDevice { listener, addr, endpoint, seen: Arc::new(Mutex::new(Vec::new())), lease: Arc::new(Mutex::new(lease)) }
    }

    /// Every resume token the fake handed out, in order. The tests keep them to compare with what the client sends and to search
    /// what it prints; nothing of them is printed here.
    pub fn issued(&self) -> Vec<ResumeToken> {
        self.lease.lock().unwrap().issued.clone()
    }

    /// What every attach the fake answered with [`Conn::answer_attach`] carried, in order.
    pub fn presented(&self) -> Vec<Option<ResumeToken>> {
        self.lease.lock().unwrap().presented.clone()
    }

    /// Every input frame that came, in order, as (session, epoch, number): the numbers say what the client counted.
    pub fn frames(&self) -> Vec<(u32, u32, u32)> {
        self.lease.lock().unwrap().frames.clone()
    }

    /// Sets the epoch of the lease the fake models: the epoch the next answers carry and the only one whose frames are applied.
    pub fn set_epoch(&self, epoch: u32) {
        self.lease.lock().unwrap().epoch = epoch;
    }

    /// Gives the right to write to another device, or back: what a takeover does on the server.
    pub fn set_writing(&self, writing: bool) {
        self.lease.lock().unwrap().writing = writing;
    }

    /// What every upgrade request carried, in the order they came.
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn accept_stream(&self, wait: Duration) -> Option<TcpStream> {
        let deadline = Instant::now() + wait;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    return Some(stream);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) => panic!("accept: {e}"),
            }
        }
    }

    /// Accepts the next connection and upgrades it. `None` when nothing connected in time.
    pub fn accept_within(&self, wait: Duration) -> Option<Conn> {
        let stream = self.accept_stream(wait)?;
        let seen = self.seen.clone();
        let ws = tungstenite::accept_hdr(stream, |request: &HttpRequest, response: Response| {
            let headers = request.headers();
            seen.lock().unwrap().push(Seen {
                authorization: headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_owned),
                has_origin: headers.contains_key("origin"),
                path: request.uri().path().to_owned(),
            });
            Ok(response)
        })
        .ok()?;
        Some(Conn { ws, lease: self.lease.clone(), acks: true })
    }

    /// Accepts the next connection and upgrades it, or fails the test.
    pub fn accept(&self) -> Conn {
        self.accept_within(PATIENCE).expect("the client connected and the upgrade succeeded")
    }

    /// Accepts the next connection and answers its upgrade with `status`.
    pub fn refuse(&self, status: u16) {
        let stream = self.accept_stream(PATIENCE).expect("the client connected");
        let seen = self.seen.clone();
        let refused = tungstenite::accept_hdr(stream, |request: &HttpRequest, _: Response| {
            seen.lock().unwrap().push(Seen {
                authorization: request.headers().get("authorization").and_then(|v| v.to_str().ok()).map(str::to_owned),
                has_origin: request.headers().contains_key("origin"),
                path: request.uri().path().to_owned(),
            });
            let response: ErrorResponse = http::Response::builder().status(status).body(Some("refused".to_owned())).expect("a response");
            Err(response)
        });
        assert!(refused.is_err(), "the peer refused the upgrade");
    }

    /// Accepts connections and answers the upgrade of each with `status`, for `wait`: a reverse proxy whose server is gone
    /// (502, 503, 504) or a server at its limit (429). The body of every answer is [`SERVER_WORDS`], which no error of the
    /// client may carry.
    pub fn refuse_for(&self, status: u16, wait: Duration) {
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            let Some(stream) = self.accept_stream(Duration::from_millis(20)) else { continue };
            let seen = self.seen.clone();
            let _ = tungstenite::accept_hdr(stream, |request: &HttpRequest, _: Response| {
                seen.lock().unwrap().push(Seen {
                    authorization: request.headers().get("authorization").and_then(|v| v.to_str().ok()).map(str::to_owned),
                    has_origin: request.headers().contains_key("origin"),
                    path: request.uri().path().to_owned(),
                });
                let response: ErrorResponse =
                    http::Response::builder().status(status).body(Some(SERVER_WORDS.to_owned())).expect("a response");
                Err(response)
            });
        }
    }

    /// Accepts connections and drops each at once, for `wait`: a server that is there and does not speak.
    pub fn drop_connections_for(&self, wait: Duration) {
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            if let Some(stream) = self.accept_stream(Duration::from_millis(20)) {
                drop(stream);
            }
        }
    }
}

/// What the client sent.
#[derive(Debug, PartialEq, Eq)]
pub enum Got {
    Request(Request),
    Input { session: u32, bytes: Vec<u8> },
    /// A message the vocabulary does not have (a test of the client never makes one).
    Strange,
    Closed(Option<u16>),
    Quiet,
}

/// One upgraded connection, seen from the server's side.
pub struct Conn {
    ws: WebSocket<TcpStream>,
    lease: Arc<Mutex<Lease>>,
    /// Whether the fake acknowledges input the way the server's rule does (it does until a test says otherwise).
    acks: bool,
}

impl Conn {
    /// The next thing the client sent, waiting at most `wait`.
    pub fn next(&mut self, wait: Duration) -> Got {
        // A connection the client has closed refuses the setting; the read then says so.
        let _ = self.ws.get_ref().set_read_timeout(Some(wait.max(Duration::from_millis(1))));
        match self.ws.read() {
            Ok(Message::Text(text)) => match Request::parse(text.as_str()) {
                Ok(request) => Got::Request(request),
                Err(_) => Got::Strange,
            },
            Ok(Message::Binary(bytes)) => match Input::parse(&bytes) {
                Ok(input) => {
                    self.judge(&input);
                    Got::Input { session: input.session, bytes: input.bytes.to_vec() }
                }
                Err(_) => Got::Strange,
            },
            Ok(Message::Close(frame)) => Got::Closed(frame.map(|f| u16::from(f.code))),
            Ok(_) => Got::Quiet,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Got::Quiet,
            Err(_) => Got::Closed(None),
        }
    }

    /// Whether the fake acknowledges input (on by default).
    pub fn set_acks(&mut self, on: bool) {
        self.acks = on;
    }

    /// An acknowledgement the test sends itself, for a client whose frames the fake does not acknowledge: every frame up to `seq`
    /// was applied, and `gap` says that a later frame came after a missing one.
    pub fn ack(&mut self, session: u32, seq: u32, gap: bool) {
        self.event(Event::Ack { session, seq, gap });
    }

    /// The server's rule for one numbered frame, as far as the fake models it: the device holds the right under the lease's epoch (1 unless a test set another);
    /// a frame in order is applied and acknowledged, a repeat is answered with the last applied number, a frame after a missing
    /// one with that number marked as a gap (once), and a frame of another epoch or while the right is elsewhere with nothing.
    fn judge(&mut self, input: &Input) {
        let ack = {
            let mut lease = self.lease.lock().unwrap();
            lease.frames.push((input.session, input.epoch, input.seq));
            let next = lease.next;
            if input.epoch != lease.epoch || !lease.writing {
                if input.seq == next {
                    lease.next = next + 1;
                }
                None
            } else if input.seq < next {
                Some((next - 1, false))
            } else if input.seq > next {
                if lease.gap_told {
                    None
                } else {
                    lease.gap_told = true;
                    Some((next - 1, true))
                }
            } else {
                lease.next = next + 1;
                lease.gap_told = false;
                Some((input.seq, false))
            }
        };
        if let (Some((seq, gap)), true) = (ack, self.acks) {
            let text = Reply::Event(Event::Ack { session: input.session, seq, gap }).encode();
            let _ = self.ws.send(Message::text(text));
        }
    }

    /// The next request of the client, skipping beats; fails the test when anything else comes.
    pub fn request(&mut self) -> Request {
        let deadline = Instant::now() + PATIENCE;
        loop {
            match self.next(Duration::from_millis(100)) {
                Got::Request(Request { op: Op::Beat { .. }, .. }) => {}
                Got::Request(request) => return request,
                Got::Quiet => assert!(Instant::now() < deadline, "the client sent no request in time"),
                other => panic!("a request was expected, got {other:?}"),
            }
        }
    }

    /// The next request that is not a beat, or `None` when none came within `wait`.
    pub fn request_within(&mut self, wait: Duration) -> Option<Request> {
        let deadline = Instant::now() + wait;
        loop {
            match self.next(Duration::from_millis(20)) {
                Got::Request(Request { op: Op::Beat { .. }, .. }) => {}
                Got::Request(request) => return Some(request),
                Got::Quiet => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                }
                _ => return None,
            }
        }
    }

    /// Reads for `wait` and returns everything the client sent in it.
    pub fn drain(&mut self, wait: Duration) -> Vec<Got> {
        let deadline = Instant::now() + wait;
        let mut out = Vec::new();
        while Instant::now() < deadline {
            match self.next(Duration::from_millis(10)) {
                Got::Quiet => {}
                other => out.push(other),
            }
        }
        out
    }

    fn send(&mut self, message: Message) {
        self.ws.send(message).expect("the client is reading");
    }

    pub fn answer(&mut self, id: u64, answer: Answer) {
        self.send(Message::text(Reply::Answer { id, result: Ok(answer) }.encode()));
    }

    pub fn error(&mut self, id: u64, word: ErrorWord) {
        self.send(Message::text(Reply::Answer { id, result: Err(word) }.encode()));
    }

    /// The answer to an attach of `session`.
    pub fn attached(&mut self, id: u64, session: u32, cols: u16, rows: u16, writer: WriterView, more: bool, snapshot: u32) {
        // Every attach of this helper is a new attachment: its input is numbered from 1.
        let epoch = self.lease.lock().unwrap().epoch;
        self.attached_as(id, session, cols, rows, writer, more, snapshot, epoch, 1);
    }

    /// The answer to an attach of `session` with the epoch and the next number the test chooses, as a server that moved the right
    /// or kept an attachment's count would say them. The fake then expects exactly that number.
    pub fn attached_as(
        &mut self,
        id: u64,
        session: u32,
        cols: u16,
        rows: u16,
        writer: WriterView,
        more: bool,
        snapshot: u32,
        epoch: u32,
        next: u32,
    ) {
        let resume = ResumeToken::generate().expect("random bytes");
        {
            let mut lease = self.lease.lock().unwrap();
            lease.epoch = epoch;
            lease.next = next;
            lease.gap_told = false;
        }
        self.answer(id, Answer::Attached { session, cols, rows, writer, more, snapshot, resume, epoch, next });
    }

    /// Answers an attach the way the server's rule does: the writer view is `Writing` only for a device that holds the right and
    /// either presents the token of the last answer or has attached nothing before (the app that made the session); a wrong or
    /// absent token on a later attach answers `Free`. Every answer carries a fresh token, which replaces the one before it, and
    /// the epoch of the lease (1 unless a test set another). The snapshot is not sent: the test sends it. Returns the writer view it said.
    pub fn answer_attach(&mut self, request: &Request, cols: u16, rows: u16, snapshot: u32) -> WriterView {
        let Op::Attach { session, resume, .. } = &request.op else { panic!("an attach was expected, got {request:?}") };
        let fresh = ResumeToken::generate().expect("random bytes");
        let (writer, next, epoch) = {
            let mut lease = self.lease.lock().unwrap();
            let good = match (resume, &lease.current) {
                (Some(presented), Some(current)) => presented == current,
                (None, None) => true,
                _ => false,
            };
            let writer = if lease.writing && good { WriterView::Writing } else { WriterView::Free };
            lease.writing = writer == WriterView::Writing;
            lease.presented.push(resume.clone());
            lease.current = Some(fresh.clone());
            lease.issued.push(fresh.clone());
            // A resumed attachment keeps its number; anything else is a new attachment, numbered from 1.
            if !good {
                lease.next = 1;
                lease.gap_told = false;
            }
            (writer, lease.next, lease.epoch)
        };
        self.answer(request.id, Answer::Attached { session: *session, cols, rows, writer, more: false, snapshot, resume: fresh, epoch, next });
        writer
    }

    pub fn event(&mut self, event: Event) {
        self.send(Message::text(Reply::Event(event).encode()));
    }

    pub fn text(&mut self, text: &str) {
        self.send(Message::text(text));
    }

    /// Text that the client may refuse before it has read all of it: a failed write is not an error here.
    pub fn text_lossy(&mut self, text: &str) {
        let _ = self.ws.send(Message::text(text));
    }

    pub fn chunk(&mut self, stream: Stream, session: u32, seq: u32, bytes: &[u8]) {
        let frame = proto::encode_chunk(stream, session, seq, bytes).expect("a chunk of the vocabulary");
        self.send(Message::binary(frame));
    }

    pub fn snapshot(&mut self, session: u32, seq: u32, bytes: &[u8]) {
        self.chunk(Stream::Snapshot, session, seq, bytes);
    }

    pub fn live(&mut self, session: u32, seq: u32, bytes: &[u8]) {
        self.chunk(Stream::Live, session, seq, bytes);
    }

    /// A binary frame of exact bytes, whatever they are.
    pub fn raw_binary(&mut self, bytes: &[u8]) {
        self.send(Message::binary(bytes.to_vec()));
    }

    /// Ends the connection with `code`.
    pub fn close(mut self, code: u16) {
        let frame = tungstenite::protocol::CloseFrame { code: code.into(), reason: "".into() };
        let _ = self.ws.close(Some(frame));
        let _ = self.ws.flush();
    }

    /// Writes bytes onto the connection as they are, under the WebSocket layer: frames that no well-behaved server sends.
    /// `false` once the client has gone.
    pub fn raw_stream(&mut self, bytes: &[u8]) -> bool {
        std::io::Write::write_all(self.ws.get_mut(), bytes).is_ok()
    }

    /// Sends one WebSocket ping, as a server does to say that it is there.
    pub fn ping(&mut self) {
        self.send(Message::Ping(Vec::new().into()));
    }

    /// Drops the connection without a close frame, as a network that failed does.
    pub fn cut(self) {
        let _ = self.ws.get_ref().shutdown(std::net::Shutdown::Both);
    }
}

/// An operation with the resume token of an attach taken out, for the tests whose subject is not the token: an attach after the
/// first one of a subscription carries the token of the answer before it.
pub fn untokened(op: &Op) -> Op {
    match op {
        Op::Attach { session, tail, .. } => Op::Attach { session: *session, tail: *tail, resume: None },
        other => other.clone(),
    }
}

/// The text of a line of numbered output, for tests that need bytes with a shape.
pub fn numbered(n: u32) -> Vec<u8> {
    format!("n {n}\r\n").into_bytes()
}
