// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! One SSH connection per saved connection, shared by everything that needs the host.
//!
//! A [`Connection`] owns the login of one saved SSH profile. The file browser ([`crate::files::SftpSource`]) and the
//! command runner ([`crate::ssh::SshExec`]) take their channels from it instead of logging in on their own, so one host
//! in use by a file browser, a monitor and the agent costs one TCP connection and one password or one-time-code prompt.
//! A [`SessionPool`] keeps one connection per profile id and generation of the connection list
//! ([`crate::connections::Connections::session`]); [`Connection::standalone`] makes a connection with a runtime of its
//! own, which is what `SshExec::new` and `SftpSource::new` use, so each of them still works without a pool.
//!
//! Five rules make the sharing safe. Each one is a test in `tests/pool.rs`.
//!
//! 1. **Every consumer of a channel drains at once, except the shell, and that only for a bounded time.** A channel that
//!    is not read gets no new window, which slows its own sender only. But the queue between the session task and a channel
//!    has a fixed number of slots, and when they are full the session task waits, and every channel of the connection with
//!    it. The consumers here read continuously into bounded buffers, and a forwarded socket ([`Connection::forward`])
//!    hands its bytes to the code that answers through a queue of [`FORWARD_QUEUE`] chunks with `try_send` and closes its
//!    channel when the queue is full. The shell ([`crate::ssh::SshLink`]) is the one consumer that may pause: its window is
//!    how the remote program is slowed down to the speed of the pane, while the others go on. It stops reading above
//!    [`crate::ssh::HIGH_WATER`], goes on below [`crate::ssh::LOW_WATER`] and ends its channel when the pane takes nothing
//!    for [`crate::ssh::STALL_LIMIT`]. A consumer added later drains at once and never queues without a bound. The shell's
//!    part is tested in `tests/pool_shell.rs`.
//! 2. **The host-key policy belongs to the opener.** An [`Open::Pinned`] opener (a monitor, the agent, an exec) checks
//!    the host key of the host and of every jump host strictly: it never *learns* a key, so an unknown key is refused
//!    and the known hosts file stays as it was. An [`Open::Interactive`] opener (a pane, a file browser) asks the
//!    person about an unknown key and learns it after their yes. While that question is open a pinned opener is not made
//!    to wait behind it, and the bounds of the login stand still. A session made by either opener serves both
//!    afterwards, since by then the key was learned by the person's own yes or was known before. A key that changed is
//!    refused for both, loudly.
//! 3. **A login runs on the pool's runtime, never on the caller's.** A channel handle is runtime-neutral, but the
//!    session task of `russh` is spawned on the runtime that runs the login: a caller that ends (a pane's thread, a
//!    one-off runtime) must not take the session with it. Logins are single flight (one at a time per connection, every
//!    waiter gets the same result) and bounded to [`OPEN_TIMEOUT`].
//! 4. **A background opener waits after a failure.** After a refused login ([`COOLDOWN_FATAL`]) or a lost connection
//!    ([`COOLDOWN_LOST`]) an [`Open::Pinned`] open answers with the same reason without any network attempt, so a wrong
//!    password is not tried every second against a server that locks accounts. An [`Open::Interactive`] open is never
//!    delayed: a person who presses Enter or clicks a folder is never made to wait.
//! 5. **Idle and bounds.** A session with no lease and no use for [`IDLE`] is closed, and at most [`MAX_CONNECTIONS`]
//!    connections are kept.

use std::collections::HashMap;
use std::future::Future;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use russh::client::Handle;
use russh::Disconnect;
use russh_sftp::client::{RawSftpSession, SftpSession};
use tokio::sync::mpsc as tmpsc;

use crate::files::sftp_said;
use crate::ssh::{
    Client, HOST_KEY_NOT_TRUSTED, HostKeyAsking, Outcome, PROMPT_BACKGROUND, PROMPT_ROUNDS, PROMPT_WAIT, SshTarget, channel_text,
    host_key_unknown, open_waiting, pin_hosts, within,
};
use crate::{Error, Result};

/// A session with no lease and no use for this long is closed by the reaper.
pub const IDLE: Duration = Duration::from_secs(120);
/// The most connections a pool keeps.
pub const MAX_CONNECTIONS: usize = 16;
/// How long a background opener waits after a refused login, a changed or refused host key or an unusable key.
pub const COOLDOWN_FATAL: Duration = Duration::from_secs(15);
/// How long a background opener waits after a lost or timed-out connection.
pub const COOLDOWN_LOST: Duration = Duration::from_secs(3);
/// How long one login (connect, host key, authentication, jump hosts) may take, when no person has to answer a question.
/// A login that does (see [`crate::ssh::SshTarget::asks_a_person`]) gets this and the time of every round of questions.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(20);
/// How long opening a channel for files or listings may take. Some servers answer every channel through one queue, and with
/// them a paused pane can hold the answer to this open for up to [`STALL_LIMIT`](crate::ssh::STALL_LIMIT), so the open waits
/// longer than that.
const FILE_CHANNEL_TIMEOUT: Duration = crate::ssh::STALL_LIMIT.saturating_add(Duration::from_secs(10));
/// How often, and how far apart, a refused SFTP channel is asked for again after the other one was ended: the server
/// frees the place a moment after the close.
const CHANNEL_WAITS: u32 = 10;
const CHANNEL_WAIT: Duration = Duration::from_millis(50);

/// The other of a session's two SFTP channels: the one for files or the one for listings.
#[derive(Clone, Copy)]
enum Other {
    Files,
    Lister,
}
/// How often the reaper looks for idle sessions.
const REAP_EVERY: Duration = Duration::from_secs(30);
/// The bound of closing a session politely.
pub(crate) const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Who opens the session, which decides the host-key rule (see the module documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    /// A person's own open: the host-key policy of the target (they are asked about a new key), and never made to wait.
    Interactive,
    /// A command runner's open: strict on the host and every jump host, and cooled down after a failure.
    Pinned,
}

/// Why a session could not be opened. The reasons are the ones `ssh::open_waiting` produced and never hold a credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenError {
    /// True for a refused login, a changed or refused host key and an unusable key; false for a lost or timed-out
    /// connection.
    pub fatal: bool,
    pub why: String,
}

impl OpenError {
    fn lost(why: impl Into<String>) -> Self {
        Self { fatal: false, why: why.into() }
    }

    fn fatal(why: impl Into<String>) -> Self {
        Self { fatal: true, why: why.into() }
    }

    fn ended() -> Self {
        Self::lost("the connection task ended")
    }

    /// How long a background opener waits after this failure.
    fn cooldown(&self) -> Duration {
        if self.fatal { COOLDOWN_FATAL } else { COOLDOWN_LOST }
    }
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for OpenError {}

/// A runtime that is shut down without waiting when its last owner lets go, so no owner can panic by dropping it inside
/// an async context.
struct OwnedRuntime(Option<tokio::runtime::Runtime>);

impl OwnedRuntime {
    fn build(workers: usize, name: &str) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .enable_all()
            .thread_name(name)
            .build()
            .map_err(|e| Error::Pty(format!("ssh runtime: {e}")))?;
        Ok(Self(Some(runtime)))
    }

    fn handle(&self) -> tokio::runtime::Handle {
        match &self.0 {
            Some(runtime) => runtime.handle().clone(),
            // Only `drop` empties the cell.
            None => unreachable!("the runtime is only taken when it is dropped"),
        }
    }
}

impl Drop for OwnedRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// One login: the `russh` handle and the SFTP subsystem made on it, once, when a file browser first needs it.
pub struct Session {
    handle: Handle<Client>,
    sftp: tokio::sync::Mutex<Option<Arc<SftpSession>>>,
    /// The channel that lists directories one reply at a time, which [`SftpSession`] cannot do.
    lister: tokio::sync::Mutex<Option<Arc<RawSftpSession>>>,
    /// Set when the session was handed to its first user.
    handed_out: AtomicBool,
    /// The forwarded sockets of this login. A replaced session takes them with it.
    forwards: Arc<Forwards>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("closed", &self.is_closed()).finish_non_exhaustive()
    }
}

impl Session {
    fn new(handle: Handle<Client>, forwards: Arc<Forwards>) -> Self {
        Self { handle, sftp: tokio::sync::Mutex::new(None), lister: tokio::sync::Mutex::new(None), handed_out: AtomicBool::new(false), forwards }
    }

    /// The `russh` handle: open a channel with it.
    pub(crate) fn handle(&self) -> &Handle<Client> {
        &self.handle
    }

    /// Whether the connection has ended.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// A new channel with the `sftp` subsystem. A server that limits the channels of a connection may refuse one more:
    /// then the session's other SFTP channel is ended and the channel asked for again, so that such a server needs only
    /// one for files and listings. The other slot is only tried, never waited for.
    async fn sftp_channel(&self, other: Other) -> std::result::Result<russh::Channel<russh::client::Msg>, String> {
        let mut waits = 0;
        let channel = loop {
            match self.handle.channel_open_session().await {
                Ok(channel) => break channel,
                Err(e) => {
                    if (waits == 0 && !self.end_channel(other).await) || waits == CHANNEL_WAITS {
                        return Err(channel_text(&e));
                    }
                    waits += 1;
                    tokio::time::sleep(CHANNEL_WAIT).await;
                }
            }
        };
        channel.request_subsystem(true, "sftp").await.map_err(|e| e.to_string())?;
        Ok(channel)
    }

    /// End the SFTP channel `which`, if the session holds one and nobody is opening it just now.
    async fn end_channel(&self, which: Other) -> bool {
        match which {
            Other::Files => {
                let Some(sftp) = self.sftp.try_lock().ok().and_then(|mut slot| slot.take()) else { return false };
                let _ = sftp.close().await;
            }
            Other::Lister => {
                let Some(lister) = self.lister.try_lock().ok().and_then(|mut slot| slot.take()) else { return false };
                let _ = lister.close_session();
            }
        }
        true
    }

    /// True for the first call only: the session was just made for this user, so a failure to open a channel on it is
    /// not a stale connection and is not tried again.
    pub(crate) fn first_use(&self) -> bool {
        !self.handed_out.swap(true, Ordering::SeqCst)
    }

    /// End the connection politely, bounded in time.
    async fn close(&self) {
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, self.handle.disconnect(Disconnect::ByApplication, "", "en")).await;
    }
}

/// The last failed open, which a background opener answers from while it is young.
struct Failure {
    at: Instant,
    error: OpenError,
}

/// How much a connection is used, for the reaper.
struct Usage {
    leases: usize,
    last_used: Instant,
}

/// The connection of one saved SSH profile. See the module documentation.
pub struct Connection {
    label: String,
    target: SshTarget,
    /// Keeps the runtime alive as long as the connection (and so its session task) is.
    _runtime: Arc<OwnedRuntime>,
    handle: tokio::runtime::Handle,
    /// The pool's reaper, woken when a session is opened.
    reaper: Arc<OnceLock<thread::Thread>>,
    /// The session. The guard is held across a login, which is what makes a login single flight.
    slot: tokio::sync::Mutex<Option<Arc<Session>>>,
    failure: Mutex<Option<Failure>>,
    usage: Mutex<Usage>,
    /// The base of [`Connection::login_bound`], in milliseconds. [`OPEN_TIMEOUT`] except in a test.
    login_base_ms: AtomicU64,
    /// How long a person has to answer, in milliseconds. [`PROMPT_WAIT`] except in a test.
    prompt_wait_ms: AtomicU64,
    /// Set while the login in progress asks about a new host key.
    asking: Arc<HostKeyAsking>,
}

impl std::fmt::Debug for Connection {
    // The target holds a secret: only the label is printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection").field("label", &self.label).finish_non_exhaustive()
    }
}

impl Connection {
    fn new(label: String, target: SshTarget, runtime: Arc<OwnedRuntime>, reaper: Arc<OnceLock<thread::Thread>>) -> Arc<Self> {
        let handle = runtime.handle();
        Arc::new(Self {
            label,
            target,
            _runtime: runtime,
            handle,
            reaper,
            slot: tokio::sync::Mutex::new(None),
            failure: Mutex::new(None),
            usage: Mutex::new(Usage { leases: 0, last_used: Instant::now() }),
            login_base_ms: AtomicU64::new(OPEN_TIMEOUT.as_millis() as u64),
            prompt_wait_ms: AtomicU64::new(PROMPT_WAIT.as_millis() as u64),
            asking: Arc::new(HostKeyAsking::new(None)),
        })
    }

    /// How long one login to `target` may take: the base for every login, and for one that a person answers (itself or any
    /// host of its jump chain) the time of every round of questions on top, so a person typing a one-time code is not cut
    /// off by the bound of a login that nobody types into.
    fn login_bound(&self, target: &SshTarget) -> Duration {
        let base = Duration::from_millis(self.login_base_ms.load(Ordering::Relaxed));
        if target.asks_a_person() { base + PROMPT_WAIT * PROMPT_ROUNDS as u32 } else { base }
    }

    /// Lower the base of the login bound, so a test of a slow person does not take [`OPEN_TIMEOUT`].
    #[doc(hidden)]
    pub fn set_login_bound(&self, base: Duration) {
        self.login_base_ms.store(base.as_millis() as u64, Ordering::Relaxed);
    }

    /// Shorten the time a person has to answer, so a test of a silent person does not take [`PROMPT_WAIT`].
    #[doc(hidden)]
    pub fn set_prompt_wait(&self, wait: Duration) {
        self.prompt_wait_ms.store(wait.as_millis() as u64, Ordering::Relaxed);
    }

    /// A connection with a runtime of its own (one worker thread drives keepalives and replies between calls), made
    /// without a pool. Nothing connects before the first use.
    pub fn standalone(label: impl Into<String>, target: SshTarget) -> Result<Arc<Self>> {
        // No pool, so no reaper to wake.
        Ok(Self::new(label.into(), target, Arc::new(OwnedRuntime::build(1, "hw-conn")?), Arc::default()))
    }

    /// The name the caller gave, for its messages.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Where this connection goes. It holds the login: never print it.
    pub fn target(&self) -> &SshTarget {
        &self.target
    }

    /// The runtime the logins and the session tasks run on.
    pub fn handle(&self) -> tokio::runtime::Handle {
        self.handle.clone()
    }

    /// Run `f` to its end on the calling thread, with the connection's runtime serving the timers and the session
    /// tasks. Blocks: never call it from an async task.
    pub fn block_on<F: Future>(&self, f: F) -> F::Output {
        self.handle.block_on(f)
    }

    /// Whether a session exists and has not ended. Says false while a login is in progress.
    pub fn is_connected(&self) -> bool {
        self.slot.try_lock().is_ok_and(|slot| slot.as_ref().is_some_and(|session| !session.is_closed()))
    }

    /// Count a use of this connection until the returned [`Lease`] is dropped: the idle reaper never closes a session
    /// that has a lease.
    pub fn lease(self: &Arc<Self>) -> Lease {
        let mut usage = self.usage.lock().unwrap_or_else(PoisonError::into_inner);
        usage.leases += 1;
        usage.last_used = usage.last_used.max(Instant::now());
        drop(usage);
        Lease { connection: self.clone() }
    }

    fn touch(&self, now: Instant) {
        let mut usage = self.usage.lock().unwrap_or_else(PoisonError::into_inner);
        usage.last_used = usage.last_used.max(now);
    }

    /// How long a background open still waits, at `now`, after the last failed open. `None` when it may try.
    pub fn cooldown_left(&self, now: Instant) -> Option<Duration> {
        let failure = self.failure.lock().unwrap_or_else(PoisonError::into_inner);
        let failure = failure.as_ref()?;
        let until = failure.at + failure.error.cooldown();
        (until > now).then(|| until - now)
    }

    /// The reason of the last failed open while a background opener must still wait.
    fn cooling(&self, now: Instant) -> Option<OpenError> {
        self.cooldown_left(now)?;
        self.failure.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|failure| failure.error.clone())
    }

    fn record(&self, now: Instant, error: &OpenError) {
        *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(Failure { at: now, error: error.clone() });
    }

    /// The session of this connection, made when there is none (or the old one ended). Safe to call from any runtime:
    /// the login runs on the connection's own runtime and keeps running if the caller is cancelled.
    pub async fn session(self: &Arc<Self>, open: Open) -> std::result::Result<Arc<Session>, OpenError> {
        self.session_at(open, Instant::now()).await
    }

    /// [`Connection::session`] with the clock of the caller, so a test can move time without sleeping.
    pub async fn session_at(self: &Arc<Self>, open: Open, now: Instant) -> std::result::Result<Arc<Session>, OpenError> {
        let me = self.clone();
        self.handle.spawn(async move { me.session_here(open, now).await }).await.map_err(|_| OpenError::ended())?
    }

    async fn session_here(&self, open: Open, now: Instant) -> std::result::Result<Arc<Session>, OpenError> {
        // A background opener never raises a prompt and never waits behind a person: with a login in progress (the slot is
        // held across it, a pane waits for its answer) it is told so at once, and so it is with no session at all.
        let background_and_asks = open == Open::Pinned && self.target.asks_a_person();
        let mut slot = if background_and_asks {
            match self.slot.try_lock() {
                Ok(slot) => slot,
                Err(_) => return Err(OpenError::lost(PROMPT_BACKGROUND)),
            }
        } else if open == Open::Pinned {
            // Nor does it wait behind a question about a new host key: until the person answered, that key is not known.
            let mut asking = self.asking.subscribe();
            let asked = async move {
                let host = asking.wait_for(Option::is_some).await.ok().and_then(|host| host.clone());
                match host {
                    Some(host) => host,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                host = asked => return Err(OpenError::fatal(host_key_unknown(&host))),
                slot = self.slot.lock() => slot,
            }
        } else {
            self.slot.lock().await
        };
        if let Some(session) = slot.as_ref().filter(|session| !session.is_closed()) {
            self.touch(now);
            return Ok(session.clone());
        }
        *slot = None;
        // No failure is recorded: the sentence says nothing about the login, and a person's own open must not wait for it.
        if background_and_asks {
            return Err(OpenError::lost(PROMPT_BACKGROUND));
        }
        // Asked after the lock: a waiter behind a login that just failed gets that failure and makes no attempt.
        if open == Open::Pinned {
            if let Some(error) = self.cooling(now) {
                return Err(error);
            }
        }
        let target = match open {
            Open::Interactive => self.target.clone(),
            Open::Pinned => pin_hosts(&self.target),
        };
        let forwards = Arc::new(Forwards::default());
        let wait = Duration::from_millis(self.prompt_wait_ms.load(Ordering::Relaxed));
        let login = open_target(&target, &forwards, wait, &self.asking);
        let outcome = match within(self.login_bound(&target), &self.asking, login).await {
            Some(outcome) => outcome,
            None => Err(OpenError::lost("the connection timed out")),
        };
        match outcome {
            Ok(handle) => {
                *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = None;
                self.touch(now);
                let session = Arc::new(Session::new(handle, forwards));
                *slot = Some(session.clone());
                if let Some(reaper) = self.reaper.get() {
                    reaper.unpark();
                }
                Ok(session)
            }
            Err(error) => {
                // What a person answered says nothing about the host: a background opener then makes its own attempt and
                // says its own sentence.
                if error.why != HOST_KEY_NOT_TRUSTED {
                    self.record(now, &error);
                }
                Err(error)
            }
        }
    }

    /// Forget `stale` and end it, if it is still this connection's session. Compared by identity, so the session that a
    /// parallel call made in the meantime is never thrown away.
    ///
    /// A session that has already ended is not waited for: whoever holds the slot then is logging in, or closing, and
    /// does not keep it. So the pane that lost it goes on reading its commands while another user logs in again.
    pub async fn invalidate(&self, stale: &Arc<Session>) {
        let mut slot = if stale.is_closed() {
            let Ok(slot) = self.slot.try_lock() else { return };
            slot
        } else {
            self.slot.lock().await
        };
        if slot.as_ref().is_some_and(|current| Arc::ptr_eq(current, stale)) {
            *slot = None;
            drop(slot);
            self.close_in_background(stale.clone());
        }
    }

    /// The SFTP session on the connection's session, made on first use, with the session it lives on. A file browser is
    /// a person's own open, so the login is [`Open::Interactive`].
    pub async fn sftp(self: &Arc<Self>) -> std::result::Result<(Arc<Session>, Arc<SftpSession>), OpenError> {
        let session = self.session(Open::Interactive).await?;
        let on = session.clone();
        let sftp = self
            .handle
            .spawn(async move {
                let mut slot = on.sftp.lock().await;
                if let Some(sftp) = slot.as_ref() {
                    return Ok(sftp.clone());
                }
                let opened = tokio::time::timeout(FILE_CHANNEL_TIMEOUT, async {
                    let channel = on.sftp_channel(Other::Lister).await?;
                    SftpSession::new(channel.into_stream()).await.map_err(|e| sftp_said(&e))
                })
                .await;
                match opened {
                    Ok(Ok(sftp)) => {
                        let sftp = Arc::new(sftp);
                        *slot = Some(sftp.clone());
                        Ok(sftp)
                    }
                    Ok(Err(why)) => Err(OpenError::lost(why)),
                    Err(_) => Err(OpenError::lost("the connection timed out")),
                }
            })
            .await
            .map_err(|_| OpenError::ended())??;
        Ok((session, sftp))
    }

    /// The SFTP channel for directory listings on the connection's session, made on first use. The caller reads it reply
    /// by reply and stops where its bound is.
    pub(crate) async fn lister(self: &Arc<Self>) -> std::result::Result<(Arc<Session>, Arc<RawSftpSession>), OpenError> {
        let session = self.session(Open::Interactive).await?;
        let on = session.clone();
        let lister = self
            .handle
            .spawn(async move {
                let mut slot = on.lister.lock().await;
                if let Some(lister) = slot.as_ref() {
                    return Ok(lister.clone());
                }
                let opened = tokio::time::timeout(FILE_CHANNEL_TIMEOUT, async {
                    let channel = on.sftp_channel(Other::Files).await?;
                    let raw = RawSftpSession::new(channel.into_stream());
                    raw.init().await.map_err(|e| sftp_said(&e))?;
                    Ok::<_, String>(raw)
                })
                .await;
                match opened {
                    Ok(Ok(raw)) => {
                        let raw = Arc::new(raw);
                        *slot = Some(raw.clone());
                        Ok(raw)
                    }
                    Ok(Err(why)) => Err(OpenError::lost(why)),
                    Err(_) => Err(OpenError::lost("the connection timed out")),
                }
            })
            .await
            .map_err(|_| OpenError::ended())??;
        Ok((session, lister))
    }

    /// Forget the listing channel `stale` of `session`, if it is still the one it holds, and end it.
    pub(crate) async fn drop_lister(&self, session: &Arc<Session>, stale: &Arc<RawSftpSession>) {
        let mut slot = session.lister.lock().await;
        if slot.as_ref().is_some_and(|current| Arc::ptr_eq(current, stale)) {
            *slot = None;
            drop(slot);
            let _ = stale.close_session();
        }
    }

    /// Forget the SFTP session `stale` of `session`, if it is still the one it holds, and end it.
    pub async fn drop_sftp(&self, session: &Arc<Session>, stale: &Arc<SftpSession>) {
        let mut slot = session.sftp.lock().await;
        if slot.as_ref().is_some_and(|current| Arc::ptr_eq(current, stale)) {
            *slot = None;
            drop(slot);
            let _ = stale.close().await;
        }
    }

    /// End the session now and wait for it, bounded in time. For the last owner of a standalone connection, which ends its
    /// login before the runtime that carries it goes.
    pub(crate) async fn close_session(&self) {
        let session = self.slot.lock().await.take();
        if let Some(session) = session {
            session.close().await;
        }
    }

    fn close_in_background(&self, session: Arc<Session>) {
        drop(self.handle.spawn(async move { session.close().await }));
    }

    /// Close the session of this connection when it has no lease and no use for [`IDLE`] before `now`. Returns whether a
    /// session was closed.
    fn reap(&self, now: Instant) -> bool {
        {
            let usage = self.usage.lock().unwrap_or_else(PoisonError::into_inner);
            if usage.leases > 0 || now.saturating_duration_since(usage.last_used) < IDLE {
                return false;
            }
        }
        // A login or a use in progress holds the lock: that session is not idle.
        let Ok(mut slot) = self.slot.try_lock() else { return false };
        let Some(session) = slot.take() else { return false };
        drop(slot);
        self.close_in_background(session);
        true
    }

    /// Close the session now, whatever its use. For a connection the pool let go of.
    fn close_now(&self) {
        if let Ok(mut slot) = self.slot.try_lock() {
            if let Some(session) = slot.take() {
                drop(slot);
                self.close_in_background(session);
            }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // The last user is gone: end the connection instead of waiting for the keepalive to find it unused.
        if let Some(session) = self.slot.get_mut().take() {
            self.close_in_background(session);
        }
    }
}

/// Log in to `target` on the current runtime.
async fn open_target(
    target: &SshTarget,
    forwards: &Arc<Forwards>,
    wait: Duration,
    asking: &Arc<HostKeyAsking>,
) -> std::result::Result<Handle<Client>, OpenError> {
    match open_waiting(target, forwards, wait, asking).await {
        Ok(handle) => Ok(handle),
        Err(Outcome::Fatal(why)) => Err(OpenError::fatal(why)),
        Err(Outcome::Lost(why)) => Err(OpenError::lost(why)),
        Err(Outcome::Exit(_) | Outcome::Closed) => Err(OpenError::lost("the connection ended")),
    }
}

/// A use of a connection. Dropping it releases the use that [`Connection::lease`] counted.
pub struct Lease {
    connection: Arc<Connection>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut usage = self.connection.usage.lock().unwrap_or_else(PoisonError::into_inner);
        usage.leases = usage.leases.saturating_sub(1);
        usage.last_used = usage.last_used.max(Instant::now());
    }
}

// ---- reverse forwards of Unix sockets ----------------------------------------------------------------------------

/// The most forwarded connections open at once for one forward; the next one is refused.
pub const MAX_FORWARDED: usize = 4;
/// The most bytes read from the remote side of one forwarded connection.
pub const FORWARD_MAX_READ: usize = 1024 * 1024;
/// How long a forwarded connection may stay silent before the sink's reader gets [`io::ErrorKind::TimedOut`].
pub const FORWARD_SILENCE: Duration = Duration::from_secs(10);
/// How long one forwarded connection lives at most.
pub const FORWARD_LIFE: Duration = Duration::from_secs(30);
/// How many chunks wait between the session and the sink. A full queue closes the connection.
pub const FORWARD_QUEUE: usize = 32;
/// How long asking the server for or against a forward may take.
const FORWARD_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// What bounds a forwarded connection. [`ForwardLimits::default`] is the product's; a test lowers the times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForwardLimits {
    /// Open forwarded connections at once.
    pub connections: usize,
    /// Bytes read from the remote side, and bytes the sink may write back.
    pub bytes: usize,
    /// The silence after which the sink's reader times out.
    pub silence: Duration,
    /// The life of a connection.
    pub life: Duration,
    /// Chunks between the session and the sink.
    pub queue: usize,
}

impl Default for ForwardLimits {
    fn default() -> Self {
        Self { connections: MAX_FORWARDED, bytes: FORWARD_MAX_READ, silence: FORWARD_SILENCE, life: FORWARD_LIFE, queue: FORWARD_QUEUE }
    }
}

/// Whether `path` is a path this code asks a server to forward: `/tmp/holzwave-`, 32 lowercase hexadecimal characters and
/// `.sock`, and nothing else. Anything else is refused before a request is made, so a path never carries a character that
/// a server's shell or file system could read as more than a name.
pub fn valid_forward_path(path: &str) -> bool {
    path.strip_prefix("/tmp/holzwave-")
        .and_then(|rest| rest.strip_suffix(".sock"))
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// Why a forward could not be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardError {
    /// The server does not allow Unix socket forwarding (or refused this one).
    Refused,
    /// Anything else, as plain text without a credential.
    Failed(String),
}

impl std::fmt::Display for ForwardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ForwardError::Refused => f.write_str("the server does not allow Unix socket forwarding"),
            ForwardError::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ForwardError {}

/// The code that answers a forwarded connection. It is called on a thread of its own for each connection (so it may
/// block) and returns when the connection is finished. The core knows nothing of what is spoken over it.
pub trait ForwardSink: Send + Sync {
    fn serve(&self, stream: ForwardedStream);
}

/// One forwarded connection, as the sink sees it.
pub struct ForwardedStream {
    pub reader: ForwardReader,
    pub writer: ForwardWriter,
}

/// The bytes the remote side sent. Ends with `Ok(0)` when it is done, and gives [`io::ErrorKind::TimedOut`] when nothing
/// arrives for the silence bound.
pub struct ForwardReader {
    rx: mpsc::Receiver<Vec<u8>>,
    pending: Vec<u8>,
    pos: usize,
    silence: Duration,
}

impl Read for ForwardReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.pos >= self.pending.len() {
            match self.rx.recv_timeout(self.silence) {
                Ok(chunk) => {
                    self.pending = chunk;
                    self.pos = 0;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(io::Error::new(io::ErrorKind::TimedOut, "the connection was silent too long")),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
            }
        }
        let n = buf.len().min(self.pending.len() - self.pos);
        buf[..n].copy_from_slice(&self.pending[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl ForwardedStream {
    /// The two ends of a forwarded connection: the stream the sink gets, the sender of what the remote side sent (a queue
    /// of `limits.queue` chunks) and the receiver of what the sink writes back.
    /// A stream over `input` that then ends, and the buffer that collects what the sink writes. For the tests of a sink
    /// outside this crate; nothing in the product calls it. The collector ends when the stream is dropped, so a test
    /// waits for the bytes it expects instead of for the end of the sink.
    #[doc(hidden)]
    pub fn in_memory(input: &[u8]) -> (ForwardedStream, Arc<Mutex<Vec<u8>>>) {
        let chunks: Vec<&[u8]> = input.chunks(4096).collect();
        let limits = ForwardLimits { queue: chunks.len().max(1), ..ForwardLimits::default() };
        let (stream, to_sink, mut from_sink) = ForwardedStream::pair(&limits);
        for chunk in chunks {
            // The queue holds every chunk, so this never waits and never fails.
            let _ = to_sink.try_send(chunk.to_vec());
        }
        drop(to_sink);
        let collected = Arc::new(Mutex::new(Vec::new()));
        let into = collected.clone();
        std::thread::spawn(move || {
            while let Some(back) = from_sink.blocking_recv() {
                if let Back::Data(bytes) = back {
                    into.lock().unwrap_or_else(PoisonError::into_inner).extend_from_slice(&bytes);
                }
            }
        });
        (stream, collected)
    }

    pub(crate) fn pair(limits: &ForwardLimits) -> (ForwardedStream, mpsc::SyncSender<Vec<u8>>, tmpsc::UnboundedReceiver<Back>) {
        let (to_sink, from_channel) = mpsc::sync_channel::<Vec<u8>>(limits.queue.max(1));
        let (to_channel, from_sink) = tmpsc::unbounded_channel::<Back>();
        let stream = ForwardedStream {
            reader: ForwardReader { rx: from_channel, pending: Vec::new(), pos: 0, silence: limits.silence },
            writer: ForwardWriter { tx: to_channel, written: 0, cap: limits.bytes },
        };
        (stream, to_sink, from_sink)
    }
}

/// What the sink says back to the channel.
pub(crate) enum Back {
    Data(Vec<u8>),
    /// The sink wrote more than it may: end the connection.
    Cut,
}

/// What the sink writes back. It refuses past the byte bound and ends the connection when it does. The queue behind it is
/// unbounded in form and bounded by that count (an answer is a few hundred bytes in real use).
pub struct ForwardWriter {
    tx: tmpsc::UnboundedSender<Back>,
    written: usize,
    cap: usize,
}

impl Write for ForwardWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written.saturating_add(buf.len()) > self.cap {
            let _ = self.tx.send(Back::Cut);
            return Err(io::Error::other("the answer is longer than a forwarded connection may carry"));
        }
        self.tx.send(Back::Data(buf.to_vec())).map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "the connection ended"))?;
        self.written += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The sinks of one login, by path, and how many connections each has open. Private to the crate: the handler of the
/// login asks it what to do with a channel the server opens.
#[derive(Default)]
pub(crate) struct Forwards {
    map: Mutex<HashMap<String, Registered>>,
}

struct Registered {
    sink: Arc<dyn ForwardSink>,
    limits: ForwardLimits,
    open: Arc<AtomicUsize>,
}

/// A place among the open connections of one forward, given back when the last owner lets go (the channel's task and the
/// sink's thread each hold it), so a panic frees it too.
pub(crate) struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What a channel that was let in is given.
pub(crate) struct Admitted {
    pub(crate) sink: Arc<dyn ForwardSink>,
    pub(crate) limits: ForwardLimits,
    pub(crate) place: Place,
}

impl Forwards {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Registered>> {
        self.map.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Register `sink` for `path`; `false` when the path has one already.
    fn register(&self, path: &str, sink: Arc<dyn ForwardSink>, limits: ForwardLimits) -> Option<Arc<AtomicUsize>> {
        let mut map = self.map();
        if map.contains_key(path) {
            return None;
        }
        let open = Arc::new(AtomicUsize::new(0));
        map.insert(path.to_owned(), Registered { sink, limits, open: open.clone() });
        Some(open)
    }

    fn unregister(&self, path: &str) {
        self.map().remove(path);
    }

    /// Let a connection for `path` in: it needs a registered sink and a free place. `None` rejects it.
    pub(crate) fn admit(&self, path: &str) -> Option<Admitted> {
        let map = self.map();
        let found = map.get(path)?;
        if found.open.fetch_add(1, Ordering::SeqCst) >= found.limits.connections {
            found.open.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Admitted { sink: found.sink.clone(), limits: found.limits, place: Place(found.open.clone()) })
    }
}

/// The threads of forwarded connections that are alive. Only tests read it.
static BRIDGE_THREADS: AtomicUsize = AtomicUsize::new(0);

/// How many threads (`hw-fwd`) that serve forwarded connections are alive now. For tests: it shows that a closed
/// connection, a cancelled forward and a panicking sink leave no thread behind.
pub fn forward_threads() -> usize {
    BRIDGE_THREADS.load(Ordering::SeqCst)
}

/// Counts a live bridge thread: made before the thread starts, dropped when it ends or fails to start.
pub(crate) struct ThreadCount;

impl ThreadCount {
    pub(crate) fn new() -> Self {
        BRIDGE_THREADS.fetch_add(1, Ordering::SeqCst);
        ThreadCount
    }
}

impl Drop for ThreadCount {
    fn drop(&mut self) {
        BRIDGE_THREADS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A forward the server agreed to. Dropping it (or [`ForwardGuard::cancel`]) asks the server to stop and forgets the sink.
pub struct ForwardGuard {
    session: Arc<Session>,
    handle: tokio::runtime::Handle,
    path: String,
    open: Arc<AtomicUsize>,
    live: bool,
}

impl std::fmt::Debug for ForwardGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The path authorises a connection to the socket, so it is not printed.
        f.debug_struct("ForwardGuard").field("open", &self.open()).finish_non_exhaustive()
    }
}

impl ForwardGuard {
    /// The forwarded connections that are open now.
    pub fn open(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }

    /// Stop the forward: the sink is forgotten at once and the server is asked to cancel, bounded in time. A session that
    /// has ended needs no request.
    pub async fn cancel(mut self) {
        self.live = false;
        self.session.forwards.unregister(&self.path);
        if self.session.is_closed() {
            return;
        }
        let _ = tokio::time::timeout(FORWARD_REQUEST_TIMEOUT.min(CLOSE_TIMEOUT), self.session.handle.cancel_streamlocal_forward(self.path.as_str())).await;
    }
}

impl Drop for ForwardGuard {
    fn drop(&mut self) {
        if !self.live {
            return;
        }
        // Dropped without `cancel` (a panic, a cancelled task): the sink goes now, the request follows on the connection's
        // runtime, and its failure does not matter.
        self.session.forwards.unregister(&self.path);
        if self.session.is_closed() {
            return;
        }
        let (session, path) = (self.session.clone(), std::mem::take(&mut self.path));
        drop(self.handle.spawn(async move {
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, session.handle.cancel_streamlocal_forward(path)).await;
        }));
    }
}

impl Connection {
    /// Ask the host to forward the Unix socket `path` back to `sink` over this connection's login, as an
    /// [`Open::Interactive`] open (a person's pane asks). The sink is registered before the request, so a channel that
    /// the server opens at once is not lost. A server that does not allow it gives [`ForwardError::Refused`] and nothing
    /// else is tried.
    pub async fn forward(self: &Arc<Self>, path: &str, sink: Arc<dyn ForwardSink>) -> std::result::Result<ForwardGuard, ForwardError> {
        self.forward_with(path, sink, ForwardLimits::default()).await
    }

    /// [`Connection::forward`] with the limits of the caller, so a test can lower the times.
    pub async fn forward_with(
        self: &Arc<Self>,
        path: &str,
        sink: Arc<dyn ForwardSink>,
        limits: ForwardLimits,
    ) -> std::result::Result<ForwardGuard, ForwardError> {
        if !valid_forward_path(path) {
            return Err(ForwardError::Failed("the socket path is not valid".into()));
        }
        let session = self.session(Open::Interactive).await.map_err(|e| ForwardError::Failed(e.why))?;
        self.forward_on(&session, path, sink, limits).await
    }

    /// The forward on one particular login: the shell that starts on a session asks on that session, never on a newer one.
    pub(crate) async fn forward_on(
        self: &Arc<Self>,
        session: &Arc<Session>,
        path: &str,
        sink: Arc<dyn ForwardSink>,
        limits: ForwardLimits,
    ) -> std::result::Result<ForwardGuard, ForwardError> {
        if !valid_forward_path(path) {
            return Err(ForwardError::Failed("the socket path is not valid".into()));
        }
        let session = session.clone();
        let Some(open) = session.forwards.register(path, sink, limits) else {
            return Err(ForwardError::Failed("this socket path is forwarded already".into()));
        };
        let asked = tokio::time::timeout(FORWARD_REQUEST_TIMEOUT, session.handle.streamlocal_forward(path)).await;
        let failure = match asked {
            Ok(Ok(())) => {
                return Ok(ForwardGuard { session, handle: self.handle.clone(), path: path.to_owned(), open, live: true });
            }
            Ok(Err(russh::Error::RequestDenied)) => ForwardError::Refused,
            Ok(Err(e)) => ForwardError::Failed(e.to_string()),
            Err(_) => ForwardError::Failed("the server did not answer the forward request".into()),
        };
        session.forwards.unregister(path);
        Err(failure)
    }
}

struct Entry {
    id: String,
    generation: u64,
    connection: Arc<Connection>,
}

/// The connections of the saved SSH profiles: one for each profile id and generation of the connection list.
pub struct SessionPool {
    entries: Mutex<Vec<Entry>>,
    /// The pool's runtime, built when the first connection is made, so a pool that is never used creates no thread.
    runtime: Mutex<Option<Arc<OwnedRuntime>>>,
    /// The worker threads of that runtime.
    workers: AtomicUsize,
    reap_every_ms: AtomicU64,
    reap_rounds: AtomicU64,
    /// The reaper's thread, parked while no session is open. Every connection holds a copy to wake it.
    reaper: Arc<OnceLock<thread::Thread>>,
    me: Weak<SessionPool>,
}

impl SessionPool {
    /// An empty pool. No thread exists until the first connection is made.
    pub fn new() -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            entries: Mutex::new(Vec::new()),
            runtime: Mutex::new(None),
            workers: AtomicUsize::new(2),
            reap_every_ms: AtomicU64::new(REAP_EVERY.as_millis() as u64),
            reap_rounds: AtomicU64::new(0),
            reaper: Arc::new(OnceLock::new()),
            me: me.clone(),
        })
    }

    /// Shorten the reaper's interval, before the first connection, so a test can count its rounds.
    #[doc(hidden)]
    pub fn set_reap_every(&self, every: Duration) {
        self.reap_every_ms.store(u64::try_from(every.as_millis()).unwrap_or(u64::MAX).max(1), Ordering::Relaxed);
    }

    /// How many times the reaper's interval has passed. For tests: it stays still while no session is open.
    #[doc(hidden)]
    pub fn reap_rounds(&self) -> u64 {
        self.reap_rounds.load(Ordering::Relaxed)
    }

    /// Set the number of worker threads, before the first connection, so a test can show that one is enough for two
    /// questions at once.
    #[doc(hidden)]
    pub fn set_workers(&self, workers: usize) {
        self.workers.store(workers.max(1), Ordering::Relaxed);
    }

    /// Whether a session is open or one of the connections is busy with one: whether the reaper has anything to watch.
    fn has_session(&self) -> bool {
        self.entries().iter().any(|e| e.connection.slot.try_lock().map_or(true, |slot| slot.is_some()))
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The runtime of the pool, built (with the reaper thread) on first use.
    fn runtime(&self) -> Result<Arc<OwnedRuntime>> {
        let mut cell = self.runtime.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(runtime) = cell.as_ref() {
            return Ok(runtime.clone());
        }
        let runtime = Arc::new(OwnedRuntime::build(self.workers.load(Ordering::Relaxed), "hw-pool")?);
        let pool = self.me.clone();
        // A thread that cannot be made leaves the pool without a reaper: sessions then end by their keepalive instead.
        let reaper = thread::Builder::new().name("hw-pool-reap".into()).spawn(move || {
            loop {
                let Some((every, idle)) = pool.upgrade().map(|pool| (pool.reap_every_ms.load(Ordering::Relaxed), !pool.has_session()))
                else {
                    break;
                };
                if idle {
                    // Woken by the next session ([`Connection::session`]) or by the pool going away; a session that came
                    // between the look above and here left its wake-up behind, so none is missed.
                    thread::park();
                    continue;
                }
                thread::sleep(Duration::from_millis(every));
                let Some(pool) = pool.upgrade() else { break };
                pool.reap_rounds.fetch_add(1, Ordering::Relaxed);
                pool.reap(Instant::now());
            }
        });
        if let Ok(reaper) = reaper {
            let _ = self.reaper.set(reaper.thread().clone());
        }
        *cell = Some(runtime.clone());
        Ok(runtime)
    }

    /// The connection of profile `id` for this `generation` of the connection list. The same id and generation give the
    /// same connection; another generation replaces it (the old one ends when its last user lets go). `build` makes the
    /// label and the target, and runs without any lock held (it reads the keychain). At most [`MAX_CONNECTIONS`] are
    /// kept: an unused one is closed to make room, and when every one is in use the call fails.
    pub fn connection(
        &self,
        id: &str,
        generation: u64,
        build: impl FnOnce() -> Result<(String, SshTarget)>,
    ) -> Result<Arc<Connection>> {
        if let Some(found) = self.find(id, generation) {
            return Ok(found);
        }
        let (label, target) = build()?;
        let runtime = self.runtime()?;
        let mut doomed = Vec::new();
        let kept = {
            let mut entries = self.entries();
            // Two callers that built the same profile at once end with one entry: the second finds the first's.
            if let Some(entry) = entries.iter().find(|e| e.id == id && e.generation == generation) {
                entry.connection.clone()
            } else {
                let (old, rest): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut *entries).into_iter().partition(|e| e.id == id);
                doomed.extend(old.into_iter().map(|e| e.connection));
                *entries = rest;
                if entries.len() >= MAX_CONNECTIONS {
                    match entries.iter().enumerate().filter_map(|(i, e)| unused_since(&e.connection).map(|at| (at, i))).min() {
                        Some((_, index)) => doomed.push(entries.remove(index).connection),
                        None => return Err(Error::Unsupported("too many connections are open".into())),
                    }
                }
                let connection = Connection::new(label, target, runtime, self.reaper.clone());
                entries.push(Entry { id: id.to_owned(), generation, connection: connection.clone() });
                connection
            }
        };
        // An evicted connection that is idle ends now; one that is replaced by a new generation ends when its users go.
        for connection in doomed {
            if unused_since(&connection).is_some() {
                connection.close_now();
            }
        }
        Ok(kept)
    }

    fn find(&self, id: &str, generation: u64) -> Option<Arc<Connection>> {
        self.entries().iter().find(|e| e.id == id && e.generation == generation).map(|e| e.connection.clone())
    }

    /// How many connections are kept.
    pub fn len(&self) -> usize {
        self.entries().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Close the session of every connection with no lease and no use for [`IDLE`] before `now`.
    pub fn reap(&self, now: Instant) {
        let connections: Vec<Arc<Connection>> = self.entries().iter().map(|e| e.connection.clone()).collect();
        for connection in connections {
            connection.reap(now);
        }
    }
}

impl Drop for SessionPool {
    fn drop(&mut self) {
        // A parked reaper wakes, finds the pool gone and ends.
        if let Some(reaper) = self.reaper.get() {
            reaper.unpark();
        }
    }
}

/// When a connection was last used, or `None` while it has a lease.
fn unused_since(connection: &Connection) -> Option<Instant> {
    let usage = connection.usage.lock().unwrap_or_else(PoisonError::into_inner);
    (usage.leases == 0).then_some(usage.last_used)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::SshAuth;

    /// A target that no test of this module connects, so its known hosts file is never read.
    fn target(host: &str) -> SshTarget {
        SshTarget::new(host, "holz", SshAuth::Password("pw".into()), "/nonexistent/known_hosts")
    }

    fn pooled(pool: &SessionPool, id: &str, generation: u64) -> Result<Arc<Connection>> {
        pool.connection(id, generation, || Ok((id.to_owned(), target("127.0.0.1"))))
    }

    #[test]
    fn a_login_that_a_person_answers_gets_the_time_of_the_questions_on_top() {
        let plain = target("alpha.example");
        let asks = SshTarget::new("beta.example", "holz", SshAuth::Interactive { prompter: None }, "/nonexistent/known_hosts");
        let connection = Connection::standalone("x", plain.clone()).unwrap();
        let extra = PROMPT_WAIT * PROMPT_ROUNDS as u32;
        assert_eq!(connection.login_bound(&plain), OPEN_TIMEOUT, "no person types into a password or key login");
        assert_eq!(connection.login_bound(&asks), OPEN_TIMEOUT + extra);
        // A jump host that asks counts as well: its questions come in the same login.
        let mut through = plain.clone();
        through.jump = Some(Box::new(asks));
        assert_eq!(connection.login_bound(&through), OPEN_TIMEOUT + extra);
        connection.set_login_bound(Duration::from_secs(1));
        assert_eq!(connection.login_bound(&plain), Duration::from_secs(1));
        assert_eq!(connection.login_bound(&through), Duration::from_secs(1) + extra);
    }

    #[test]
    fn a_refused_login_waits_fifteen_seconds_and_a_lost_connection_three() {
        let connection = Connection::standalone("x", target("127.0.0.1")).unwrap();
        let t0 = Instant::now();
        assert_eq!(connection.cooldown_left(t0), None, "nothing failed yet");
        connection.record(t0, &OpenError::fatal("x@y refused the login"));
        assert_eq!(connection.cooldown_left(t0), Some(COOLDOWN_FATAL));
        assert_eq!(connection.cooldown_left(t0 + Duration::from_secs(14)), Some(Duration::from_secs(1)));
        assert_eq!(connection.cooldown_left(t0 + COOLDOWN_FATAL), None);
        assert_eq!(connection.cooling(t0 + Duration::from_secs(1)).unwrap().why, "x@y refused the login");
        connection.record(t0, &OpenError::lost("the connection timed out"));
        assert_eq!(connection.cooldown_left(t0 + Duration::from_secs(2)), Some(Duration::from_secs(1)));
        assert_eq!(connection.cooldown_left(t0 + COOLDOWN_LOST), None);
        assert!(connection.cooling(t0 + COOLDOWN_LOST).is_none());
    }

    #[test]
    fn a_connection_is_idle_after_two_minutes_without_a_lease_and_never_while_leased() {
        let connection = Connection::standalone("x", target("127.0.0.1")).unwrap();
        let t0 = Instant::now();
        connection.touch(t0);
        assert_eq!(unused_since(&connection), Some(t0));
        let lease = connection.lease();
        assert_eq!(unused_since(&connection), None, "a leased connection is never unused");
        assert!(!connection.reap(t0 + IDLE * 10), "a leased connection is never reaped");
        drop(lease);
        // Nothing to close here (no session was ever made), so the answer is false; the rule is in `tests/pool.rs`.
        assert!(!connection.reap(t0 + IDLE));
    }

    #[test]
    fn the_pool_keeps_sixteen_and_evicts_the_one_unused_longest() {
        let pool = SessionPool::new();
        assert!(pool.is_empty(), "a new pool is empty and has built no runtime");
        let mut first = Vec::new();
        for n in 0..MAX_CONNECTIONS {
            let connection = pooled(&pool, &format!("c{n}"), 1).unwrap();
            // A distinct, increasing last-use time (the clock moves forward by `n` seconds).
            connection.touch(Instant::now() + Duration::from_secs(n as u64));
            first.push(connection);
        }
        assert_eq!(pool.len(), MAX_CONNECTIONS);
        // c0 was used least recently: it goes for the newest.
        pooled(&pool, "new", 1).unwrap();
        assert_eq!(pool.len(), MAX_CONNECTIONS);
        let again = pooled(&pool, "c0", 1).unwrap();
        assert!(!Arc::ptr_eq(&again, &first[0]), "c0 was evicted and is made again");
        // c1 was the next-oldest and went for c0.
        assert!(Arc::ptr_eq(&pooled(&pool, "c2", 1).unwrap(), &first[2]), "c2 is still the same connection");
    }

    #[test]
    fn a_new_generation_replaces_the_old_connection_of_a_profile() {
        let pool = SessionPool::new();
        let one = pooled(&pool, "a", 1).unwrap();
        assert!(Arc::ptr_eq(&one, &pooled(&pool, "a", 1).unwrap()));
        let two = pooled(&pool, "a", 2).unwrap();
        assert!(!Arc::ptr_eq(&one, &two));
        assert_eq!(pool.len(), 1, "the old generation is gone from the pool");
    }

    #[test]
    fn the_debug_text_of_a_connection_is_its_label_only() {
        let connection = Connection::standalone("Talos", target("secret-host.example")).unwrap();
        let text = format!("{connection:?}");
        assert!(text.contains("Talos") && !text.contains("secret-host") && !text.contains("pw"), "{text}");
    }
}
