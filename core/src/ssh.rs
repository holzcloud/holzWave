// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! SSH as a [`Link`]: a shell on another machine, over `russh`, with a reconnect that keeps the pane.
//!
//! The pane reads and writes plain bytes; this module runs the protocol on a thread of its own with a small
//! single-threaded tokio runtime. When the connection is lost the pane stays: a line says so on its screen, what is
//! typed meanwhile is kept and the connection is made again, up to [`Reconnect::attempts`] times. Kept input is whole
//! writes and at most [`MAX_BUFFERED`] bytes: the first write that does not fit is left out with all that follows it,
//! and the pane says that not everything was kept. A shell that ends on its own, a refused login and a changed host key end the pane
//! at once, because trying again cannot change them.
//!
//! The shell runs on the session of a [`Connection`] (see [`crate::pool`]): a pane, a file browser and a command runner
//! of one saved connection share one login. Closing a pane closes its channel and leaves the session to the others.
//!
//! The output of the shell is handed to the pane through a counted queue. When more than [`HIGH_WATER`] bytes wait for
//! the pane, the shell's channel is no longer read until fewer than [`LOW_WATER`] wait, so the remote program is slowed
//! down the way a local program is by its terminal and no byte is lost. `russh` gives a channel's window back only as the
//! channel is read, so what slows the server is the window of this one channel: the files and commands of the same
//! connection go on while a pane catches up, and what is typed and a new size still leave. A pause in which the pane takes
//! nothing for [`STALL_LIMIT`] ends the shell, and the pane says why. [`MAX_BACKLOG`] stays as the last resort.
//!
//! Two things can still make the other channels wait, at most until the stall limit ends the shell: a server that answers
//! all channels through one queue (one built on this library can), and a server that sends more than [`CHANNEL_SLOTS`]
//! window notices and pieces of data in turn into a paused shell, because then the session task waits for a free slot.
//!
//! The way in is bounded too. When [`MAX_UNSENT`] bytes wait for the server to take them, the pane's writer thread waits
//! in its write, as it does for a local program that does not read; nothing is dropped or cut to make room. A write that
//! is still waiting when its shell ends is discarded whole, like what was already queued for that shell, and so is what
//! the pane had queued up behind it ([`crate::conn::ShellEnded`]).
//!
//! A pane may also carry a [`Tunnel`] ([`SshLink::attach_with`]): the socket of the app is forwarded back from the host over
//! the same login ([`crate::pool::Connection::forward`]), and the shell is started by one constant exec line that sets the
//! three variables `wsh` finds the app by ([`wrapped_shell_command`]). What arrives through the socket is handed to the
//! sink of the tunnel by [`bridge`], which bounds every connection (count, bytes, silence, life, queue) and never waits for
//! the sink, so a slow or hostile peer cannot hold up the other channels of the login.
//!
//! Secrets (a key's passphrase, a password) are given by the caller in [`SshAuth`] and are never written to disk or
//! to the screen here. Host keys are checked against holzWave's own `known_hosts` file and then against the person's
//! `~/.ssh/known_hosts`, which is only read ([`HostKeyPolicy`]). A key neither knows is shown to the person
//! ([`Prompter::confirm_host_key`]) and remembered in holzWave's file only after their yes; a changed or revoked key, and
//! a file that cannot be read or written, end the login.
//!
//! A third way to log in is the user's ssh-agent ([`SshAuth::Agent`]): the agent signs the server's challenge, so the
//! private key never enters this program and agent forwarding is never offered to the host. It is an explicit choice
//! of the connection, never a fallback from a key file or a password.
//!
//! [`SshExec`] is the other way in: it runs one command at a time per call on the host of a saved connection, on a
//! channel that asks for no terminal, no environment and no agent forwarding, and never types into a pane. It never
//! learns a host key (an unknown or changed key is refused), keeps only the last bytes of each output stream up to a
//! cap, ends a command at a time limit or when the caller cancels, and reports in an [`ExecResult`] what the command
//! printed, its exit status and how it ended ([`ExecEnd`]). A command is written at most once: a connection lost while
//! it runs is reported as [`ExecEnd::Lost`] and the command is not run again.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, mpsc};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use russh::client::{self, Handle};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{Algorithm, HashAlg, PrivateKeyWithHashAlg, PrivateKey, PublicKey, PublicKeyOrCertificate, decode_secret_key, known_hosts};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, ChannelReadHalf, ChannelWriteHalf, Sig};
use tokio::sync::{Notify, mpsc as tmpsc, watch};
use zeroize::Zeroizing;

use crate::conn::{ConnState, Link, SharedState, ShellEnded};
use crate::engine::MAX_EVENT_BYTES;
use crate::persist::read_limited;
use crate::safetext;
use crate::pool::{
    Admitted, Back, CLOSE_TIMEOUT, Connection, ForwardError, ForwardGuard, ForwardLimits, ForwardSink, ForwardedStream, Forwards, Open,
    Place, Session, ThreadCount, valid_forward_path,
};
use crate::{Error, Result};

/// The most input kept while the connection is down. More is left out, so a stuck key cannot fill the memory.
pub const MAX_BUFFERED: usize = 64 * 1024;

/// What the pane says, once in an outage, when typed input was left out.
const NOT_KEPT: &str = "Not everything you typed was kept.";

/// The most shell output that may wait for the pane to read it, in bytes: the last resort. The reading pauses at
/// [`HIGH_WATER`], and one message holds at most a window of 2 MiB, so a server that keeps to its window stays far below
/// it. Past it the shell's channel is closed and the pane says that the output piled up faster than it could be shown.
pub const MAX_BACKLOG: usize = 16 * 1024 * 1024;

/// With this much shell output waiting for the pane, the shell's channel is no longer read.
pub const HIGH_WATER: usize = 4 * 1024 * 1024;

/// A paused shell is read again once less than this waits for the pane.
pub const LOW_WATER: usize = 1024 * 1024;

/// A pause in which the pane takes not one byte for this long ends the shell, so a stopped pane does not hold a remote
/// program and its output for good, nor, where the module comment says it can, the other channels of its connection.
pub const STALL_LIMIT: Duration = Duration::from_secs(30);

/// How many messages wait in one channel's queue before the session task, and with it every channel of the login, waits
/// for a free slot. Data behind data takes no slot, but every notice of a new window does, and so does the data after it.
/// A server with a small window sends such a notice for every few KiB it takes, so a paste into a paused shell whose server
/// echoes it fills the library's 100 slots after some hundred KiB. What comes back into a pause is at most the window of
/// 2 MiB, which is 256 notices and 256 pieces of data for a server that gives a notice every 8 KiB. The library sizes its
/// queue of outgoing messages by the same number.
const CHANNEL_SLOTS: usize = 1024;

/// The most bytes of input that wait for the server before the next write waits too. A single write larger than this (a
/// paste) is taken whole, and only when nothing else waits.
pub const MAX_UNSENT: usize = 256 * 1024;
/// What a small write counts for at least, so that very many tiny ones cannot grow the queue by their bookkeeping.
const MIN_UNSENT_WEIGHT: usize = 64;

/// What a pane that did not take the output is told.
const OUTPUT_PILED_UP: &str = "the output arrived faster than the pane could show it";

/// How long closing a shell channel may take before it is let go of.
const CHANNEL_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long one attempt to connect and log in may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// How to log in.
#[derive(Clone)]
pub enum SshAuth {
    /// A private key file, with its passphrase if it has one.
    Key { path: PathBuf, passphrase: Option<String> },
    /// A password.
    Password(String),
    /// The user's ssh-agent signs the login. The private key never enters this program: only the server's challenge goes
    /// to the agent and a signature comes back. Agent forwarding is never offered to the host.
    Agent {
        /// Where the agent listens. `None` finds it the way `ssh` does (`SSH_AUTH_SOCK` on Unix, the OpenSSH agent pipe on
        /// Windows) when the connection is made; `Some` is for tests and tools.
        socket: Option<PathBuf>,
        /// A public key file that picks one of the agent's keys; `None` offers the agent's keys in the order it lists
        /// them, at most [`AGENT_MAX_TRIES`].
        identity: Option<PathBuf>,
    },
    /// The server asks the questions (a password prompt of PAM, a one-time code, a token's challenge) and a person answers
    /// them through the [`Prompter`]. Nothing is kept: the answers go to this one login and are gone.
    Interactive {
        /// Who asks the person. `None` fails the login with a sentence ([`PROMPT_NO_WINDOW`]); a profile's target has none
        /// until [`crate::connections::Connections::set_prompter`] put one in.
        prompter: Option<Arc<dyn Prompter>>,
    },
}

impl std::fmt::Debug for SshAuth {
    // A secret never reaches a log line through `{:?}`. The agent's socket is not a secret but names a folder, so only the
    // name of the identity file is shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SshAuth::Agent { identity, .. } => {
                let name = identity.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
                write!(f, "Agent({})", name.as_deref().unwrap_or("none"))
            }
            SshAuth::Key { path, passphrase } => f
                .debug_struct("Key")
                .field("path", path)
                .field("passphrase", &passphrase.as_ref().map(|_| "<set>"))
                .finish(),
            SshAuth::Password(_) => f.write_str("Password(<set>)"),
            SshAuth::Interactive { .. } => f.write_str("Interactive"),
        }
    }
}

/// How many rounds of questions a server may ask in one login. A round with no prompts does not count (it is answered
/// without asking), but a server that sends [`PROMPT_EMPTY_ROUNDS`] of them in a row is cut off all the same.
pub const PROMPT_ROUNDS: usize = 3;
/// How many questions one round may hold.
pub const PROMPT_LINES: usize = 5;
/// The most characters of one question's text that the person sees.
pub const PROMPT_TEXT: usize = 200;
/// The most characters of a round's instructions that the person sees.
pub const PROMPT_INSTRUCTIONS: usize = 300;
/// The most characters of a round's name that the person sees.
pub const PROMPT_NAME: usize = 60;
/// How long the person has to answer one round.
pub const PROMPT_WAIT: Duration = Duration::from_secs(120);
/// How many rounds with no questions in them a server may send in a row.
const PROMPT_EMPTY_ROUNDS: usize = 8;
/// What a question with no text becomes.
const PROMPT_BLANK: &str = "Answer";

/// The sentences of an interactive login. Each is a constant: no answer and no text of the server can be in one.
pub const PROMPT_CANCELLED: &str = "the login was cancelled";
pub const PROMPT_TIMED_OUT: &str = "no answer was given in time";
pub const PROMPT_TOO_MANY: &str = "the server asked too many questions";
/// What a background opener (a monitor, a command) says when the connection needs a person's answer first.
pub const PROMPT_BACKGROUND: &str = "this connection asks for a login code; open a pane on it first";
pub const PROMPT_NO_WINDOW: &str = "this connection needs a window to ask in";
const PROMPT_WRONG_COUNT: &str = "the answers do not match the questions";

/// One question of the server, as the person sees it: cleaned and bounded by [`clean_server_text`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptLine {
    pub text: String,
    /// True when what the person types may be shown; false for a password or a code that must stay hidden.
    pub echo: bool,
}

/// One round of questions of the server, for the person. Every text is already cleaned and bounded; none of it is a
/// holzWave sentence. `connection` is the id of the saved connection (stamped by the program that owns the profiles, never
/// by the server), so the dialog can say whose login it is from the person's own list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptRound {
    pub connection: String,
    /// The host the login goes to, as the person saved it.
    pub host: String,
    pub name: String,
    pub instructions: String,
    pub prompts: Vec<PromptLine>,
}

/// What the person did with a round.
pub enum PromptAnswer {
    /// One answer per question, in the order of the questions.
    Answers(Vec<String>),
    /// The person gave up, or the window that asks is gone.
    Cancelled,
}

impl std::fmt::Debug for PromptAnswer {
    // An answer is a password or a code: only how many there are can be printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PromptAnswer::Answers(answers) => write!(f, "Answers(<{} hidden>)", answers.len()),
            PromptAnswer::Cancelled => f.write_str("Cancelled"),
        }
    }
}

/// What a pane or a file browser says when the person did not trust a new host key, or when there is nobody to ask.
pub const HOST_KEY_NOT_TRUSTED: &str = "The host key was not trusted, so no connection was made.";

/// A host key seen for the first time, for the person. `connection` is the id of the saved connection, stamped by the
/// program that owns the profiles; `host` and `port` are what the person saved. The type and the fingerprint are
/// computed here from the presented key: nothing in a round is a text the server wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostKeyRound {
    pub connection: String,
    pub host: String,
    pub port: u16,
    /// The key type as OpenSSH names it, such as `ssh-ed25519`.
    pub key_type: String,
    /// `SHA256:` and the base64 digest, as `ssh-keygen -lf` prints it.
    pub fingerprint: String,
    /// The types of the other keys that holzWave's own known hosts or the person's `~/.ssh/known_hosts` hold for this host (not
    /// the revoked ones), as OpenSSH names them, sorted, each once and at most [`MAX_KNOWN_TYPES`]. Empty for a host none of the
    /// files knows: the first contact. Never a text the server wrote.
    pub known_types: Vec<String>,
}

/// The most types of other known keys a question names. Every type OpenSSH has fits.
pub const MAX_KNOWN_TYPES: usize = 8;

/// Whether `name` has the shape of a key type as OpenSSH writes one, as the page reads it.
fn is_key_type_name(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
}

/// What the person decided about a new host key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyAnswer {
    /// Remember the key and connect.
    Trust,
    /// Do not connect: the person said no, gave no answer, or could not be asked.
    Refuse,
}

/// Who asks the person. Called from a blocking task and never from a runtime worker, so it may block until the person
/// answers (the caller stops waiting after [`PROMPT_WAIT`]).
pub trait Prompter: Send + Sync {
    fn ask(&self, round: PromptRound) -> PromptAnswer;

    /// Whether to trust a host key seen for the first time. A prompter that cannot ask refuses.
    fn confirm_host_key(&self, _round: HostKeyRound) -> HostKeyAnswer {
        HostKeyAnswer::Refuse
    }
}

impl std::fmt::Debug for dyn Prompter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Prompter")
    }
}

/// Text the server wrote, made safe to show: control characters become spaces, the characters that change the direction or
/// the look of text without a mark of their own (bidirectional controls, zero-width and invisible format characters, tag
/// characters) are removed, runs of spaces become one, and at most four line breaks are kept (a longer run or a fifth break
/// becomes a space). The result has at most `max_chars` characters, cut at a character boundary, and no space at either end.
/// It is text for the person to read and never markup, a title or a holzWave sentence.
pub fn clean_server_text(text: &str, max_chars: usize) -> String {
    const MAX_BREAKS: usize = 4;
    let mut out = String::new();
    let mut chars = 0usize;
    let mut breaks = 0usize;
    // `true` while the last thing written was a space or a break (or nothing yet), so no space is doubled or leads.
    let mut gap = true;
    let mut pending = text.chars().peekable();
    while let Some(c) = pending.next() {
        if chars >= max_chars {
            break;
        }
        let c = match c {
            '\r' if pending.peek() == Some(&'\n') => continue,
            '\r' | '\n' | '\u{2028}' | '\u{2029}' | '\u{85}' => '\n',
            c if c.is_control() => ' ',
            // Bidi controls, zero-width and invisible format characters, soft hyphen, tag characters: nothing to show.
            c if safetext::is_invisible(c) => continue,
            c if c.is_whitespace() => ' ',
            c => c,
        };
        if c == '\n' {
            // No break leads, and a run of them is one. A break after a space takes the space's place.
            if out.is_empty() || out.ends_with('\n') {
                continue;
            }
            if out.ends_with(' ') {
                out.pop();
                chars -= 1;
            }
            if breaks < MAX_BREAKS {
                breaks += 1;
                out.push('\n');
            } else {
                out.push(' ');
            }
            chars += 1;
            gap = true;
            continue;
        }
        if c == ' ' {
            if gap {
                continue;
            }
            gap = true;
        } else {
            gap = false;
        }
        out.push(c);
        chars += 1;
    }
    out.truncate(out.trim_end().len());
    out
}

/// A name or a question: one line.
fn clean_line(text: &str, max_chars: usize) -> String {
    clean_server_text(text, max_chars).replace('\n', " ")
}

/// What to do with a host key that no known hosts file knows. No policy skips the check: a key that differs from a known
/// one, and a revoked key, are refused under each of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HostKeyPolicy {
    /// Show it to the person through [`SshTarget::host_key_prompter`] and remember it only when they trust it. With
    /// nobody to ask it is refused.
    #[default]
    Ask,
    /// Refuse an unknown key.
    Strict,
}

/// How often and how fast a lost connection is made again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reconnect {
    /// Attempts in a row before the pane gives up. 0 does not reconnect.
    pub attempts: u32,
    /// The wait before each attempt.
    pub delay: Duration,
}

impl Default for Reconnect {
    fn default() -> Self {
        Self { attempts: 5, delay: Duration::from_secs(3) }
    }
}

/// Where and how to connect.
#[derive(Clone, Debug)]
pub struct SshTarget {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: SshAuth,
    /// A host to go through first (`ProxyJump`). It has its own login.
    pub jump: Option<Box<SshTarget>>,
    /// A line typed into the shell once it runs, such as `tmux attach -t main`.
    pub startup: Option<String>,
    pub reconnect: Reconnect,
    /// The file that holds the known host keys. Every connection checks the server's key against it.
    pub known_hosts: PathBuf,
    /// The person's own known hosts files, as OpenSSH keeps them. They are only ever read: a key in one of them needs no
    /// question, and their changed and revoked keys are refused.
    pub person_known_hosts: Vec<PathBuf>,
    pub host_key: HostKeyPolicy,
    /// Who is asked about a new key of this host under [`HostKeyPolicy::Ask`], whatever the login method. A profile's
    /// target has none until [`crate::connections::Connections::set_prompter`] put one in.
    pub host_key_prompter: Option<Arc<dyn Prompter>>,
    /// The `TERM` the remote shell is told.
    pub term: String,
}

impl SshTarget {
    /// Whether a person has to answer questions to log in to this target: its own login or the login of any host of its
    /// jump chain is [`SshAuth::Interactive`].
    pub fn asks_a_person(&self) -> bool {
        let mut at = Some(self);
        while let Some(target) = at {
            if matches!(target.auth, SshAuth::Interactive { .. }) {
                return true;
            }
            at = target.jump.as_deref();
        }
        false
    }

    /// A target on port 22. `known_hosts` is the file its host key is checked against: there is no target without one.
    pub fn new(host: impl Into<String>, user: impl Into<String>, auth: SshAuth, known_hosts: impl Into<PathBuf>) -> Self {
        Self {
            host: host.into(),
            port: 22,
            user: user.into(),
            auth,
            jump: None,
            startup: None,
            reconnect: Reconnect::default(),
            known_hosts: known_hosts.into(),
            person_known_hosts: Vec::new(),
            host_key: HostKeyPolicy::default(),
            host_key_prompter: None,
            term: "xterm-256color".into(),
        }
    }
}

/// A pane's tunnel: the Unix socket to forward back, the environment the remote shell gets, and the code that answers what
/// arrives through the socket. The core knows nothing of what is spoken over it ([`ForwardSink`]).
#[derive(Clone)]
pub struct Tunnel {
    /// The path of the socket on the host (see [`crate::pool::valid_forward_path`]) for the first start of the shell. A start
    /// after a lost login or a failure asks for a new path of the same form, and `HOLZWAVE_SOCKET` of that shell names it.
    pub path: String,
    /// `HOLZWAVE_SOCKET`, `HOLZWAVE_TOKEN` and `HOLZWAVE_PANE`, each once, in any order ([`wrapped_shell_command`]).
    pub env: Vec<(String, String)>,
    pub sink: Arc<dyn ForwardSink>,
}

impl std::fmt::Debug for Tunnel {
    // The environment holds the token and the path holds 128 random bits of its own: neither is printed, because a
    // `PaneSpec` derives `Debug` and a debug print must never carry what authorises a request.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnel").finish_non_exhaustive()
    }
}

/// The three names of the environment, in the order the start line sets them.
const ENV_NAMES: [&str; 3] = ["HOLZWAVE_SOCKET", "HOLZWAVE_TOKEN", "HOLZWAVE_PANE"];
/// The longest value of one of them, in bytes.
const MAX_ENV_VALUE: usize = 128;

/// Whether `name` is `HOLZWAVE_` and then capitals and underscores.
fn is_env_name(name: &str) -> bool {
    name.strip_prefix("HOLZWAVE_").is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'))
}

/// The one line that starts a pane's shell on a host with its environment, as an SSH exec request. The text is a constant
/// with three values in it, and each value is 1 to [`MAX_ENV_VALUE`] bytes of letters, digits and `./_:-` (nothing a
/// POSIX shell reads as more than a word), so no value can end the quotes or add a command. There is no newline, no `!`
/// (a C shell reads it) and no backslash, and the only quotes are the two around the script. The environment is set
/// here and never typed into the shell, so no secret reaches the history file of the host.
///
/// `env` must hold exactly `HOLZWAVE_SOCKET`, `HOLZWAVE_TOKEN` and `HOLZWAVE_PANE`, once each, in any order. The error
/// says what is wrong with the shape and never holds a value.
pub fn wrapped_shell_command(env: &[(String, String)]) -> std::result::Result<String, String> {
    let mut values: [Option<&str>; 3] = [None; 3];
    for (name, value) in env {
        if !is_env_name(name) {
            return Err("an environment name is not HOLZWAVE_ and capitals".into());
        }
        let Some(index) = ENV_NAMES.iter().position(|known| known == name) else {
            return Err("an environment name is not one of the three".into());
        };
        if values[index].is_some() {
            return Err("an environment name is given twice".into());
        }
        let word = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'/' | b'_' | b':' | b'-');
        if value.is_empty() || value.len() > MAX_ENV_VALUE || !value.bytes().all(word) {
            return Err("an environment value is empty, too long or has a character outside letters, digits and ./_:-".into());
        }
        values[index] = Some(value);
    }
    let [Some(socket), Some(token), Some(pane)] = values else {
        return Err("the environment must name exactly HOLZWAVE_SOCKET, HOLZWAVE_TOKEN and HOLZWAVE_PANE".into());
    };
    Ok(format!(
        "exec sh -c 'HOLZWAVE_SOCKET={socket}; HOLZWAVE_TOKEN={token}; HOLZWAVE_PANE={pane}; \
         PATH=\"$PATH:$HOME/.holzwave/bin\"; export HOLZWAVE_SOCKET HOLZWAVE_TOKEN HOLZWAVE_PANE PATH; \
         exec \"${{SHELL:-/bin/sh}}\" -l'"
    ))
}

// ---- the bridge of a forwarded socket -----------------------------------------------------------------------------

/// A switch that ends both halves of a bridge.
struct Stop(watch::Sender<bool>);

impl Stop {
    fn stop(&self) {
        self.0.send_replace(true);
    }

    async fn stopped(&self) {
        let mut rx = self.0.subscribe();
        if rx.wait_for(|stopped| *stopped).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

type WriteHalf = ChannelWriteHalf<client::Msg>;

/// Bridge a channel the server opened to the sink: a thread runs the sink, and two tasks on the current runtime move the
/// bytes. The reading task never waits for the sink: it hands chunks over with `try_send` and closes the channel when the
/// queue is full, when more than the byte bound was read or when the life of the connection is over. The writing task
/// waits only for the remote side's window, which never holds anything else.
pub(crate) fn bridge(channel: Channel<client::Msg>, admitted: Admitted) {
    let Admitted { sink, limits, place } = admitted;
    let place = Arc::new(place);
    let (stream, to_sink, from_sink) = ForwardedStream::pair(&limits);
    let (read, write) = channel.split();
    let write = Arc::new(write);
    let stop = Arc::new(Stop(watch::channel(false).0));
    let counted = ThreadCount::new();
    let thread_place = place.clone();
    let spawned = thread::Builder::new().name("hw-fwd".into()).spawn(move || {
        let _counted = counted;
        let _place = thread_place;
        sink.serve(stream);
    });
    if spawned.is_err() {
        // The sink never ran: close the channel and let the places go.
        let write = write.clone();
        drop(tokio::spawn(async move {
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, write.close()).await;
        }));
        return;
    }
    drop(tokio::spawn(read_side(read, write.clone(), to_sink, stop.clone(), limits, place)));
    drop(tokio::spawn(write_side(write, from_sink, stop)));
}

async fn read_side(
    mut read: ChannelReadHalf,
    write: Arc<WriteHalf>,
    to_sink: mpsc::SyncSender<Vec<u8>>,
    stop: Arc<Stop>,
    limits: ForwardLimits,
    _place: Arc<Place>,
) {
    let mut to_sink = Some(to_sink);
    let mut total = 0usize;
    let life = tokio::time::sleep(limits.life);
    tokio::pin!(life);
    loop {
        tokio::select! {
            biased;
            () = stop.stopped() => break,
            () = &mut life => break,
            msg = read.wait() => match msg {
                Some(ChannelMsg::Data { data }) => {
                    total = total.saturating_add(data.len());
                    if total > limits.bytes {
                        break;
                    }
                    if let Some(tx) = &to_sink {
                        match tx.try_send(data.to_vec()) {
                            Ok(()) => {}
                            // The sink cannot keep up: the connection ends and the session goes on.
                            Err(mpsc::TrySendError::Full(_)) => break,
                            // The sink stopped reading (it has its request): what follows is dropped, but still counted,
                            // and the answer that may still be on its way is not cut.
                            Err(mpsc::TrySendError::Disconnected(_)) => to_sink = None,
                        }
                    }
                }
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    total = total.saturating_add(data.len());
                    if total > limits.bytes {
                        break;
                    }
                }
                // The remote side is done sending; it may still wait for the answer.
                Some(ChannelMsg::Eof) => to_sink = None,
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            },
        }
    }
    stop.stop();
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, write.close()).await;
}

async fn write_side(write: Arc<WriteHalf>, mut from_sink: tmpsc::UnboundedReceiver<Back>, stop: Arc<Stop>) {
    loop {
        tokio::select! {
            biased;
            () = stop.stopped() => return,
            back = from_sink.recv() => match back {
                Some(Back::Data(bytes)) => {
                    tokio::select! {
                        biased;
                        () = stop.stopped() => return,
                        sent = write.data_bytes(bytes) => {
                            if sent.is_err() {
                                break;
                            }
                        }
                    }
                }
                Some(Back::Cut) => break,
                // The sink is finished: what it wrote is sent, then the end.
                None => {
                    let _ = tokio::time::timeout(CLOSE_TIMEOUT, write.eof()).await;
                    break;
                }
            },
        }
    }
    stop.stop();
}


/// The room for input that the server has not taken yet ([`MAX_UNSENT`]).
#[derive(Default)]
struct Unsent {
    state: Mutex<UnsentState>,
    changed: Condvar,
}

#[derive(Default)]
struct UnsentState {
    waiting: usize,
    /// How many shells have ended on this link.
    ended: u64,
}

/// The room one write takes. It is given back when this is dropped, so however a write leaves the queues (sent, kept,
/// thrown away with a connection) its room is free again.
struct Held {
    unsent: Arc<Unsent>,
    weight: usize,
}

impl Unsent {
    fn state(&self) -> std::sync::MutexGuard<'_, UnsentState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait for room for `len` bytes. `None` when a shell ended during the wait.
    fn hold(self: &Arc<Self>, len: usize) -> Option<Held> {
        let weight = len.max(MIN_UNSENT_WEIGHT);
        let mut state = self.state();
        let ended = state.ended;
        while state.waiting != 0 && state.waiting.saturating_add(weight) > MAX_UNSENT {
            state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
            if state.ended != ended {
                return None;
            }
        }
        state.waiting = state.waiting.saturating_add(weight);
        Some(Held { unsent: self.clone(), weight })
    }

    /// Take room for `len` bytes without waiting for it: for the startup line and the kept input, which are bounded
    /// already and are queued by the connection thread, which must never wait here.
    fn take(self: &Arc<Self>, len: usize) -> Held {
        let weight = len.max(MIN_UNSENT_WEIGHT);
        let mut state = self.state();
        state.waiting = state.waiting.saturating_add(weight);
        Held { unsent: self.clone(), weight }
    }

    /// Say that a shell ended. Called before what was queued for it is dropped, so no waiting write takes that room.
    fn shell_ended(&self) {
        self.state().ended += 1;
        self.changed.notify_all();
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut state = self.unsent.state();
        state.waiting = state.waiting.saturating_sub(self.weight);
        drop(state);
        self.unsent.changed.notify_all();
    }
}

/// What the connection thread is told.
enum Cmd {
    Data(Vec<u8>, Held),
    Resize { cols: u16, rows: u16, px_w: u32, px_h: u32 },
    Close,
}

/// How one connected session ended.
pub(crate) enum Outcome {
    /// The remote shell ended with this code.
    Exit(u32),
    /// The user closed the pane.
    Closed,
    /// The connection broke; trying again may help.
    Lost(String),
    /// Trying again cannot help (login refused, host key changed, unusable key).
    Fatal(String),
}

/// The hand-over of the shell's output to the pane: a standard channel (the pane's reader blocks on it) and the count of
/// the bytes that are queued in it and not yet read.
///
/// The loop that owns the shell's channel is the only sender and never blocks on the pane: it stops reading the channel
/// at [`HIGH_WATER`] and waits to be told that the pane took bytes ([`pump_output`]). A push that would take the queue
/// past [`MAX_BACKLOG`] is refused, and the loop ends the shell.
struct Backlog {
    tx: mpsc::Sender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    /// Signalled by the reader every time it hands bytes on.
    taken: Arc<Notify>,
    /// [`STALL_LIMIT`]; tests shorten it.
    stall: Duration,
}

/// What became of a chunk of shell output.
enum Pushed {
    Queued,
    /// The queue would pass [`MAX_BACKLOG`]; nothing was queued.
    Full,
    /// The pane no longer reads.
    Gone,
}

/// Whether `add` more bytes on top of `queued` pass `cap`.
fn passes_cap(queued: usize, add: usize, cap: usize) -> bool {
    queued.saturating_add(add) > cap
}

impl Backlog {
    fn new() -> (Self, ChanReader) {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let queued = Arc::new(AtomicUsize::new(0));
        let taken = Arc::new(Notify::new());
        (
            Self { tx, queued: queued.clone(), taken: taken.clone(), stall: STALL_LIMIT },
            ChanReader { rx, pending: Vec::new(), pos: 0, queued, taken },
        )
    }

    /// The bytes that wait for the pane.
    fn waiting(&self) -> usize {
        self.queued.load(Ordering::SeqCst)
    }

    /// Queue a chunk of the shell's output, unless it would pass the cap.
    fn push(&self, chunk: Vec<u8>) -> Pushed {
        // The loop is the only one that adds, so the check and the add cannot race; the reader only subtracts.
        if passes_cap(self.queued.load(Ordering::SeqCst), chunk.len(), MAX_BACKLOG) {
            return Pushed::Full;
        }
        self.queue(chunk)
    }

    fn queue(&self, chunk: Vec<u8>) -> Pushed {
        let n = chunk.len();
        self.queued.fetch_add(n, Ordering::SeqCst);
        if self.tx.send(chunk).is_err() {
            self.queued.fetch_sub(n, Ordering::SeqCst);
            return Pushed::Gone;
        }
        Pushed::Queued
    }

    /// Show the pane a line of the connection's own. It is a few bytes and the pane must be told even when the queue is
    /// full, so it is not held to the cap. `false` when the pane no longer reads.
    fn notice(&self, text: &str) -> bool {
        matches!(self.queue(notice(text)), Pushed::Queued)
    }
}

/// The ends the pane reads and writes.
struct ChanReader {
    rx: mpsc::Receiver<Vec<u8>>,
    pending: Vec<u8>,
    pos: usize,
    /// The bytes in the queue that this reader has not handed on yet.
    queued: Arc<AtomicUsize>,
    /// Told after bytes were handed on, so a paused shell knows that the pane moves.
    taken: Arc<Notify>,
}

impl Read for ChanReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.pending.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.pending = chunk;
                    self.pos = 0;
                }
                // The thread ended: end of output.
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.pending.len() - self.pos);
        buf[..n].copy_from_slice(&self.pending[self.pos..self.pos + n]);
        self.pos += n;
        // What was handed on is no longer waiting. Every byte was counted before it was queued, so this cannot underflow.
        self.queued.fetch_sub(n, Ordering::SeqCst);
        if n > 0 {
            // A permit is kept when nobody waits, so a signal between the check and the wait is not lost.
            self.taken.notify_one();
        }
        Ok(n)
    }
}

struct ChanWriter {
    tx: tmpsc::UnboundedSender<Cmd>,
    unsent: Arc<Unsent>,
}

impl Write for ChanWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // This blocks, so it belongs on a thread that may wait: the pane's writer thread.
        let Some(held) = self.unsent.hold(buf.len()) else {
            // The shell this waited for ended. It goes the way of what was already queued for that shell, and the pane is
            // told so that what queued up behind it goes the same way.
            return Err(io::Error::other(ShellEnded));
        };
        self.tx
            .send(Cmd::Data(buf.to_vec(), held))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "the connection ended"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A shell on another machine.
pub struct SshLink {
    reader: Option<Box<dyn Read + Send>>,
    writer: Option<Box<dyn Write + Send>>,
    cmd: tmpsc::UnboundedSender<Cmd>,
    state: SharedState,
    exit: Arc<Mutex<Option<u32>>>,
    thread: Option<JoinHandle<()>>,
    queued: Arc<AtomicUsize>,
}

impl SshLink {
    /// Start connecting to `target` with a grid of `cols` x `rows`, on a connection of its own. Returns at once; the
    /// connection is made on a thread of its own and its progress is in [`SshLink::state`] and on the pane's screen.
    pub fn connect(target: SshTarget, cols: u16, rows: u16) -> Result<Self> {
        let label = target.host.clone();
        Self::attach(Connection::standalone(label, target)?, cols, rows)
    }

    /// Start a shell on `connection`, the connection of a saved profile that the file browser and the command runner
    /// share. The shell takes a channel of the connection's one login and never ends the login: closing the pane closes
    /// the channel and leaves the session to the others. Returns at once, like [`SshLink::connect`].
    pub fn attach(connection: Arc<Connection>, cols: u16, rows: u16) -> Result<Self> {
        Self::attach_with(connection, cols, rows, None)
    }

    /// [`SshLink::attach`] with a tunnel: the shell starts through one constant exec line that sets `HOLZWAVE_SOCKET`,
    /// `HOLZWAVE_TOKEN` and `HOLZWAVE_PANE` (see [`wrapped_shell_command`]) after the socket was forwarded back to the
    /// tunnel's sink. A server that refuses the forward or the line leaves the pane a plain shell with one line that says
    /// why. The forward is asked for again after a reconnect and cancelled when the pane closes.
    pub fn attach_with(connection: Arc<Connection>, cols: u16, rows: u16, tunnel: Option<Tunnel>) -> Result<Self> {
        Self::attach_stalling(connection, cols, rows, tunnel, STALL_LIMIT)
    }

    /// [`SshLink::attach_with`] with the stall limit given, so a test does not wait for [`STALL_LIMIT`].
    fn attach_stalling(connection: Arc<Connection>, cols: u16, rows: u16, tunnel: Option<Tunnel>, stall: Duration) -> Result<Self> {
        let (mut backlog, reader) = Backlog::new();
        backlog.stall = stall;
        let queued = backlog.queued.clone();
        let (cmd_tx, cmd_rx) = tmpsc::unbounded_channel::<Cmd>();
        let unsent = Arc::new(Unsent::default());
        let shell_unsent = unsent.clone();
        let state = SharedState::new(ConnState::Connecting);
        let exit = Arc::new(Mutex::new(None));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| Error::Pty(format!("ssh runtime: {e}")))?;
        let thread = {
            let (state, exit) = (state.clone(), exit.clone());
            thread::Builder::new().name("ssh".into()).spawn(move || {
                let code =
                    runtime.block_on(run(&connection, (cols, rows), cmd_rx, backlog, &shell_unsent, state.clone(), tunnel.as_ref()));
                *exit.lock().unwrap_or_else(PoisonError::into_inner) = Some(code);
                state.set(ConnState::Closed);
                // The last owner of a connection (a link made by `connect`) ends its login now, politely, before the
                // runtime that carries it goes. A shared connection is left to the others and to the idle reaper.
                if Arc::strong_count(&connection) == 1 {
                    connection.block_on(connection.close_session());
                }
            })?
        };
        Ok(Self {
            reader: Some(Box::new(reader)),
            writer: Some(Box::new(ChanWriter { tx: cmd_tx.clone(), unsent })),
            cmd: cmd_tx,
            state,
            exit,
            thread: Some(thread),
            queued,
        })
    }

    /// The state of the connection.
    pub fn state(&self) -> ConnState {
        self.state.get()
    }

    /// A handle on the state that outlives the link, for the code that shows it.
    pub fn shared_state(&self) -> SharedState {
        self.state.clone()
    }

    /// How many bytes of the shell's output wait for the pane to read them. For tests and diagnostics; never above
    /// [`MAX_BACKLOG`] plus the few bytes of a notice.
    pub fn backlog_bytes(&self) -> usize {
        self.queued.load(Ordering::SeqCst)
    }
}

impl Link for SshLink {
    fn take_reader(&mut self) -> Option<Box<dyn Read + Send>> {
        self.reader.take()
    }

    fn take_writer(&mut self) -> Option<Box<dyn Write + Send>> {
        self.writer.take()
    }

    fn process_id(&self) -> Option<u32> {
        None
    }

    fn resize_px(&self, cols: u16, rows: u16, px_w: u32, px_h: u32) -> Result<()> {
        self.cmd
            .send(Cmd::Resize { cols, rows, px_w, px_h })
            .map_err(|_| Error::Pty("the connection ended".into()))
    }

    fn try_wait(&mut self) -> Result<Option<u32>> {
        Ok(*self.exit.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn close(mut self: Box<Self>) -> Result<u32> {
        let _ = self.cmd.send(Cmd::Close);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let code = *self.exit.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(code.unwrap_or(0))
    }

    fn state(&self) -> ConnState {
        self.state.get()
    }

    fn shared_state(&self) -> Option<SharedState> {
        Some(self.state.clone())
    }
}

/// The text a pane shows for something the connection has to say: dim, on a line of its own, never an escape
/// sequence from the network.
fn notice(text: &str) -> Vec<u8> {
    let clean = safetext::clean_line(text, MAX_EVENT_BYTES);
    format!("\r\n\x1b[33m{clean}\x1b[0m\r\n").into_bytes()
}

/// The whole life of a pane's connection: connect, run, and connect again while that makes sense. Returns the exit code.
async fn run(
    connection: &Arc<Connection>,
    size: (u16, u16),
    mut cmd: tmpsc::UnboundedReceiver<Cmd>,
    out: Backlog,
    unsent: &Arc<Unsent>,
    state: SharedState,
    tunnel: Option<&Tunnel>,
) -> u32 {
    let target = connection.target();
    let mut size = (size.0, size.1, 0u32, 0u32);
    let mut buffered = Kept::default();
    let mut attempt = 0u32;
    // How many times a shell was tried for. A start after the first asks for a socket path that was never asked for.
    let mut starts = 0u32;
    loop {
        let retry = starts > 0;
        starts = starts.saturating_add(1);
        let outcome = session(connection, &mut size, &mut cmd, &out, unsent, &state, &mut buffered, &mut attempt, tunnel, retry).await;
        match outcome {
            Outcome::Exit(code) => return code,
            Outcome::Closed => return 0,
            Outcome::Fatal(why) => {
                // The sentence about a key that was not trusted stands on its own.
                let text = match why.as_str() {
                    HOST_KEY_NOT_TRUSTED => why,
                    _ => format!("Connection to {} failed: {why}.", target.host),
                };
                if !wait_for_enter(&text, &mut cmd, &out, &state, &mut size, &mut buffered).await {
                    return 255;
                }
                attempt = 0;
            }
            Outcome::Lost(why) => {
                if attempt >= target.reconnect.attempts {
                    let text = format!("Connection to {} lost: {why}. Giving up.", target.host);
                    if !wait_for_enter(&text, &mut cmd, &out, &state, &mut size, &mut buffered).await {
                        return 255;
                    }
                    attempt = 0;
                    continue;
                }
                attempt += 1;
                let of = target.reconnect.attempts;
                let in_secs = target.reconnect.delay.as_secs();
                state.set(ConnState::Reconnecting { attempt, of, in_secs });
                let _ = out.notice(&format!(
                    "Connection lost: {why}. Retrying {attempt}/{of} in {in_secs} s. What you type is kept."
                ));
                // Wait, and keep listening: input is kept, a resize is remembered, a close ends it.
                let sleep = tokio::time::sleep(target.reconnect.delay);
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        () = &mut sleep => break,
                        msg = cmd.recv() => match msg {
                            None | Some(Cmd::Close) => return 0,
                            Some(Cmd::Data(bytes, _)) => buffered.keep(&bytes, &out),
                            Some(Cmd::Resize { cols, rows, px_w, px_h }) => size = (cols, rows, px_w, px_h),
                        },
                    }
                }
            }
        }
    }
}

/// The pane stays open after a failure, so the reason can be read. It says so and waits: Enter tries again (`true`),
/// closing the pane ends it (`false`). What else is typed is dropped.
async fn wait_for_enter(
    text: &str,
    cmd: &mut tmpsc::UnboundedReceiver<Cmd>,
    out: &Backlog,
    state: &SharedState,
    size: &mut (u16, u16, u32, u32),
    buffered: &mut Kept,
) -> bool {
    state.set(ConnState::Failed);
    let _ = out.notice(&format!("{text} Press Enter to try again."));
    *buffered = Kept::default();
    loop {
        match cmd.recv().await {
            None | Some(Cmd::Close) => return false,
            Some(Cmd::Data(bytes, _)) if bytes.iter().any(|b| *b == b'\r' || *b == b'\n') => {
                state.set(ConnState::Connecting);
                return true;
            }
            Some(Cmd::Data(..)) => {}
            Some(Cmd::Resize { cols, rows, px_w, px_h }) => *size = (cols, rows, px_w, px_h),
        }
    }
}

/// What was typed while no shell could take it, for the next one: whole writes from the first on, without a gap, at most
/// [`MAX_BUFFERED`] bytes. A part of a paste, or an Enter after a piece that is missing, would run what nobody typed.
#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    /// A write was left out, so everything after it is left out too.
    cut: bool,
}

impl Kept {
    /// Keep one write, or leave it out and tell the pane the first time that happens.
    fn keep(&mut self, write: &[u8], out: &Backlog) {
        if self.cut {
            return;
        }
        if write.len() > MAX_BUFFERED - self.bytes.len() {
            self.cut = true;
            let _ = out.notice(NOT_KEPT);
            return;
        }
        self.bytes.extend_from_slice(write);
    }
}

/// The host whose new key a login is asking the person about, while it is asking. The time bounds of a login stand still
/// meanwhile (see [`within`]) and a background opener does not wait behind the question.
pub(crate) type HostKeyAsking = watch::Sender<Option<String>>;

/// Marks the question as open until it is dropped.
struct Asking<'a>(&'a HostKeyAsking);

impl<'a> Asking<'a> {
    fn about(asking: &'a HostKeyAsking, host: &str) -> Self {
        asking.send_replace(Some(host.to_owned()));
        Self(asking)
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.0.send_replace(None);
    }
}

/// Run `future` for at most `limit`, not counting the time in which a person is asked about a host key (the question has a
/// bound of its own). `None` when the time ran out.
pub(crate) async fn within<F: std::future::Future>(limit: Duration, asking: &HostKeyAsking, future: F) -> Option<F::Output> {
    let mut seen = asking.subscribe();
    let mut left = limit;
    tokio::pin!(future);
    loop {
        let paused = seen.borrow_and_update().is_some();
        let since = tokio::time::Instant::now();
        tokio::select! {
            output = &mut future => return Some(output),
            Ok(()) = seen.changed() => {
                if !paused {
                    left = left.saturating_sub(since.elapsed());
                }
            }
            () = tokio::time::sleep(left), if !paused => return None,
        }
    }
}

/// What a login says when it may not ask and the key is not in the file.
pub(crate) fn host_key_unknown(host: &str) -> String {
    format!("the host key of {host} is not known")
}

/// What a login says about a `key` that differs from the one on `line` of the known hosts `file`, and what the person can
/// do: when the host's owner confirms the fingerprint, the old line goes. holzWave never deletes it, in either file: the
/// person's own is only read, and in its own a refusal must not undo itself.
fn host_key_changed(host: &str, key: &PublicKey, line: usize, file: &Path) -> String {
    let (file, fingerprint) = (file.display(), key.fingerprint(HashAlg::Sha256));
    format!(
        "the host key of {host} CHANGED (line {line} of {file}). Someone may be intercepting the connection. If the host's \
         owner says its key is now {fingerprint}, delete line {line} of {file} and connect again"
    )
}

/// What a login says when a known hosts file cannot be used.
fn known_hosts_unreadable(why: impl std::fmt::Display) -> String {
    format!("the known hosts file could not be read: {why}")
}

/// What a login says about a key that a known hosts `file` marks as revoked on `line`.
fn host_key_revoked(host: &str, line: usize, file: &Path) -> String {
    format!("the host key of {host} is marked as revoked (line {line} of {}), so no connection was made", file.display())
}

/// Whether holzWave's own known hosts file at `path` vouches for `key`: `Ok(false)` when it says nothing about this
/// host, and the reason of a refusal when the key changed or was revoked or the file cannot be read. A file that does not
/// exist yet says nothing.
///
/// The library's own check reads the file with no bound on size or kind, takes one that cannot be opened for an empty
/// one and compares the host name letter by letter. So holzWave's reader looks first ([`crate::known_hosts::lookup`]):
/// it refuses what is not a regular file of a bounded size, and a changed key under any case of the name.
fn known_key(host: &str, port: u16, key: &PublicKey, path: &Path) -> std::result::Result<bool, String> {
    use crate::known_hosts::Verdict;
    match crate::known_hosts::lookup(host, port, key, &[path.to_path_buf()]).map_err(known_hosts_unreadable)? {
        Verdict::Revoked { file, line } => return Err(host_key_revoked(host, line, &file)),
        Verdict::Changed { file, line } => return Err(host_key_changed(host, key, line, &file)),
        Verdict::Known | Verdict::Unknown => {}
    }
    match known_hosts::check_known_hosts_path(host, port, key, path) {
        Ok(known) => Ok(known),
        Err(russh::keys::Error::KeyChanged { line }) => Err(host_key_changed(host, key, line, path)),
        Err(e) => Err(known_hosts_unreadable(e)),
    }
}

/// The order in which the kinds of host key are asked for: those already known for the host first, as `ssh` does, so
/// that a host the person trusted by one kind is not met with another one it also has. The SHA-1 form of RSA is never
/// moved up.
fn known_first(order: &[Algorithm], known: &[Algorithm]) -> Vec<Algorithm> {
    // A line of a file says `ssh-rsa` for every RSA key, whichever hash the login then uses.
    let rsa = |a: &Algorithm| matches!(a, Algorithm::Rsa { .. });
    let up = |a: &&Algorithm| {
        !matches!(a, Algorithm::Rsa { hash: None }) && known.iter().any(|k| k == *a || (rsa(k) && rsa(a)))
    };
    order.iter().filter(up).chain(order.iter().filter(|a| !up(a))).cloned().collect()
}

/// The kinds of key known for the host of `target`: those of holzWave's own file, or else those of the person's files.
fn known_algorithms(target: &SshTarget) -> Vec<Algorithm> {
    let of = |files: &[PathBuf]| crate::known_hosts::algorithms(&target.host, target.port, files);
    let own = of(std::slice::from_ref(&target.known_hosts));
    if own.is_empty() { of(&target.person_known_hosts) } else { own }
}

/// The host key check of one connection.
pub(crate) struct Client {
    host: String,
    port: u16,
    known_hosts: PathBuf,
    /// The person's own files, only read.
    person_known_hosts: Vec<PathBuf>,
    policy: HostKeyPolicy,
    /// Who is asked about a new key, and how long they have.
    prompter: Option<Arc<dyn Prompter>>,
    wait: Duration,
    asking: Arc<HostKeyAsking>,
    /// Why the key was refused, for the message.
    refused: Arc<Mutex<Option<String>>>,
    /// The forwarded sockets of this login: what a channel the server opens may be bridged to.
    forwards: Arc<Forwards>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    /// The server opened a channel for a connection to a forwarded Unix socket. It is let in only for a path that has a
    /// sink on this login and a free place; every other one is rejected. The bytes of an accepted one never wait for the
    /// sink (see [`bridge`]).
    async fn server_channel_open_forwarded_streamlocal(
        &mut self,
        channel: Channel<client::Msg>,
        socket_path: &str,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        // A dropped reply rejects the channel.
        let Some(admitted) = self.forwards.admit(socket_path) else { return Ok(()) };
        reply.accept().await;
        bridge(channel, admitted);
        Ok(())
    }

    // The library takes a channel a server opens unless the handler says otherwise, and keeps an entry for each until
    // the login ends. Nothing here asks for one of the kinds below (no agent forwarding, no X11, no forwarded port), so
    // each is refused: a `reply` that is dropped refuses, and nothing about the channel stays.

    async fn server_channel_open_session(
        &mut self,
        _channel: Channel<client::Msg>,
        _reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        Ok(())
    }

    async fn server_channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<client::Msg>,
        _host_to_connect: &str,
        _port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        _reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        Ok(())
    }

    async fn server_channel_open_direct_streamlocal(
        &mut self,
        _channel: Channel<client::Msg>,
        _socket_path: &str,
        _reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        _channel: Channel<client::Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        _reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        _channel: Channel<client::Msg>,
        _originator_address: &str,
        _originator_port: u32,
        _reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        _channel: Channel<client::Msg>,
        _reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        Ok(())
    }

    // Only the key exchange of the login asks here. A later one calls `check_server_key_rekey`, which is left to the library
    // on purpose: it takes only the key that was accepted here and ends the login for any other.
    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> std::result::Result<bool, Self::Error> {
        let refuse = |why: String| {
            *self.refused.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
            Ok(false)
        };
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return refuse("the server offered a certificate, which is not supported".into());
        };
        match self.vouched(key) {
            Ok(true) => Ok(true),
            Ok(false) => match self.policy {
                HostKeyPolicy::Strict => refuse(host_key_unknown(&self.host)),
                HostKeyPolicy::Ask => match self.ask_and_learn(key).await {
                    Ok(()) => Ok(true),
                    Err(why) => refuse(why),
                },
            },
            Err(why) => refuse(why),
        }
    }
}

impl Client {
    /// Whether a known hosts file vouches for `key`: holzWave's own, and the person's, which is only read. `Ok(false)`
    /// when neither says anything about it, and the reason of a refusal otherwise. A revocation of the person outweighs
    /// everything, and a key that differs from one of the same kind in either file is refused, also when the other file
    /// has it: holzWave's own may hold a key an earlier version learned without asking, so it does not outweigh a key the
    /// person verified with `ssh`. Keys of other kinds are no conflict, so a host with several keys still connects.
    fn vouched(&self, key: &PublicKey) -> std::result::Result<bool, String> {
        use crate::known_hosts::Verdict;
        let own = known_key(&self.host, self.port, key, &self.known_hosts)?;
        let theirs = crate::known_hosts::lookup(&self.host, self.port, key, &self.person_known_hosts)
            .map_err(known_hosts_unreadable)?;
        match theirs {
            Verdict::Revoked { file, line } => Err(host_key_revoked(&self.host, line, &file)),
            Verdict::Changed { file, line } => Err(host_key_changed(&self.host, key, line, &file)),
            Verdict::Known => Ok(true),
            Verdict::Unknown => Ok(own),
        }
    }

    /// The types of the keys the files hold for this host besides the type of `key` (see [`HostKeyRound::known_types`]). Read
    /// after [`Client::vouched`], which already refused for a file that cannot be read, so such a file only names nothing.
    /// A key of the same type cannot be among them: it would have been refused as a changed key.
    fn other_known_types(&self, key: &PublicKey) -> Vec<String> {
        let own = crate::known_hosts::algorithms(&self.host, self.port, std::slice::from_ref(&self.known_hosts));
        let theirs = crate::known_hosts::algorithms(&self.host, self.port, &self.person_known_hosts);
        let presented = key.algorithm();
        let mut types: Vec<String> = own
            .into_iter()
            .chain(theirs)
            .filter(|algorithm| *algorithm != presented)
            .map(|algorithm| algorithm.as_str().to_owned())
            .filter(|name| is_key_type_name(name))
            .collect();
        types.sort();
        types.dedup();
        types.truncate(MAX_KNOWN_TYPES);
        types
    }

    /// Ask the person about a key the file does not know, and remember it when they trust it. `Err` is the reason there is
    /// no connection: nothing is written without a yes, and no login follows a key that could not be written.
    async fn ask_and_learn(&self, key: &PublicKey) -> std::result::Result<(), String> {
        let not_trusted = || HOST_KEY_NOT_TRUSTED.to_owned();
        let Some(prompter) = self.prompter.clone() else { return Err(not_trusted()) };
        let round = HostKeyRound {
            // The program that owns the profiles stamps the connection's id (see `Connections::set_prompter`).
            connection: String::new(),
            host: self.host.clone(),
            port: self.port,
            key_type: key.algorithm().as_str().to_owned(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            known_types: self.other_known_types(key),
        };
        let answer = {
            let _open = Asking::about(&self.asking, &self.host);
            // A blocking task: the prompter waits for a person. On a timeout the task is let go of and ends by itself.
            let asked = tokio::task::spawn_blocking(move || prompter.confirm_host_key(round));
            tokio::time::timeout(self.wait, asked).await
        };
        if !matches!(answer, Ok(Ok(HostKeyAnswer::Trust))) {
            return Err(not_trusted());
        }
        // The files may have changed while the person decided: another key for this host is a change, not a second key.
        if self.vouched(key)? {
            return Ok(());
        }
        // The pane puts `Connection to HOST failed: ` in front, so the sentence does not name the host again.
        let not_saved = |why: &dyn std::fmt::Display| format!("its host key could not be saved, so no connection was made: {why}");
        known_hosts::learn_known_hosts_path(&self.host, self.port, key, &self.known_hosts).map_err(|e| not_saved(&e))?;
        // The library drops the error of its last write, so the key is read back.
        if !known_key(&self.host, self.port, key, &self.known_hosts)? {
            return Err(not_saved(&"the file did not keep it"));
        }
        Ok(())
    }
}

/// What a login offers: the library's defaults without the two entries that are only there for old servers, host key
/// signatures with SHA-1 (`ssh-rsa`) and compression, which would start before the login and cover the password.
fn offered() -> russh::Preferred {
    let mut preferred = russh::Preferred::default();
    let keys: Vec<Algorithm> = preferred.key.iter().filter(|a| !matches!(a, Algorithm::Rsa { hash: None })).cloned().collect();
    preferred.key = keys.into();
    preferred.compression = vec![russh::compression::NONE].into();
    preferred
}

/// The hash an RSA key signs a login with, from what the server names (see [`Handle::best_supported_rsa_hash`]): its
/// best one, and SHA-512 when it names none or only SHA-1.
fn rsa_hash(named: Option<Option<HashAlg>>) -> HashAlg {
    named.flatten().unwrap_or(HashAlg::Sha512)
}

/// An error that trying again cannot cure.
fn is_fatal(error: &russh::Error) -> bool {
    matches!(error, russh::Error::UnknownKey | russh::Error::NotAuthenticated | russh::Error::KeyChanged { .. })
}

/// Open a session to `target`, going through its jump host if it has one, and log in. Everything gets its session from a
/// [`crate::pool::Connection`], which calls it. `wait` is how long a person has for each round of questions and for a new
/// host key; the program passes [`PROMPT_WAIT`] and a test shortens it. `asking` says while a host key is asked about.
pub(crate) async fn open_waiting(
    target: &SshTarget,
    forwards: &Arc<Forwards>,
    wait: Duration,
    asking: &Arc<HostKeyAsking>,
) -> std::result::Result<Handle<Client>, Outcome> {
    let mut config = client::Config::default();
    config.keepalive_interval = Some(Duration::from_secs(15));
    config.keepalive_max = 3;
    config.nodelay = true;
    config.channel_buffer_size = CHANNEL_SLOTS;
    config.preferred = offered();
    config.preferred.key = known_first(&config.preferred.key, &known_algorithms(target)).into();
    let config = Arc::new(config);
    let refused = Arc::new(Mutex::new(None));
    let handler = |t: &SshTarget| Client {
        host: t.host.clone(),
        port: t.port,
        known_hosts: t.known_hosts.clone(),
        person_known_hosts: t.person_known_hosts.clone(),
        policy: t.host_key,
        prompter: t.host_key_prompter.clone(),
        wait,
        asking: asking.clone(),
        refused: refused.clone(),
        forwards: forwards.clone(),
    };
    let lost = |e: &dyn std::fmt::Display| Outcome::Lost(e.to_string());
    let why_refused = || refused.lock().unwrap_or_else(PoisonError::into_inner).clone();

    let mut session = if let Some(jump) = &target.jump {
        // Only the target's own login serves forwards; a jump host's registry stays empty, so it rejects every one.
        let via = Box::pin(open_waiting(jump, &Arc::new(Forwards::default()), wait, asking)).await?;
        let channel = via
            .channel_open_direct_tcpip(target.host.clone(), target.port as u32, "127.0.0.1", 0)
            .await
            .map_err(|e| lost(&e))?;
        client::connect_stream(config, channel.into_stream(), handler(target)).await
    } else {
        // A host on the local network needs the platform's permission on Android 17; asked here, when the connection is made, and a
        // refusal is the plain sentence instead of a timeout. Nowhere else is a gate installed, and this returns at once.
        crate::reach::ensure(&target.host, target.port).await.map_err(Outcome::Fatal)?;
        let connect = client::connect(config, (target.host.as_str(), target.port), handler(target));
        match within(CONNECT_TIMEOUT, asking, connect).await {
            Some(result) => result,
            None => return Err(Outcome::Lost("the connection timed out".into())),
        }
    }
    .map_err(|e| match why_refused() {
        Some(why) => Outcome::Fatal(why),
        None if is_fatal(&e) => Outcome::Fatal(e.to_string()),
        None => lost(&e),
    })?;

    let authenticated = match &target.auth {
        SshAuth::Password(password) => session
            .authenticate_password(target.user.clone(), password.clone())
            .await
            .map_err(|e| lost(&e))?
            .success(),
        SshAuth::Key { path, passphrase } => {
            let key = read_key(path, passphrase.as_deref())
                .map_err(|why| Outcome::Fatal(format!("the key {} cannot be used: {why}", path.display())))?;
            // An RSA key is the only one that has a choice; for every other key the hash is left aside.
            let hash = Some(rsa_hash(session.best_supported_rsa_hash().await.map_err(|e| lost(&e))?));
            session
                .authenticate_publickey(target.user.clone(), PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(|e| lost(&e))?
                .success()
        }
        // The agent says why it failed in its own words; success is the only way out of it without an error.
        SshAuth::Agent { socket, identity } => {
            agent_login(&mut session, &target.user, socket.as_deref(), identity.as_deref()).await?;
            true
        }
        // The same: a sentence for every way it can fail, and no answer in any of them.
        SshAuth::Interactive { prompter } => {
            interactive_login(&mut session, &target.user, &target.host, prompter.as_ref(), wait).await?;
            true
        }
    };
    if !authenticated {
        return Err(Outcome::Fatal(format!("{}@{} refused the login", target.user, target.host)));
    }
    Ok(session)
}

/// Log in by answering the server's questions: each round with questions is shown to the person through `prompter` and
/// answered once; a round with none is answered with nothing. At most [`PROMPT_ROUNDS`] rounds with questions, [`PROMPT_LINES`]
/// questions in a round and `wait` for each answer. The texts are cleaned and bounded here, so whoever draws them shows
/// text only. The answers are moved into the protocol and never copied, stored or printed.
async fn interactive_login(
    session: &mut Handle<Client>,
    user: &str,
    host: &str,
    prompter: Option<&Arc<dyn Prompter>>,
    wait: Duration,
) -> std::result::Result<(), Outcome> {
    use russh::client::KeyboardInteractiveAuthResponse as Reply;
    let fatal = |why: &str| Outcome::Fatal(why.to_owned());
    let Some(prompter) = prompter else { return Err(fatal(PROMPT_NO_WINDOW)) };
    let lost = |e: russh::Error| Outcome::Lost(e.to_string());
    let mut reply = session.authenticate_keyboard_interactive_start(user, None::<String>).await.map_err(lost)?;
    let (mut asked, mut empty) = (0usize, 0usize);
    loop {
        let (name, instructions, prompts) = match reply {
            Reply::Success => return Ok(()),
            Reply::Failure { .. } => return Err(Outcome::Fatal(format!("{user}@{host} refused the login"))),
            Reply::InfoRequest { name, instructions, prompts } => (name, instructions, prompts),
        };
        if prompts.is_empty() {
            empty += 1;
            if empty > PROMPT_EMPTY_ROUNDS {
                return Err(fatal(PROMPT_TOO_MANY));
            }
            reply = session.authenticate_keyboard_interactive_respond(Vec::new()).await.map_err(lost)?;
            continue;
        }
        asked += 1;
        if asked > PROMPT_ROUNDS || prompts.len() > PROMPT_LINES {
            return Err(fatal(PROMPT_TOO_MANY));
        }
        let lines: Vec<PromptLine> = prompts
            .into_iter()
            .map(|p| {
                let text = clean_line(&p.prompt, PROMPT_TEXT);
                PromptLine { text: if text.is_empty() { PROMPT_BLANK.to_owned() } else { text }, echo: p.echo }
            })
            .collect();
        let round = PromptRound {
            // The program that owns the profiles stamps the connection's id (see `Connections::set_prompter`).
            connection: String::new(),
            host: host.to_owned(),
            name: clean_line(&name, PROMPT_NAME),
            instructions: clean_server_text(&instructions, PROMPT_INSTRUCTIONS),
            prompts: lines,
        };
        let questions = round.prompts.len();
        let who = prompter.clone();
        // A blocking task: the prompter may wait for a person. On a timeout the task is let go of and ends by itself.
        let asking = tokio::task::spawn_blocking(move || who.ask(round));
        let answers = match tokio::time::timeout(wait, asking).await {
            Ok(Ok(PromptAnswer::Answers(answers))) => answers,
            Ok(Ok(PromptAnswer::Cancelled) | Err(_)) => return Err(fatal(PROMPT_CANCELLED)),
            Err(_) => return Err(fatal(PROMPT_TIMED_OUT)),
        };
        if answers.len() != questions {
            let mut answers = answers;
            for answer in &mut answers {
                zeroize::Zeroize::zeroize(answer);
            }
            return Err(fatal(PROMPT_WRONG_COUNT));
        }
        reply = session.authenticate_keyboard_interactive_respond(answers).await.map_err(lost)?;
    }
}

/// At most this many of the agent's keys are offered to a server, in the order the agent lists them. A server allows six
/// attempts by default (`MaxAuthTries`), so more would lock a person with many keys out; such a person names the key to
/// use by its public key file.
pub const AGENT_MAX_TRIES: usize = 5;

/// The sentences of an agent login. Each is a constant, so no key, no signature and no path of a socket can be in one.
#[cfg(not(windows))]
const AGENT_NOT_RUNNING: &str = "no ssh-agent is running (SSH_AUTH_SOCK is not set)";
const AGENT_UNREACHABLE: &str = "the ssh-agent cannot be reached";
const AGENT_NO_KEYS: &str = "the ssh-agent holds no keys";
const AGENT_NO_ACCEPTED_KEY: &str = "the ssh-agent has no key that this host accepts";
const AGENT_REFUSED: &str = "the ssh-agent refused to sign";
const AGENT_BAD_IDENTITY: &str = "the public key file cannot be used";
const AGENT_KEY_NOT_HELD: &str = "the public key is not in the ssh-agent";

/// The OpenSSH agent of Windows listens on this named pipe.
#[cfg(windows)]
const AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

/// How long the agent may take to connect and to list its keys. Signing is not bound here (a key that waits for a touch
/// may take a while); the login as a whole is bound by the pool.
const AGENT_LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// The most a public key file may hold; a real one is a few hundred bytes.
const MAX_IDENTITY_FILE: u64 = 16 * 1024;

/// A connection to an agent, whatever carries it (a Unix socket or a Windows pipe).
type AgentConnection = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// Where the agent listens: `explicit` (a test or a tool), else `SSH_AUTH_SOCK` on Unix, else the OpenSSH pipe on
/// Windows. The environment is an argument so that no test has to change the environment of the process.
fn agent_endpoint(explicit: Option<&Path>, env: Option<std::ffi::OsString>) -> std::result::Result<PathBuf, &'static str> {
    if let Some(path) = explicit {
        return Ok(path.to_path_buf());
    }
    #[cfg(windows)]
    {
        let _ = env;
        Ok(PathBuf::from(AGENT_PIPE))
    }
    #[cfg(not(windows))]
    match env {
        Some(value) if !value.is_empty() => Ok(PathBuf::from(value)),
        _ => Err(AGENT_NOT_RUNNING),
    }
}

/// The keys of the agent's identities in the order it listed them. A certificate is skipped: its signature would be made
/// for the certificate, which this login does not offer.
fn plain_keys(identities: Vec<AgentIdentity>) -> Vec<PublicKey> {
    identities
        .into_iter()
        .filter_map(|identity| match identity {
            AgentIdentity::PublicKey { key, .. } => Some(key),
            AgentIdentity::Certificate { .. } => None,
        })
        .collect()
}

/// The public key in `path`, or `None` when it is not a readable public key file. A private key is never read: the first
/// bytes of one say what it is, and the file is left unread then.
fn read_identity(path: &Path) -> Option<PublicKey> {
    use std::io::Read;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut text = vec![0u8; 10];
    file.read_exact(&mut text).ok()?;
    if text.starts_with(b"-----BEGIN") {
        return None;
    }
    file.take(MAX_IDENTITY_FILE).read_to_end(&mut text).ok()?;
    PublicKey::from_openssh(std::str::from_utf8(&text).ok()?).ok()
}

/// Connect to the agent at `path`.
async fn connect_agent(path: &Path) -> Option<AgentConnection> {
    #[cfg(unix)]
    {
        Some(AgentClient::connect_uds(path).await.ok()?.dynamic())
    }
    #[cfg(windows)]
    {
        Some(AgentClient::connect_named_pipe(path).await.ok()?.dynamic())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// Why a signature could not be made: the connection to the host went (the login may be tried again) or the agent said no.
fn agent_sign_error(error: &russh::AgentAuthError) -> Outcome {
    use russh::keys::Error as KeyError;
    match error {
        russh::AgentAuthError::Send(e) => Outcome::Lost(e.to_string()),
        russh::AgentAuthError::Key(KeyError::IO(_)) => Outcome::Fatal(AGENT_UNREACHABLE.into()),
        russh::AgentAuthError::Key(_) => Outcome::Fatal(AGENT_REFUSED.into()),
    }
}

/// Log in with the user's agent: the agent's keys are offered in turn (at most [`AGENT_MAX_TRIES`]) and the agent signs
/// the server's challenge for the one the server wants. Nothing here sees a private key; nothing is stored; the agent is
/// never forwarded.
async fn agent_login(
    session: &mut Handle<Client>,
    user: &str,
    socket: Option<&Path>,
    identity: Option<&Path>,
) -> std::result::Result<(), Outcome> {
    let fatal = |why: &str| Outcome::Fatal(why.to_owned());
    // The file the person named comes first: it is local and its fault is theirs to fix.
    let wanted = match identity {
        Some(file) => Some(read_identity(file).ok_or_else(|| fatal(AGENT_BAD_IDENTITY))?),
        None => None,
    };
    let endpoint = agent_endpoint(socket, std::env::var_os("SSH_AUTH_SOCK")).map_err(fatal)?;
    let listing = async {
        let mut agent = connect_agent(&endpoint).await?;
        let identities = agent.request_identities().await.ok()?;
        Some((agent, identities))
    };
    let Ok(Some((mut agent, identities))) = tokio::time::timeout(AGENT_LIST_TIMEOUT, listing).await else {
        return Err(fatal(AGENT_UNREACHABLE));
    };
    let keys = plain_keys(identities);
    if keys.is_empty() {
        return Err(fatal(AGENT_NO_KEYS));
    }
    let offered: Vec<PublicKey> = match wanted {
        Some(wanted) => vec![keys.into_iter().find(|key| key.key_data() == wanted.key_data()).ok_or_else(|| fatal(AGENT_KEY_NOT_HELD))?],
        None => keys.into_iter().take(AGENT_MAX_TRIES).collect(),
    };
    for key in offered {
        let hash = if matches!(key.algorithm(), russh::keys::Algorithm::Rsa { .. }) {
            Some(rsa_hash(session.best_supported_rsa_hash().await.map_err(|e| Outcome::Lost(e.to_string()))?))
        } else {
            None
        };
        match session.authenticate_publickey_with(user, key, hash, &mut agent).await {
            Ok(result) if result.success() => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(agent_sign_error(&e)),
        }
    }
    Err(fatal(AGENT_NO_ACCEPTED_KEY))
}

/// The most a private key file may hold; an RSA key of 16384 bits is below 16 KiB.
const MAX_KEY_FILE: u64 = 64 * 1024;

const KEY_NOT_A_FILE: &str = "it is not a regular file";
const KEY_TOO_LARGE: &str = "it is larger than 64 KiB";

/// The private key in the file at `path`, or the words for why it cannot be used. Only a regular file of at most
/// [`MAX_KEY_FILE`] bytes is read (a link to one is followed): a pipe or a device would hold up the login or never end.
/// The bytes are wiped when the key is decoded, and no error holds any of them.
fn read_key(path: &Path, passphrase: Option<&str>) -> std::result::Result<PrivateKey, String> {
    use russh::keys::Error as KeyError;
    let unreadable = |e: io::Error| key_error_text(passphrase.is_some(), &KeyError::IO(e));
    let bytes = match read_limited(path, MAX_KEY_FILE) {
        Ok(Some(bytes)) => Zeroizing::new(bytes),
        Ok(None) => return Err(unreadable(io::Error::new(io::ErrorKind::NotFound, "there is no such file"))),
        // The two refusals of the bounded read; their own words name the path, which the line already does.
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => return Err(KEY_NOT_A_FILE.into()),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => return Err(KEY_TOO_LARGE.into()),
        Err(e) => return Err(unreadable(e)),
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| unreadable(io::Error::new(io::ErrorKind::InvalidData, "the file is not text")))?;
    decode_secret_key(text, passphrase).map_err(|e| key_error_text(passphrase.is_some(), &e))
}

/// What the pane says when a key file cannot be used, in words that tell the person what to do.
///
/// The text is decided by the error and by whether a passphrase was given, never by a guess about the key's cipher: a
/// wrong passphrase of an OpenSSH key and a damaged file both fail as a decoding error, so the sentence says both.
/// The function sees no secret (the error and one flag), so no passphrase, password or key byte can be part of the text.
fn key_error_text(passphrase_given: bool, error: &russh::keys::Error) -> String {
    use russh::keys::Error as KeyError;
    match error {
        KeyError::KeyIsEncrypted if passphrase_given => "the passphrase was not accepted for this key".into(),
        KeyError::KeyIsEncrypted => "the key is protected by a passphrase; save the passphrase in the connection".into(),
        KeyError::IO(e) => format!("the key file cannot be read: {e}"),
        KeyError::UnsupportedKeyType { .. } | KeyError::UnknownAlgorithm(_) => "the key type is not supported".into(),
        // A PKCS#8 file whose encryption the library cannot read (PBKDF2 with HMAC-SHA-1, as LibreSSL and OpenSSL 1 write
        // it) is not a wrong passphrase: saying so would send the person to retype one that is right.
        KeyError::Pkcs8(e) if e.to_string().ends_with("is unsupported") => {
            "the key is encrypted in a way that is not supported; save it again in the OpenSSH format".into()
        }
        KeyError::SshKey(_)
        | KeyError::SshEncoding(_)
        | KeyError::Pkcs8(_)
        | KeyError::Pkcs1(_)
        | KeyError::Der(_)
        | KeyError::Spki(_)
        | KeyError::Sec1(_)
        | KeyError::Pad(_)
        | KeyError::Unpad(_)
        | KeyError::Rsa(_)
        | KeyError::Decode(_)
        | KeyError::Ed25519KeyError(_)
        | KeyError::EcdsaKeyError(_)
        | KeyError::KeyIsCorrupt
        | KeyError::CouldNotReadKey => {
            if passphrase_given {
                "the passphrase is wrong or the key file is damaged".into()
            } else {
                "the key file is damaged".into()
            }
        }
        other => other.to_string(),
    }
}

/// The sentence for a refused channel, and the text of every other error as it is.
///
/// A server that limits how many channels one connection may have open (OpenSSH's `MaxSessions`) refuses the next one
/// with a bare protocol reason; the person is told what that means. The text holds no host name and no credential.
pub(crate) fn channel_text(error: &russh::Error) -> String {
    match error {
        russh::Error::ChannelOpenFailure(ChannelOpenFailure::AdministrativelyProhibited | ChannelOpenFailure::ResourceShortage) => {
            "the server refuses another channel on this connection; it limits how many can be open at once".into()
        }
        other => other.to_string(),
    }
}

/// One connected session: take the connection's login (making it when there is none), open the shell on it, and pump
/// bytes until it ends. The login is the connection's and outlives this shell: only the shell's channel is closed.
#[allow(clippy::too_many_arguments)]
async fn session(
    connection: &Arc<Connection>,
    size: &mut (u16, u16, u32, u32),
    cmd: &mut tmpsc::UnboundedReceiver<Cmd>,
    out: &Backlog,
    unsent: &Arc<Unsent>,
    state: &SharedState,
    buffered: &mut Kept,
    attempt: &mut u32,
    tunnel: Option<&Tunnel>,
    retry: bool,
) -> Outcome {
    // The shell counts as a use of the connection, so the idle reaper never closes the login under it.
    let _lease = connection.lease();
    // While the login runs the pane listens: closing it must not wait for a person who is typing a code (the login goes on
    // for the others), what is typed is kept for the shell, and a resize is remembered.
    let login = connection.session(Open::Interactive);
    tokio::pin!(login);
    let session = loop {
        tokio::select! {
            result = &mut login => match result {
                Ok(session) => break session,
                Err(e) if e.fatal => return Outcome::Fatal(e.why),
                Err(e) => return Outcome::Lost(e.why),
            },
            msg = cmd.recv() => match msg {
                None | Some(Cmd::Close) => return Outcome::Closed,
                Some(Cmd::Data(bytes, _)) => buffered.keep(&bytes, out),
                Some(Cmd::Resize { cols, rows, px_w, px_h }) => *size = (cols, rows, px_w, px_h),
            },
        }
    };
    let outcome = shell(connection, &session, size, cmd, out, unsent, state, buffered, attempt, tunnel, retry).await;
    // A login that ended under the shell is replaced by the next attempt, once for every user of the connection.
    if matches!(outcome, Outcome::Lost(_)) && session.is_closed() {
        connection.invalidate(&session).await;
    }
    outcome
}

/// Close a shell's channel without waiting for the server for long. Errors do not matter: the channel is gone either way.
async fn close_channel(channel: &Channel<client::Msg>) {
    let _ = tokio::time::timeout(CHANNEL_CLOSE_TIMEOUT, channel.close()).await;
}

/// The start of every sentence that says why a pane has no tunnel.
const NOT_AVAILABLE: &str = "wsh is not available on this host: ";
/// How long the server may take to answer the start line.
const START_REPLY_TIMEOUT: Duration = Duration::from_secs(15);

/// A plain shell request.
async fn plain_shell(channel: &Channel<client::Msg>) -> std::result::Result<(), Outcome> {
    channel.request_shell(false).await.map_err(|e| Outcome::Lost(channel_text(&e)))
}

/// How the server answered the start line.
enum StartReply {
    Success,
    Failure,
    /// The channel ended or the server said nothing in time.
    Gone,
}

/// Wait for the answer to the exec request. Output that arrives before it is queued for the pane as usual.
async fn start_reply(channel: &mut Channel<client::Msg>, out: &Backlog) -> StartReply {
    let wait = async {
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return StartReply::Success,
                Some(ChannelMsg::Failure) => return StartReply::Failure,
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    let _ = out.push(data.to_vec());
                }
                Some(ChannelMsg::Eof | ChannelMsg::Close) | None => return StartReply::Gone,
                Some(_) => {}
            }
        }
    };
    tokio::time::timeout(START_REPLY_TIMEOUT, wait).await.unwrap_or(StartReply::Gone)
}

/// A socket path of the form [`valid_forward_path`] accepts, from 128 fresh random bits, or `None` when the system has no
/// random numbers.
fn fresh_forward_path() -> Option<String> {
    use std::fmt::Write as _;
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).ok()?;
    let mut path = String::from("/tmp/holzwave-");
    for byte in raw {
        let _ = write!(path, "{byte:02x}");
    }
    path.push_str(".sock");
    valid_forward_path(&path).then_some(path)
}

/// The socket path and the environment of one start of the shell. The first start uses the tunnel as it was made. A start
/// after that (a reconnect, or Enter after a failure) uses a path nobody asked for before, and the new shell's environment
/// names it: after a login that was lost without a goodbye the host may still hold the old socket, `sshd` does not unlink
/// an existing socket path unless it is told to, and so it would refuse the same path with the old login still counted. A
/// shell that started after a reconnect is a new process, so nothing running sees its `HOLZWAVE_SOCKET` change, and the
/// path keeps its 128 random bits. The token and the pane are the same: the sink of the tunnel knows them, not the path.
fn start_values(tunnel: &Tunnel, retry: bool) -> (String, Vec<(String, String)>) {
    let same = || (tunnel.path.clone(), tunnel.env.clone());
    // A path that is not the rule is refused as it was the first time: a retry does not make it valid.
    if !retry || !valid_forward_path(&tunnel.path) {
        return same();
    }
    let Some(path) = fresh_forward_path() else { return same() };
    let env = tunnel.env.iter().map(|(name, value)| if name == ENV_NAMES[0] { (name.clone(), path.clone()) } else { (name.clone(), value.clone()) }).collect();
    (path, env)
}

/// Start the remote shell on `channel`, which has its terminal. Without a tunnel that is a shell request. With one the
/// socket is forwarded back first and the shell is started by the constant exec line that carries the environment; a
/// refusal at any step leaves a plain shell and one notice that says why, and never the environment. Returns the forward
/// that must live as long as the shell.
async fn start_shell(
    channel: &mut Channel<client::Msg>,
    connection: &Arc<Connection>,
    session: &Arc<Session>,
    tunnel: Option<&Tunnel>,
    retry: bool,
    out: &Backlog,
) -> std::result::Result<Option<ForwardGuard>, Outcome> {
    let Some(tunnel) = tunnel else {
        plain_shell(channel).await?;
        return Ok(None);
    };
    let say = |why: &str| out.notice(&format!("{NOT_AVAILABLE}{why}"));
    // The line is built before anything is asked of the server: a refused environment costs no request.
    let (path, env) = start_values(tunnel, retry);
    let Ok(command) = wrapped_shell_command(&env) else {
        say("the environment was refused");
        plain_shell(channel).await?;
        return Ok(None);
    };
    let guard = match connection.forward_on(session, &path, tunnel.sink.clone(), ForwardLimits::default()).await {
        Ok(guard) => guard,
        Err(ForwardError::Refused) => {
            say(&ForwardError::Refused.to_string());
            plain_shell(channel).await?;
            return Ok(None);
        }
        Err(ForwardError::Failed(why)) => {
            let why = safetext::clean_chars(&why, 120);
            say(&format!("the forward could not be set up: {why}"));
            plain_shell(channel).await?;
            return Ok(None);
        }
    };
    if let Err(e) = channel.exec(true, command).await {
        guard.cancel().await;
        return Err(Outcome::Lost(channel_text(&e)));
    }
    match start_reply(channel, out).await {
        StartReply::Success => Ok(Some(guard)),
        StartReply::Failure => {
            guard.cancel().await;
            say("the server did not run the start line");
            plain_shell(channel).await?;
            Ok(None)
        }
        StartReply::Gone => {
            guard.cancel().await;
            Err(Outcome::Lost("the connection was reset".into()))
        }
    }
}

/// The shell itself, on a login that is already made.
///
/// Every wait for the server is beside the reading of commands, so that no server can hold up a close: the set-up of the
/// channel first, then the writes, which start with the startup line and the kept input.
#[allow(clippy::too_many_arguments)]
async fn shell(
    connection: &Arc<Connection>,
    session: &Arc<Session>,
    size: &mut (u16, u16, u32, u32),
    cmd: &mut tmpsc::UnboundedReceiver<Cmd>,
    out: &Backlog,
    unsent: &Arc<Unsent>,
    state: &SharedState,
    buffered: &mut Kept,
    attempt: &mut u32,
    tunnel: Option<&Tunnel>,
    retry: bool,
) -> Outcome {
    let target = connection.target();
    let asked = *size;
    let setup = async {
        let mut channel = session.handle().channel_open_session().await.map_err(|e| Outcome::Lost(channel_text(&e)))?;
        let (cols, rows, px_w, px_h) = asked;
        if let Err(e) = channel.request_pty(false, &target.term, cols as u32, rows as u32, px_w, px_h, &[]).await {
            close_channel(&channel).await;
            return Err(Outcome::Lost(channel_text(&e)));
        }
        match start_shell(&mut channel, connection, session, tunnel, retry, out).await {
            Ok(guard) => Ok((channel, guard)),
            Err(outcome) => {
                close_channel(&channel).await;
                Err(outcome)
            }
        }
    };
    tokio::pin!(setup);
    // What is typed while the channel is set up, in order and each write with its room.
    let mut early: Vec<Cmd> = Vec::new();
    let ready = loop {
        tokio::select! {
            ready = &mut setup => break ready,
            msg = cmd.recv() => match msg {
                None | Some(Cmd::Close) => {
                    // A set-up that is about to finish is let finish, so its channel is closed and not left on the login.
                    if let Ok(Ok((channel, guard))) = tokio::time::timeout(CHANNEL_CLOSE_TIMEOUT, &mut setup).await {
                        if let Some(guard) = guard {
                            guard.cancel().await;
                        }
                        close_channel(&channel).await;
                    }
                    return Outcome::Closed;
                }
                Some(Cmd::Resize { cols, rows, px_w, px_h }) => *size = (cols, rows, px_w, px_h),
                Some(typed) => early.push(typed),
            },
        }
    };
    let (channel, guard) = match ready {
        Ok(ready) => ready,
        Err(outcome) => {
            // No shell got it: it is kept for the next one.
            for typed in early {
                if let Cmd::Data(bytes, _) = typed {
                    buffered.keep(&bytes, out);
                }
            }
            return outcome;
        }
    };
    // From here on the connection works: the count of failed attempts starts again.
    *attempt = 0;
    state.set(ConnState::Connected);

    // Reading and writing are apart, because either may wait for the other: a write waits when the session task is
    // behind, and the session task waits when the queue of this channel is full. One loop for both could stand still for
    // good.
    let (mut read, write) = channel.split();
    let outcome = {
        let (queue, mut queued) = tmpsc::unbounded_channel::<Cmd>();
        // Ahead of anything typed, and through the same queue: a size that changed during the set-up, the startup line,
        // the kept input, then what was typed during the set-up.
        if *size != asked {
            let (cols, rows, px_w, px_h) = *size;
            let _ = queue.send(Cmd::Resize { cols, rows, px_w, px_h });
        }
        let startup = target.startup.as_ref().map(|line| format!("{line}\n").into_bytes());
        // Taking it also ends the outage: the next one starts empty.
        let kept = Some(std::mem::take(buffered).bytes).filter(|bytes| !bytes.is_empty());
        for bytes in startup.into_iter().chain(kept) {
            let held = unsent.take(bytes.len());
            let _ = queue.send(Cmd::Data(bytes, held));
        }
        for typed in early {
            let _ = queue.send(typed);
        }
        let commands = async move {
            loop {
                match cmd.recv().await {
                    None | Some(Cmd::Close) => break,
                    Some(next) => {
                        if let Cmd::Resize { cols, rows, px_w, px_h } = next {
                            *size = (cols, rows, px_w, px_h);
                        }
                        let _ = queue.send(next);
                    }
                }
            }
            // What was typed before the close goes out first; a connection that takes nothing is not waited for long.
            drop(queue);
            tokio::time::sleep(CHANNEL_CLOSE_TIMEOUT).await;
            Outcome::Closed
        };
        let writes = async {
            while let Some(next) = queued.recv().await {
                let done = match next {
                    // The room is given back once the channel has taken the bytes.
                    Cmd::Data(bytes, _held) => write.data_bytes(bytes).await,
                    Cmd::Resize { cols, rows, px_w, px_h } => write.window_change(cols as u32, rows as u32, px_w, px_h).await,
                    Cmd::Close => break,
                };
                if let Err(e) = done {
                    return Outcome::Lost(e.to_string());
                }
            }
            Outcome::Closed
        };
        // Pinned here, so that the write on its way still holds its room when the end of the shell is said below.
        tokio::pin!(writes);
        let outcome = tokio::select! {
            outcome = &mut writes => outcome,
            outcome = commands => outcome,
            outcome = pump_output(&mut read, out) => outcome,
        };
        unsent.shell_ended();
        outcome
    };
    // First of all: a session task that waits to hand this channel more goes on once nobody reads it.
    drop(read);
    // The forward ends with the shell, before its channel goes: the sink is forgotten and the server is asked to cancel.
    if let Some(guard) = guard {
        guard.cancel().await;
    }
    // Only the shell's channel ends here; the login belongs to the connection.
    if matches!(outcome, Outcome::Closed | Outcome::Exit(_) | Outcome::Fatal(_)) {
        let _ = tokio::time::timeout(CHANNEL_CLOSE_TIMEOUT, write.close()).await;
    }
    outcome
}

/// Hand the shell's output to the pane until the shell ends, no faster than the pane takes it.
///
/// Above [`HIGH_WATER`] the channel is not read until the pane is below [`LOW_WATER`] again. A pause in which the pane
/// takes nothing for the stall limit ends the shell.
async fn pump_output(read: &mut ChannelReadHalf, out: &Backlog) -> Outcome {
    let mut exit: Option<u32> = None;
    let mut paused = false;
    let stall = tokio::time::sleep(out.stall);
    tokio::pin!(stall);
    loop {
        // Registered before the count is looked at, so bytes taken in between still wake the wait.
        let mut taken = std::pin::pin!(out.taken.notified());
        if paused {
            taken.as_mut().enable();
            if out.waiting() < LOW_WATER {
                paused = false;
            }
        }
        tokio::select! {
            () = taken, if paused => stall.as_mut().reset(tokio::time::Instant::now() + out.stall),
            // Trying again would only restart the flood, so the pane fails and waits for Enter.
            () = &mut stall, if paused => return Outcome::Fatal(OUTPUT_PILED_UP.into()),
            msg = read.wait(), if !paused => match msg {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    match out.push(data.to_vec()) {
                        Pushed::Queued => {}
                        Pushed::Gone => return Outcome::Closed,
                        // More came at once than any window this client grants.
                        Pushed::Full => return Outcome::Fatal(OUTPUT_PILED_UP.into()),
                    }
                    if out.waiting() >= HIGH_WATER {
                        paused = true;
                        stall.as_mut().reset(tokio::time::Instant::now() + out.stall);
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                Some(ChannelMsg::ExitSignal { .. }) => exit = Some(128),
                Some(ChannelMsg::Eof | ChannelMsg::Close) => return Outcome::Exit(exit.unwrap_or(0)),
                Some(_) => {}
                // The channel's stream ended without a close: the network went away.
                None => return match exit {
                    Some(code) => Outcome::Exit(code),
                    None => Outcome::Lost("the connection was reset".into()),
                },
            },
        }
    }
}

/// Check a public key against a known hosts file; used by the connection manager to show a fingerprint.
pub fn learn_host_key(host: &str, port: u16, key: &PublicKey, path: &std::path::Path) -> Result<()> {
    known_hosts::learn_known_hosts_path(host, port, key, path).map_err(|e| Error::Pty(e.to_string()))
}

// ---- exec: one command on a saved connection, without a terminal -------------------------------------------------

/// The longest command [`SshExec::exec`] accepts, in bytes.
pub const MAX_EXEC_COMMAND: usize = 16 * 1024;
/// The output kept per stream when the caller does not say.
pub const DEFAULT_EXEC_OUTPUT: usize = 64 * 1024;
/// The most output kept per stream, whatever the caller asks for.
pub const MAX_EXEC_OUTPUT: usize = 1024 * 1024;
/// How long a command may run when the caller does not say.
pub const DEFAULT_EXEC_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest a command may run, whatever the caller asks for.
pub const MAX_EXEC_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Open the channel and write the request.
const EXEC_OPEN_TIMEOUT: Duration = Duration::from_secs(15);
/// The shortest time limit; a smaller one is raised to it, so a zero cannot end every command before it starts.
const MIN_EXEC_TIMEOUT: Duration = Duration::from_millis(10);

/// What a caller of [`SshExec::exec`] bounds a command with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecLimits {
    /// The most bytes kept of each of stdout and stderr: the last ones. At most [`MAX_EXEC_OUTPUT`].
    pub max_output: usize,
    /// The wall-clock time the command may run, from the moment the request was written. At most [`MAX_EXEC_TIMEOUT`].
    pub timeout: Duration,
}

impl Default for ExecLimits {
    fn default() -> Self {
        Self { max_output: DEFAULT_EXEC_OUTPUT, timeout: DEFAULT_EXEC_TIMEOUT }
    }
}

impl ExecLimits {
    /// The limits brought into the allowed range: `max_output` from 1 to [`MAX_EXEC_OUTPUT`], `timeout` from 10 ms to
    /// [`MAX_EXEC_TIMEOUT`]. [`SshExec::exec`] applies it to whatever the caller passes, so every caller is bounded.
    pub fn clamped(self) -> Self {
        Self {
            max_output: self.max_output.clamp(1, MAX_EXEC_OUTPUT),
            timeout: self.timeout.clamp(MIN_EXEC_TIMEOUT, MAX_EXEC_TIMEOUT),
        }
    }
}

/// A switch that stops a running [`SshExec::exec`]. One per run: the caller keeps a clone and calls
/// [`ExecCancel::cancel`] from any thread; the run ends promptly with [`ExecEnd::Cancelled`] and keeps what it read.
#[derive(Clone, Debug)]
pub struct ExecCancel(Arc<watch::Sender<bool>>);

impl Default for ExecCancel {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecCancel {
    /// A switch that is not raised.
    pub fn new() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }

    /// Stop the run that holds this switch. Idempotent, and callable from any thread.
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    /// Whether [`ExecCancel::cancel`] was called.
    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    /// Completes once [`ExecCancel::cancel`] was called, and otherwise never.
    async fn cancelled(&self) {
        let mut rx = self.0.subscribe();
        // The sender lives in `self`, so the wait cannot fail while this future exists.
        if rx.wait_for(|cancelled| *cancelled).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// How a command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecEnd {
    /// The server closed the channel: the command ended (or closed its output, see [`ExecResult::status`]).
    Finished,
    /// The time limit passed. The client sent signal KILL and closed the channel; the command may still run.
    TimedOut,
    /// The caller cancelled. The same stop as for a time-out.
    Cancelled,
    /// The connection broke while the command ran, so whether it finished is unknown. This code never runs the
    /// command again: the caller treats the result as an error with partial output.
    Lost,
}

/// What a command printed and how it ended.
///
/// The output fields are bytes, not text: a cut can split a UTF-8 sequence, so callers decode lossily. They are raw and
/// not sanitised: the consumer redacts secrets and removes escape sequences before it shows or sends them.
#[derive(Clone, PartialEq, Eq)]
pub struct ExecResult {
    /// The last [`ExecLimits::max_output`] bytes of standard output.
    pub stdout: Vec<u8>,
    /// The last [`ExecLimits::max_output`] bytes of standard error (extended data of type 1).
    pub stderr: Vec<u8>,
    /// The remote exit code; 128 plus the signal number for a process ended by a signal; `None` when the command did
    /// not end by itself (time-out, cancel, lost connection) or the server sent no status.
    pub status: Option<u32>,
    pub end: ExecEnd,
    /// Whether any output was dropped to stay inside the limit.
    pub truncated: bool,
    /// The number of bytes dropped, both streams together.
    pub dropped: u64,
}

impl std::fmt::Debug for ExecResult {
    // The output may hold a secret; only its size is shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExecResult")
            .field("stdout_bytes", &self.stdout.len())
            .field("stderr_bytes", &self.stderr.len())
            .field("status", &self.status)
            .field("end", &self.end)
            .field("truncated", &self.truncated)
            .field("dropped", &self.dropped)
            .finish()
    }
}

/// The last `cap` bytes of everything pushed, and the count of the bytes that fell off the front. A deque,
/// so a chunk is appended and the excess is taken off the front without moving what stays.
struct Tail {
    cap: usize,
    bytes: VecDeque<u8>,
    dropped: u64,
}

impl Tail {
    fn new(cap: usize) -> Self {
        Self { cap, bytes: VecDeque::new(), dropped: 0 }
    }

    fn push(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        if chunk.len() >= self.cap {
            // The chunk alone fills the buffer: everything before it, and the front of the chunk, is dropped.
            let lost = self.bytes.len() + (chunk.len() - self.cap);
            self.dropped = self.dropped.saturating_add(lost as u64);
            self.bytes.clear();
            self.bytes.extend(&chunk[chunk.len() - self.cap..]);
            return;
        }
        let excess = (self.bytes.len() + chunk.len()).saturating_sub(self.cap);
        if excess > 0 {
            self.bytes.drain(..excess);
            self.dropped = self.dropped.saturating_add(excess as u64);
        }
        self.bytes.extend(chunk);
    }

    fn dropped(&self) -> u64 {
        self.dropped
    }

    fn into_vec(self) -> Vec<u8> {
        Vec::from(self.bytes)
    }
}

/// A copy of `target` in which this host and every jump host checks host keys strictly, for the pool's
/// [`crate::pool::Open::Pinned`] opener.
///
/// Why: under [`HostKeyPolicy::Ask`] the person is asked about an unknown key. A pane or a file browser is their own act;
/// an action an agent takes must never be the first contact with a host, and nothing in the background raises a question.
/// A host can therefore be used by exec only after the user's own pane or file browser learned its key.
pub(crate) fn pin_hosts(target: &SshTarget) -> SshTarget {
    let mut pinned = target.clone();
    let mut next = Some(&mut pinned);
    while let Some(hop) = next {
        hop.host_key = HostKeyPolicy::Strict;
        hop.host_key_prompter = None;
        next = hop.jump.as_deref_mut();
    }
    pinned
}

/// A refusal or failure of an exec: a fixed phrase or the reason the login gave, never the command or a credential.
fn exec_error(text: impl std::fmt::Display) -> Error {
    Error::Unsupported(format!("ssh exec: {text}"))
}

/// Refuse a command that cannot be run, before anything is connected. The texts never include the command: it may hold a
/// secret. Newlines are allowed (a script is a legitimate command); the approval layer owns what may run.
fn check_command(command: &str) -> Result<()> {
    if command.trim().is_empty() {
        return Err(exec_error("the command is empty"));
    }
    if command.contains('\0') {
        return Err(exec_error("the command contains a NUL byte"));
    }
    if command.len() > MAX_EXEC_COMMAND {
        return Err(exec_error(format!("the command is longer than {MAX_EXEC_COMMAND} bytes")));
    }
    Ok(())
}

/// The POSIX number of a signal the SSH protocol names, for the exit status `128 + n` of a shell. A name this code does
/// not know counts as 0.
fn signal_number(signal: &Sig) -> u32 {
    match signal {
        Sig::HUP => 1,
        Sig::INT => 2,
        Sig::QUIT => 3,
        Sig::ILL => 4,
        Sig::ABRT => 6,
        Sig::FPE => 8,
        Sig::KILL => 9,
        Sig::USR1 => 10,
        Sig::SEGV => 11,
        Sig::PIPE => 13,
        Sig::ALRM => 14,
        Sig::TERM => 15,
        Sig::Custom(_) => 0,
    }
}

/// Stop a command: signal KILL, then close the channel. Errors are ignored and the whole stop is bounded, so a dead
/// connection cannot hold the caller.
///
/// A server may ignore the signal and a shell may leave child processes running; the channel is closed either way. A
/// caller who needs a hard stop wraps the command with `timeout` itself.
async fn stop(channel: &Channel<client::Msg>) {
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        let _ = channel.signal(Sig::KILL).await;
        let _ = channel.close().await;
    })
    .await;
}

/// Run commands on the host of a saved connection, one channel per command, without a terminal.
///
/// The commands run on the session of a [`Connection`] (see [`crate::pool`]), so a host that a file browser or a monitor
/// already logged in to costs no second login. The session is opened as [`Open::Pinned`]: jump hosts, authentication and
/// the host key check are `open`'s, and a key is never learned (see [`pin_hosts`]); a session that a person's
/// own open made serves the commands too. Output and time are bounded, and the result says how a command ended. The
/// connection is kept for the next call.
pub struct SshExec {
    conn: Arc<Connection>,
}

impl SshExec {
    /// Prepare an exec primitive for `target` on a connection of its own. Opens no socket: nothing connects before the
    /// first call of [`SshExec::exec`].
    ///
    /// The host key of an exec connection, and of every jump host on the way, is always checked and never learned.
    pub fn new(label: impl Into<String>, target: SshTarget) -> Result<Self> {
        Self::on(Connection::standalone(label, target)?)
    }

    /// Prepare an exec primitive on a connection that others share (the one of a saved profile).
    pub fn on(conn: Arc<Connection>) -> Result<Self> {
        Ok(Self { conn })
    }

    /// The name the caller gave, for its own messages.
    pub fn label(&self) -> &str {
        self.conn.label()
    }

    /// Run `command` on the host and return its output, its exit status and how it ended.
    ///
    /// This blocks: never call it from an async task or from the UI thread. `reconnect` and `startup` of the target are
    /// ignored. The command runs in the account's login shell exactly as given: nothing is quoted or interpreted here,
    /// and a caller that builds a command from data quotes it for a POSIX shell itself. The run is bounded by
    /// `limits.timeout`, measured from the moment the request was written; connecting and opening the channel have
    /// their own bounds.
    ///
    /// A command is written at most once. [`ExecEnd::Lost`] means the connection broke while it ran: it may or may not
    /// have finished, and this code never runs it again.
    pub fn exec(&self, command: &str, limits: &ExecLimits, cancel: &ExecCancel) -> Result<ExecResult> {
        check_command(command)?;
        let limits = limits.clamped();
        // The connection counts this run as a use, so the idle reaper never closes it under the command.
        let _lease = self.conn.lease();
        self.conn.block_on(self.run(command, &limits, cancel))
    }

    /// The whole run of one command.
    ///
    /// A command is written at most once. A cached session that cannot open a channel, or cannot take the
    /// request, is replaced once; the same failure on a session this call just made, a refused request, and every
    /// failure after the request was written are final. A connection lost while the command runs gives
    /// [`ExecEnd::Lost`], and nothing is ever tried again after that.
    async fn run(&self, command: &str, limits: &ExecLimits, cancel: &ExecCancel) -> Result<ExecResult> {
        let nothing = |end| ExecResult { stdout: Vec::new(), stderr: Vec::new(), status: None, end, truncated: false, dropped: 0 };
        let mut replaced = false;
        loop {
            // Connect and open the channel. A cancel here ends the run before anything is written; the login itself
            // belongs to the connection and finishes for whoever asks next.
            let opening = async {
                let session = self.conn.session(Open::Pinned).await.map_err(exec_error)?;
                let fresh = session.first_use();
                let channel = match tokio::time::timeout(EXEC_OPEN_TIMEOUT, session.handle().channel_open_session()).await {
                    Ok(Ok(channel)) => Ok(channel),
                    Ok(Err(e)) => Err(exec_error(channel_text(&e))),
                    Err(_) => Err(exec_error("opening a channel timed out")),
                };
                Ok::<_, Error>((session, fresh, channel))
            };
            let (session, fresh, channel) = tokio::select! {
                biased;
                () = cancel.cancelled() => return Ok(nothing(ExecEnd::Cancelled)),
                opening = opening => opening?,
            };
            // Nothing but the command is requested: no terminal, no environment, no agent forwarding, no X11.
            // The end of input follows at once, so a command that reads it does not wait for the time-out.
            let why = match channel {
                Ok(channel) => match tokio::time::timeout(EXEC_OPEN_TIMEOUT, channel.exec(true, command)).await {
                    Ok(Ok(())) => {
                        let _ = channel.eof().await;
                        // From here the command is written: no failure below is tried again.
                        let result = pump(channel, limits, cancel).await?;
                        if result.end == ExecEnd::Lost {
                            self.conn.invalidate(&session).await;
                        }
                        return Ok(result);
                    }
                    Ok(Err(e)) => exec_error(e),
                    Err(_) => exec_error("writing the command timed out"),
                },
                Err(why) => why,
            };
            // The request was not written. A session this call just made is not tried again, and a cached one is
            // replaced once.
            if fresh || replaced {
                return Err(why);
            }
            replaced = true;
            self.conn.invalidate(&session).await;
        }
    }
}

/// Read a command's channel until it ends, the time runs out or the caller cancels.
async fn pump(mut channel: Channel<client::Msg>, limits: &ExecLimits, cancel: &ExecCancel) -> Result<ExecResult> {
    let mut stdout = Tail::new(limits.max_output);
    let mut stderr = Tail::new(limits.max_output);
    let mut status: Option<u32> = None;
    // An end of output or a close was seen; only a close, the deadline or a cancel ends the wait, because an exit status
    // can still follow the end of output and a process that closed its output may still run.
    let mut output_ended = false;
    let cancelled = cancel.cancelled();
    tokio::pin!(cancelled);
    let deadline = tokio::time::sleep(limits.timeout);
    tokio::pin!(deadline);
    let end = loop {
        tokio::select! {
            biased;
            () = &mut cancelled => {
                stop(&channel).await;
                break ExecEnd::Cancelled;
            }
            () = &mut deadline => {
                stop(&channel).await;
                break ExecEnd::TimedOut;
            }
            msg = channel.wait() => match msg {
                Some(ChannelMsg::Success) => {}
                Some(ChannelMsg::Failure) => {
                    let _ = channel.close().await;
                    return Err(exec_error("the server refused to run the command"));
                }
                Some(ChannelMsg::Data { data }) => stdout.push(&data),
                Some(ChannelMsg::ExtendedData { data, ext }) => {
                    if ext == 1 {
                        stderr.push(&data);
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
                Some(ChannelMsg::ExitSignal { signal_name, .. }) => status = Some(128 + signal_number(&signal_name)),
                Some(ChannelMsg::Eof) => output_ended = true,
                Some(ChannelMsg::Close) => break ExecEnd::Finished,
                Some(_) => {}
                None if output_ended => break ExecEnd::Finished,
                None => break ExecEnd::Lost,
            },
        }
    };
    let dropped = stdout.dropped().saturating_add(stderr.dropped());
    Ok(ExecResult { stdout: stdout.into_vec(), stderr: stderr.into_vec(), status, end, truncated: dropped > 0, dropped })
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::{Algorithm, PrivateKey};
    use russh::server::{self, Auth, Msg, Server as _, Session};
    use russh::{Channel, ChannelId, Disconnect};
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;
    use tokio::net::TcpListener;

    /// A tiny SSH server: password `pw` for user `holz`, a shell that greets, echoes, and ends on the line `exit`.
    #[derive(Clone)]
    struct Fake {
        connections: Arc<AtomicUsize>,
        /// Cut the first connection a moment after the shell starts.
        drop_first: bool,
        resizes: Arc<Mutex<Vec<(u32, u32)>>>,
        /// The answer to the shell line `flood` is this many bytes of [`pattern`]; 0 makes it an ordinary line.
        flood: usize,
        /// Everything the shell was sent.
        inputs: Arc<Mutex<Vec<u8>>>,
        /// After the shell line `hold` the server takes nothing more, and opens no window, until this is set.
        open: Arc<std::sync::atomic::AtomicBool>,
        holding: bool,
        /// From this connection on the server holds from the first input, until `open` is set.
        hold_from: usize,
        /// Set while the server holds: the connection is ended there, as a network that failed would.
        cut: Arc<std::sync::atomic::AtomicBool>,
        /// Leave the request for a session channel without an answer, and count it.
        silent: bool,
        unanswered: Arc<Mutex<Vec<server::ChannelOpenHandle>>>,
        index: usize,
    }

    /// The bytes of a flood from offset `at` on: a pattern whose period does not divide a packet size, so a lost, doubled
    /// or swapped packet changes the digest.
    fn pattern(at: usize, len: usize) -> Vec<u8> {
        (at..at + len).map(|i| (i % 251) as u8).collect()
    }

    impl server::Server for Fake {
        type Handler = Self;
        fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
            let mut handler = self.clone();
            handler.index = self.connections.fetch_add(1, Ordering::SeqCst);
            handler
        }
    }

    impl server::Handler for Fake {
        type Error = russh::Error;

        async fn auth_password(&mut self, user: &str, password: &str) -> std::result::Result<Auth, Self::Error> {
            Ok(if user == "holz" && password == "pw" { Auth::Accept } else { Auth::reject() })
        }

        async fn channel_open_session(
            &mut self,
            _channel: Channel<Msg>,
            reply: server::ChannelOpenHandle,
            _session: &mut Session,
        ) -> std::result::Result<(), Self::Error> {
            if self.silent {
                self.unanswered.lock().unwrap().push(reply);
                return Ok(());
            }
            reply.accept().await;
            Ok(())
        }

        async fn pty_request(
            &mut self,
            channel: ChannelId,
            _term: &str,
            cols: u32,
            rows: u32,
            _px_w: u32,
            _px_h: u32,
            _modes: &[(russh::Pty, u32)],
            session: &mut Session,
        ) -> std::result::Result<(), Self::Error> {
            self.resizes.lock().unwrap().push((cols, rows));
            session.channel_success(channel)?;
            Ok(())
        }

        async fn window_change_request(
            &mut self,
            _channel: ChannelId,
            cols: u32,
            rows: u32,
            _px_w: u32,
            _px_h: u32,
            _session: &mut Session,
        ) -> std::result::Result<(), Self::Error> {
            self.resizes.lock().unwrap().push((cols, rows));
            Ok(())
        }

        async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> std::result::Result<(), Self::Error> {
            session.channel_success(channel)?;
            session.data(channel, format!("welcome {}\r\n", self.index).into_bytes())?;
            if self.drop_first && self.index == 0 {
                let handle = session.handle();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    let _ = handle.disconnect(Disconnect::ByApplication, "cut".into(), "en".into()).await;
                });
            }
            Ok(())
        }

        async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> std::result::Result<(), Self::Error> {
            // The handler runs inside the session's loop: while it waits here, nothing more is read from the client.
            while (self.holding || self.index >= self.hold_from) && !self.open.load(Ordering::SeqCst) {
                if self.cut.load(Ordering::SeqCst) {
                    return Err(russh::Error::Disconnect);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            self.inputs.lock().unwrap().extend_from_slice(data);
            // A holding server only records: an echo would fill the pane, which these tests do not read.
            if self.holding {
                return Ok(());
            }
            let text = String::from_utf8_lossy(data).to_string();
            if text.trim() == "hold" {
                self.holding = true;
            } else if text.trim() == "flood" && self.flood > 0 {
                // From a task of its own, as fast as the connection takes it, so the handler returns at once.
                let (handle, total) = (session.handle(), self.flood);
                tokio::spawn(async move {
                    let mut sent = 0;
                    while sent < total {
                        let n = (total - sent).min(32 * 1024);
                        if handle.data(channel, pattern(sent, n)).await.is_err() {
                            return;
                        }
                        sent += n;
                    }
                });
            } else if text.trim() == "exit" {
                session.exit_status_request(channel, 3)?;
                session.close(channel)?;
            } else {
                session.data(channel, format!("echo:{text}").into_bytes())?;
            }
            Ok(())
        }
    }

    struct Running {
        addr: SocketAddr,
        key: PrivateKey,
        /// The folder of the known hosts file that holds `key`.
        hosts: Scratch,
        resizes: Arc<Mutex<Vec<(u32, u32)>>>,
        connections: Arc<AtomicUsize>,
        inputs: Arc<Mutex<Vec<u8>>>,
        open: Arc<std::sync::atomic::AtomicBool>,
        unanswered: Arc<Mutex<Vec<server::ChannelOpenHandle>>>,
        cut: Arc<std::sync::atomic::AtomicBool>,
    }

    /// Start the fake server on a thread of its own; it runs until the process ends.
    fn serve(drop_first: bool) -> Running {
        serve_with(drop_first, 0)
    }

    fn serve_with(drop_first: bool, flood: usize) -> Running {
        serve_windowed(drop_first, flood, server::Config::default().window_size)
    }

    fn serve_windowed(drop_first: bool, flood: usize, window_size: u32) -> Running {
        serve_tuned(drop_first, flood, window_size, |_| {})
    }

    fn serve_tuned(drop_first: bool, flood: usize, window_size: u32, tune: impl FnOnce(&mut Fake)) -> Running {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let mut config = server::Config::default();
        config.keys = vec![key.clone()];
        config.auth_rejection_time = Duration::from_millis(0);
        config.auth_rejection_time_initial = Some(Duration::from_millis(0));
        config.window_size = window_size;
        let config = Arc::new(config);
        let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let resizes = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let inputs = Arc::new(Mutex::new(Vec::new()));
        let unanswered = Arc::new(Mutex::new(Vec::new()));
        let cut = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut fake = Fake {
            connections: connections.clone(),
            drop_first,
            resizes: resizes.clone(),
            flood,
            inputs: inputs.clone(),
            open: open.clone(),
            holding: false,
            hold_from: usize::MAX,
            cut: cut.clone(),
            silent: false,
            unanswered: unanswered.clone(),
            index: 0,
        };
        tune(&mut fake);
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                let socket = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
                tx.send(socket.local_addr().unwrap()).unwrap();
                let _ = fake.run_on_socket(config, &socket).await;
            });
        });
        let addr = rx.recv().unwrap();
        let hosts = pin_server(addr, &key);
        Running { addr, key, hosts, resizes, connections, inputs, open, unanswered, cut }
    }

    /// A known hosts file that holds `key` for the server at `addr`, in a folder of its own.
    fn pin_server(addr: SocketAddr, key: &PrivateKey) -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = scratch_dir(&format!("hosts-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
        learn_host_key("127.0.0.1", addr.port(), key.public_key(), &dir.path().join("known_hosts")).unwrap();
        dir
    }

    /// A password target for the server at `addr`, checked against `known_hosts` with the default policy.
    fn target(addr: SocketAddr, known_hosts: &Path) -> SshTarget {
        let mut t = SshTarget::new("127.0.0.1", "holz", SshAuth::Password("pw".into()), known_hosts);
        t.port = addr.port();
        t.reconnect = Reconnect { attempts: 3, delay: Duration::from_millis(100) };
        t
    }

    /// [`target`] for `server` with its key pinned: nothing else is accepted.
    fn pinned(server: &Running) -> SshTarget {
        let mut t = target(server.addr, &server.hosts.path().join("known_hosts"));
        t.host_key = HostKeyPolicy::Strict;
        t
    }

    #[test]
    fn server_text_is_cleaned_and_bounded() {
        let clean = |text: &str| clean_server_text(text, 200);
        // Control characters (ESC, NUL, tab, DEL) become spaces; nothing of an escape sequence can act.
        assert_eq!(clean("a\x1b[31mb\0c\td\x7fe"), "a [31mb c d e");
        // Bidi controls and zero-width characters go, so text cannot be reordered or hidden.
        assert_eq!(clean("pay \u{202e}0001\u{202c} now"), "pay 0001 now");
        assert_eq!(clean("a\u{2066}b\u{2069}c\u{200b}d\u{200f}e\u{feff}f\u{e0041}g\u{ad}h\u{2060}i"), "abcdefghi");
        // Line breaks: one at most between lines, never a leading one, four at most in all.
        assert_eq!(clean("\n\na\r\nb\n\n\nc \n d"), "a\nb\nc\nd");
        assert_eq!(clean("1\n2\n3\n4\n5\n6\n7"), "1\n2\n3\n4\n5 6 7");
        assert_eq!(clean("a\u{2028}b\u{85}c"), "a\nb\nc");
        // Spaces: no run, none at either end.
        assert_eq!(clean("   Password:    "), "Password:");
        assert_eq!(clean("  \u{a0}\u{3000} "), "");
        // The bound counts characters and cuts at a character boundary.
        let long = "\u{e9}".repeat(500);
        assert_eq!(clean_server_text(&long, PROMPT_TEXT).chars().count(), PROMPT_TEXT);
        assert_eq!(clean_server_text(&long, PROMPT_NAME), "\u{e9}".repeat(PROMPT_NAME));
        assert_eq!(clean_server_text("abc", 0), "");
        assert_eq!(clean_server_text("ab cd", 3), "ab");
        // A name or a question is one line.
        assert_eq!(clean_line("a\nb\n\nc", PROMPT_NAME), "a b c");
        assert_eq!(clean_line(&"x".repeat(400), PROMPT_NAME).chars().count(), PROMPT_NAME);
        // Cleaning twice changes nothing, whatever the input.
        for text in ["", " \n ", "a\n \nb", "\u{202e}\n x \u{200b}\n y", "1\n2\n3\n4\n5\n6", "\u{1b}[2J\u{7}done  "] {
            let once = clean(text);
            assert_eq!(clean(&once), once, "{text:?}");
        }
    }

    #[test]
    fn a_login_asks_a_person_when_it_or_a_jump_host_is_interactive() {
        let asks = || SshAuth::Interactive { prompter: None };
        let unused = "/nonexistent/known_hosts";
        let plain = SshTarget::new("a.example", "holz", SshAuth::Password("pw".into()), unused);
        assert!(!plain.asks_a_person());
        assert!(SshTarget::new("b.example", "holz", asks(), unused).asks_a_person());
        let mut middle = SshTarget::new("m.example", "holz", asks(), unused);
        middle.jump = Some(Box::new(SshTarget::new("j.example", "holz", SshAuth::Password("pw".into()), unused)));
        let mut outer = plain.clone();
        outer.jump = Some(Box::new(middle));
        assert!(outer.asks_a_person(), "a jump host that asks counts");
        assert_eq!(format!("{:?}", outer.auth), "Password(<set>)");
        assert_eq!(format!("{:?}", PromptAnswer::Answers(vec!["hunter2".into()])), "Answers(<1 hidden>)");
        assert_eq!(format!("{:?}", PromptAnswer::Cancelled), "Cancelled");
    }

    /// A server that asks one question and goes on to accept whatever is answered.
    struct AsksOnce;

    impl server::Server for AsksOnce {
        type Handler = Self;
        fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
            Self
        }
    }

    impl server::Handler for AsksOnce {
        type Error = russh::Error;

        async fn auth_keyboard_interactive<'a>(
            &'a mut self,
            _user: &str,
            _submethods: &str,
            response: Option<server::Response<'a>>,
        ) -> std::result::Result<Auth, Self::Error> {
            Ok(match response {
                None => Auth::Partial {
                    name: "".into(),
                    instructions: "".into(),
                    prompts: std::borrow::Cow::Owned(vec![("Code:".into(), false)]),
                },
                Some(_) => Auth::Accept,
            })
        }
    }

    /// A person who never answers in time.
    struct Asleep;

    impl Prompter for Asleep {
        fn ask(&self, _round: PromptRound) -> PromptAnswer {
            thread::sleep(Duration::from_millis(1500));
            PromptAnswer::Answers(vec!["late".into()])
        }
    }

    #[test]
    fn no_answer_in_time_ends_the_login() {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let mut config = server::Config::default();
        config.keys = vec![key.clone()];
        config.auth_rejection_time = Duration::from_millis(0);
        config.auth_rejection_time_initial = Some(Duration::from_millis(0));
        let config = Arc::new(config);
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                let socket = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
                tx.send(socket.local_addr().unwrap()).unwrap();
                let _ = AsksOnce.run_on_socket(config, &socket).await;
            });
        });
        let addr = rx.recv().unwrap();
        let prompter: Arc<dyn Prompter> = Arc::new(Asleep);
        let hosts = pin_server(addr, &key);
        let target = {
            let auth = SshAuth::Interactive { prompter: Some(prompter) };
            let mut t = SshTarget::new("127.0.0.1", "holz", auth, hosts.path().join("known_hosts"));
            t.port = addr.port();
            t.host_key = HostKeyPolicy::Strict;
            t
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let started = Instant::now();
        let asking = Arc::new(HostKeyAsking::new(None));
        let result = rt.block_on(open_waiting(&target, &Arc::new(Forwards::default()), Duration::from_millis(200), &asking));
        match result {
            Err(Outcome::Fatal(why)) => assert_eq!(why, PROMPT_TIMED_OUT),
            Err(Outcome::Lost(why)) => panic!("unexpected: {why}"),
            Err(_) => panic!("unexpected outcome"),
            Ok(_) => panic!("a login that nobody answered succeeded"),
        }
        // The login ends at the wait, not when the person finally answers.
        assert!(started.elapsed() < Duration::from_millis(1200), "{:?}", started.elapsed());
    }

    /// The link's output, read by one helper thread, so a test can wait for text as often as it likes.
    struct Out {
        rx: mpsc::Receiver<Vec<u8>>,
        seen: String,
    }

    impl Out {
        fn new(mut reader: Box<dyn Read + Send>) -> Self {
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send(buf[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
            Self { rx, seen: String::new() }
        }

        /// Wait until `needle` has been seen in the output, or fail after `secs` seconds.
        fn until(&mut self, needle: &str, secs: u64) {
            let deadline = Instant::now() + Duration::from_secs(secs);
            while !self.seen.contains(needle) {
                let left = deadline.saturating_duration_since(Instant::now());
                match self.rx.recv_timeout(left) {
                    Ok(chunk) => self.seen.push_str(&String::from_utf8_lossy(&chunk)),
                    Err(_) => panic!("no {needle:?} within {secs} s; saw {:?}", self.seen),
                }
            }
        }
    }

    #[test]
    fn a_login_gives_a_shell_that_echoes_and_ends_with_its_code() {
        let server = serve(false);
        let mut link = SshLink::connect(pinned(&server), 100, 30).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        let mut writer = link.take_writer().unwrap();
        out.until("welcome 0", 10);
        assert_eq!(link.state(), ConnState::Connected);
        assert_eq!(server.resizes.lock().unwrap()[0], (100, 30), "the PTY request carries the size");
        link.resize_px(120, 40, 0, 0).unwrap();
        let _ = writer.write(b"exit\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut boxed: Box<dyn Link> = Box::new(link);
        while boxed.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the shell's exit was never seen");
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(boxed.try_wait().unwrap(), Some(3), "the remote exit code");
        assert!(server.resizes.lock().unwrap().contains(&(120, 40)), "the resize reached the server");
        assert_eq!(boxed.close().unwrap(), 3);
    }

    #[test]
    fn what_is_typed_reaches_the_shell() {
        let server = serve(false);
        let mut link = SshLink::connect(pinned(&server), 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        let mut writer = link.take_writer().unwrap();
        out.until("welcome 0", 10);
        writer.write_all(b"hello").unwrap();
        out.until("echo:hello", 10);
        Box::new(link).close().unwrap();
    }

    #[test]
    fn a_wrong_password_keeps_the_pane_open_with_the_reason_and_enter_tries_again() {
        let server = serve(false);
        let mut t = pinned(&server);
        t.auth = SshAuth::Password("wrong".into());
        let mut link = SshLink::connect(t, 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        let mut writer = link.take_writer().unwrap();
        out.until("refused the login", 10);
        out.until("Press Enter to try again", 10);
        assert_eq!(link.state(), ConnState::Failed);
        assert_eq!(link.try_wait().unwrap(), None, "the pane is not ended: the reason stays on the screen");
        assert_eq!(server.connections.load(Ordering::SeqCst), 1, "a refused login is not tried again by itself");
        writer.write_all(b"x").unwrap();
        thread::sleep(Duration::from_millis(100));
        assert_eq!(server.connections.load(Ordering::SeqCst), 1, "only Enter tries again");
        writer.write_all(b"\r").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while server.connections.load(Ordering::SeqCst) < 2 {
            assert!(Instant::now() < deadline, "Enter did not try again");
            thread::sleep(Duration::from_millis(20));
        }
        // Closing while the second login is still under way ends the pane with 0; the pane has to be waiting again.
        while link.state() != ConnState::Failed {
            assert!(Instant::now() < deadline, "the second refusal never left the pane waiting");
            thread::sleep(Duration::from_millis(20));
        }
        let boxed: Box<dyn Link> = Box::new(link);
        assert_eq!(boxed.close().unwrap(), 255);
    }

    #[test]
    fn a_lost_connection_is_made_again_and_the_typing_in_between_is_kept() {
        let server = serve(true);
        let mut link = SshLink::connect(pinned(&server), 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        let mut writer = link.take_writer().unwrap();
        out.until("welcome 0", 10);
        // The server cuts the connection 200 ms after the greeting; the pane says so and tries again.
        out.until("Retrying 1/3", 10);
        writer.write_all(b"kept").unwrap();
        out.until("welcome 1", 10);
        out.until("echo:kept", 10);
        assert_eq!(link.state(), ConnState::Connected);
        assert_eq!(server.connections.load(Ordering::SeqCst), 2);
        Box::new(link).close().unwrap();
    }

    #[test]
    fn a_pane_gives_up_after_its_attempts_and_waits_for_enter() {
        // Nothing listens on this port: bind and drop to find a free one.
        let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        // No key is ever checked, so the file is never read.
        let mut t = SshTarget::new("127.0.0.1", "holz", SshAuth::Password("pw".into()), "/nonexistent/known_hosts");
        t.port = port;
        t.reconnect = Reconnect { attempts: 2, delay: Duration::from_millis(50) };
        let mut link = SshLink::connect(t, 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        out.until("Giving up", 15);
        assert!(out.seen.contains("Retrying 2/2"), "{:?}", out.seen);
        out.until("Press Enter to try again", 5);
        assert_eq!(link.state(), ConnState::Failed);
        assert_eq!(link.try_wait().unwrap(), None);
        let boxed: Box<dyn Link> = Box::new(link);
        assert_eq!(boxed.close().unwrap(), 255);
    }

    /// A person who trusts every new key.
    struct Trusting;

    impl Prompter for Trusting {
        fn ask(&self, _round: PromptRound) -> PromptAnswer {
            PromptAnswer::Cancelled
        }

        fn confirm_host_key(&self, _round: HostKeyRound) -> HostKeyAnswer {
            HostKeyAnswer::Trust
        }
    }

    #[test]
    fn the_time_of_a_question_does_not_count_against_a_bound() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let asking = HostKeyAsking::new(None);
            let ms = Duration::from_millis;
            // 400 ms of work under a bound of 300 ms, 250 ms of them spent waiting for the person.
            let work = async {
                tokio::time::sleep(ms(50)).await;
                {
                    let _open = Asking::about(&asking, "host.example");
                    tokio::time::sleep(ms(250)).await;
                }
                tokio::time::sleep(ms(100)).await;
                1
            };
            assert_eq!(within(ms(300), &asking, work).await, Some(1));
            // Without a question the bound holds.
            assert_eq!(within(ms(50), &asking, tokio::time::sleep(ms(400))).await, None);
        });
    }

    #[test]
    fn host_keys_are_learned_once_and_a_change_is_refused() {
        let dir = std::env::temp_dir().join(format!("holzwave-ssh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let known = dir.join("known_hosts");
        let _ = std::fs::remove_file(&known);

        let strict = {
            let server = serve(false);
            let mut t = target(server.addr, &known);
            t.host_key = HostKeyPolicy::Strict;
            t
        };
        let mut link = SshLink::connect(strict, 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        out.until("is not known", 10);

        let first = serve(false);
        let mut t = target(first.addr, &known);
        t.host_key_prompter = Some(Arc::new(Trusting));
        let mut link = SshLink::connect(t, 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        out.until("welcome 0", 10);
        Box::new(link).close().unwrap();
        let learned = std::fs::read_to_string(&known).unwrap();
        assert!(learned.contains("ssh-ed25519"), "{learned}");

        // Another server with another key under the same host and port name: rewrite the port in the file.
        let second = serve(false);
        let rewritten = learned.replace(&format!("[127.0.0.1]:{}", first.addr.port()), &format!("[127.0.0.1]:{}", second.addr.port()));
        let rewritten = if rewritten == learned { learned.replace("127.0.0.1", &format!("[127.0.0.1]:{}", second.addr.port())) } else { rewritten };
        std::fs::write(&known, rewritten).unwrap();
        let t = target(second.addr, &known);
        let mut link = SshLink::connect(t, 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        out.until("CHANGED", 10);
        let _ = second.key;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_agent_is_told_in_words() {
        // The environment is an argument, so no test changes the process's own.
        let none = agent_endpoint(None, None);
        let empty = agent_endpoint(None, Some(std::ffi::OsString::new()));
        let set = agent_endpoint(None, Some("/run/user/1000/agent.sock".into()));
        let given = agent_endpoint(Some(Path::new("/x/a.sock")), None);
        #[cfg(not(windows))]
        {
            assert_eq!(none, Err("no ssh-agent is running (SSH_AUTH_SOCK is not set)"));
            assert_eq!(empty, Err("no ssh-agent is running (SSH_AUTH_SOCK is not set)"), "an empty variable is no agent");
            assert_eq!(set, Ok(PathBuf::from("/run/user/1000/agent.sock")));
        }
        #[cfg(windows)]
        {
            let pipe = Ok(PathBuf::from(r"\\.\pipe\openssh-ssh-agent"));
            assert_eq!((none, empty, set), (pipe.clone(), pipe.clone(), pipe), "Windows has one well-known pipe");
        }
        // A socket that a test or a tool names wins over the environment.
        assert_eq!(given, Ok(PathBuf::from("/x/a.sock")));
    }

    #[test]
    fn a_certificate_is_never_offered() {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let other = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let authority = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let mut builder =
            russh::keys::ssh_key::certificate::Builder::new(vec![1u8; 16], key.public_key().key_data().clone(), 0, u64::MAX).unwrap();
        builder.valid_principal("holz").unwrap();
        let certificate = builder.sign(&authority).unwrap();
        let listed = vec![
            AgentIdentity::Certificate { certificate, comment: "cert".into() },
            AgentIdentity::PublicKey { key: other.public_key().clone(), comment: "plain".into() },
            AgentIdentity::PublicKey { key: key.public_key().clone(), comment: String::new() },
        ];
        let kept = plain_keys(listed);
        assert_eq!(kept.len(), 2, "only the plain keys are kept");
        assert_eq!(kept[0].key_data(), other.public_key().key_data(), "in the order the agent listed them");
        assert_eq!(kept[1].key_data(), key.public_key().key_data());
    }

    #[test]
    fn a_public_key_file_is_read_and_a_private_key_never_is() {
        let dir = std::env::temp_dir().join(format!("holzwave-ssh-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let public = dir.join("id.pub");
        std::fs::write(&public, key.public_key().to_openssh().unwrap() + "\n").unwrap();
        assert_eq!(read_identity(&public).unwrap().key_data(), key.public_key().key_data());
        // A private key, a file of nonsense, a short file, a folder and a missing file are all not a public key.
        let private = dir.join("id");
        std::fs::write(&private, key.to_openssh(russh::keys::ssh_key::LineEnding::LF).unwrap()).unwrap();
        assert!(read_identity(&private).is_none());
        std::fs::write(dir.join("junk"), "hello world, this is not a key").unwrap();
        std::fs::write(dir.join("short"), "ssh").unwrap();
        for name in ["junk", "short", "missing"] {
            assert!(read_identity(&dir.join(name)).is_none(), "{name}");
        }
        assert!(read_identity(&dir).is_none());
        // More than the bound is cut, so a huge file cannot fill the memory.
        std::fs::write(dir.join("huge"), "ssh-ed25519 ".to_owned() + &"A".repeat(1 << 20)).unwrap();
        assert!(read_identity(&dir.join("huge")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The error of really decoding `text` as a key file, for the variants a hand cannot build.
    fn decode_error(text: &str, passphrase: Option<&str>) -> russh::keys::Error {
        russh::keys::decode_secret_key(text, passphrase).expect_err("the text is not a usable key")
    }

    #[test]
    fn key_errors_are_worded_by_one_function() {
        use russh::keys::Error as KeyError;
        use russh::keys::ssh_key;
        const PASSPHRASE: &str = "correct horse battery staple";
        const PROTECTED: &str = "the key is protected by a passphrase; save the passphrase in the connection";
        const NOT_ACCEPTED: &str = "the passphrase was not accepted for this key";
        const WRONG_OR_DAMAGED: &str = "the passphrase is wrong or the key file is damaged";
        const DAMAGED: &str = "the key file is damaged";
        const UNSUPPORTED: &str = "the key type is not supported";
        const UNREADABLE: &str = "the key is encrypted in a way that is not supported; save it again in the OpenSSH format";
        // What the old text for a wrong passphrase of an OpenSSH key was; it must never come back.
        assert_eq!(KeyError::SshKey(ssh_key::Error::Crypto).to_string(), "SshKey: cryptographic error");

        let not_found = || KeyError::IO(io::Error::from(io::ErrorKind::NotFound));
        let unsupported = || KeyError::UnsupportedKeyType { key_type_string: "dsa".into(), key_type_raw: vec![1, 2] };
        // Variants that only a real decode can produce: garbage in a PKCS#8 block, an unknown block, a bad base64 text.
        let pkcs8 = decode_error("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n", None);
        let sealed = decode_error("-----BEGIN ENCRYPTED PRIVATE KEY-----\nAAAA\n-----END ENCRYPTED PRIVATE KEY-----\n", Some(PASSPHRASE));
        let no_block = decode_error("this is not a key", None);
        let rsa = decode_error("-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----\n", None);
        // An encrypted PKCS#8 file whose key derivation the library does not read (PBKDF2 with HMAC-SHA-1, which LibreSSL
        // and OpenSSL 1 write). The bytes are a bare algorithm description and a short filler, not key material.
        let old_pbkdf2 = decode_error(
            "-----BEGIN ENCRYPTED PRIVATE KEY-----\n\
             MF0wSQYJKoZIhvcNAQUNMDwwGwYJKoZIhvcNAQUMMA4ECAABAgMEBQYHAgIIADAdBglghkgBZQMEAQIEEAABAgMEBQYH\n\
             CAkKCwwNDg8EEAABAgMEBQYHCAkKCwwNDg8=\n\
             -----END ENCRYPTED PRIVATE KEY-----\n",
            Some(PASSPHRASE),
        );

        let table: Vec<(&str, bool, KeyError, String)> = vec![
            ("KeyIsEncrypted", false, KeyError::KeyIsEncrypted, PROTECTED.into()),
            ("KeyIsEncrypted", true, KeyError::KeyIsEncrypted, NOT_ACCEPTED.into()),
            ("KeyIsCorrupt", false, KeyError::KeyIsCorrupt, DAMAGED.into()),
            ("KeyIsCorrupt", true, KeyError::KeyIsCorrupt, WRONG_OR_DAMAGED.into()),
            ("CouldNotReadKey", false, KeyError::CouldNotReadKey, DAMAGED.into()),
            ("CouldNotReadKey", true, KeyError::CouldNotReadKey, WRONG_OR_DAMAGED.into()),
            ("SshKey(Crypto)", false, KeyError::SshKey(ssh_key::Error::Crypto), DAMAGED.into()),
            ("SshKey(Crypto)", true, KeyError::SshKey(ssh_key::Error::Crypto), WRONG_OR_DAMAGED.into()),
            ("UnsupportedKeyType", false, unsupported(), UNSUPPORTED.into()),
            ("UnsupportedKeyType", true, unsupported(), UNSUPPORTED.into()),
            ("a garbage PKCS#8 block", false, pkcs8, DAMAGED.into()),
            ("a garbage encrypted PKCS#8 block", true, sealed, WRONG_OR_DAMAGED.into()),
            ("a text with no key block", false, no_block, DAMAGED.into()),
            ("a garbage PKCS#1 block", true, rsa, WRONG_OR_DAMAGED.into()),
            ("an encrypted PKCS#8 key with an unsupported key derivation", true, old_pbkdf2, UNREADABLE.into()),
        ];
        for (name, given, error, sentence) in &table {
            let text = key_error_text(*given, error);
            assert_eq!(&text, sentence, "{name}, passphrase given: {given}");
            assert!(!text.contains("cryptographic error"), "{name}: {text}");
            assert!(!text.contains(PASSPHRASE), "{name}: {text}");
        }
        // A file that cannot be read keeps the reason of the system and says it is the file, with or without a passphrase.
        for given in [false, true] {
            let text = key_error_text(given, &not_found());
            assert!(text.starts_with("the key file cannot be read: "), "{text}");
            assert!(!text.contains(PASSPHRASE), "{text}");
        }
        // Anything that is none of the above is the error's own text.
        assert_eq!(key_error_text(true, &KeyError::NoHomeDir), KeyError::NoHomeDir.to_string());
    }

    #[test]
    fn the_cap_decision_is_exact_at_the_limit() {
        assert!(!passes_cap(0, 0, 10));
        assert!(!passes_cap(4, 6, 10), "exactly the cap is allowed");
        assert!(passes_cap(4, 7, 10), "one byte over is not");
        assert!(passes_cap(10, 1, 10));
        assert!(!passes_cap(10, 0, 10));
        assert!(passes_cap(usize::MAX, 1, usize::MAX - 1), "the sum saturates instead of wrapping");
        assert!(!passes_cap(0, MAX_BACKLOG, MAX_BACKLOG));
        assert!(passes_cap(1, MAX_BACKLOG, MAX_BACKLOG));
    }

    #[test]
    fn the_backlog_counts_what_is_queued_and_what_is_read() {
        let (backlog, mut reader) = Backlog::new();
        assert!(matches!(backlog.push(vec![1; 100]), Pushed::Queued));
        assert!(matches!(backlog.push(vec![2; 50]), Pushed::Queued));
        assert_eq!(backlog.queued.load(Ordering::SeqCst), 150);
        let mut buf = [0u8; 30];
        assert_eq!(reader.read(&mut buf).unwrap(), 30);
        assert_eq!(backlog.queued.load(Ordering::SeqCst), 120, "a partly read chunk still waits for the rest");
        let mut rest = vec![0u8; 200];
        assert_eq!(reader.read(&mut rest).unwrap(), 70);
        assert_eq!(reader.read(&mut rest).unwrap(), 50);
        assert_eq!(backlog.queued.load(Ordering::SeqCst), 0);
        // A notice is counted too, and is not held to the cap.
        assert!(backlog.queued.fetch_add(MAX_BACKLOG, Ordering::SeqCst) == 0);
        assert!(matches!(backlog.push(vec![0; 1]), Pushed::Full), "a push past the cap is refused and counts nothing");
        assert_eq!(backlog.queued.load(Ordering::SeqCst), MAX_BACKLOG);
        assert!(backlog.notice("full"));
        assert!(backlog.queued.load(Ordering::SeqCst) > MAX_BACKLOG, "the notice went in past the cap");
        // A pane that no longer reads: nothing stays counted.
        let (backlog, reader) = Backlog::new();
        drop(reader);
        assert!(matches!(backlog.push(vec![0; 10]), Pushed::Gone));
        assert_eq!(backlog.queued.load(Ordering::SeqCst), 0);
        assert!(!backlog.notice("gone"));
        assert_eq!(backlog.queued.load(Ordering::SeqCst), 0);
    }

    /// Read the greeting of the fake shell, ask for the flood and return without reading any of it.
    fn start_flood(link: &mut SshLink) -> (Box<dyn Read + Send>, Box<dyn Write + Send>) {
        let mut reader = link.take_reader().unwrap();
        let mut writer = link.take_writer().unwrap();
        let mut greeting = vec![0u8; b"welcome 0\r\n".len()];
        reader.read_exact(&mut greeting).unwrap();
        assert_eq!(greeting, b"welcome 0\r\n");
        writer.write_all(b"flood\n").unwrap();
        (reader, writer)
    }

    /// Read exactly `total` bytes of the flood, on a thread so that a stall fails the test instead of hanging it, and
    /// return how many arrived and their SHA-256.
    fn digest_of(mut reader: Box<dyn Read + Send>, total: usize) -> (usize, [u8; 32]) {
        use sha2::{Digest, Sha256};
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let (mut got, mut hash, mut buf) = (0, Sha256::new(), vec![0u8; 64 * 1024]);
            while got < total {
                let want = buf.len().min(total - got);
                match reader.read(&mut buf[..want]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        hash.update(&buf[..n]);
                        got += n;
                    }
                }
            }
            let _ = tx.send((got, <[u8; 32]>::from(hash.finalize())));
        });
        rx.recv_timeout(Duration::from_secs(90)).expect("the flood was never read to its end")
    }

    #[test]
    fn a_flood_into_a_held_pane_slows_the_server_down_and_arrives_whole() {
        use sha2::{Digest, Sha256};
        const TOTAL: usize = 64 * 1024 * 1024;
        let server = serve_with(false, TOTAL);
        let mut link = SshLink::connect(pinned(&server), 80, 24).unwrap();
        let (reader, _writer) = start_flood(&mut link);
        // The pane does not read for a while.
        thread::sleep(Duration::from_secs(2));
        assert_eq!(link.state(), ConnState::Connected, "a held pane is not ended");
        assert!(link.backlog_bytes() < MAX_BACKLOG / 2, "the server was not slowed down: {} bytes wait", link.backlog_bytes());
        let (got, digest) = digest_of(reader, TOTAL);
        assert_eq!(got, TOTAL, "every byte arrived");
        assert_eq!(digest, <[u8; 32]>::from(Sha256::digest(pattern(0, TOTAL))), "in order and unchanged");
        assert_eq!(link.state(), ConnState::Connected);
        assert_eq!(server.connections.load(Ordering::SeqCst), 1, "the session stayed up");
        Box::new(link).close().unwrap();
    }

    fn wait_for(what: &str, secs: u64, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !condition() {
            assert!(Instant::now() < deadline, "no {what} within {secs} s");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn typing_and_a_new_size_reach_the_server_while_the_pane_is_held() {
        let server = serve_with(false, 64 * 1024 * 1024);
        let mut link = SshLink::connect(pinned(&server), 80, 24).unwrap();
        let (_reader, mut writer) = start_flood(&mut link);
        wait_for("the pause", 10, || link.backlog_bytes() >= HIGH_WATER);
        // Long enough for the server to fill the channel behind the pause.
        thread::sleep(Duration::from_millis(500));
        writer.write_all(b"\x03").unwrap();
        wait_for("the typed byte at the server", 10, || server.inputs.lock().unwrap().contains(&3));
        link.resize_px(132, 43, 0, 0).unwrap();
        wait_for("the new size at the server", 10, || server.resizes.lock().unwrap().contains(&(132, 43)));
        assert_eq!(link.state(), ConnState::Connected);
        assert!(link.backlog_bytes() >= HIGH_WATER, "the pane is still held");
        assert!(link.backlog_bytes() < MAX_BACKLOG, "{} bytes wait", link.backlog_bytes());
        Box::new(link).close().unwrap();
    }

    fn stalling_link(server: &Running, stall: Duration) -> SshLink {
        let target = pinned(server);
        let connection = Connection::standalone(target.host.clone(), target).unwrap();
        SshLink::attach_stalling(connection, 80, 24, None, stall).unwrap()
    }

    #[test]
    fn a_pane_that_takes_nothing_for_the_stall_limit_ends_the_shell_with_the_sentence() {
        const STALL: Duration = Duration::from_secs(1);
        let server = serve_with(false, 64 * 1024 * 1024);
        let mut link = stalling_link(&server, STALL);
        let (reader, _writer) = start_flood(&mut link);
        wait_for("the pause", 10, || link.backlog_bytes() >= HIGH_WATER);
        let paused = Instant::now();
        wait_for("the end of the shell", 10, || link.state() == ConnState::Failed);
        assert!(paused.elapsed() >= STALL / 2, "ended after only {:?}", paused.elapsed());
        assert!(link.backlog_bytes() < MAX_BACKLOG / 2, "ended by the stall, not by the cap: {}", link.backlog_bytes());
        // The pane reads on: the sentence is after what was queued.
        let mut out = Out::new(reader);
        out.until("the output arrived faster than the pane could show it. Press Enter to try again.", 30);
        Box::new(link).close().unwrap();
    }

    #[test]
    fn a_pane_that_reads_slowly_is_not_stalled() {
        const STALL: Duration = Duration::from_secs(1);
        let server = serve_with(false, 64 * 1024 * 1024);
        let mut link = stalling_link(&server, STALL);
        let (mut reader, _writer) = start_flood(&mut link);
        wait_for("the pause", 10, || link.backlog_bytes() >= HIGH_WATER);
        // For three stall limits the pane takes a little at a time and never gets below the low mark.
        let mut buf = vec![0u8; 16 * 1024];
        for _ in 0..30 {
            thread::sleep(Duration::from_millis(100));
            assert!(reader.read(&mut buf).unwrap() > 0);
        }
        assert_eq!(link.state(), ConnState::Connected, "a pane that moves is not ended");
        assert!(link.backlog_bytes() >= LOW_WATER);
        Box::new(link).close().unwrap();
    }

    /// The window the holding server grants: small, so that what waits is the client's own.
    const HELD_WINDOW: usize = 64 * 1024;
    const HELD_PIECE: usize = 4096;

    /// A link to a server that has stopped taking input, and a thread that writes `total` bytes of [`pattern`] into it.
    /// The count is what the link's writer has accepted.
    #[allow(clippy::type_complexity)]
    fn write_into_a_held_server(total: usize) -> (Running, SshLink, Box<dyn Read + Send>, Arc<AtomicUsize>, mpsc::Receiver<io::Result<()>>) {
        let server = serve_windowed(false, 0, HELD_WINDOW as u32);
        let mut link = SshLink::connect(pinned(&server), 80, 24).unwrap();
        let mut reader = link.take_reader().unwrap();
        let mut writer = link.take_writer().unwrap();
        let mut greeting = vec![0u8; b"welcome 0\r\n".len()];
        reader.read_exact(&mut greeting).unwrap();
        writer.write_all(b"hold\n").unwrap();
        wait_for("the hold at the server", 10, || server.inputs.lock().unwrap().ends_with(b"hold\n"));
        let accepted = Arc::new(AtomicUsize::new(0));
        let (tx, done) = mpsc::channel();
        let count = accepted.clone();
        thread::spawn(move || {
            let mut sent = 0;
            let result = loop {
                if sent >= total {
                    break Ok(());
                }
                let n = (total - sent).min(HELD_PIECE);
                if let Err(e) = writer.write_all(&pattern(sent, n)) {
                    break Err(e);
                }
                sent += n;
                count.store(sent, Ordering::SeqCst);
            };
            let _ = tx.send(result);
        });
        (server, link, reader, accepted, done)
    }

    #[test]
    fn input_for_a_server_that_takes_none_waits_within_a_bound_and_arrives_whole() {
        use sha2::{Digest, Sha256};
        const TOTAL: usize = 8 * 1024 * 1024;
        let (server, link, _reader, accepted, done) = write_into_a_held_server(TOTAL);
        thread::sleep(Duration::from_secs(2));
        let held = accepted.load(Ordering::SeqCst);
        // The window of the server, what waits here, and the piece that went in last.
        let bound = HELD_WINDOW + MAX_UNSENT + HELD_PIECE;
        assert!(held <= bound, "{held} bytes were taken from the writer for a server that takes none");
        server.open.store(true, Ordering::SeqCst);
        done.recv_timeout(Duration::from_secs(60)).expect("the writer never finished").unwrap();
        wait_for("all of the input at the server", 60, || server.inputs.lock().unwrap().len() == 5 + TOTAL);
        let inputs = server.inputs.lock().unwrap();
        assert_eq!(Sha256::digest(&inputs[5..]), Sha256::digest(pattern(0, TOTAL)), "in order and unchanged");
        drop(inputs);
        Box::new(link).close().unwrap();
    }

    #[test]
    fn closing_a_link_ends_a_write_that_waits_for_the_server() {
        let (_server, link, _reader, accepted, done) = write_into_a_held_server(8 * 1024 * 1024);
        wait_for("a full queue", 10, || accepted.load(Ordering::SeqCst) >= MAX_UNSENT);
        thread::sleep(Duration::from_millis(200));
        assert!(done.try_recv().is_err(), "the write waits");
        let (tx, closed) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(Box::new(link).close().is_ok());
        });
        assert!(closed.recv_timeout(Duration::from_secs(20)).expect("the close never returned"));
        // Either it is refused because the connection is gone, or the rest was discarded with the shell.
        let _ = done.recv_timeout(Duration::from_secs(10)).expect("the writer is still waiting");
    }

    /// Close `link` and fail when that takes longer than any of the bounds of a close together.
    fn close_within_bounds(link: SshLink) {
        let (tx, closed) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(Box::new(link).close().is_ok());
        });
        assert!(closed.recv_timeout(Duration::from_secs(20)).expect("the close never returned"));
    }

    #[test]
    fn a_close_is_read_while_the_startup_line_waits_for_the_server() {
        // A window of nothing: the server never lets one byte of input in.
        let server = serve_windowed(false, 0, 0);
        let mut target = pinned(&server);
        target.startup = Some("tmux attach".into());
        let mut link = SshLink::connect(target, 80, 24).unwrap();
        let _reader = link.take_reader().unwrap();
        wait_for("the shell", 10, || link.state() == ConnState::Connected);
        thread::sleep(Duration::from_millis(200));
        close_within_bounds(link);
        assert!(server.inputs.lock().unwrap().is_empty());
    }

    #[test]
    fn a_close_is_read_while_the_kept_input_waits_for_the_server() {
        let server = serve_windowed(true, 0, 0);
        let mut link = SshLink::connect(pinned(&server), 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        let mut writer = link.take_writer().unwrap();
        out.until("Retrying 1/3", 10);
        writer.write_all(b"kept").unwrap();
        wait_for("the second shell", 10, || server.connections.load(Ordering::SeqCst) == 2 && link.state() == ConnState::Connected);
        thread::sleep(Duration::from_millis(200));
        close_within_bounds(link);
        assert!(server.inputs.lock().unwrap().is_empty());
    }

    #[test]
    fn the_first_writes_of_a_shell_arrive_in_order_and_whole_once_the_window_opens() {
        const STARTUP: &str = "a startup line that is longer than the window of the server";
        let server = serve_tuned(true, 0, 8, |fake| fake.hold_from = 1);
        let mut target = pinned(&server);
        target.startup = Some(STARTUP.into());
        let mut link = SshLink::connect(target, 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        let mut writer = link.take_writer().unwrap();
        out.until("Retrying 1/3", 10);
        writer.write_all(b"kept while down;").unwrap();
        wait_for("the second shell", 10, || server.connections.load(Ordering::SeqCst) == 2 && link.state() == ConnState::Connected);
        writer.write_all(b"typed afterwards").unwrap();
        thread::sleep(Duration::from_millis(200));
        let expected = format!("{STARTUP}\nkept while down;typed afterwards").into_bytes();
        assert!(!server.inputs.lock().unwrap().ends_with(b"typed afterwards"), "the server holds");
        server.open.store(true, Ordering::SeqCst);
        wait_for("all of it, in order", 10, || server.inputs.lock().unwrap().ends_with(&expected));
        Box::new(link).close().unwrap();
    }

    #[test]
    fn a_close_is_read_while_the_server_leaves_the_channel_unanswered() {
        let server = serve_tuned(false, 0, 64 * 1024, |fake| fake.silent = true);
        let link = SshLink::connect(pinned(&server), 80, 24).unwrap();
        wait_for("the request for a channel", 10, || !server.unanswered.lock().unwrap().is_empty());
        close_within_bounds(link);
    }

    #[test]
    fn what_queued_up_for_a_shell_that_ended_does_not_reach_the_next_one() {
        use crate::pane::{Chunk, write_chunks};
        const PIECES: usize = 1024;
        const ALL: usize = PIECES * HELD_PIECE;
        let server = serve_windowed(false, 0, HELD_WINDOW as u32);
        let mut link = SshLink::connect(pinned(&server), 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        let mut writer = link.take_writer().unwrap();
        out.until("welcome 0", 10);
        writer.write_all(b"hold\n").unwrap();
        wait_for("the hold at the server", 10, || server.inputs.lock().unwrap().ends_with(b"hold\n"));

        // What a pane holds: typed pieces and answers to the program's queries, written by the pane's own writer loop.
        let (tx, rx) = mpsc::channel();
        let pending = Arc::new(AtomicUsize::new(0));
        let replies = Arc::new(AtomicUsize::new(0));
        for i in 0..PIECES {
            pending.fetch_add(HELD_PIECE, Ordering::SeqCst);
            let piece = vec![b'o'; HELD_PIECE];
            if i % 2 == 0 {
                tx.send(Chunk::Input(piece)).unwrap();
            } else {
                replies.fetch_add(HELD_PIECE, Ordering::SeqCst);
                tx.send(Chunk::Reply(piece)).unwrap();
            }
        }
        {
            let (pending, replies) = (pending.clone(), replies.clone());
            thread::spawn(move || write_chunks(writer, &rx, &pending, &replies));
        }
        wait_for("a full queue", 10, || pending.load(Ordering::SeqCst) <= ALL - MAX_UNSENT / 2);
        thread::sleep(Duration::from_millis(200));
        assert!(pending.load(Ordering::SeqCst) > ALL / 2, "the writer waits for the server");

        let before = server.inputs.lock().unwrap().len();
        server.cut.store(true, Ordering::SeqCst);
        out.until("welcome 1", 10);
        wait_for("the end of what waited", 10, || pending.load(Ordering::SeqCst) == 0);
        assert_eq!(replies.load(Ordering::SeqCst), 0);

        pending.fetch_add(3, Ordering::SeqCst);
        tx.send(Chunk::Input(b"new".to_vec())).unwrap();
        wait_for("what was typed for the new shell", 10, || server.inputs.lock().unwrap().ends_with(b"new"));
        let reached = server.inputs.lock().unwrap()[before..].to_vec();
        assert_eq!(reached.len(), 3, "bytes of the ended shell reached the new one");
        Box::new(link).close().unwrap();
    }

    /// A person who answers the question about a new host key only when told to, with yes.
    struct Waits(Mutex<mpsc::Receiver<()>>);

    impl Prompter for Waits {
        fn ask(&self, _round: PromptRound) -> PromptAnswer {
            PromptAnswer::Cancelled
        }
        fn confirm_host_key(&self, _round: HostKeyRound) -> HostKeyAnswer {
            let _ = self.0.lock().unwrap().recv_timeout(Duration::from_secs(30));
            HostKeyAnswer::Trust
        }
    }

    #[test]
    fn typing_during_the_login_is_kept_in_whole_writes_and_the_pane_says_what_was_not() {
        let server = serve(false);
        let dir = scratch_dir("kept-login");
        let (answer, question) = mpsc::channel();
        let mut t = target(server.addr, &dir.path().join("known_hosts"));
        t.host_key_prompter = Some(Arc::new(Waits(Mutex::new(question))));
        let mut link = SshLink::connect(t, 80, 24).unwrap();
        let mut out = Out::new(link.take_reader().unwrap());
        let mut writer = link.take_writer().unwrap();
        wait_for("the connection", 10, || server.connections.load(Ordering::SeqCst) == 1);
        // Half the bound, then a write that does not fit, then one that would.
        writer.write_all(&vec![b'a'; MAX_BUFFERED / 2]).unwrap();
        writer.write_all(&vec![b'b'; MAX_BUFFERED / 2 + 1]).unwrap();
        writer.write_all(b"c\r").unwrap();
        out.until("Not everything you typed was kept.", 10);
        answer.send(()).unwrap();
        out.until("welcome 0", 10);
        wait_for("the kept input", 10, || server.inputs.lock().unwrap().len() >= MAX_BUFFERED / 2);
        writer.write_all(b"after").unwrap();
        wait_for("what was typed afterwards", 10, || server.inputs.lock().unwrap().ends_with(b"after"));
        let mut expected = vec![b'a'; MAX_BUFFERED / 2];
        expected.extend_from_slice(b"after");
        assert!(*server.inputs.lock().unwrap() == expected, "a write was cut, or one after a gap was kept");
        assert_eq!(out.seen.matches("Not everything you typed was kept.").count(), 1, "said once");
        Box::new(link).close().unwrap();
    }

    #[test]
    fn the_room_for_unsent_input_is_bounded_and_given_back() {
        let unsent = Arc::new(Unsent::default());
        let waiter = |len: usize| {
            let (unsent, (tx, rx)) = (unsent.clone(), mpsc::channel());
            thread::spawn(move || {
                let _ = tx.send(unsent.hold(len));
            });
            rx
        };
        let short = Duration::from_millis(100);
        let long = Duration::from_secs(5);

        // More than the whole room is taken when nothing else waits, and then nothing more is.
        let paste = unsent.hold(MAX_UNSENT * 4).expect("a large write alone is taken whole");
        let next = waiter(1);
        assert!(next.recv_timeout(short).is_err(), "it waits");
        drop(paste);
        let byte = next.recv_timeout(long).unwrap().expect("room was given back");
        assert_eq!(unsent.state().waiting, MIN_UNSENT_WEIGHT, "a tiny write counts for its bookkeeping");

        // A write that waits when the shell ends is not taken, though room becomes free right after.
        let large = waiter(MAX_UNSENT);
        assert!(large.recv_timeout(short).is_err(), "it waits");
        unsent.shell_ended();
        assert!(large.recv_timeout(long).unwrap().is_none());
        drop(byte);
        assert_eq!(unsent.state().waiting, 0);
        assert!(unsent.hold(MAX_UNSENT).is_some(), "the next shell has all of it");
    }

    #[test]
    fn a_refused_channel_is_worded_and_every_other_error_keeps_its_text() {
        let sentence = "the server refuses another channel on this connection; it limits how many can be open at once";
        assert_eq!(channel_text(&russh::Error::ChannelOpenFailure(ChannelOpenFailure::AdministrativelyProhibited)), sentence);
        assert_eq!(channel_text(&russh::Error::ChannelOpenFailure(ChannelOpenFailure::ResourceShortage)), sentence);
        let other = russh::Error::ChannelOpenFailure(ChannelOpenFailure::ConnectFailed);
        assert_eq!(channel_text(&other), other.to_string(), "a failure of another kind is not worded as a limit");
        assert_eq!(channel_text(&russh::Error::Disconnect), russh::Error::Disconnect.to_string());
    }

    #[test]
    fn a_secret_never_shows_in_debug_output() {
        let auth = SshAuth::Password("hunter2".into());
        assert!(!format!("{auth:?}").contains("hunter2"));
        let auth = SshAuth::Key { path: "/k".into(), passphrase: Some("hunter2".into()) };
        assert!(!format!("{auth:?}").contains("hunter2"));
    }

    // ---- the exec server and the exec tests ----------------------------------------------------------------------

    /// What the exec server saw, shared with the test that started it.
    #[derive(Default)]
    struct ExecSeen {
        /// Connections accepted so far; the index of a connection is the count before it.
        connections: AtomicUsize,
        /// `channel_close` and `channel_eof` calls: the client closed, or ended its input.
        closes: AtomicUsize,
        eofs: AtomicUsize,
        /// Requests an exec channel must never make.
        ptys: AtomicUsize,
        envs: AtomicUsize,
        agents: AtomicUsize,
        /// Every command text, in the order received.
        commands: Mutex<Vec<String>>,
        /// Every signal name the client sent (`KILL`).
        signals: Mutex<Vec<String>>,
    }

    impl ExecSeen {
        fn commands(&self) -> Vec<String> {
            self.commands.lock().unwrap().clone()
        }
    }

    /// Which session channels the exec server accepts.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ChannelPolicy {
        Open,
        /// The first channel of a connection is accepted and every later one is rejected: a cached connection that
        /// has gone bad without being closed.
        RejectAfterFirst,
        RejectAll,
    }

    /// The exec server: password `pw` for user `holz`, and a "shell" whose commands are the verbs of `exec_request`.
    #[derive(Clone)]
    struct ExecFake {
        seen: Arc<ExecSeen>,
        /// The index of this connection.
        index: usize,
        policy: ChannelPolicy,
        /// Channels opened on this connection so far.
        channels: usize,
        /// Channels of a `cat` command: it ends when the client's end of input arrives.
        cats: std::collections::HashSet<ChannelId>,
    }

    impl server::Server for ExecFake {
        type Handler = Self;
        fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
            let mut handler = self.clone();
            handler.index = self.seen.connections.fetch_add(1, Ordering::SeqCst);
            handler
        }
    }

    /// End a command the way a shell does: the exit status, the end of output, then the close.
    fn end_command(session: &mut Session, channel: ChannelId, status: u32) -> std::result::Result<(), russh::Error> {
        session.exit_status_request(channel, status)?;
        session.eof(channel)?;
        session.close(channel)?;
        Ok(())
    }

    impl server::Handler for ExecFake {
        type Error = russh::Error;

        async fn auth_password(&mut self, user: &str, password: &str) -> std::result::Result<Auth, Self::Error> {
            Ok(if user == "holz" && password == "pw" { Auth::Accept } else { Auth::reject() })
        }

        async fn channel_open_session(
            &mut self,
            _channel: Channel<Msg>,
            reply: server::ChannelOpenHandle,
            _session: &mut Session,
        ) -> std::result::Result<(), Self::Error> {
            self.channels += 1;
            let accept = match self.policy {
                ChannelPolicy::Open => true,
                ChannelPolicy::RejectAfterFirst => self.channels == 1,
                ChannelPolicy::RejectAll => false,
            };
            if accept {
                reply.accept().await;
            } else {
                // A dropped handle rejects the channel.
                drop(reply);
            }
            Ok(())
        }

        async fn pty_request(
            &mut self,
            _channel: ChannelId,
            _term: &str,
            _cols: u32,
            _rows: u32,
            _px_w: u32,
            _px_h: u32,
            _modes: &[(russh::Pty, u32)],
            _session: &mut Session,
        ) -> std::result::Result<(), Self::Error> {
            self.seen.ptys.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn env_request(
            &mut self,
            _channel: ChannelId,
            _name: &str,
            _value: &str,
            _session: &mut Session,
        ) -> std::result::Result<(), Self::Error> {
            self.seen.envs.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn agent_request(&mut self, _channel: ChannelId, _session: &mut Session) -> std::result::Result<bool, Self::Error> {
            self.seen.agents.fetch_add(1, Ordering::SeqCst);
            Ok(false)
        }

        async fn channel_eof(&mut self, channel: ChannelId, session: &mut Session) -> std::result::Result<(), Self::Error> {
            self.seen.eofs.fetch_add(1, Ordering::SeqCst);
            if self.cats.remove(&channel) {
                session.data(channel, b"eof\n".to_vec())?;
                end_command(session, channel, 0)?;
            }
            Ok(())
        }

        async fn channel_close(&mut self, _channel: ChannelId, _session: &mut Session) -> std::result::Result<(), Self::Error> {
            self.seen.closes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn signal(&mut self, _channel: ChannelId, signal: Sig, _session: &mut Session) -> std::result::Result<(), Self::Error> {
            self.seen.signals.lock().unwrap().push(format!("{signal:?}"));
            Ok(())
        }

        async fn exec_request(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> std::result::Result<(), Self::Error> {
            let command = String::from_utf8_lossy(data).to_string();
            self.seen.commands.lock().unwrap().push(command.clone());
            let (verb, arg) = command.split_once(' ').unwrap_or((command.as_str(), ""));
            if verb == "refuse" {
                session.channel_failure(channel)?;
                return Ok(());
            }
            session.channel_success(channel)?;
            match verb {
                "exit" => end_command(session, channel, arg.parse().unwrap())?,
                // Ended by a signal: the exit-signal request, then the close, as a shell reports a killed child.
                "kill" => {
                    let signal = match arg {
                        "HUP" => Sig::HUP,
                        "KILL" => Sig::KILL,
                        "TERM" => Sig::TERM,
                        other => Sig::Custom(other.to_string()),
                    };
                    session.exit_signal_request(channel, signal, false, "", "")?;
                    session.close(channel)?;
                }
                // `n` bytes on stdout (byte i is i % 251) and on stderr (byte i is (i + 100) % 251), in 16 KiB chunks.
                "flood" => {
                    let total: usize = arg.parse().unwrap();
                    let mut sent = 0;
                    while sent < total {
                        let n = (total - sent).min(16 * 1024);
                        session.data(channel, (sent..sent + n).map(|i| (i % 251) as u8).collect::<Vec<u8>>())?;
                        session.extended_data(channel, 1, (sent..sent + n).map(|i| ((i + 100) % 251) as u8).collect::<Vec<u8>>())?;
                        sent += n;
                    }
                    end_command(session, channel, 0)?;
                }
                // `conn <index>`: which connection of the server ran the command.
                "conn" => {
                    session.data(channel, format!("conn {}\n", self.index).into_bytes())?;
                    end_command(session, channel, 0)?;
                }
                // The server drops the connection 50 ms after the command, without a reply.
                "cut" => {
                    let handle = session.handle();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        let _ = handle.disconnect(Disconnect::ByApplication, "cut".into(), "en".into()).await;
                    });
                }
                // A finished command, and then the server drops the idle connection.
                "bye" => {
                    session.data(channel, b"bye\n".to_vec())?;
                    end_command(session, channel, 0)?;
                    let handle = session.handle();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        let _ = handle.disconnect(Disconnect::ByApplication, "bye".into(), "en".into()).await;
                    });
                }
                // `nap <ms>`: a slow command, so two calls overlap.
                "nap" => {
                    let wait: u64 = arg.parse().unwrap();
                    let handle = session.handle();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(wait)).await;
                        let _ = handle.data(channel, b"napped\n".to_vec()).await;
                        let _ = handle.exit_status_request(channel, 0).await;
                        let _ = handle.eof(channel).await;
                        let _ = handle.close(channel).await;
                    });
                }
                // Prints a line and then never ends.
                "partial" => session.data(channel, format!("{arg}\n").into_bytes())?,
                // Closes without an exit status.
                "quiet" => session.close(channel)?,
                // The end of output comes first and the exit status 150 ms later.
                "late" => {
                    let status: u32 = arg.parse().unwrap();
                    session.data(channel, b"x".to_vec())?;
                    session.eof(channel)?;
                    let handle = session.handle();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        let _ = handle.exit_status_request(channel, status).await;
                        let _ = handle.close(channel).await;
                    });
                }
                "say" => {
                    session.data(channel, format!("{arg}\n").into_bytes())?;
                    end_command(session, channel, 0)?;
                }
                // Reads its input like `cat`: it ends only when the client's end of input arrives.
                "cat" => {
                    self.cats.insert(channel);
                }
                "mixed" => {
                    session.data(channel, b"out-1\n".to_vec())?;
                    session.extended_data(channel, 1, b"err-1\n".to_vec())?;
                    session.data(channel, b"out-2\n".to_vec())?;
                    end_command(session, channel, 3)?;
                }
                // Any other verb is a command the "shell" does not know.
                _ => {
                    session.extended_data(channel, 1, b"not found\n".to_vec())?;
                    end_command(session, channel, 127)?;
                }
            }
            Ok(())
        }
    }

    struct ExecServer {
        addr: SocketAddr,
        key: PrivateKey,
        seen: Arc<ExecSeen>,
    }

    /// Start the exec server on a thread of its own; it runs until the process ends.
    fn serve_exec() -> ExecServer {
        serve_exec_with(ChannelPolicy::Open)
    }

    fn serve_exec_with(policy: ChannelPolicy) -> ExecServer {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let mut config = server::Config::default();
        config.keys = vec![key.clone()];
        config.auth_rejection_time = Duration::from_millis(0);
        config.auth_rejection_time_initial = Some(Duration::from_millis(0));
        let config = Arc::new(config);
        let seen = Arc::new(ExecSeen::default());
        let mut fake = ExecFake { seen: seen.clone(), index: 0, policy, channels: 0, cats: Default::default() };
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                let socket = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
                tx.send(socket.local_addr().unwrap()).unwrap();
                let _ = fake.run_on_socket(config, &socket).await;
            });
        });
        ExecServer { addr: rx.recv().unwrap(), key, seen }
    }

    /// A directory of the test's own, removed when the test ends (also when it fails).
    struct Scratch(PathBuf);

    impl Scratch {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch_dir(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("holzwave-exec-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    /// A saved connection to the exec server the way `profiles.rs` builds one: a known hosts file, the asking policy,
    /// and the server's key already learned (as if the user's own pane had connected before).
    fn exec_target(server: &ExecServer, dir: &std::path::Path) -> SshTarget {
        let known = dir.join("known_hosts");
        let mut t = target(server.addr, &known);
        t.host_key = HostKeyPolicy::Ask;
        learn_host_key("127.0.0.1", server.addr.port(), server.key.public_key(), &known).unwrap();
        t
    }

    /// The same target with an existing empty known hosts file: the server's key is unknown.
    fn exec_target_untrusted(server: &ExecServer, dir: &std::path::Path) -> SshTarget {
        let known = dir.join("known_hosts");
        std::fs::write(&known, "").unwrap();
        let mut t = target(server.addr, &known);
        t.host_key = HostKeyPolicy::Ask;
        t
    }

    fn run_default(exec: &SshExec, command: &str) -> ExecResult {
        exec.exec(command, &ExecLimits::default(), &ExecCancel::new()).unwrap()
    }

    /// Poll `condition` until it holds, or fail after five seconds.
    fn wait_until(what: &str, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "{what} was never seen");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn exec_round_trip_carries_stdout_stderr_and_exit_status() {
        let server = serve_exec();
        let dir = scratch_dir("s5");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        assert_eq!(exec.label(), "Test host");
        let result = run_default(&exec, "mixed");
        assert_eq!(result.stdout, b"out-1\nout-2\n", "stdout: Data");
        assert_eq!(result.stderr, b"err-1\n", "stderr: ExtendedData with type 1");
        assert_eq!(result.status, Some(3), "the exit status");
        assert_eq!(result.end, ExecEnd::Finished);
        assert!(!result.truncated);
        assert_eq!(result.dropped, 0);
    }

    #[test]
    fn exec_asks_for_no_terminal_no_environment_and_no_agent_and_closes_stdin() {
        let server = serve_exec();
        let dir = scratch_dir("channel");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let result = run_default(&exec, "say hello");
        assert_eq!(result.stdout, b"hello\n");
        assert!(result.stderr.is_empty());
        assert_eq!(result.status, Some(0));
        // A command that reads its input ends as soon as the client ends it, instead of waiting for the time-out.
        let limits = ExecLimits { max_output: DEFAULT_EXEC_OUTPUT, timeout: Duration::from_secs(10) };
        let started = Instant::now();
        let result = exec.exec("cat", &limits, &ExecCancel::new()).unwrap();
        assert_eq!(result.stdout, b"eof\n");
        assert_eq!(result.end, ExecEnd::Finished);
        assert!(started.elapsed() < Duration::from_secs(5), "the end of input was not sent at once");
        wait_until("the client's end of input", || server.seen.eofs.load(Ordering::SeqCst) >= 1);
        assert_eq!(server.seen.commands(), vec!["say hello".to_string(), "cat".to_string()], "each command is written once, as given");
        assert_eq!(server.seen.ptys.load(Ordering::SeqCst), 0, "no terminal");
        assert_eq!(server.seen.envs.load(Ordering::SeqCst), 0, "no environment");
        assert_eq!(server.seen.agents.load(Ordering::SeqCst), 0, "no agent forwarding");
    }

    #[test]
    fn exec_never_learns_a_host_key() {
        let server = serve_exec();
        let dir = scratch_dir("learn");
        let target = exec_target_untrusted(&server, dir.path());
        assert_eq!(target.host_key, HostKeyPolicy::Ask, "the policy the caller gave would have asked and could have learned the key");
        let known = target.known_hosts.clone();
        let exec = SshExec::new("Test host", target).unwrap();
        let error = exec.exec("say hello", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
        assert!(error.contains("is not known"), "{error}");
        assert_eq!(std::fs::read_to_string(&known).unwrap(), "", "no key was written");
        assert!(server.seen.commands().is_empty(), "no command reached the server");
    }

    #[test]
    fn exec_refuses_a_changed_host_key() {
        let first = serve_exec();
        let second = serve_exec();
        let dir = scratch_dir("changed");
        let known = dir.path().join("known_hosts");
        // The first server's key is known under the second server's name.
        learn_host_key("127.0.0.1", second.addr.port(), first.key.public_key(), &known).unwrap();
        let mut t = target(second.addr, &known);
        t.host_key = HostKeyPolicy::Ask;
        let exec = SshExec::new("Test host", t).unwrap();
        let error = exec.exec("say hello", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
        assert!(error.contains("CHANGED"), "{error}");
        assert!(second.seen.commands().is_empty());
    }

    // There is no case for a target without a known hosts file or one that accepts any key: the type rules both out.

    #[test]
    fn exec_pins_every_host_of_a_jump_chain() {
        let known = std::path::PathBuf::from("/nonexistent/known_hosts");
        let inner = SshTarget::new("inner.example", "holz", SshAuth::Password("pw".into()), &known);
        let mut middle = SshTarget::new("middle.example", "holz", SshAuth::Password("pw".into()), &known);
        middle.jump = Some(Box::new(inner));
        let mut outer = SshTarget::new("outer.example", "holz", SshAuth::Password("pw".into()), &known);
        outer.jump = Some(Box::new(middle));

        let pinned = pin_hosts(&outer);
        assert_eq!(pinned.host_key, HostKeyPolicy::Strict);
        let middle = pinned.jump.as_deref().unwrap();
        assert_eq!(middle.host_key, HostKeyPolicy::Strict);
        assert_eq!(middle.jump.as_deref().unwrap().host_key, HostKeyPolicy::Strict);
        // The caller's target is untouched: the pinned one is a copy.
        assert_eq!(outer.host_key, HostKeyPolicy::Ask);
        assert_eq!(outer.jump.as_deref().unwrap().host_key, HostKeyPolicy::Ask);
    }

    #[test]
    fn exec_tail_keeps_the_last_bytes_and_counts_the_rest() {
        // 3 then 4 bytes at cap 5: the last 5 of the 7 remain.
        let mut tail = Tail::new(5);
        tail.push(b"abc");
        tail.push(b"defg");
        assert_eq!(tail.dropped(), 2);
        assert_eq!(tail.into_vec(), b"cdefg");

        // One push longer than the cap keeps its last `cap` bytes.
        let mut tail = Tail::new(4);
        tail.push(b"xy");
        tail.push(b"0123456789");
        assert_eq!(tail.dropped(), 8);
        assert_eq!(tail.into_vec(), b"6789");

        // A cap of 1 keeps the last byte.
        let mut tail = Tail::new(1);
        tail.push(b"ab");
        tail.push(b"c");
        assert_eq!(tail.dropped(), 2);
        assert_eq!(tail.into_vec(), b"c");

        // An empty push changes nothing.
        let mut tail = Tail::new(3);
        tail.push(b"ab");
        tail.push(b"");
        assert_eq!(tail.dropped(), 0);
        assert_eq!(tail.into_vec(), b"ab");

        // Order survives the wrap of the ring: many small pushes against a small cap.
        let mut tail = Tail::new(7);
        let all: Vec<u8> = (0..100u8).collect();
        for chunk in all.chunks(3) {
            tail.push(chunk);
        }
        assert_eq!(tail.dropped(), 93);
        assert_eq!(tail.into_vec(), all[93..].to_vec());
    }

    #[test]
    fn exec_result_debug_hides_the_output() {
        let result = ExecResult {
            stdout: b"secret-marker".to_vec(),
            stderr: b"err".to_vec(),
            status: Some(0),
            end: ExecEnd::Finished,
            truncated: false,
            dropped: 0,
        };
        let shown = format!("{result:?}");
        assert!(!shown.contains("secret-marker"), "{shown}");
        assert!(shown.contains("13"), "the byte count of stdout is shown: {shown}");
    }

    #[test]
    fn exec_limits_are_clamped() {
        let low = ExecLimits { max_output: 0, timeout: Duration::ZERO }.clamped();
        assert_eq!(low, ExecLimits { max_output: 1, timeout: MIN_EXEC_TIMEOUT });
        let high = ExecLimits { max_output: usize::MAX, timeout: Duration::MAX }.clamped();
        assert_eq!(high, ExecLimits { max_output: MAX_EXEC_OUTPUT, timeout: MAX_EXEC_TIMEOUT });
        assert_eq!(MAX_EXEC_OUTPUT, 1024 * 1024);
        assert_eq!(MAX_EXEC_TIMEOUT, Duration::from_secs(600));
        let inside = ExecLimits { max_output: 4096, timeout: Duration::from_secs(5) };
        assert_eq!(inside.clamped(), inside);
        assert_eq!(ExecLimits::default().clamped(), ExecLimits::default());

        // `exec` applies it to what the caller passes: a cap of 0 keeps one byte.
        let server = serve_exec();
        let dir = scratch_dir("clamp");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let limits = ExecLimits { max_output: 0, timeout: Duration::MAX };
        let result = exec.exec("say hello", &limits, &ExecCancel::new()).unwrap();
        assert_eq!(result.stdout, b"\n");
        assert_eq!(result.dropped, 5);
        assert!(result.truncated);
        assert_eq!(result.end, ExecEnd::Finished);
    }

    #[test]
    fn exec_checks_the_command_before_it_connects() {
        let server = serve_exec();
        let dir = scratch_dir("check");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let too_long = "a".repeat(MAX_EXEC_COMMAND + 1);
        for (command, needle) in
            [("", "empty"), ("   \t\n ", "empty"), ("say a\0b", "NUL"), (too_long.as_str(), "longer")]
        {
            let error = exec.exec(command, &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
            assert!(error.contains(needle), "{needle}: {error}");
            assert!(command.trim().is_empty() || !error.contains(command), "the error repeats the command: {error}");
        }
        assert_eq!(server.seen.connections.load(Ordering::SeqCst), 0, "nothing was connected for a bad command");
        // The longest command passes the check, and a script with newlines does too.
        check_command(&"a".repeat(MAX_EXEC_COMMAND)).unwrap();
        check_command("set -e\necho one\necho two").unwrap();
    }

    #[test]
    fn exec_errors_never_contain_the_command_or_the_password() {
        let server = serve_exec();
        let dir = scratch_dir("secret");
        let exec = SshExec::new("Test host", exec_target_untrusted(&server, dir.path())).unwrap();
        let error = exec
            .exec("echo SECRET-MARKER-123", &ExecLimits::default(), &ExecCancel::new())
            .unwrap_err()
            .to_string();
        assert!(error.contains("is not known"), "the host key is what was refused: {error}");
        assert!(!error.contains("SECRET-MARKER-123"), "{error}");
        assert!(!error.contains("pw"), "{error}");
    }

    #[test]
    fn exec_flood_is_cut_to_the_tail_per_stream_and_counted() {
        let server = serve_exec();
        let dir = scratch_dir("flood");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        // 2 097 229 bytes per stream is a little more than the 2 MiB window of the connection.
        let total = 2_097_229usize;
        let cap = 65_536usize;
        let limits = ExecLimits { max_output: cap, timeout: Duration::from_secs(60) };
        let result = exec.exec(&format!("flood {total}"), &limits, &ExecCancel::new()).unwrap();
        let expected_out: Vec<u8> = (total - cap..total).map(|i| (i % 251) as u8).collect();
        let expected_err: Vec<u8> = (total - cap..total).map(|i| ((i + 100) % 251) as u8).collect();
        assert!(result.stdout == expected_out, "stdout is not the last {cap} bytes of the sequence");
        assert!(result.stderr == expected_err, "stderr is not the last {cap} bytes of its sequence");
        assert_eq!(result.dropped, 2 * (total - cap) as u64);
        assert!(result.truncated);
        assert_eq!(result.status, Some(0));
        assert_eq!(result.end, ExecEnd::Finished);
    }

    #[test]
    fn exec_a_command_that_never_ends_stops_at_the_timeout_and_keeps_its_output() {
        let server = serve_exec();
        let dir = scratch_dir("timeout");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let limits = ExecLimits { max_output: DEFAULT_EXEC_OUTPUT, timeout: Duration::from_millis(300) };
        let started = Instant::now();
        let result = exec.exec("partial hello", &limits, &ExecCancel::new()).unwrap();
        assert!(started.elapsed() < Duration::from_secs(3), "took {:?}", started.elapsed());
        assert_eq!(result.end, ExecEnd::TimedOut);
        assert_eq!(result.stdout, b"hello\n");
        assert_eq!(result.status, None);
        wait_until("signal KILL", || server.seen.signals.lock().unwrap().iter().any(|s| s == "KILL"));
        wait_until("the client's close", || server.seen.closes.load(Ordering::SeqCst) >= 1);
        // The connection outlives the closed channel.
        let again = run_default(&exec, "say again");
        assert_eq!(again.stdout, b"again\n");
        assert_eq!(server.seen.connections.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn exec_cancel_stops_a_running_command_and_keeps_its_output() {
        let server = serve_exec();
        let dir = scratch_dir("cancel");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let cancel = ExecCancel::new();
        let raised = Arc::new(Mutex::new(None::<Instant>));
        let helper = {
            let (cancel, seen, raised) = (cancel.clone(), server.seen.clone(), raised.clone());
            thread::spawn(move || {
                wait_until("the command", || seen.commands().iter().any(|c| c == "partial hello"));
                // Let the first line cross the loopback before the cancel.
                thread::sleep(Duration::from_millis(300));
                *raised.lock().unwrap() = Some(Instant::now());
                cancel.cancel();
            })
        };
        let limits = ExecLimits { max_output: DEFAULT_EXEC_OUTPUT, timeout: Duration::from_secs(60) };
        let result = exec.exec("partial hello", &limits, &cancel).unwrap();
        let returned = Instant::now();
        helper.join().unwrap();
        let raised = raised.lock().unwrap().unwrap();
        assert!(returned.duration_since(raised) < Duration::from_secs(1), "took {:?}", returned.duration_since(raised));
        assert!(cancel.is_cancelled());
        assert_eq!(result.end, ExecEnd::Cancelled);
        assert_eq!(result.stdout, b"hello\n");
        assert_eq!(result.status, None);
        wait_until("signal KILL", || server.seen.signals.lock().unwrap().iter().any(|s| s == "KILL"));
    }

    #[test]
    fn exec_cancelled_before_it_starts_sends_nothing() {
        let server = serve_exec();
        let dir = scratch_dir("precancel");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let cancel = ExecCancel::new();
        cancel.cancel();
        cancel.cancel();
        let result = exec.exec("say hello", &ExecLimits::default(), &cancel).unwrap();
        assert_eq!(result.end, ExecEnd::Cancelled);
        assert!(result.stdout.is_empty() && result.stderr.is_empty());
        assert_eq!(result.status, None);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(server.seen.connections.load(Ordering::SeqCst), 0, "nothing was connected");
        assert!(server.seen.commands().is_empty());
    }

    #[test]
    fn exec_a_signal_exit_is_128_plus_the_signal_number() {
        let server = serve_exec();
        let dir = scratch_dir("signals");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        for (command, status) in [("kill TERM", 143), ("kill KILL", 137), ("kill HUP", 129), ("kill XYZ", 128), ("exit 7", 7)] {
            let result = run_default(&exec, command);
            assert_eq!(result.status, Some(status), "{command}");
            assert_eq!(result.end, ExecEnd::Finished, "{command}");
        }
        assert_eq!(signal_number(&Sig::INT), 2);
        assert_eq!(signal_number(&Sig::QUIT), 3);
        assert_eq!(signal_number(&Sig::ABRT), 6);
        assert_eq!(signal_number(&Sig::SEGV), 11);
        assert_eq!(signal_number(&Sig::PIPE), 13);
        assert_eq!(signal_number(&Sig::ALRM), 14);
    }

    #[test]
    fn exec_reads_the_exit_status_that_follows_the_end_of_output() {
        let server = serve_exec();
        let dir = scratch_dir("late");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let result = run_default(&exec, "late 5");
        assert_eq!(result.stdout, b"x");
        assert_eq!(result.status, Some(5));
        assert_eq!(result.end, ExecEnd::Finished);
    }

    #[test]
    fn exec_a_close_without_a_status_gives_none() {
        let server = serve_exec();
        let dir = scratch_dir("quiet");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let result = run_default(&exec, "quiet");
        assert_eq!(result.status, None);
        assert_eq!(result.end, ExecEnd::Finished);
    }

    #[test]
    fn exec_a_refused_request_is_an_error() {
        let server = serve_exec();
        let dir = scratch_dir("refuse");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let error = exec.exec("refuse", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
        assert!(error.contains("refused"), "{error}");
    }

    #[test]
    fn exec_replaces_a_cached_connection_once_when_no_channel_opens_on_it() {
        let server = serve_exec_with(ChannelPolicy::RejectAfterFirst);
        let dir = scratch_dir("replace");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        assert_eq!(run_default(&exec, "conn").stdout, b"conn 0\n");
        // The cached connection refuses the next channel; it is replaced, and the command runs on the new one.
        assert_eq!(run_default(&exec, "conn").stdout, b"conn 1\n");
        assert_eq!(server.seen.connections.load(Ordering::SeqCst), 2);
        assert_eq!(server.seen.commands(), vec!["conn".to_string(), "conn".to_string()], "once per connection");
    }

    #[test]
    fn exec_does_not_retry_on_a_connection_it_just_made() {
        let server = serve_exec_with(ChannelPolicy::RejectAll);
        let dir = scratch_dir("noretry");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let error = exec.exec("conn", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
        assert!(error.starts_with("unsupported: ssh exec: "), "{error}");
        assert_eq!(server.seen.connections.load(Ordering::SeqCst), 1);
        assert!(server.seen.commands().is_empty());
    }

    #[test]
    fn exec_never_runs_a_command_twice_when_the_connection_is_lost_while_it_runs() {
        let server = serve_exec();
        let dir = scratch_dir("lost");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let result = run_default(&exec, "cut");
        assert_eq!(result.end, ExecEnd::Lost);
        assert!(result.stdout.is_empty());
        assert_eq!(result.status, None);
        assert_eq!(server.seen.connections.load(Ordering::SeqCst), 1);
        assert_eq!(server.seen.commands().iter().filter(|c| *c == "cut").count(), 1, "the command was written once");
        // The lost connection is forgotten: the next command runs on a new one, and `cut` is still not repeated.
        assert_eq!(run_default(&exec, "conn").stdout, b"conn 1\n");
        assert_eq!(server.seen.connections.load(Ordering::SeqCst), 2);
        assert_eq!(server.seen.commands().iter().filter(|c| *c == "cut").count(), 1);
    }

    #[test]
    fn exec_replaces_a_connection_the_server_closed_while_idle() {
        let server = serve_exec();
        let dir = scratch_dir("idle");
        let exec = SshExec::new("Test host", exec_target(&server, dir.path())).unwrap();
        let result = run_default(&exec, "bye");
        assert_eq!(result.stdout, b"bye\n");
        assert_eq!(result.end, ExecEnd::Finished);
        wait_until("the cached connection to be closed", || !exec.conn.is_connected());
        // No attempt on the dead handle: the next command goes straight to a new connection.
        assert_eq!(run_default(&exec, "conn").stdout, b"conn 1\n");
        assert_eq!(server.seen.connections.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn exec_calls_at_the_same_time_share_one_connection() {
        let server = serve_exec();
        let dir = scratch_dir("parallel");
        let exec = Arc::new(SshExec::new("Test host", exec_target(&server, dir.path())).unwrap());
        let calls: Vec<_> = (0..2)
            .map(|_| {
                let exec = exec.clone();
                thread::spawn(move || run_default(&exec, "nap 300"))
            })
            .collect();
        for call in calls {
            let result = call.join().unwrap();
            assert_eq!(result.stdout, b"napped\n");
            assert_eq!(result.end, ExecEnd::Finished);
        }
        assert_eq!(server.seen.connections.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn exec_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<SshExec>();
        assert_send_sync::<ExecCancel>();
        assert_send_sync::<ExecResult>();
    }

    /// Against a real SSH server, for the questions the in-process server cannot answer: the order of exit status and
    /// close, whether a signal request stops a process, the sessions limit. What it prints is for the owner to read.
    #[test]
    #[ignore = "needs a real SSH server: set HOLZWAVE_TEST_SSH_HOST, _USER, _KEY, _KNOWN_HOSTS and optionally _PORT"]
    fn exec_against_a_real_host() {
        fn var(name: &str) -> String {
            std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
        }
        let mut t = SshTarget::new(
            var("HOLZWAVE_TEST_SSH_HOST"),
            var("HOLZWAVE_TEST_SSH_USER"),
            SshAuth::Key { path: var("HOLZWAVE_TEST_SSH_KEY").into(), passphrase: None },
            var("HOLZWAVE_TEST_SSH_KNOWN_HOSTS"),
        );
        if let Ok(port) = std::env::var("HOLZWAVE_TEST_SSH_PORT") {
            t.port = port.parse().expect("HOLZWAVE_TEST_SSH_PORT is a port number");
        }
        t.host_key = HostKeyPolicy::Strict;
        let exec = SshExec::new("Real host", t).unwrap();

        let result = run_default(&exec, "sh -c 'echo out; echo err >&2; exit 3'");
        assert_eq!(result.stdout, b"out\n");
        assert_eq!(result.stderr, b"err\n");
        assert_eq!(result.status, Some(3));
        assert_eq!(result.end, ExecEnd::Finished);

        // The input is closed at once, so `cat` ends instead of waiting.
        let started = Instant::now();
        let result = run_default(&exec, "cat");
        assert_eq!((result.status, result.end), (Some(0), ExecEnd::Finished));
        assert!(started.elapsed() < Duration::from_secs(10), "cat waited for input");

        let limits = ExecLimits { max_output: 1000, timeout: Duration::from_secs(30) };
        let result = exec.exec("head -c 3000000 /dev/zero", &limits, &ExecCancel::new()).unwrap();
        assert_eq!(result.stdout.len(), 1000);
        assert_eq!(result.dropped, 2_999_000);

        // For a human to read: what a process killed by a signal reports, and what a timed-out `sleep 30` does.
        let result = run_default(&exec, "sh -c 'kill -TERM $$'");
        println!("killed by TERM: status {:?}, end {:?}", result.status, result.end);
        let limits = ExecLimits { max_output: 1000, timeout: Duration::from_secs(1) };
        let started = Instant::now();
        let result = exec.exec("sleep 30", &limits, &ExecCancel::new()).unwrap();
        println!("sleep 30 with a 1 s limit: end {:?} after {:?}, status {:?}", result.end, started.elapsed(), result.status);
    }
}
