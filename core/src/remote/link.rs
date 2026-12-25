// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The link a pane runs on when it shows a session that lives on a holzWave server.
//!
//! The pane's own engine draws the session from the bytes the server sends, so scroll, selection and search stay with the pane.
//! This link is the byte path and the rules around it:
//!
//! * **Bytes.** The reader hands the pane, in order: a notice line, the reset that makes the engine empty, the snapshot the
//!   server sent with the attach, and then the live bytes. Notices (the words of the design record) travel the same path, so
//!   their order with the bytes is the order they happened in. The grid of the session is applied before the first byte of a
//!   snapshot ([`PaneSink::grid`]); a size that changes while the session runs is applied after the live bytes before it
//!   ([`PaneSink::grid_in_order`]), which the session wrote at the old size.
//! * **The writer rule.** Only the writer's typed bytes are sent. While the pane attaches again or reconnects after it attached
//!   once, what it types goes to the hub, which keeps it (at most 64 KiB and 30 seconds, in memory, wiped when dropped) and sends
//!   it once when the same writer is back, or refuses it with [`SubEvent::NotSent`] when it cannot be sent (a pane that watches,
//!   the bounds, the right gone). A first attach has no earlier right for the hub to keep keys under, so this link keeps what is
//!   typed meanwhile: at most [`FIRST_KEEP_BYTES`] (4 KiB) for at most [`KEEP_AGE`] (30 seconds), only in memory, in a buffer
//!   that is set to zero when it is dropped. A write that does not fit whole in what is left is not kept, and nothing typed after
//!   it either, so that what is sent is always the start of what was typed. The kept bytes are sent once, in order and before
//!   any later key, when the server answers the attach with a pane that writes; for any other answer, the 30 seconds, the tries
//!   used, a loss and a sign-in that ended they are wiped and counted as not sent, and closing the pane wipes them without a word.
//!   What a pane cannot send at all (it watches, nobody is told it writes, no try is left, it was signed out) is dropped here, at
//!   once. Either way the bytes are counted ([`RemoteView::dropped_input`]) and a drop sets [`RemoteView::not_sent`], which stays
//!   until this pane sends typed bytes again, so the header can say `Not sent` through a reconnect. Typed bytes are never logged
//!   or shown (only their number is), and a kept key never puts a line on the screen.
//! * **The grid rule.** The writer's size is the session's size: a resize of the writer's tile is sent, a watcher's is only
//!   recorded, and when a pane starts to write it sends its recorded tile size once if that is not the session's size. The
//!   pane's engine follows the size the server states.
//! * **A re-attach is the one mechanism** for a reconnect, a resync and older lines: the server sends the screen and a tail
//!   again, the engine is reset to nothing and fed it, so it shows exactly what a fresh pane would show. Older lines are a
//!   re-attach with a longer tail; the viewport keeps its distance from the bottom.
//! * **Ends.** A session that ended on the server ends the pane with its exit code and keeps `Session ended · exit N` on the
//!   screen. A failure that cannot be helped (a session that is not there, a token the server no longer takes) is one fixed
//!   sentence on the screen and the end of the pane with the status 255, as a lost SSH login is. Closing the pane only detaches.

use std::fmt;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::hub::{Cause, Hub, HubError, KEEP_AGE, SubEvent, SubHandle, Subscription};
use super::proto::{MAX_TAIL, WriterView};
use crate::Result;
use crate::engine::MAX_EVENT_BYTES;
use crate::safetext;
use crate::server_link::Fault;
use crate::conn::{ConnState, Link, RemoteControl, RemoteState, RemoteView, SharedState};
use crate::pane::{PaneSink, RemoteAttach};
use zeroize::Zeroizing;

/// What the pane says while the first attach is on its way.
pub const NOTICE_ATTACHING: &str = "Attaching…";
/// What the pane says while an attach with a longer tail is on its way.
pub const NOTICE_LOADING_OLDER: &str = "Loading older lines…";
/// What the pane says when the server asked for a fresh start, or the pane fell behind.
pub const NOTICE_RESYNCING: &str = "Resyncing…";
/// What the pane says while the connection is made again.
pub const NOTICE_RECONNECTING: &str = "Reconnecting…";
/// What the pane says when the tries are used.
pub const NOTICE_UNREACHABLE: &str = "Server unreachable. Press Enter to try again.";

/// The notice of a session that ended, with its status when it was readable.
pub fn notice_ended(code: Option<u32>) -> String {
    match code {
        Some(code) => format!("Session ended · exit {code}"),
        None => "Session ended".to_owned(),
    }
}

/// What the engine is fed before a snapshot: a full reset (`ESC c`), which leaves the terminal as new, with no screen, no
/// scrollback, no mode and no tab stop of what was shown before, and the size it has. It is the smallest sequence that makes a
/// pane that was fed anything show exactly what a fresh pane shows when it is fed the same snapshot; the test
/// `a_full_reset_before_the_snapshot_is_the_smallest_prefix_that_makes_an_engine_new` in `core/tests/remote_pane.rs` shows
/// what each smaller one leaves behind.
pub const RESET_BEFORE_SNAPSHOT: &[u8] = b"\x1bc";

/// How many rows of scrollback an attach asks for when the pane's spec did not say: the server's own default, which is also
/// what the doubling of [`RemoteControl::load_older`] starts from.
const DEFAULT_TAIL: u32 = 1000;

/// How long the pane says that input was dropped after the server last said so. The server says it at most once a second
/// while it lasts, so the state holds while input keeps being dropped and ends a few seconds after.
pub const INPUT_DROPPED_FOR: Duration = Duration::from_secs(5);

/// The exit status of a pane that ended because the link could not go on.
pub const EXIT_GAVE_UP: u32 = 255;

/// The most typed bytes a first attach keeps until the server answers it: 4 KiB, a power of two, which holds a long command line
/// and refuses a paste. Typed bytes can be passwords, so the bound is small.
const FIRST_KEEP_BYTES: usize = 4096;

/// How long the reader waits for an event before it looks again. A pane that is closed wakes it at once.
const READ_WAIT: Duration = Duration::from_secs(1);

/// The text a pane shows for something the connection has to say: warn colour, on a line of its own, and never an escape
/// sequence (control characters become spaces, and what hides or reorders text is removed).
pub fn notice(text: &str) -> Vec<u8> {
    let clean = safetext::clean_line(text, MAX_EVENT_BYTES);
    format!("\r\n\x1b[33m{clean}\x1b[0m\r\n").into_bytes()
}

/// What was typed while the first attach of a pane was on its way. Memory only, never printed, and set to zero when it is dropped
/// or taken out and used (a buffer that grew would leave copies behind, so the room is made once).
#[derive(Default)]
struct FirstKeep {
    bytes: Zeroizing<Vec<u8>>,
    /// When the first byte was typed: the age bound counts from there.
    since: Option<Instant>,
    /// A write did not fit: nothing more is kept until the keep is empty again, so that what is sent is always the start of what was
    /// typed and never what came after a part that was left out.
    full: bool,
}

impl fmt::Debug for FirstKeep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FirstKeep").field("bytes", &self.bytes.len()).field("full", &self.full).finish()
    }
}

impl FirstKeep {
    /// Keeps `typed`, typed at `at`. `false` (nothing kept) when it does not fit whole in what is left of [`FIRST_KEEP_BYTES`] or an
    /// earlier write did not fit; the keep is then full until it is emptied.
    fn push(&mut self, at: Instant, typed: &[u8]) -> bool {
        if typed.is_empty() {
            return true;
        }
        if self.full || self.bytes.len().saturating_add(typed.len()) > FIRST_KEEP_BYTES {
            self.full = true;
            return false;
        }
        if self.bytes.is_empty() {
            self.bytes.reserve_exact(FIRST_KEEP_BYTES);
            self.since = Some(at);
        }
        self.bytes.extend_from_slice(typed);
        true
    }

    /// Whether the first byte was typed more than [`KEEP_AGE`] before `now`: at exactly that age it is not old yet.
    fn is_old(&self, now: Instant) -> bool {
        self.since.is_some_and(|since| now.saturating_duration_since(since) > KEEP_AGE)
    }

    /// Takes everything out, in the order it was typed, and leaves the keep empty and not full.
    fn take(&mut self) -> Zeroizing<Vec<u8>> {
        self.since = None;
        self.full = false;
        std::mem::take(&mut self.bytes)
    }
}

struct Inner {
    view: RemoteView,
    /// The size of the pane's tile in cells.
    tile: (u16, u16),
    /// The rows of scrollback the last attach asked for.
    tail: u32,
    /// The size of the snapshot of the last attach that was accepted, in bytes.
    snapshot: u32,
    /// An attach for older lines was asked for and has not been answered.
    older: bool,
    /// The status of the program, once the session ended.
    exit: Option<u32>,
    /// Until when the pane says that input was dropped ([`RemoteState::InputDropped`]).
    dropped_until: Option<Instant>,
}

/// The view as the header shows it, the dropped input still counted until the reader takes it away, and without the count
/// of dropped bytes, which the header does not show.
fn shown(inner: &Inner) -> RemoteView {
    let mut view = inner.view.clone();
    if view.state == RemoteState::None && inner.dropped_until.is_some() {
        view.state = RemoteState::InputDropped;
    }
    view
}

/// Makes a new subscription to the same session, for a pane whose sign-in ended and that is asked to try again.
pub type Renew = Arc<dyn Fn() -> Subscription + Send + Sync>;

struct Shared {
    /// The handle of the subscription now: it is replaced when a pane that was signed out attaches again.
    handle: Mutex<SubHandle>,
    renew: Renew,
    /// The sign-in ended: the pane waits for Enter and then takes a new subscription (the token comes from the endpoint again).
    signed_out: AtomicBool,
    /// An attach was accepted at least once: only then is there an earlier right to come back to, and only then does the hub
    /// keep what is typed while the pane attaches again. Before it, this link keeps what is typed (`first_keep`).
    attached_once: AtomicBool,
    /// What was typed during the first attach. Locked for the writer's decision (keep it, or the attach landed) and for the
    /// reader's flush together with `attached_once`, so no key overtakes a kept one. Lock order: this one, then `inner`.
    first_keep: Mutex<FirstKeep>,
    /// Enter was pressed in the signed-out state.
    again: AtomicBool,
    state: SharedState,
    inner: Mutex<Inner>,
    dropped: AtomicU64,
    closed: AtomicBool,
}

impl Shared {
    /// The state of a pane whose first attach is on its way.
    fn new(handle: SubHandle, renew: Renew, session: u32, size: (u16, u16), tail: Option<u32>) -> Arc<Shared> {
        let view = RemoteView {
            session,
            writer: WriterView::Free,
            cols: size.0,
            rows: size.1,
            more: false,
            state: RemoteState::Attaching,
            dropped_input: 0,
            not_sent: false,
        };
        Arc::new(Shared {
            handle: Mutex::new(handle),
            renew,
            signed_out: AtomicBool::new(false),
            attached_once: AtomicBool::new(false),
            first_keep: Mutex::new(FirstKeep::default()),
            again: AtomicBool::new(false),
            state: SharedState::new(ConnState::Connecting),
            inner: Mutex::new(Inner {
                view,
                tile: size,
                tail: tail.unwrap_or(DEFAULT_TAIL),
                snapshot: 0,
                older: false,
                exit: None,
                dropped_until: None,
            }),
            dropped: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn first_keep(&self) -> std::sync::MutexGuard<'_, FirstKeep> {
        self.first_keep.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn handle(&self) -> SubHandle {
        self.handle.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Change what is behind the view and announce it when what the header shows differs.
    fn change<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let (out, changed) = {
            let mut inner = self.lock();
            let before = shown(&inner);
            let out = f(&mut inner);
            (out, shown(&inner) != before)
        };
        if changed {
            self.state.announce();
        }
        out
    }

    /// The time during which the header says that input was dropped is over at `now`: it goes and that is announced. The
    /// reader calls this every time it looks again, so the end is said within the wait of one look.
    fn expire_dropped(&self, now: Instant) {
        if self.lock().dropped_until.is_some_and(|until| now >= until) {
            self.change(|inner| inner.dropped_until = None);
        }
    }

    fn view(&self) -> RemoteView {
        let inner = self.lock();
        let mut view = inner.view.clone();
        // A state that is under way says more than the drop of a moment ago, and takes its place.
        if view.state == RemoteState::None && inner.dropped_until.is_some_and(|until| Instant::now() < until) {
            view.state = RemoteState::InputDropped;
        }
        drop(inner);
        view.dropped_input = self.dropped.load(Ordering::Relaxed);
        view
    }

    /// The keys kept during the first attach are wiped (set to zero as they are dropped). When `say` and something was kept, the pane
    /// says it was not sent; a close says nothing. Returns how many bytes there were.
    fn wipe_first_keep(&self, say: bool) -> usize {
        let mut keep = self.first_keep();
        let wiped = keep.take().len();
        if say && wiped > 0 {
            self.not_sent(wiped);
        }
        wiped
    }

    /// The keys kept during the first attach are older than [`KEEP_AGE`] at `now`: they are wiped and the pane says it. The reader
    /// calls this every time it looks again, so a key never waits much longer than its bound.
    fn expire_first_keep(&self, now: Instant) {
        let mut keep = self.first_keep();
        if keep.is_old(now) {
            let wiped = keep.take().len();
            self.not_sent(wiped);
        }
    }

    /// Typed bytes that were not sent and are not kept: counted, and the view says so until this pane sends a key again.
    fn not_sent(&self, bytes: usize) {
        self.dropped.fetch_add(bytes as u64, Ordering::Relaxed);
        self.change(|inner| inner.view.not_sent = true);
    }

    /// The older lines that were asked for do not come as asked: the request could not be sent, or the connection went before
    /// the answer. The pane may ask again, and the header no longer says they are loading. A reconnect still attaches with
    /// the longer tail.
    fn older_not_coming(&self) {
        self.change(|inner| {
            inner.older = false;
            if inner.view.state == RemoteState::LoadingOlder {
                inner.view.state = RemoteState::None;
            }
        });
    }

    /// The pane starts to write: the session takes the size of its tile, once, when that is not the size it has.
    fn send_tile_if_needed(&self) {
        let inner = self.lock();
        if inner.tile != (inner.view.cols, inner.view.rows) {
            let (cols, rows) = inner.tile;
            drop(inner);
            let _ = self.handle().resize(cols, rows);
        }
    }
}

impl RemoteControl for Shared {
    fn view(&self) -> RemoteView {
        Shared::view(self)
    }

    fn takeover(&self) -> Result<()> {
        if self.signed_out.load(Ordering::SeqCst) {
            return Err(HubError::Fault(Fault::SignedOut).into());
        }
        if self.state.get() != ConnState::Connected {
            return Err(HubError::Fault(Fault::Unreachable).into());
        }
        Ok(self.handle().takeover()?)
    }

    fn load_older(&self) -> Result<()> {
        let connected = self.state.get() == ConnState::Connected;
        let Some(tail) = self.change(|inner| {
            if !inner.view.more || inner.older || !connected {
                return None;
            }
            inner.older = true;
            inner.view.state = RemoteState::LoadingOlder;
            inner.tail = inner.tail.max(1).saturating_mul(2).min(MAX_TAIL);
            Some(inner.tail)
        }) else {
            return Ok(());
        };
        self.handle().reattach(Some(tail), Cause::Older).inspect_err(|_| self.older_not_coming())?;
        Ok(())
    }

    fn tile(&self, cols: u16, rows: u16) {
        self.lock().tile = (cols, rows);
    }
}

/// A pane's link to a session on a server.
pub struct ServerLink {
    reader: Option<Box<dyn Read + Send>>,
    writer: Option<Box<dyn Write + Send>>,
    shared: Arc<Shared>,
}

impl ServerLink {
    /// A link that shows `session` for a pane of `size` cells, on `sub`. Returns at once.
    pub fn new(sub: Subscription, tail: Option<u32>, size: (u16, u16), sink: PaneSink, renew: Renew) -> ServerLink {
        let shared = Shared::new(sub.handle(), renew, sub.session(), size, tail);
        let reader = ServerReader {
            sub,
            shared: shared.clone(),
            sink,
            pending: notice(NOTICE_ATTACHING),
            pos: 0,
            snapshot_left: 0,
            restore: false,
            restore_after_attach: false,
            reconnect_noticed: false,
            unreachable_noticed: false,
            ending: None,
        };
        let writer = ServerWriter { shared: shared.clone() };
        ServerLink { reader: Some(Box::new(reader)), writer: Some(Box::new(writer)), shared }
    }
}

/// What the reader does when its pending bytes are used up.
enum Ending {
    /// The session ended with this status: the pane ends.
    Exited(Option<u32>),
    /// The link could not go on: the pane ends with [`EXIT_GAVE_UP`].
    GaveUp,
    /// The pane was closed.
    Closed,
}

struct ServerReader {
    sub: Subscription,
    shared: Arc<Shared>,
    sink: PaneSink,
    /// Bytes for the pane that were not handed over yet, from `pos` on.
    pending: Vec<u8>,
    pos: usize,
    /// Bytes of the snapshot that are still to come.
    snapshot_left: u32,
    /// Put the viewport back once the snapshot is fed.
    restore: bool,
    /// The viewport was marked for older lines and the answer has not come yet: `restore` is set when it does.
    restore_after_attach: bool,
    /// The notice of a lost connection was shown for this loss.
    reconnect_noticed: bool,
    /// The notice that the server is unreachable was shown for this failure: an Enter whose try fails again does not write it
    /// again, and the pane being attached again starts a new failure.
    unreachable_noticed: bool,
    ending: Option<Ending>,
}

impl ServerReader {
    fn say(&mut self, text: &str) {
        self.pending.extend_from_slice(&notice(text));
    }

    /// Enter in the signed-out state: attach again on a new subscription.
    fn renew(&mut self) {
        // Nothing is kept while signed out; whatever is left of an earlier try goes before a new attach starts.
        self.shared.wipe_first_keep(true);
        self.shared.signed_out.store(false, Ordering::SeqCst);
        let sub = (self.shared.renew)();
        *self.shared.handle.lock().unwrap_or_else(PoisonError::into_inner) = sub.handle();
        self.sub = sub;
        self.shared.change(|inner| inner.view.state = RemoteState::Attaching);
        self.reconnect_noticed = false;
        self.unreachable_noticed = false;
        self.say(NOTICE_ATTACHING);
    }

    fn event(&mut self, event: SubEvent) {
        match event {
            SubEvent::Attached { cols, rows, writer, more, snapshot, .. } => {
                // The size before the first byte of the snapshot.
                self.sink.grid(cols, rows);
                // One lock across the answer: a key typed meanwhile is either in the keep before it is taken, or sees the attach
                // and goes to the hub after the kept ones, because the state says connected only when they are sent.
                let mut keep = self.shared.first_keep();
                self.shared.change(|inner| {
                    let older = std::mem::take(&mut inner.older);
                    // A longer tail that brought nothing more has reached what the server keeps.
                    let grew = snapshot > inner.snapshot;
                    inner.snapshot = snapshot;
                    inner.view.cols = cols;
                    inner.view.rows = rows;
                    inner.view.writer = writer;
                    inner.view.more = more && (!older || grew);
                    inner.view.state = RemoteState::None;
                });
                self.reconnect_noticed = false;
                self.unreachable_noticed = false;
                self.shared.attached_once.store(true, Ordering::SeqCst);
                self.snapshot_left = snapshot;
                self.restore = std::mem::take(&mut self.restore_after_attach);
                self.pending.extend_from_slice(RESET_BEFORE_SNAPSHOT);
                // A key that waited longer than its bound is not sent, however late the answer came.
                let old = keep.is_old(Instant::now());
                let kept = keep.take();
                if writer == WriterView::Writing {
                    self.shared.send_tile_if_needed();
                    // What was typed during the first attach goes first, once, in one frame; the zeroed copy is dropped here.
                    if !kept.is_empty() && (old || self.shared.handle().input(&kept).is_err()) {
                        self.shared.not_sent(kept.len());
                    }
                } else if !kept.is_empty() {
                    // Watching or free: there is no right to type under, and nothing typed during the attach is sent.
                    self.shared.not_sent(kept.len());
                }
                drop(kept);
                self.shared.state.set(ConnState::Connected);
                drop(keep);
            }
            SubEvent::Snapshot(bytes) => {
                self.snapshot_left = self.snapshot_left.saturating_sub(u32::try_from(bytes.len()).unwrap_or(u32::MAX));
                self.pending = bytes;
                self.pos = 0;
            }
            SubEvent::Live(bytes) => {
                self.pending = bytes;
                self.pos = 0;
            }
            SubEvent::Writer(writer) => {
                self.shared.change(|inner| inner.view.writer = writer);
                if writer == WriterView::Writing {
                    self.shared.send_tile_if_needed();
                }
            }
            SubEvent::Size(cols, rows) => {
                self.shared.change(|inner| {
                    inner.view.cols = cols;
                    inner.view.rows = rows;
                });
                // After the live bytes before it: they were written at the old size.
                self.sink.grid_in_order(cols, rows);
            }
            SubEvent::Exited(code) => {
                self.say(&notice_ended(code));
                self.ending = Some(Ending::Exited(code));
            }
            SubEvent::Reattaching(cause) => {
                let (word, state) = match cause {
                    Cause::Resync => (NOTICE_RESYNCING, RemoteState::Resyncing),
                    Cause::Older => (NOTICE_LOADING_OLDER, RemoteState::LoadingOlder),
                };
                self.shared.change(|inner| inner.view.state = state);
                if cause == Cause::Older {
                    // The distance from the bottom is read before the notice goes on the screen: the notice is not in the
                    // session and its rows must not count.
                    self.sink.mark_scroll();
                    self.restore_after_attach = true;
                }
                self.say(word);
            }
            SubEvent::Reconnecting { attempt, of, in_secs } => {
                self.shared.older_not_coming();
                self.shared.state.set(ConnState::Reconnecting { attempt, of, in_secs });
                if !self.reconnect_noticed {
                    self.reconnect_noticed = true;
                    self.say(NOTICE_RECONNECTING);
                }
            }
            SubEvent::GaveUp => {
                // The tries are used: what was typed during the first attach is not sent, and the header says so.
                self.shared.wipe_first_keep(true);
                self.shared.older_not_coming();
                self.shared.state.set(ConnState::Failed);
                // Once per failure: the header shows each try, and a column of the same line says nothing more.
                if !std::mem::replace(&mut self.unreachable_noticed, true) {
                    self.say(NOTICE_UNREACHABLE);
                }
            }
            // Only the header says it: a line on the screen would move the session's own text, which the server's screen does
            // not have.
            SubEvent::InputDropped => self.shared.change(|inner| inner.dropped_until = Some(Instant::now() + INPUT_DROPPED_FOR)),
            // The hub kept what was typed and could not send it in the end, or could not keep it: the header says so, the screen
            // does not.
            SubEvent::NotSent { bytes } => self.shared.not_sent(bytes),
            SubEvent::Lost(HubError::Closed) => {
                self.shared.wipe_first_keep(false);
                self.ending = Some(Ending::Closed);
            }
            SubEvent::Lost(error @ HubError::Fault(Fault::SignedOut)) => {
                // The server does not take the token any more. The pane stays and says so; after a new sign-in Enter attaches
                // again, with the token the endpoint has then.
                self.shared.wipe_first_keep(true);
                self.say(error.sentence());
                self.shared.older_not_coming();
                self.shared.state.set(ConnState::Failed);
                self.shared.signed_out.store(true, Ordering::SeqCst);
            }
            SubEvent::Lost(error) => {
                self.shared.wipe_first_keep(true);
                self.say(error.sentence());
                self.ending = Some(Ending::GaveUp);
            }
        }
    }
}

impl Read for ServerReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos < self.pending.len() {
                let n = buf.len().min(self.pending.len() - self.pos);
                buf[..n].copy_from_slice(&self.pending[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            self.pending.clear();
            self.pos = 0;
            // Everything of the snapshot was handed over: the viewport goes back to where it was.
            if self.restore && self.snapshot_left == 0 {
                self.restore = false;
                self.sink.restore_scroll();
            }
            if let Some(ending) = self.ending.take() {
                // Nothing typed outlives the pane.
                self.shared.wipe_first_keep(false);
                // The pane has every byte there is to show; now it may end.
                let code = match ending {
                    Ending::Exited(code) => code.unwrap_or(0),
                    Ending::GaveUp => EXIT_GAVE_UP,
                    Ending::Closed => 0,
                };
                self.shared.lock().exit.get_or_insert(code);
                self.shared.state.set(ConnState::Closed);
                return Ok(0);
            }
            self.shared.expire_dropped(Instant::now());
            let signed_out = self.shared.signed_out.load(Ordering::SeqCst);
            match self.sub.recv(if signed_out { Duration::from_millis(50) } else { READ_WAIT }) {
                Some(event) => self.event(event),
                None => {
                    self.shared.expire_first_keep(Instant::now());
                    if self.shared.closed.load(Ordering::SeqCst) {
                        self.ending = Some(Ending::Closed);
                    } else if signed_out && self.shared.again.swap(false, Ordering::SeqCst) {
                        self.renew();
                    }
                }
            }
        }
    }
}

struct ServerWriter {
    shared: Arc<Shared>,
}

impl ServerWriter {
    /// Bytes this pane could not send: counted, forgotten, and the view says so until a write is sent.
    fn dropped(&self, bytes: usize) {
        self.shared.not_sent(bytes);
    }
}

impl Write for ServerWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.shared.state.get() {
            ConnState::Connected => {
                if self.shared.lock().view.writer == WriterView::Writing {
                    match self.shared.handle().input(buf) {
                        Ok(()) => self.shared.change(|inner| inner.view.not_sent = false),
                        // The hub is gone: nothing went anywhere.
                        Err(_) => self.dropped(buf.len()),
                    }
                } else {
                    // A pane that watches, or that nobody is told writes: nothing is sent.
                    self.dropped(buf.len());
                }
            }
            // Enter tries once more; the other bytes of the buffer are dropped, and a buffer that is only Enter drops nothing.
            ConnState::Failed if buf.iter().any(|b| *b == b'\r' || *b == b'\n') => {
                self.shared.state.set(ConnState::Connecting);
                if self.shared.signed_out.load(Ordering::SeqCst) {
                    self.shared.again.store(true, Ordering::SeqCst);
                } else {
                    let _ = self.shared.handle().retry();
                }
                let others = buf.iter().filter(|b| **b != b'\r' && **b != b'\n').count();
                if others > 0 {
                    self.dropped(others);
                }
            }
            // Attaching again or reconnecting: after an attach the hub decides. It keeps what a pane that wrote typed meanwhile and
            // sends it when the same writer is back; it refuses the rest and says so ([`SubEvent::NotSent`]), which sets the view.
            // Before the first attach is answered the link keeps it itself (below).
            ConnState::Connecting | ConnState::Reconnecting { .. } => {
                if self.shared.signed_out.load(Ordering::SeqCst) {
                    self.dropped(buf.len());
                } else {
                    // A pane that never attached has no right to come back to, so the hub would refuse these keys; the link keeps
                    // them until the attach is answered. The decision is made under the lock the reader flushes under, with
                    // `attached_once` read again: an attach that landed meanwhile has sent what was kept, and these keys follow
                    // it through the hub.
                    let mut keep = self.shared.first_keep();
                    if self.shared.attached_once.load(Ordering::SeqCst) {
                        drop(keep);
                        if self.shared.handle().input(buf).is_err() {
                            self.dropped(buf.len());
                        }
                    } else {
                        let now = Instant::now();
                        // Keys that waited longer than their bound are wiped before new ones are kept.
                        let old = if keep.is_old(now) { keep.take().len() } else { 0 };
                        let kept = keep.push(now, buf);
                        drop(keep);
                        if old > 0 {
                            self.shared.not_sent(old);
                        }
                        if !kept {
                            self.dropped(buf.len());
                        }
                    }
                }
            }
            // No try left, closed: nothing typed is sent and none of it is kept, but it is counted and the view says so.
            _ => self.dropped(buf.len()),
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Link for ServerLink {
    fn take_reader(&mut self) -> Option<Box<dyn Read + Send>> {
        self.reader.take()
    }

    fn take_writer(&mut self) -> Option<Box<dyn Write + Send>> {
        self.writer.take()
    }

    fn process_id(&self) -> Option<u32> {
        None
    }

    fn resize_px(&self, cols: u16, rows: u16, _px_w: u32, _px_h: u32) -> Result<()> {
        // Only the writer sets the size of the session, and only when it differs from the one it has.
        let sends = {
            let inner = self.shared.lock();
            self.shared.state.get() == ConnState::Connected
                && inner.view.writer == WriterView::Writing
                && (cols, rows) != (inner.view.cols, inner.view.rows)
        };
        if sends {
            self.shared.handle().resize(cols, rows)?;
        }
        Ok(())
    }

    fn try_wait(&mut self) -> Result<Option<u32>> {
        Ok(self.shared.lock().exit)
    }

    fn close(self: Box<Self>) -> Result<u32> {
        // Detaches; the session goes on. The reader that waits is woken and ends.
        self.shared.closed.store(true, Ordering::SeqCst);
        self.shared.wipe_first_keep(false);
        self.shared.handle().close();
        let code = self.shared.lock().exit.unwrap_or(0);
        self.shared.state.set(ConnState::Closed);
        Ok(code)
    }

    fn state(&self) -> ConnState {
        self.shared.state.get()
    }

    fn shared_state(&self) -> Option<SharedState> {
        Some(self.shared.state.clone())
    }

    fn remote_control(&self) -> Option<Arc<dyn RemoteControl>> {
        Some(self.shared.clone())
    }
}

impl RemoteAttach for Hub {
    fn link(&self, session: u32, tail: Option<u32>, size: (u16, u16), sink: PaneSink) -> Result<Box<dyn Link>> {
        let sub = self.attach(session, tail);
        let hub = self.clone();
        let renew: Renew = Arc::new(move || hub.attach(session, tail));
        Ok(Box::new(ServerLink::new(sub, tail, size, sink, renew)))
    }

    fn host(&self) -> String {
        Hub::host(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::hub::{Endpoint, HubOptions};
    use crate::server_link::{Origin, Token};

    fn at() -> Instant {
        Instant::now()
    }

    #[test]
    fn the_first_attach_keeps_what_is_typed_in_order_and_hands_it_over_once() {
        let mut keep = FirstKeep::default();
        assert!(keep.push(at(), b"ls"));
        assert!(keep.push(at(), b" -l"));
        assert!(keep.push(at(), b"\r"));
        assert_eq!(keep.bytes.len(), 6);
        let taken = keep.take();
        assert_eq!(&taken[..], b"ls -l\r");
        assert_eq!(keep.bytes.len(), 0, "taken once");
        assert!(keep.take().is_empty());
        // The keep starts again after it was taken: not full, no old age.
        assert!(keep.push(at(), b"x"));
        assert_eq!(&keep.take()[..], b"x");
    }

    #[test]
    fn the_keep_never_holds_more_than_it_may_and_never_prints_what_it_holds() {
        let mut keep = FirstKeep::default();
        assert!(keep.push(at(), b"hunter2"));
        let text = format!("{keep:?}");
        assert!(!text.contains("hunter2") && text.contains("bytes: 7"), "{text}");
        // The bytes are in a buffer made once: pushing never moves them to a larger one that would leave a copy behind.
        assert!(keep.bytes.capacity() >= FIRST_KEEP_BYTES);
        let first = keep.bytes.as_ptr();
        assert!(keep.push(at(), &[b'a'; FIRST_KEEP_BYTES - 7]));
        assert_eq!(keep.bytes.as_ptr(), first);
        assert_eq!(keep.bytes.len(), FIRST_KEEP_BYTES);
    }

    #[test]
    fn four_kib_in_pieces_fit_the_next_byte_is_refused_and_the_keep_stays_full_until_it_is_taken() {
        assert_eq!(FIRST_KEEP_BYTES, 4096);
        let mut keep = FirstKeep::default();
        for _ in 0..4 {
            assert!(keep.push(at(), &[b'k'; 1000]));
        }
        assert!(keep.push(at(), &[b'k'; 96]));
        assert_eq!(keep.bytes.len(), 4096);
        assert!(!keep.push(at(), b"x"), "the 4097th byte is refused");
        assert!(keep.full);
        assert_eq!(keep.bytes.len(), 4096, "a refused write adds nothing");
        // Full until it is emptied, so a small write that would have fitted is refused too: what is sent is the start of what was typed.
        let mut small = FirstKeep::default();
        assert!(small.push(at(), &[b'k'; 4000]));
        assert!(!small.push(at(), &[b'k'; 97]));
        assert!(!small.push(at(), b"y"), "96 bytes are left, and it is still refused");
        assert_eq!(small.bytes.len(), 4000);
        assert_eq!(small.take().len(), 4000);
        assert!(small.push(at(), b"y"), "emptied: it keeps again");
        // One write of 4097 bytes is refused whole.
        let mut whole = FirstKeep::default();
        assert!(!whole.push(at(), &[b'k'; 4097]));
        assert!(whole.bytes.is_empty() && whole.since.is_none());
        // Nothing is not a write.
        assert!(whole.push(at(), b""));
    }

    #[test]
    fn a_keep_is_old_thirty_seconds_and_a_millisecond_after_its_first_byte_and_not_before() {
        let mut keep = FirstKeep::default();
        let t0 = at();
        assert!(!keep.is_old(t0 + Duration::from_secs(3600)), "an empty keep is never old");
        assert!(keep.push(t0, b"a"));
        // The age counts from the first byte, not from the last.
        assert!(keep.push(t0 + Duration::from_secs(20), b"b"));
        assert_eq!(KEEP_AGE, Duration::from_secs(30));
        assert!(!keep.is_old(t0 + Duration::from_secs(30) - Duration::from_millis(1)));
        assert!(!keep.is_old(t0 + Duration::from_secs(30)), "exactly 30 seconds is not older");
        assert!(keep.is_old(t0 + Duration::from_secs(30) + Duration::from_millis(1)));
        // A time before the first byte is not an age.
        assert!(!keep.is_old(t0.checked_sub(Duration::from_secs(1)).unwrap_or(t0)));
    }

    /// An endpoint of a device that is signed out: the hub never connects, which is all the glue below needs.
    struct NoServer;

    impl Endpoint for NoServer {
        fn origin(&self) -> Option<Origin> {
            None
        }

        fn token(&self) -> std::result::Result<Token, Fault> {
            Err(Fault::SignedOut)
        }
    }

    fn shared() -> Arc<Shared> {
        let hub = Hub::new(Arc::new(NoServer), HubOptions::default());
        let renew_hub = hub.clone();
        let renew: Renew = Arc::new(move || renew_hub.attach(7, None));
        Shared::new(hub.attach(7, None).handle(), renew, 7, (80, 24), None)
    }

    fn view_says_not_sent(shared: &Shared) -> (bool, u64) {
        let view = shared.view();
        (view.not_sent, view.dropped_input)
    }

    #[test]
    fn the_age_tick_wipes_a_keep_older_than_its_bound_says_so_and_leaves_a_younger_one_alone() {
        let shared = shared();
        let t0 = at();
        assert!(shared.first_keep().push(t0, b"secret"));
        shared.expire_first_keep(t0 + Duration::from_secs(30));
        assert_eq!(view_says_not_sent(&shared), (false, 0), "not old yet");
        assert_eq!(shared.first_keep().bytes.len(), 6);
        shared.expire_first_keep(t0 + Duration::from_secs(30) + Duration::from_millis(1));
        assert_eq!(view_says_not_sent(&shared), (true, 6), "wiped, counted and said");
        assert_eq!(shared.first_keep().bytes.len(), 0);
        // An empty keep ticks without a word.
        let quiet = self::shared();
        quiet.expire_first_keep(t0 + Duration::from_secs(3600));
        assert_eq!(view_says_not_sent(&quiet), (false, 0));
    }

    #[test]
    fn a_wipe_says_not_sent_only_when_something_was_kept_and_a_close_says_nothing() {
        let shared = shared();
        assert_eq!(shared.wipe_first_keep(true), 0);
        assert_eq!(view_says_not_sent(&shared), (false, 0), "nothing was kept: nothing to say");
        assert!(shared.first_keep().push(at(), b"abc"));
        assert_eq!(shared.wipe_first_keep(false), 3);
        assert_eq!(view_says_not_sent(&shared), (false, 0), "a close drops them without a word");
        assert!(shared.first_keep().push(at(), b"abcd"));
        assert_eq!(shared.wipe_first_keep(true), 4);
        assert_eq!(view_says_not_sent(&shared), (true, 4));
        assert_eq!(shared.first_keep().bytes.len(), 0, "wiped");
    }
}
