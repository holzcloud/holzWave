// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The local socket between the running app and `wsh`.
//!
//! The app listens on a Unix domain socket in a directory only its user can enter (macOS, Linux), or on a named pipe
//! (Windows). It hands every pane it starts these variables:
//!
//! | Variable | macOS, Linux | Windows | A host reached over SSH |
//! |---|---|---|---|
//! | `HOLZWAVE_IPC` | the directory of the socket | a directory of the app; the shell hooks test that it is set | not set |
//! | `HOLZWAVE_SOCKET` | not set | the name of the pipe ([`random_pipe_name`]) | the path of the forwarded socket |
//! | `HOLZWAVE_TOKEN` | a random secret of the pane | the same | the same |
//! | `HOLZWAVE_PANE` | the pane | the same | the same |
//!
//! The pipes of Windows share one namespace for the whole machine, so the name of the pipe is new with every run and
//! carries 128 random bits: another user cannot create it before the app does. It is not a secret once the pipe exists,
//! so two more things guard it: the pipe is created with a security descriptor that admits only the user of the app and
//! denies network logons (remote clients are refused as well), and a client goes on only when the process that serves the
//! pipe runs as its own user ([`FOREIGN_SERVER`]). The Windows side has been compiled, not run.
//!
//! A request is one line of JSON and so is the answer. A request without a token is refused before anything is read from
//! it, so only a process that was started inside a pane (or that can read its environment, which is the same user) can
//! control the app. Every size is bounded and every field is checked here, before the app's handler sees it.
//!
//! Every local pane has a token of its own ([`PaneTokens`]): it is new with every start of the pane and refused once the
//! pane has ended. The token alone says which pane a request counts for, so a program acts for the pane it runs in, whatever
//! it writes: the `pane` member of a request is read, because `wsh` sends it, and ignored. Between processes of one user the
//! systems draw no line, so one that reads the environment of another pane's process has that pane's token.
//!
//! # Streaming commands
//!
//! A few commands carry a body and answer with a stream (today: `ai`). On the wire every message is one JSON object per
//! line (UTF-8, `\n`), except the body, which is raw UTF-8 text of an announced length:
//!
//! 1. The client writes the request line, for example `{"token":..,"pane":..,"cmd":"ai","prompt":..,"stdin_bytes":N}`.
//!    `stdin_bytes` announces the length of the body.
//! 2. A request that is refused before the stream starts (wrong token, malformed request, a member the command does not
//!    have, a size over its limit, no free stream slot) is answered by one line `{"ok":false,"message":..}`, and the server
//!    closes. The body is never read in that case, and the token is checked before anything else is looked at.
//! 3. Otherwise the server writes `{"event":"ready"}`. Only then the client writes exactly N bytes of UTF-8 text without a
//!    NUL, and nothing more. The server reads them through the same buffered reader that read the request line, so no byte
//!    is lost or read twice.
//! 4. The server writes zero or more `{"event":"text","text":..}` lines (the answer, for standard output) and
//!    `{"event":"note","text":..}` lines (status, for standard error), then exactly one
//!    `{"event":"end","ok":..,"message":..}`, and closes. After `ready` every problem is an `end` line.
//! 5. The client keeps its end open until `end`. Closing it earlier, or sending anything after the body, cancels the request:
//!    the handler is told through [`Gone`] and its next write fails.
//!
//! # Places and time
//!
//! The server works on a few requests at once ([`Limits`]), and a client that says nothing must not keep a place. A request
//! line, and after it a body, has to be there in time as a whole; sending a little now and then does not help. A stream gives
//! its place back when its handler is done, also when the client stays connected. On a Unix socket the limits are the
//! receive timeout of the system. A named pipe has none, so there the server asks the pipe whether something has arrived
//! before it reads, every few milliseconds until the time is over.
//!
//! Writing has no limit of time: a client that does not read its answer holds its own place until it leaves, and no other.
//! The long answers are those of the streams, and fewer streams run at once than there are places.
//!
//! This crate has no command that confirms, approves or decides anything on the user's behalf: those exist only as commands
//! of the webview, because every process in a pane holds its token and the token cannot prove what a person agreed to.
//!
//! # The remote scope
//!
//! A request that arrives through an SSH forward (a remote pane's `wsh`) is answered by [`serve_remote`], one request per
//! connection, and may ask four things only: `ping`, `view`, `edit` and `setmeta` ([`Cmd::allowed_remote`]). Every other
//! command is refused with [`REMOTE_REFUSED`] before a body is read and before the handler is called. The pane comes from
//! the caller (the forward and its token identify it), never from the request: the `pane` member of a request is ignored.
//! The token is checked in constant time before anything else is looked at, and a pane may send [`REMOTE_REQUESTS`]
//! requests in [`REMOTE_WINDOW`] ([`RateLimit`]); the next one is answered `busy`. The local socket does not use any of this.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(not(windows))]
use interprocess::local_socket::traits::RecvHalf as _;
use interprocess::local_socket::traits::{ListenerExt as _, Stream as _};
use interprocess::local_socket::{GenericFilePath, GenericNamespaced, ListenerOptions, RecvHalf, Stream, ToFsName, ToNsName};
use serde::{Deserialize, Serialize};

mod stream;
mod tokens;
#[cfg(any(windows, test))]
mod winpipe;
pub use stream::{Event, Gone, Outcome, Sink, stream_request, stream_request_at};
pub use stream::{MAX_CHUNK, MAX_NOTE, MAX_OUTPUT, MAX_REPLY};
pub use tokens::PaneTokens;

/// The longest request line, in bytes.
pub const MAX_LINE: usize = 64 * 1024;
/// The longest path in a command.
pub const MAX_PATH: usize = 4096;
/// The longest command of `hist`.
pub const MAX_HIST: usize = 8192;
/// The longest value of `setmeta`.
pub const MAX_VALUE: usize = 200;
/// The longest prompt of `ai`, in bytes.
pub const MAX_PROMPT: usize = 16 * 1024;
/// The longest body (the text piped into `wsh ai`), in bytes.
pub const MAX_STDIN: usize = 1024 * 1024;
/// How many requests are handled at once.
const MAX_CLIENTS: usize = 8;
/// How many streams run at once. They count against [`MAX_CLIENTS`] too, so the rest stays free for the shell hooks.
const MAX_STREAMS: usize = 2;
/// How long a request line, and after it an input, may take to arrive before the connection is dropped.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// What a remote pane is refused with when it asks for a command outside its scope.
pub const REMOTE_REFUSED: &str = "not available over a remote connection";
/// How many requests a remote pane may send in [`REMOTE_WINDOW`].
pub const REMOTE_REQUESTS: usize = 20;
/// The window of [`REMOTE_REQUESTS`].
pub const REMOTE_WINDOW: Duration = Duration::from_secs(10);

/// What a Windows client says when the program at the other end of the pipe does not run as the client's own user, or
/// when that cannot be found out. Nothing has been sent to it then.
pub const FOREIGN_SERVER: &str = "the program serving this pipe is not yours";

/// Refusal texts that tests and clients rely on.
const PROMPT_TOO_LONG: &str = "the prompt is longer than 16384 bytes or has a NUL";
const INPUT_TOO_LONG: &str = "the input is longer than 1048576 bytes";
const NOTHING_TO_ASK: &str = "there is nothing to ask: give a prompt or pipe text in";
const BUSY_STREAMS: &str = "busy: wsh ai requests are running already; try again when one has ended";
const NO_REQUEST_IN_TIME: &str = "no request arrived in time";

/// What `wsh` can ask.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Cmd {
    /// Show a file in a preview beside the pane.
    View { path: String },
    /// Open a file in the editor beside the pane.
    Edit { path: String },
    /// Set a property of the pane. `key` is `title`.
    Setmeta { key: String, value: String },
    /// A command the shell ran, for the history. The app decides whether it is worth keeping.
    Hist { line: String, cwd: String, exit: Option<i32> },
    /// Ask the app to open its history search for the pane.
    HistOpen,
    /// Ask the model of the running app. `prompt` is the text as typed; `stdin_bytes` is the length of the text that follows
    /// the request line.
    Ai { prompt: String, stdin_bytes: u32 },
    /// Nothing: asks whether the app answers.
    Ping,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub token: String,
    /// The pane the command was typed in, as `wsh` read it from `HOLZWAVE_PANE`. A server takes the pane from the token and
    /// ignores what is written here.
    pub pane: Option<u64>,
    #[serde(flatten)]
    pub cmd: Cmd,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    pub message: String,
}

impl std::fmt::Debug for Request {
    /// The token is a secret: it never shows in a debug print.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request").field("token", &format_args!("<hidden>")).field("pane", &self.pane).field("cmd", &self.cmd).finish()
    }
}

impl Cmd {
    /// Whether the command answers with a stream (and so carries a body).
    pub fn is_stream(&self) -> bool {
        matches!(self, Cmd::Ai { .. })
    }

    /// The length in bytes of the body that follows the request line.
    pub fn body_len(&self) -> usize {
        match self {
            Cmd::Ai { stdin_bytes, .. } => *stdin_bytes as usize,
            _ => 0,
        }
    }

    /// Whether a request that arrives through an SSH forward may ask this command: `ping`, `view`, `edit` and `setmeta`.
    /// Every other command is refused in the remote scope ([`serve_remote`]). There is no wildcard arm on purpose: a
    /// command added to the enum does not compile until it is given a decision here.
    pub fn allowed_remote(&self) -> bool {
        match self {
            Cmd::Ping | Cmd::View { .. } | Cmd::Edit { .. } | Cmd::Setmeta { .. } => true,
            Cmd::Hist { .. } | Cmd::HistOpen | Cmd::Ai { .. } => false,
        }
    }

    /// Whether the command is well formed: sizes and characters. The app checks what it means.
    pub fn check(&self) -> Result<(), String> {
        let path_ok = |p: &str| !p.is_empty() && p.len() <= MAX_PATH && !p.contains('\0');
        match self {
            Cmd::View { path } | Cmd::Edit { path } if !path_ok(path) => Err("the path is empty, too long or has a NUL".into()),
            Cmd::Setmeta { key, value } => {
                if key != "title" {
                    return Err(format!("unknown property {key:?}; the property is `title`"));
                }
                if value.chars().count() > MAX_VALUE || value.chars().any(char::is_control) {
                    return Err(format!("the title is longer than {MAX_VALUE} characters or has a control character"));
                }
                Ok(())
            }
            Cmd::Hist { line, cwd, .. } => {
                if line.is_empty() || line.len() > MAX_HIST || cwd.len() > MAX_PATH {
                    return Err("the command or the directory is empty or too long".into());
                }
                Ok(())
            }
            Cmd::Ai { prompt, stdin_bytes } => {
                if prompt.len() > MAX_PROMPT || prompt.contains('\0') {
                    return Err(PROMPT_TOO_LONG.into());
                }
                if *stdin_bytes as usize > MAX_STDIN {
                    return Err(INPUT_TOO_LONG.into());
                }
                if prompt.trim().is_empty() && *stdin_bytes == 0 {
                    return Err(NOTHING_TO_ASK.into());
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// What the app does with a command. `Ok` is the text `wsh` prints, `Err` the reason it exits with an error.
pub trait Handler: Send + Sync {
    fn handle(&self, pane: Option<u64>, cmd: Cmd) -> Result<String, String>;

    /// A command that answers with a stream (see the module documentation): `input` is the body, `gone` tells when the
    /// client left, `out` takes the text (for standard output) and the notes (for standard error). `Ok(())` ends the stream
    /// with `end` ok, `Err(message)` with `end` not ok. A handler must return soon after `gone` fires. The default answers
    /// through [`Handler::handle`] and sends a non-empty answer as one text.
    fn handle_stream(&self, pane: Option<u64>, cmd: Cmd, input: String, gone: &Gone, out: &mut dyn Sink) -> Result<(), String> {
        let _ = (input, gone);
        let answer = self.handle(pane, cmd)?;
        if !answer.is_empty() {
            out.text(&answer).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// A new random token: 128 bits as hex.
pub fn new_token() -> io::Result<String> {
    use std::fmt::Write;
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| io::Error::other(format!("no random bytes: {e}")))?;
    Ok(raw.iter().fold(String::with_capacity(32), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    }))
}

/// What every name of a pipe starts with.
const PIPE_PREFIX: &str = "holzwave-";

/// A new name for the pipe of one run on Windows: `holzwave-` and 128 random bits as 32 lowercase hex digits.
pub fn random_pipe_name() -> io::Result<String> {
    Ok(format!("{PIPE_PREFIX}{}", new_token()?))
}

/// Whether `name` has exactly the shape [`random_pipe_name`] gives. A Windows client connects to no other name, so a value
/// of `HOLZWAVE_SOCKET` cannot point it at a path, another machine or a pipe of another program's naming.
pub fn is_pipe_name(name: &str) -> bool {
    name.strip_prefix(PIPE_PREFIX)
        .is_some_and(|bits| bits.len() == 32 && bits.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// Compare two secrets without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().min(b.len()) {
        diff |= usize::from(a[i] ^ b[i]);
    }
    diff == 0
}

/// Where the app listens, as a client finds it: the folder that holds the socket of this computer (`HOLZWAVE_IPC`), or one
/// socket by itself (`HOLZWAVE_SOCKET`: the end of a reverse forward on a remote host, or the pipe of this computer on
/// Windows). This is the one place that decides how a name is made from either; [`connect`], [`request`] and
/// [`stream_request`] are the folder forms of the `_at` functions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// The folder of the app's socket (`ipc.sock` in it). Windows picks its pipe name at random, so a folder does not lead
    /// to the pipe there and connecting to this fails.
    Dir(PathBuf),
    /// The path of a Unix socket; on Windows the name of a pipe, which must pass [`is_pipe_name`].
    Socket(PathBuf),
}

impl From<&Path> for Endpoint {
    fn from(dir: &Path) -> Self {
        Endpoint::Dir(dir.to_path_buf())
    }
}

/// The longest socket path: `sun_path` is about 104 bytes on macOS and 108 on Linux.
const MAX_SOCKET_PATH: usize = 100;

/// A socket before it becomes a name of the system. The platform is an argument, so the Windows rules are tested everywhere.
#[derive(Debug, PartialEq, Eq)]
enum Address {
    /// The file of a Unix domain socket.
    File(PathBuf),
    /// The name of a Windows pipe, without the `\\.\pipe\` in front.
    Pipe(String),
}

impl Address {
    /// What a new server listens on. On Windows a fresh random name, in which the folder has no part.
    fn listen(windows: bool, dir: &Path) -> io::Result<Address> {
        if windows { random_pipe_name().map(Address::Pipe) } else { Address::in_folder(dir) }
    }

    /// What a client of `endpoint` connects to.
    fn of(windows: bool, endpoint: &Endpoint) -> io::Result<Address> {
        match endpoint {
            Endpoint::Dir(_) if windows => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "HOLZWAVE_SOCKET is not set, and on Windows the folder does not name the pipe",
            )),
            Endpoint::Dir(dir) => Address::in_folder(dir),
            Endpoint::Socket(name) if windows => match name.to_str().filter(|name| is_pipe_name(name)) {
                Some(name) => Ok(Address::Pipe(name.to_owned())),
                None => Err(io::Error::new(io::ErrorKind::InvalidInput, "HOLZWAVE_SOCKET is not the name of a holzWave pipe")),
            },
            Endpoint::Socket(path) => {
                if path.as_os_str().len() > MAX_SOCKET_PATH {
                    return Err(io::Error::other("the socket path is too long"));
                }
                Ok(Address::File(path.clone()))
            }
        }
    }

    fn in_folder(dir: &Path) -> io::Result<Address> {
        let path = dir.join("ipc.sock");
        if path.as_os_str().len() > MAX_SOCKET_PATH {
            return Err(io::Error::other("the socket path is too long; set XDG_RUNTIME_DIR to a shorter one"));
        }
        Ok(Address::File(path))
    }

    fn name(&self) -> io::Result<interprocess::local_socket::Name<'static>> {
        let name = match self {
            Address::File(path) => path.as_path().to_fs_name::<GenericFilePath>(),
            Address::Pipe(pipe) => pipe.as_str().to_ns_name::<GenericNamespaced>(),
        };
        name.map(interprocess::local_socket::Name::into_owned)
    }
}

/// Read one line of at most [`MAX_LINE`] bytes, for a client that reads one answer.
fn read_line(stream: &mut impl Read) -> io::Result<String> {
    read_bounded_line(&mut BufReader::new(stream))
}

/// Read one line of at most [`MAX_LINE`] bytes through `reader`. Whatever the reader buffered beyond the newline stays in
/// it, so a body that follows the line is read through the same reader.
fn read_bounded_line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    (&mut *reader).take(MAX_LINE as u64 + 1).read_line(&mut line)?;
    if line.len() > MAX_LINE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the request is too long"));
    }
    Ok(line)
}

/// Let the next read of `recv` end by `until`: the receive timeout of the socket is set to what is left. A time under a
/// millisecond could mean none at all.
#[cfg(not(windows))]
fn allow_until(recv: &RecvHalf, until: Instant) -> io::Result<()> {
    let left = until.saturating_duration_since(Instant::now());
    let _ = recv.set_timeout(Some(left.max(Duration::from_millis(1))));
    Ok(())
}

/// Let the next read of `recv` end by `until`: a read of a pipe cannot be given a time, so the wait comes before it. The
/// server is the only reader of its end, so a read after this returns at once.
#[cfg(windows)]
fn allow_until(recv: &RecvHalf, until: Instant) -> io::Result<()> {
    match winpipe::wait_for_data(recv, Some(until), &|| false)? {
        winpipe::Waited::Data | winpipe::Waited::End => Ok(()),
        winpipe::Waited::TimedOut | winpipe::Waited::Stopped => Err(io::ErrorKind::TimedOut.into()),
    }
}

/// Read at most `limit` bytes through `reader`, all of them by `until`: the timeout of a receive starts again with every
/// byte, so before each one the stream is given only what is left ([`allow_until`]). Stops at the end of the stream, at `limit`, or after
/// the byte `stop`, which is kept; what follows it stays in `reader`. An error of kind `TimedOut` says that `until` passed.
fn read_by(reader: &mut BufReader<RecvHalf>, limit: usize, stop: Option<u8>, until: Instant) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while bytes.len() < limit {
        if reader.buffer().is_empty() {
            if Instant::now() >= until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            allow_until(reader.get_ref(), until)?;
        }
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            break;
        }
        let room = available.len().min(limit - bytes.len());
        let found = stop.and_then(|stop| available[..room].iter().position(|b| *b == stop));
        let take = found.map_or(room, |at| at + 1);
        bytes.extend_from_slice(&available[..take]);
        reader.consume(take);
        if found.is_some() {
            break;
        }
    }
    Ok(bytes)
}

/// [`read_bounded_line`] for the local socket, with one limit of time for the whole line.
fn read_request_line(reader: &mut BufReader<RecvHalf>, until: Instant) -> io::Result<String> {
    let bytes = read_by(reader, MAX_LINE + 1, Some(b'\n'), until)?;
    if bytes.len() > MAX_LINE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the request is too long"));
    }
    String::from_utf8(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "stream did not contain valid UTF-8"))
}

fn answer(stream: &mut impl Write, ok: bool, message: impl Into<String>) {
    let mut line = serde_json::to_string(&Response { ok, message: message.into() }).unwrap_or_default();
    line.push('\n');
    let _ = stream.write_all(line.as_bytes());
}

fn serve_one(stream: Stream, tokens: &PaneTokens, handler: &dyn Handler, limits: &Limits, streams: &Arc<AtomicUsize>) {
    let (recv, mut send) = stream.split();
    let mut reader = BufReader::new(recv);
    // A connection whose request is not there in time is dropped.
    let line = match read_request_line(&mut reader, Instant::now() + limits.read_timeout) {
        Ok(l) => l,
        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
            return answer(&mut send, false, NO_REQUEST_IN_TIME);
        }
        Err(e) => return answer(&mut send, false, e.to_string()),
    };
    // The token first: a request that does not carry one of a running pane is not looked at any further.
    let value: serde_json::Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(_) => return answer(&mut send, false, "not a valid request"),
    };
    let Some(pane) = value.get("token").and_then(|t| t.as_str()).and_then(|t| tokens.pane_of(t)) else {
        return answer(&mut send, false, "refused: wsh must run in a holzWave terminal (the token is missing or wrong)");
    };
    // The structure of the request type ignores members it does not know; an `ai` request is held to its five names, so a
    // request that carries `consent: true` or the like fails before any handler.
    if let Some(key) = stream::stray_member(&value) {
        return answer(&mut send, false, format!("unknown field `{key}` in an ai request"));
    }
    let request = match serde_json::from_value::<Request>(value) {
        // The pane is the one of the token from here on, whatever the request says.
        Ok(r) => Request { pane: Some(pane), ..r },
        Err(e) => return answer(&mut send, false, format!("unknown command: {e}")),
    };
    if let Err(why) = request.cmd.check() {
        return answer(&mut send, false, why);
    }
    if request.cmd.is_stream() {
        return stream::serve(reader, send, request, handler, limits, streams);
    }
    match handler.handle(request.pane, request.cmd) {
        Ok(m) => answer(&mut send, true, m),
        Err(e) => answer(&mut send, false, e),
    }
}

/// How many requests may be accepted in a window. One per pane in the remote scope; it counts only requests that passed the
/// token and the scope, so a flood of refused ones neither uses it up nor is helped by it.
pub struct RateLimit {
    max: usize,
    window: Duration,
    accepted: Mutex<VecDeque<Instant>>,
}

impl RateLimit {
    /// At most `max` requests in any `window`.
    pub fn new(max: usize, window: Duration) -> Self {
        Self { max, window, accepted: Mutex::new(VecDeque::new()) }
    }

    /// Whether a request at `now` is inside the budget. A request that is let in is counted; one that is not, is not.
    pub fn allow(&self, now: Instant) -> bool {
        let mut accepted = self.accepted.lock().unwrap_or_else(PoisonError::into_inner);
        while accepted.front().is_some_and(|at| now.saturating_duration_since(*at) >= self.window) {
            accepted.pop_front();
        }
        if accepted.len() >= self.max {
            return false;
        }
        accepted.push_back(now);
        true
    }
}

/// Answer one request that arrived through an SSH forward (see the module documentation, "The remote scope").
///
/// The order is fixed: one bounded line is read; the token is checked in constant time before the line is looked at any
/// further; the request is parsed; the scope is checked ([`Cmd::allowed_remote`]), so a command outside it is refused
/// before its own checks, before the budget and before a body is read; then the budget ([`RateLimit`]); then the command's
/// own checks; then the handler, with `pane` (the caller's, never the request's). Exactly one answer line is written.
pub fn serve_remote(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    token: &str,
    pane: u64,
    handler: &dyn Handler,
    limit: &RateLimit,
) {
    let line = match read_bounded_line(reader) {
        Ok(line) => line,
        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
            return answer(writer, false, NO_REQUEST_IN_TIME);
        }
        Err(e) => return answer(writer, false, e.to_string()),
    };
    let value: serde_json::Value = match serde_json::from_str(&line) {
        Ok(value) => value,
        Err(_) => return answer(writer, false, "not a valid request"),
    };
    if !value.get("token").and_then(|t| t.as_str()).is_some_and(|t| same(t, token)) {
        return answer(writer, false, "refused: wsh must run in a holzWave terminal (the token is missing or wrong)");
    }
    let request: Request = match serde_json::from_value(value) {
        Ok(request) => request,
        Err(e) => return answer(writer, false, format!("unknown command: {e}")),
    };
    if !request.cmd.allowed_remote() {
        return answer(writer, false, REMOTE_REFUSED);
    }
    if !limit.allow(Instant::now()) {
        return answer(writer, false, "busy");
    }
    if let Err(why) = request.cmd.check() {
        return answer(writer, false, why);
    }
    match handler.handle(Some(pane), request.cmd) {
        Ok(message) => answer(writer, true, message),
        Err(message) => answer(writer, false, message),
    }
}

/// A running server. Dropping it stops accepting.
#[derive(Debug)]
pub struct Server {
    stop: Arc<AtomicBool>,
    dir: PathBuf,
    /// The name of the pipe it listens on (Windows only).
    pipe: Option<String>,
}

impl Server {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// On Windows the name of the pipe of this run, which the panes get in `HOLZWAVE_SOCKET`. `None` elsewhere, where the
    /// folder says where the socket is.
    pub fn endpoint(&self) -> Option<&str> {
        self.pipe.as_deref()
    }

    /// How a client reaches this server, on every platform.
    pub fn client_endpoint(&self) -> Endpoint {
        match &self.pipe {
            Some(pipe) => Endpoint::Socket(pipe.into()),
            None => Endpoint::Dir(self.dir.clone()),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // A connection wakes the blocked accept; the socket file goes.
        let _ = connect_endpoint(&self.client_endpoint());
        let _ = std::fs::remove_file(self.dir.join("ipc.sock"));
    }
}

/// How many connections run at once and how long a silent one is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Requests of every kind that are handled at once.
    pub clients: usize,
    /// Streams that run at once; they are part of `clients`, so `clients - streams` slots stay for the others.
    pub streams: usize,
    /// How long a request line, and after it an input, may take to arrive.
    pub read_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { clients: MAX_CLIENTS, streams: MAX_STREAMS, read_timeout: READ_TIMEOUT }
    }
}

/// A place in a counted pool, given back when the guard is dropped (so a panic or a failed thread start leaks none).
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(counter: &Arc<AtomicUsize>, max: usize) -> Option<Slot> {
        if counter.fetch_add(1, Ordering::SeqCst) >= max {
            counter.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Slot(counter.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Make the directory (only its user may enter it) and listen in it, with the default [`Limits`]. When a server that runs
/// listens there already (a second app of the same user), this one listens in a folder of its own inside it
/// ([`Server::dir`] says which). On Windows the server listens on a new pipe name ([`Server::endpoint`]) and not in the
/// directory. A request counts for the pane that `tokens` has its token for.
pub fn serve(dir: &Path, tokens: Arc<PaneTokens>, handler: Arc<dyn Handler>) -> io::Result<Server> {
    serve_with(dir, tokens, handler, Limits::default())
}

/// [`serve`] with other [`Limits`].
pub fn serve_with(dir: &Path, tokens: Arc<PaneTokens>, handler: Arc<dyn Handler>, limits: Limits) -> io::Result<Server> {
    make_private_dir(dir)?;
    let mut dir = dir.to_path_buf();
    // Removing the socket of an app that runs would cut its terminals off from it.
    if !cfg!(windows) && connect(&dir).is_ok() {
        dir = dir.join(std::process::id().to_string());
        make_private_dir(&dir)?;
    }
    let dir = dir.as_path();
    // A socket left by a crashed run is not a reason to refuse to start.
    if !cfg!(windows) {
        let _ = std::fs::remove_file(dir.join("ipc.sock"));
    }
    let address = Address::listen(cfg!(windows), dir)?;
    // A named pipe turns remote clients away unless it is asked to take them, which is never done here.
    let options = ListenerOptions::new().name(address.name()?);
    // Without the descriptor the pipe would get the default one of Windows, so a failure to build it stops the server.
    #[cfg(windows)]
    let options = {
        use interprocess::os::windows::local_socket::ListenerOptionsExt as _;
        options.security_descriptor(winpipe::owner_only()?)
    };
    let listener = options.create_sync()?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let active = Arc::new(AtomicUsize::new(0));
    let streams = Arc::new(AtomicUsize::new(0));
    thread::Builder::new().name("holzwave-ipc".into()).spawn(move || {
        for stream in listener.incoming() {
            if flag.load(Ordering::SeqCst) {
                return;
            }
            let Ok(stream) = stream else { continue };
            let Some(slot) = Slot::take(&active, limits.clients) else {
                let mut stream = stream;
                answer(&mut stream, false, "busy");
                continue;
            };
            let (tokens, handler, streams) = (tokens.clone(), handler.clone(), streams.clone());
            // The slot moves into the thread: it is given back when the thread ends, however it ends, and when the thread
            // cannot start the closure (and the slot with it) is dropped.
            let _ = thread::Builder::new().name("holzwave-ipc-client".into()).spawn(move || {
                let _slot = slot;
                serve_one(stream, &tokens, &*handler, &limits, &streams);
            });
        }
    })?;
    let pipe = match address {
        Address::Pipe(pipe) => Some(pipe),
        Address::File(_) => None,
    };
    Ok(Server { stop, dir: dir.to_path_buf(), pipe })
}

#[cfg(unix)]
fn make_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    // A link is not taken: whoever made it can point it elsewhere afterwards, and `wsh` would follow with the token.
    if !std::fs::symlink_metadata(dir)?.is_dir() {
        return Err(io::Error::other("the folder of the socket is a link"));
    }
    // A directory that was there before keeps its mode otherwise.
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn make_private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// Connect to the app whose socket is in `dir`. Not on Windows, where a folder names no pipe ([`Endpoint::Dir`]).
pub fn connect(dir: &Path) -> io::Result<Stream> {
    connect_endpoint(&Endpoint::from(dir))
}

/// Connect to the app at `endpoint`. On Windows a pipe that is served by another user is refused ([`FOREIGN_SERVER`]).
pub fn connect_endpoint(endpoint: &Endpoint) -> io::Result<Stream> {
    let stream = Stream::connect(Address::of(cfg!(windows), endpoint)?.name()?)?;
    // Before the caller can write a byte: a request carries the token, and a server that has read from a pipe may act in
    // the name of its client.
    #[cfg(windows)]
    winpipe::check_server_owner(&stream)?;
    Ok(stream)
}

/// Send one request and read the answer. A command that streams needs [`stream_request`].
pub fn request(dir: &Path, request: &Request) -> io::Result<Response> {
    request_at(&Endpoint::from(dir), request)
}

/// [`request`] to an [`Endpoint`].
pub fn request_at(endpoint: &Endpoint, request: &Request) -> io::Result<Response> {
    if request.cmd.is_stream() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "this command streams; use stream_request"));
    }
    let mut stream = connect_endpoint(endpoint)?;
    let mut line = serde_json::to_string(request).map_err(io::Error::other)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let answer = read_line(&mut stream)?;
    serde_json::from_str(&answer).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the app sent no valid answer"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Echo(Mutex<Vec<(Option<u64>, Cmd)>>);

    impl Handler for Echo {
        fn handle(&self, pane: Option<u64>, cmd: Cmd) -> Result<String, String> {
            self.0.lock().unwrap().push((pane, cmd.clone()));
            match cmd {
                Cmd::View { path } if path == "/boom" => Err("no such file".into()),
                _ => Ok("done".into()),
            }
        }
    }

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hw-ipc-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// One pane, number 3, with this token.
    fn only(token: &str) -> Arc<PaneTokens> {
        Arc::new(PaneTokens::fixed_for_tests([(3, token)]))
    }

    fn req(token: &str, pane: Option<u64>, cmd: Cmd) -> Request {
        Request { token: token.into(), pane, cmd }
    }

    #[test]
    fn a_command_with_the_token_reaches_the_handler_and_its_answer_comes_back() {
        let d = dir("a");
        let echo = Arc::new(Echo(Mutex::default()));
        let server = serve(&d, only("secret"), echo.clone()).unwrap();
        let at = server.client_endpoint();
        let ok = request_at(&at, &req("secret", Some(3), Cmd::View { path: "/a/b".into() })).unwrap();
        assert_eq!(ok, Response { ok: true, message: "done".into() });
        assert_eq!(echo.0.lock().unwrap().as_slice(), &[(Some(3), Cmd::View { path: "/a/b".into() })]);
        let err = request_at(&at, &req("secret", None, Cmd::View { path: "/boom".into() })).unwrap();
        assert_eq!(err, Response { ok: false, message: "no such file".into() });
        assert!(request_at(&at, &req("secret", None, Cmd::Ping)).unwrap().ok);
    }

    #[test]
    fn a_wrong_or_missing_token_is_refused_and_the_handler_never_runs() {
        let d = dir("b");
        let echo = Arc::new(Echo(Mutex::default()));
        let server = serve(&d, only("secret"), echo.clone()).unwrap();
        let at = server.client_endpoint();
        let r = request_at(&at, &req("guess", None, Cmd::Ping)).unwrap();
        assert!(!r.ok && r.message.contains("refused"));
        let mut stream = connect_endpoint(&at).unwrap();
        stream.write_all(b"{\"cmd\":\"view\",\"path\":\"/x\"}\n").unwrap();
        let answer = read_line(&mut stream).unwrap();
        assert!(answer.contains("refused"), "{answer}");
        assert!(echo.0.lock().unwrap().is_empty());
    }

    /// Sends `cmd` with `token`, naming `pane`, whichever way the command is answered.
    fn send(at: &Endpoint, token: &str, pane: Option<u64>, cmd: Cmd) -> (bool, String) {
        let request = req(token, pane, cmd);
        if request.cmd.is_stream() {
            let outcome = stream_request_at(at, &request, b"", &mut |_| Ok(())).unwrap();
            return (outcome.ok, outcome.message);
        }
        let answer = request_at(at, &request).unwrap();
        (answer.ok, answer.message)
    }

    #[test]
    fn a_request_counts_for_the_pane_of_its_token_whatever_pane_it_names() {
        let d = dir("pane");
        let echo = Arc::new(Echo(Mutex::default()));
        let tokens = Arc::new(PaneTokens::new());
        let (one, two) = (tokens.issue(1).unwrap(), tokens.issue(2).unwrap());
        let server = serve(&d, tokens, echo.clone()).unwrap();
        let at = server.client_endpoint();
        let mut wrong = Vec::new();
        for cmd in every_command() {
            for (token, pane, other) in [(&one, 1, 2), (&two, 2, 1)] {
                for named in [Some(other), None, Some(pane), Some(u64::MAX)] {
                    let (ok, message) = send(&at, token, named, cmd.clone());
                    assert!(ok, "{cmd:?}: {message}");
                    let seen = std::mem::take(&mut *echo.0.lock().unwrap());
                    if seen != [(Some(pane), cmd.clone())] {
                        wrong.push(format!("pane {pane} named {named:?}: {seen:?}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_token_that_is_unknown_empty_replaced_or_revoked_is_refused_for_every_command() {
        let d = dir("old");
        let echo = Arc::new(Echo(Mutex::default()));
        let tokens = Arc::new(PaneTokens::new());
        let (replaced, revoked) = (tokens.issue(1).unwrap(), tokens.issue(2).unwrap());
        let server = serve(&d, tokens.clone(), echo.clone()).unwrap();
        let at = server.client_endpoint();
        assert!(send(&at, &replaced, None, Cmd::Ping).0 && send(&at, &revoked, None, Cmd::Ping).0, "both work at first");
        echo.0.lock().unwrap().clear();
        let current = tokens.issue(1).unwrap();
        tokens.revoke(2);

        let refused = "refused: wsh must run in a holzWave terminal (the token is missing or wrong)";
        for token in ["", "guess", &current[1..], &replaced, &revoked] {
            for cmd in every_command() {
                assert_eq!(send(&at, token, Some(1), cmd.clone()), (false, refused.to_owned()), "{cmd:?}");
            }
        }
        assert!(echo.0.lock().unwrap().is_empty(), "no handler ran");
        assert!(send(&at, &current, None, Cmd::Ping).0);
    }

    #[test]
    fn the_debug_output_of_a_server_holds_no_token() {
        let d = dir("dbg");
        let server = serve(&d, only("s3cr3t-token-value"), Arc::new(Echo(Mutex::default()))).unwrap();
        for shown in [format!("{server:?}"), format!("{server:#?}")] {
            assert!(!shown.contains("s3cr3t"), "{shown}");
        }
    }

    #[test]
    fn malformed_oversized_and_unknown_requests_are_answered_not_crashed_on() {
        let d = dir("c");
        let echo = Arc::new(Echo(Mutex::default()));
        let server = serve(&d, only("secret"), echo.clone()).unwrap();
        let at = server.client_endpoint();
        for (line, expect) in [
            ("not json\n".to_owned(), "not a valid request"),
            ("{\"token\":\"secret\",\"cmd\":\"rm\"}\n".to_owned(), "unknown command"),
            (format!("{}\n", "x".repeat(MAX_LINE + 10)), "too long"),
        ] {
            let mut stream = connect_endpoint(&at).unwrap();
            stream.write_all(line.as_bytes()).unwrap();
            let answer = read_line(&mut stream).unwrap();
            assert!(answer.contains(expect), "{answer}");
        }
        let bad = request_at(&at, &req("secret", None, Cmd::Setmeta { key: "cwd".into(), value: "x".into() })).unwrap();
        assert!(!bad.ok);
        let bad = request_at(&at, &req("secret", None, Cmd::Edit { path: "a\0b".into() })).unwrap();
        assert!(!bad.ok);
        assert!(echo.0.lock().unwrap().is_empty());
    }

    #[test]
    fn tokens_are_32_hex_characters_and_differ() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert!(a.len() == 32 && a.bytes().all(|c| c.is_ascii_hexdigit()) && a != b);
    }

    #[test]
    fn a_pipe_name_is_the_prefix_and_128_random_bits_and_differs_each_time() {
        let (a, b) = (random_pipe_name().unwrap(), random_pipe_name().unwrap());
        assert_ne!(a, b);
        for name in [a, b] {
            let hex = name.strip_prefix("holzwave-").unwrap_or_default();
            assert!(hex.len() == 32 && hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')), "{name}");
            assert!(is_pipe_name(&name), "{name}");
        }
    }

    #[test]
    fn only_that_shape_is_a_pipe_name() {
        let hex = "0123456789abcdef0123456789abcdef";
        assert!(is_pipe_name(&format!("holzwave-{hex}")));
        for other in [
            String::new(),
            "holzwave-".to_owned(),
            hex.to_owned(),
            "/tmp/holzwave/ipc.sock".to_owned(),
            format!("holzwave-{}", &hex[1..]),
            format!("holzwave-{hex}0"),
            format!("holzwave-{}", hex.to_uppercase()),
            format!("Holzwave-{hex}"),
            format!("holzwave-{}g", &hex[1..]),
            format!("holzwave-{}\\", &hex[1..]),
            format!("holzwave-{}\0", &hex[1..]),
            format!("holzwave-{}\u{e9}", &hex[2..]),
            format!("holzwave-{hex}\n"),
            format!(r"\\.\pipe\holzwave-{hex}"),
            format!(r"\\host\pipe\holzwave-{hex}"),
        ] {
            assert!(!is_pipe_name(&other), "{other:?}");
        }
    }

    #[test]
    fn what_windows_listens_on_does_not_come_from_the_folder() {
        let dir = Path::new("/Users/someone/AppData/Roaming/holzwave/ipc");
        let names: Vec<String> = (0..2)
            .map(|_| match Address::listen(true, dir).unwrap() {
                Address::Pipe(name) => name,
                Address::File(path) => panic!("Windows listens on a pipe, not on {path:?}"),
            })
            .collect();
        assert!(is_pipe_name(&names[0]) && is_pipe_name(&names[1]) && names[0] != names[1], "{names:?}");
        assert_eq!(Address::listen(false, Path::new("/run/x")).unwrap(), Address::File("/run/x/ipc.sock".into()));
    }

    #[test]
    fn a_client_on_windows_takes_a_pipe_name_and_nothing_else() {
        let name = random_pipe_name().unwrap();
        let named = Endpoint::Socket(name.clone().into());
        assert_eq!(Address::of(true, &named).unwrap(), Address::Pipe(name));
        let forged = Address::of(true, &Endpoint::Socket("/tmp/x/ipc.sock".into())).unwrap_err();
        assert_eq!(forged.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(forged.to_string(), "HOLZWAVE_SOCKET is not the name of a holzWave pipe");
        let folder = Address::of(true, &Endpoint::Dir("/tmp/x".into())).unwrap_err();
        assert_eq!(folder.kind(), io::ErrorKind::Unsupported);
        assert_eq!(folder.to_string(), "HOLZWAVE_SOCKET is not set, and on Windows the folder does not name the pipe");
        // Elsewhere both stay what they were: a path.
        let socket = Address::of(false, &Endpoint::Socket("/tmp/f.sock".into())).unwrap();
        assert_eq!(socket, Address::File("/tmp/f.sock".into()));
        let dir = Address::of(false, &Endpoint::Dir("/tmp/d".into())).unwrap();
        assert_eq!(dir, Address::File("/tmp/d/ipc.sock".into()));
    }

    #[test]
    fn a_server_names_a_pipe_on_windows_only_and_is_reached_either_way() {
        let d = dir("ep");
        let server = serve(&d, only("secret"), Arc::new(Echo(Mutex::default()))).unwrap();
        assert_eq!(server.endpoint().is_some(), cfg!(windows));
        assert!(server.endpoint().is_none_or(is_pipe_name));
        assert!(request_at(&server.client_endpoint(), &req("secret", None, Cmd::Ping)).unwrap().ok);
    }

    #[test]
    fn the_secrets_compare_exactly() {
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd") && !same("abc", "ab") && !same("", "a"));
    }

    #[cfg(unix)]
    #[test]
    fn the_directory_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("d");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _server = serve(&d, only("t"), Arc::new(Echo(Mutex::default()))).unwrap();
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn a_second_server_does_not_take_the_socket_of_one_that_runs() {
        let d = dir("2nd");
        let first = serve(&d, only("first"), Arc::new(Echo(Mutex::default()))).unwrap();
        let second = serve(&d, only("second"), Arc::new(Echo(Mutex::default()))).unwrap();
        assert_eq!(first.dir(), d);
        assert_eq!(second.dir(), d.join(std::process::id().to_string()), "a folder of its own inside the folder");
        for (server, token) in [(&first, "first"), (&second, "second")] {
            let answer = request_at(&server.client_endpoint(), &req(token, None, Cmd::Ping)).unwrap();
            assert!(answer.ok, "{token}: {answer:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_nothing_answers_on_is_taken_over() {
        let d = dir("stale");
        std::fs::create_dir_all(&d).unwrap();
        drop(std::os::unix::net::UnixListener::bind(d.join("ipc.sock")).unwrap());
        assert!(d.join("ipc.sock").exists(), "the file of the run before is still there");
        let server = serve(&d, only("t"), Arc::new(Echo(Mutex::default()))).unwrap();
        assert_eq!(server.dir(), d);
        assert!(request_at(&server.client_endpoint(), &req("t", None, Cmd::Ping)).unwrap().ok);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_place_of_the_folder_is_not_taken() {
        use std::os::unix::fs::PermissionsExt;
        let (link, target) = (dir("link"), dir("link-target"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let refused = serve(&link, only("t"), Arc::new(Echo(Mutex::default())));
        assert_eq!(refused.err().map(|e| e.to_string()).as_deref(), Some("the folder of the socket is a link"));
        assert!(!target.join("ipc.sock").exists(), "nothing was made where it points");
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755, "nor changed");
        let _ = std::fs::remove_file(&link);
    }

    #[test]
    fn a_path_that_is_too_long_for_a_socket_is_said() {
        let long = PathBuf::from("/tmp").join("x".repeat(120));
        if !cfg!(windows) {
            assert!(serve(&long, only("t"), Arc::new(Echo(Mutex::default()))).is_err());
        }
    }

    #[test]
    fn the_ai_request_names_a_prompt_and_an_input_length_and_nothing_else() {
        let r = req("t", Some(2), Cmd::Ai { prompt: "why".into(), stdin_bytes: 5 });
        let value = serde_json::to_value(&r).unwrap();
        let mut keys: Vec<&str> = value.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["cmd", "pane", "prompt", "stdin_bytes", "token"]);
        assert_eq!(value["cmd"], "ai");
        let back: Request = serde_json::from_value(value).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn the_ai_command_is_checked_for_size_text_and_emptiness() {
        let ai = |prompt: &str, n: u32| Cmd::Ai { prompt: prompt.into(), stdin_bytes: n };
        assert_eq!(ai(&"x".repeat(MAX_PROMPT + 1), 0).check(), Err(PROMPT_TOO_LONG.into()));
        assert_eq!(ai("a\0b", 0).check(), Err(PROMPT_TOO_LONG.into()));
        assert_eq!(ai("ok", MAX_STDIN as u32 + 1).check(), Err(INPUT_TOO_LONG.into()));
        assert_eq!(ai("  \n", 0).check(), Err(NOTHING_TO_ASK.into()));
        assert_eq!(ai("", 0).check(), Err(NOTHING_TO_ASK.into()));
        assert_eq!(ai(&"x".repeat(MAX_PROMPT), MAX_STDIN as u32).check(), Ok(()));
        assert_eq!(ai("", 1).check(), Ok(()), "the question may be in the input");
        assert_eq!(ai("q", 0).check(), Ok(()));
    }

    #[test]
    fn the_history_open_request_names_nothing_but_the_command() {
        let r = req("t", Some(2), Cmd::HistOpen);
        let value = serde_json::to_value(&r).unwrap();
        let mut keys: Vec<&str> = value.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["cmd", "pane", "token"]);
        assert_eq!(value["cmd"], "hist_open");
        let back: Request = serde_json::from_value(value).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn history_open_is_a_plain_command_and_passes_the_check() {
        assert!(!Cmd::HistOpen.is_stream());
        assert_eq!(Cmd::HistOpen.body_len(), 0);
        assert_eq!(Cmd::HistOpen.check(), Ok(()));
    }

    #[test]
    fn history_open_reaches_the_handler_with_the_pane() {
        let d = dir("ho");
        let echo = Arc::new(Echo(Mutex::default()));
        let server = serve(&d, only("secret"), echo.clone()).unwrap();
        let at = server.client_endpoint();
        let answer = request_at(&at, &req("secret", Some(3), Cmd::HistOpen)).unwrap();
        assert!(answer.ok, "{answer:?}");
        assert_eq!(echo.0.lock().unwrap().as_slice(), &[(Some(3), Cmd::HistOpen)]);
    }

    #[test]
    fn a_stream_command_needs_the_stream_client() {
        let d = dir("s");
        let echo = Arc::new(Echo(Mutex::default()));
        let server = serve(&d, only("secret"), echo.clone()).unwrap();
        let at = server.client_endpoint();
        let err = request_at(&at, &req("secret", None, Cmd::Ai { prompt: "hi".into(), stdin_bytes: 0 })).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(echo.0.lock().unwrap().is_empty(), "nothing was sent");
        assert!(!Cmd::Ping.is_stream() && Cmd::Ai { prompt: String::new(), stdin_bytes: 3 }.is_stream());
        assert_eq!((Cmd::Ping.body_len(), Cmd::Ai { prompt: String::new(), stdin_bytes: 3 }.body_len()), (0, 3));
    }

    /// The words that say a command decides, approves, confirms or grants something.
    const DECIDING_WORDS: [&str; 14] = [
        "decide", "decision", "approve", "approval", "consent", "grant", "allow", "deny", "confirm", "accept", "permit",
        "authorize", "authorise", "trust",
    ];

    /// The names among `names` that say a command decides, approves, confirms or grants something.
    fn deciding_words(names: &[String]) -> Vec<String> {
        names.iter().filter(|name| DECIDING_WORDS.iter().any(|w| name.to_lowercase().contains(w))).cloned().collect()
    }

    /// The identifiers in the block of the enum `name` in `source` (its doc comments left out) that say the command decides,
    /// approves, confirms or grants something.
    fn deciding_names(source: &str, name: &str) -> Vec<String> {
        let header = format!("pub enum {name} {{");
        let Some(start) = source.find(&header) else { return vec![format!("no enum named {name}")] };
        let mut found = Vec::new();
        for line in source[start + header.len()..].lines().skip(1) {
            if line == "}" {
                return found;
            }
            if line.trim_start().starts_with("//") {
                continue;
            }
            for word in line.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()) {
                if !deciding_words(&[word.to_owned()]).is_empty() {
                    found.push(word.to_owned());
                }
            }
        }
        vec![format!("the block of {name} does not end")]
    }

    #[test]
    fn no_command_of_the_local_socket_can_decide_approve_confirm_or_grant() {
        let names = deciding_names(include_str!("lib.rs"), "Cmd");
        assert!(names.is_empty(), "the socket must not decide, approve, confirm or grant: {names:?}");
    }

    #[test]
    fn the_deciding_name_guard_flags_a_synthetic_enum_and_passes_the_real_one() {
        let (a, b, c) = (["Ai", "Decide"].concat(), ["Con", "sent"].concat(), ["Grant", "Access"].concat());
        let synthetic = format!("pub enum Fake {{\n    /// A doc line that says allow.\n    {a} {{ call: String }},\n    {b},\n    {c} {{ id: u32 }},\n    Ping,\n}}\n");
        assert_eq!(deciding_names(&synthetic, "Fake"), [a, b, c]);
        assert!(deciding_names(&synthetic, "Missing")[0].starts_with("no enum"));
        assert!(deciding_names("pub enum Fake {\n    Ping,\n", "Fake")[0].contains("does not end"));
    }

    /// One value of every variant of `Cmd`. The match has no wildcard: a variant added to the enum does not compile here
    /// until it is listed, and `allowed_remote` has the same property, so a new command always gets a remote decision.
    fn every_command() -> Vec<Cmd> {
        let list = vec![
            Cmd::View { path: "/a".into() },
            Cmd::Edit { path: "/a".into() },
            Cmd::Setmeta { key: "title".into(), value: "t".into() },
            Cmd::Hist { line: "ls".into(), cwd: "/".into(), exit: Some(0) },
            Cmd::HistOpen,
            Cmd::Ai { prompt: "q".into(), stdin_bytes: 0 },
            Cmd::Ping,
        ];
        for cmd in &list {
            match cmd {
                Cmd::View { .. }
                | Cmd::Edit { .. }
                | Cmd::Setmeta { .. }
                | Cmd::Hist { .. }
                | Cmd::HistOpen
                | Cmd::Ai { .. }
                | Cmd::Ping => {}
            }
        }
        list
    }

    #[test]
    fn every_command_has_a_remote_decision() {
        let decisions: Vec<(String, bool)> =
            every_command().iter().map(|cmd| (serde_json::to_value(cmd).unwrap()["cmd"].as_str().unwrap().to_owned(), cmd.allowed_remote())).collect();
        assert_eq!(
            decisions,
            [
                ("view".to_owned(), true),
                ("edit".to_owned(), true),
                ("setmeta".to_owned(), true),
                ("hist".to_owned(), false),
                ("hist_open".to_owned(), false),
                ("ai".to_owned(), false),
                ("ping".to_owned(), true),
            ]
        );
    }

    #[test]
    fn no_remote_command_can_decide_approve_confirm_or_grant() {
        let accepted: Vec<Cmd> = every_command().into_iter().filter(Cmd::allowed_remote).collect();
        // Both spellings of every accepted command: the name on the wire and the name of the variant.
        let mut names: Vec<String> = accepted.iter().map(|cmd| serde_json::to_value(cmd).unwrap()["cmd"].as_str().unwrap().to_owned()).collect();
        names.extend(accepted.iter().map(|cmd| format!("{cmd:?}").split([' ', '{']).next().unwrap_or("").to_owned()));
        assert_eq!(accepted.len(), 4, "the remote scope has four commands");
        assert!(deciding_words(&names).is_empty(), "a remote command must not decide, approve, confirm or grant: {names:?}");
        // The matching itself flags a decision, and a name that merely contains no such word passes.
        let (consent, grant) = (["con", "sent"].concat(), ["Grant", "Access"].concat());
        assert_eq!(deciding_words(&[consent.clone(), "view".into(), grant.clone()]), [consent, grant]);
    }

    #[test]
    fn the_debug_output_of_a_request_hides_the_token() {
        let r = req("s3cr3t-token-value", Some(4), Cmd::Ai { prompt: "hello".into(), stdin_bytes: 2 });
        let shown = format!("{r:?}");
        assert!(shown.contains("hidden") && !shown.contains("s3cr3t-token-value"), "{shown}");
        assert!(shown.contains("pane"), "{shown}");
        assert!(!format!("{r:#?}").contains("s3cr3t"));
    }
}
