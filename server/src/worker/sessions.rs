// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The session host: programs that live in a person's worker, outside every window, and the clients that attach to them.
//!
//! A session is one headless pane of the core: a program on a PTY with an engine that draws for no page. It keeps running
//! when no client is attached, and it does not outlive its worker (a worker that ends, by its idle time or with the server,
//! ends its sessions). A client attaches and gets the screen and a bounded tail of the scrollback as one atomic snapshot of
//! the engine, then every byte the program writes after that, with no byte missed or repeated across the join. The host is
//! the one place that sees every attachment, so it owns the writer lease ([`crate::worker::lease`]) and applies it to input
//! and resizes before anything reaches the program.
//!
//! A client is anything that can take bytes: it implements [`Attachment`], and the host calls it from its own threads. A
//! method of an attachment never blocks and never calls back into the host; a push that cannot be taken is reported by
//! returning `false`, and the host then ends that attachment's stream with `resync` and goes on. The host never waits for
//! a client.
//!
//! A holder whose socket is lost is suspended, not removed: it keeps the right to write for what is left of the holder's own
//! silence (the lease's timeout, counted from its last sign of life), its stream is ended, and its client number finds nothing.
//! Every attach answer carries a new resume token for the attachment; an attach that names the token of the holder takes that
//! attachment over (same lease identity, same paste state), whether it was suspended or the host had not yet heard that its
//! old socket ended. A token that is unknown, used, of another session or too old is no token: an ordinary attach. A takeover
//! by another attachment and the sweep after the timeout end a suspended holder. The token lives in memory only, is never
//! logged, and is compared in constant time.
//!
//! Input of a device socket is numbered ([`SessionHost::input_seq`]): each frame carries the epoch of the lease its sender writes
//! under and a number that counts up from 1 in the attachment (the attach answer says which number it expects next, and the
//! number survives a suspension and a resume with the attachment and its paste state). A frame reaches the program only when
//! its epoch is the lease's epoch now, its sender holds the lease and its number is the next one expected, and it is then
//! acknowledged with the number (every frame up to it is applied). A number already applied is not applied again and is
//! answered with the last applied number; a frame after a missing number is not applied and the last applied number is said
//! once, marked as a gap, until the missing frame comes; a frame under another epoch, or from an attachment that does not
//! hold the lease, never reaches the program and is not answered, so input never lands after a takeover (its number is used
//! up when it is the next one, so the sender's count and the host's stay together while the right is elsewhere). The host keeps
//! no input for this: a frame that is not applied is dropped, not stored.
//!
//! The ids of sessions are a key in this host's own table, and a host is one person's. Another person's session id is an id
//! this host has not made: it is `not found`, the same answer as an id that never existed.
//!
//! An id is never used again for the person, across a restart of the worker and of the server: the worker's host records the
//! next id in the person's data folder ([`SessionNumbers`], `session_numbers.json`) before it hands one out, and refuses a new
//! session when it cannot. An id from before a restart therefore names no session, also after new ones were made, and a
//! client that still holds it is told `not found` instead of reaching a new, unrelated session.
//!
//! # Threads
//!
//! One housekeeping thread per host: it frees leases whose holder was silent for the whole time, ends sessions whose program
//! ended, and sleeps until the next deadline (an idle host wakes for nothing). One reader thread per attachment moves the
//! snapshot and the live bytes to the attachment and ends with the stream. A session's lock is never held while the host's
//! table is locked, and the sink of a pane (which runs on the pane's engine thread) never takes a session's lock: the
//! engine thread may be the one a locked session is waiting for.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use holzwave_core::Error as PaneError;
use holzwave_core::persist;
use holzwave_core::layout::PaneId;
use holzwave_core::pane::{
    MAX_DIM, MAX_RAW_BACKLOG, MAX_TAPS, MIN_COLS, MIN_ROWS, PaneEvent, PaneHandle, PaneSpec, RAW_BACKLOG_FULL, TapEnd, TapId,
    TapMsg, TapReceiver,
};

use holzwave_core::remote::proto::ResumeToken;
use holzwave_core::safetext;
use rustix::fs::{Mode, OFlags};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use crate::log::Level;
use crate::worker::dispatch::WorkerLog;
use crate::worker::lease::{Changes, Input, Lease, Refused, Who, WriterState};
use crate::worker::paste::PasteGate;

/// The most bytes of a snapshot chunk or of a live chunk one call of an attachment carries. A snapshot is cut into chunks of
/// this size; a live chunk is never larger because the pane reads its PTY in chunks of this size.
pub const CHUNK_BYTES: usize = 64 * 1024;

/// The most bytes of input one call takes.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// The longest title of a session in the list, in bytes.
pub const MAX_TITLE_BYTES: usize = 256;

/// The longest working directory of a session in the list, in bytes.
pub const MAX_CWD_BYTES: usize = 4096;

/// The most sessions a list carries. The pane cap of a worker is at most 1024 (`workers.max_panes`).
pub const MAX_LISTED: usize = 1024;

/// How long a session whose program ended stays in the list for the clients that are attached, in milliseconds. It leaves at
/// once when the last attachment detaches.
pub const EXITED_GRACE_MS: u64 = 10_000;

/// The bytes that may wait for one attachment's reader, per attachment: a client that falls further behind loses its stream
/// and is told to attach again.
pub const TAP_QUEUE_BYTES: usize = 4 * 1024 * 1024;

/// How often, at most, a client is told that its input was dropped because the program does not read, in milliseconds. Input
/// arrives in many small frames; one word a second is enough for the pane to say so while it lasts.
pub const DROPPED_NOTE_MS: u64 = 1_000;

/// How long the reader of a stream waits for the program's exit status after the stream ended with its pane.
const EXIT_STATUS_WAIT: Duration = Duration::from_secs(2);

/// How long the longest sleep of the housekeeping thread is, whatever it knows of the deadlines.
const LONGEST_SLEEP: Duration = Duration::from_secs(60);

/// How short the sleep of the housekeeping thread may be, so that a deadline that has just passed is not a busy loop.
const SHORTEST_SLEEP: Duration = Duration::from_millis(5);

/// The number a session's pane is given, added to the session id: a label for the pane's thread names, distinct from the
/// numbers of the layout's panes.
const PANE_LABEL_BASE: PaneId = 1 << 40;

// ---- the numbers of the four keys --------------------------------------------------------------------------------------------

/// The four settings that bound what a client may ask of a session (the `remote` section of the configuration).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionLimits {
    /// The rows of scrollback that come with the screen when a client does not say how many it wants.
    pub attach_tail_lines: u32,
    /// The most rows of scrollback any attach may bring, whatever the client asks; never above the pane's own scrollback.
    pub history_max_lines: u32,
    /// The most bytes a snapshot may have; a larger one is refused, never cut.
    pub snapshot_max_bytes: u32,
    /// How long the holder of a session may be silent before the right to write is free, in milliseconds.
    pub writer_timeout_ms: u32,
}

impl SessionLimits {
    /// The defaults of the four keys.
    pub const DEFAULT: SessionLimits = SessionLimits {
        attach_tail_lines: 1000,
        history_max_lines: 10_000,
        snapshot_max_bytes: 4 * 1024 * 1024,
        writer_timeout_ms: 30_000,
    };
}

impl Default for SessionLimits {
    fn default() -> SessionLimits {
        SessionLimits::DEFAULT
    }
}

// ---- errors, answers ---------------------------------------------------------------------------------------------------------

/// Why a request of a client is not done. A closed set of words: no echo of anything the client sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SesError {
    /// No such session on this host (an id that was never made, that has ended, or that another person's host made).
    NotFound,
    /// The request is understood and not allowed: not the writer, a snapshot over its cap, a pane that cannot start.
    Refused,
    /// The session cannot answer now.
    Busy,
    /// A cap is reached: the panes of the person, or the attachments of one session.
    TooMany,
    /// The request is not valid.
    BadRequest,
}

impl SesError {
    /// The word the device socket answers with.
    pub fn word(self) -> &'static str {
        match self {
            SesError::NotFound => "not_found",
            SesError::Refused => "refused",
            SesError::Busy => "busy",
            SesError::TooMany => "too_many",
            SesError::BadRequest => "bad_request",
        }
    }
}

impl fmt::Display for SesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.word())
    }
}

impl std::error::Error for SesError {}

/// One line of the list of sessions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: u32,
    /// The program's own title, cleaned and bounded; empty when it set none.
    pub title: String,
    /// The program's working directory as the shell reported it; empty when it did not.
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    /// The start, in seconds since the Unix epoch.
    pub started: u64,
    /// How many clients are attached.
    pub attached: u16,
    /// Whether an attachment holds the right to write.
    pub writer_held: bool,
}

/// What an attach answers: the grid the client sets before it feeds the snapshot, its own view of the right to write, whether
/// older lines exist beyond the tail that was sent, how many bytes of snapshot follow in chunks, the token that proves a later
/// attach is this attachment, and the epoch of the lease (it changes whenever the holder of the right changes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    pub cols: u16,
    pub rows: u16,
    pub writer: WriterState,
    pub more: bool,
    pub snapshot_bytes: u32,
    /// The token for the next attach of this attachment; every answer gives a new one and the old one is used up.
    pub resume: ResumeToken,
    /// The epoch of the lease at the time of the answer: from 1, never 0.
    pub epoch: u32,
    /// The number of the next input frame this attachment is expected to send: 1 for a new attachment, the kept number for
    /// one that was resumed or attached again.
    pub next: u32,
}

// ---- the seams: attachment, clock, spawner -----------------------------------------------------------------------------------

/// A client of a session, as the host sees it. Every method returns at once and never calls the host.
pub trait Attachment: Send + Sync {
    /// The next chunk of the snapshot, `seq` counting from 0. `false` when it cannot be taken now (a full queue).
    fn snapshot_chunk(&self, session: u32, seq: u32, bytes: &[u8]) -> bool;
    /// The next bytes the program wrote, `seq` continuing the count of the snapshot. `false` when they cannot be taken.
    fn live(&self, session: u32, seq: u32, bytes: &[u8]) -> bool;
    /// This attachment's own view of the right to write changed; `epoch` is the lease's epoch after the change.
    fn writer(&self, session: u32, state: WriterState, epoch: u32);
    /// The grid of the session changed.
    fn size(&self, session: u32, cols: u16, rows: u16);
    /// The program ended, with its exit status when it could be read.
    fn exited(&self, session: u32, code: Option<u32>);
    /// The stream of this attachment was lost: attach again for a fresh snapshot.
    fn resync(&self, session: u32);
    /// Every input frame of this attachment up to `seq` is applied (0: none yet); `gap` says that a frame came after a missing
    /// one and was not applied.
    fn ack(&self, session: u32, seq: u32, gap: bool);
}

/// The time the lease and the grace are measured in: milliseconds from some point, never going back.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

/// The real clock: monotonic milliseconds since it was made.
pub struct MonotonicClock {
    start: Instant,
}

impl MonotonicClock {
    pub fn new() -> MonotonicClock {
        MonotonicClock { start: Instant::now() }
    }
}

impl Default for MonotonicClock {
    fn default() -> MonotonicClock {
        MonotonicClock::new()
    }
}

impl Clock for MonotonicClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// A place under the person's pane cap, held by a session while it lives and given back when it is dropped.
pub type Place = Box<dyn Send + Sync>;

/// What starts a session: the program (the person's shell in the product, a script in a test) and the place under the cap.
pub trait Spawner: Send + Sync {
    /// How a session of `cols` x `rows` starts. The host makes it headless whatever this says.
    fn spec(&self, cols: u16, rows: u16) -> PaneSpec;
    /// A place under the pane cap, or `None` when the person has as many panes and sessions as the cap allows.
    fn take_place(&self) -> Option<Place>;
}

// ---- the numbers of sessions -------------------------------------------------------------------------------------------------

/// The name of the record of the next session number, in the worker's data folder.
pub const NUMBERS_FILE: &str = "session_numbers.json";

/// The most bytes of the record that are read. A whole record (`{"version":1,"next":4294967295}`) is 31 bytes; anything
/// longer than this is damaged and is never read whole.
pub const NUMBERS_MAX_BYTES: u64 = 256;

/// Where the numbers go on when the record was damaged: 2^31.
///
/// A damaged record cannot say which numbers were handed out. Every number below this one was handed out only if the person
/// made two billion sessions, so starting here does not bring a number back in practice. A second damage would start here
/// again and could bring back the numbers handed out since the first one; that is the one case this rule does not cover.
pub const NUMBERS_AFTER_DAMAGE: u32 = 1 << 31;

/// The event the worker logs when the record was damaged and put aside. It carries the file name and the number the
/// numbers go on from, and nothing of the record's content.
pub const NUMBERS_DAMAGED_EVENT: &str = "session_numbers_damaged";

/// The record on disk: the number the next session gets.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NumbersRecord {
    version: u32,
    next: u64,
}

/// What a read of the record found.
enum Recorded {
    /// No record: a person who never had a session.
    Absent,
    /// The number the next session gets.
    Next(u32),
    /// Anything else: not a regular file, too long, not the record of version 1, a number out of range.
    Damaged,
}

/// The record of the next session number of one person: a number is written here before it is handed out, so a number
/// is never handed out twice, across a restart of the worker or of the server. A host for a test keeps it in memory.
pub struct SessionNumbers {
    state: Mutex<NumbersState>,
}

struct NumbersState {
    next: u32,
    /// The record on disk; `None` in memory.
    file: Option<PathBuf>,
}

impl SessionNumbers {
    /// Numbers that start at 1 and are kept in memory only: for a host whose numbers end with it.
    pub fn memory() -> SessionNumbers {
        SessionNumbers { state: Mutex::new(NumbersState { next: 1, file: None }) }
    }

    /// The numbers recorded in `dir` (the worker's data folder). An absent record starts at 1. A damaged one is moved aside
    /// (`session_numbers.json.bad`), the numbers go on from [`NUMBERS_AFTER_DAMAGE`], that start is recorded at once, and
    /// `log` gets the fixed event [`NUMBERS_DAMAGED_EVENT`].
    pub fn in_folder(dir: &Path, log: &WorkerLog) -> SessionNumbers {
        let path = dir.join(NUMBERS_FILE);
        let next = match read_numbers(&path) {
            Recorded::Absent => 1,
            Recorded::Next(next) => next,
            Recorded::Damaged => {
                let bad = persist::bad_path(&path);
                // An older copy that is a file or a link gives way; anything else stays, and then the rename fails and so
                // does every write below: sessions are refused, a number is never guessed.
                let _ = fs::remove_file(&bad);
                let _ = fs::rename(&path, &bad);
                // A failed write here is tried again before the first number is handed out.
                let _ = write_numbers(&path, NUMBERS_AFTER_DAMAGE);
                log.event(
                    Level::Warn,
                    NUMBERS_DAMAGED_EVENT,
                    &[("file", NUMBERS_FILE), ("next", &NUMBERS_AFTER_DAMAGE.to_string())],
                );
                NUMBERS_AFTER_DAMAGE
            }
        };
        SessionNumbers { state: Mutex::new(NumbersState { next, file: Some(path) }) }
    }

    /// The number the next session gets.
    pub fn next(&self) -> u32 {
        lock(&self.state).next
    }

    /// The next number, recorded before it is handed out. `too_many` at the top of the range (the last number is never
    /// handed out, so the record never needs a number beyond it), `refused` when the record cannot be written; in both cases
    /// nothing changes and no number is handed out.
    fn take(&self) -> Result<u32, SesError> {
        let mut state = lock(&self.state);
        let id = state.next;
        let after = id.checked_add(1).ok_or(SesError::TooMany)?;
        if let Some(path) = &state.file {
            write_numbers(path, after).map_err(|_| SesError::Refused)?;
        }
        state.next = after;
        Ok(id)
    }
}

/// Reads the record at `path`, bounded to [`NUMBERS_MAX_BYTES`] and strictly: a regular file (a link is not followed), the
/// record of version 1, a number from 1 to `u32::MAX`.
fn read_numbers(path: &Path) -> Recorded {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Recorded::Absent,
        Err(_) => return Recorded::Damaged,
        Ok(meta) if !meta.file_type().is_file() || meta.len() > NUMBERS_MAX_BYTES => return Recorded::Damaged,
        Ok(_) => {}
    }
    // Opened without following a link and without waiting on a pipe, in case the file was swapped since the look above.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let Ok(fd) = rustix::fs::open(path, flags, Mode::empty()) else { return Recorded::Damaged };
    let file = fs::File::from(fd);
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Recorded::Damaged;
    }
    let mut bytes = Vec::with_capacity(64);
    let read = file.take(NUMBERS_MAX_BYTES + 1).read_to_end(&mut bytes);
    if read.is_err() || u64::try_from(bytes.len()).map_or(true, |len| len > NUMBERS_MAX_BYTES) {
        return Recorded::Damaged;
    }
    match serde_json::from_slice::<NumbersRecord>(&bytes) {
        Ok(NumbersRecord { version: 1, next }) => match u32::try_from(next) {
            Ok(next) if next >= 1 => Recorded::Next(next),
            _ => Recorded::Damaged,
        },
        _ => Recorded::Damaged,
    }
}

/// Writes the record atomically and private to the person.
fn write_numbers(path: &Path, next: u32) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(&NumbersRecord { version: 1, next: u64::from(next) }).map_err(std::io::Error::other)?;
    persist::write_atomic_private(path, &bytes)
}

// ---- the host ----------------------------------------------------------------------------------------------------------------

/// What a pane told, kept apart from the session so that the pane's own thread never needs the session's lock.
#[derive(Default)]
struct Meta {
    state: Mutex<MetaState>,
    changed: Condvar,
}

#[derive(Default)]
struct MetaState {
    title: String,
    cwd: String,
    /// `Some` once the program ended; the inner `None` is an exit status that could not be read.
    exit: Option<Option<u32>>,
}

impl Meta {
    fn lock(&self) -> MutexGuard<'_, MetaState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn exit(&self) -> Option<Option<u32>> {
        self.lock().exit
    }

    /// The exit status once there is one, waiting at most `wait` for it.
    fn wait_exit(&self, wait: Duration) -> Option<Option<u32>> {
        let deadline = Instant::now() + wait;
        let mut state = self.lock();
        loop {
            if let Some(exit) = state.exit {
                return Some(exit);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            state = self.changed.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// Removes control characters and cuts at a character boundary at or below `max` bytes.
fn clean(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

enum Event {
    /// The program of a session ended.
    Exited(u32),
    /// A deadline may have changed.
    Wake,
    /// The host ends.
    Stop,
}

/// The end of a stream on purpose. The reader holds it while it hands anything to its attachment, and whoever ends the stream
/// takes it to do so: once [`Halt::set`] has returned, nothing of this stream reaches the attachment any more. That is what
/// lets an attach answer a client right after it ended the client's old stream, with no old byte after the answer.
#[derive(Default)]
struct Halt(Mutex<bool>);

impl Halt {
    /// Ends the stream; waits for a push that is under way, which never blocks (see [`Attachment`]).
    fn set(&self) {
        *lock(&self.0) = true;
    }

    fn is_set(&self) -> bool {
        *lock(&self.0)
    }

    /// Runs `push` unless the stream was ended, and keeps it from being ended while `push` runs; `None` when it was ended.
    fn unless<R>(&self, push: impl FnOnce() -> R) -> Option<R> {
        let halted = lock(&self.0);
        if *halted { None } else { Some(push()) }
    }
}

/// The flags of one attachment's reader thread.
struct Stream {
    tap: TapId,
    /// Set by whoever ends the stream on purpose: the reader then says nothing more.
    stop: Arc<Halt>,
    /// Set by the reader as its last act.
    done: Arc<AtomicBool>,
    /// Set by whoever tells this attachment that the program ended, so that it is told once.
    told_exit: Arc<AtomicBool>,
}

struct Member {
    client: u64,
    who: Who,
    att: Arc<dyn Attachment>,
    /// `None` between `create` and the first `attach`, and after an overflow.
    stream: Option<Stream>,
    /// When this client was last told that input of its was dropped because the program does not read, on the host's clock.
    told_dropped: Option<u64>,
    /// The bracketed paste of this client that is on its way, see [`crate::worker::paste`].
    paste: PasteGate,
    /// The token the last answer to this attachment carried; `None` until its first attach. Memory only.
    token: Option<ResumeToken>,
    /// The number of the next input frame of this attachment: from 1, kept through a suspension and a resume.
    next_seq: u32,
    /// Whether the gap before `next_seq` was told already: it is said once, until a frame is applied or the attachment attaches.
    gap_told: bool,
    /// The socket of this attachment ended while it held the lease: it keeps the right until the lease's timeout, its stream
    /// is ended and its client number finds nothing, until an attach with its token takes it over or the sweep or a takeover
    /// by another attachment removes it.
    suspended: bool,
}

/// What a suspended attachment holds instead of the socket that ended: it takes nothing and tells nobody anything.
struct Away;

impl Attachment for Away {
    fn snapshot_chunk(&self, _: u32, _: u32, _: &[u8]) -> bool {
        false
    }
    fn live(&self, _: u32, _: u32, _: &[u8]) -> bool {
        false
    }
    fn writer(&self, _: u32, _: WriterState, _: u32) {}
    fn size(&self, _: u32, _: u16, _: u16) {}
    fn exited(&self, _: u32, _: Option<u32>) {}
    fn resync(&self, _: u32) {}
    fn ack(&self, _: u32, _: u32, _: bool) {}
}

struct Session {
    id: u32,
    pane: PaneHandle,
    lease: Lease,
    members: Vec<Member>,
    cols: u16,
    rows: u16,
    /// The scrollback the pane was started with, which no attach can exceed.
    scrollback: usize,
    started: u64,
    meta: Arc<Meta>,
    /// The time the program's end was seen.
    exited_at: Option<u64>,
    _place: Place,
}

impl Session {
    /// The place of the member of `client` that is attached: a suspended member has no client.
    fn position(&self, client: u64) -> Option<usize> {
        self.members.iter().position(|m| m.client == client && !m.suspended)
    }

    /// The member that holds the lease and was given `token`, while the holder is inside its time. Every member is compared
    /// whatever the first answer is, in constant time, so that the time says nothing of a guess.
    fn resumable(&self, token: &ResumeToken, now: u64) -> Option<usize> {
        let holder = self.lease.holder()?;
        if !self.lease.deadline().is_some_and(|deadline| now < deadline) {
            return None;
        }
        let mut found = None;
        for (at, member) in self.members.iter().enumerate() {
            let same = match &member.token {
                Some(held) => bool::from(held.expose().ct_eq(token.expose())),
                None => false,
            };
            if same && member.who == holder {
                found = Some(at);
            }
        }
        found
    }

    /// Removes the suspended members that no longer hold the lease (a takeover moved it, or the sweep freed it). Nobody is
    /// told: a suspended member has no client. Whether any member was removed.
    fn release_suspended(&mut self) -> bool {
        let holder = self.lease.holder();
        let mut released = false;
        let mut at = 0;
        while at < self.members.len() {
            if self.members[at].suspended && holder != Some(self.members[at].who) {
                let member = self.members.remove(at);
                self.lease.detach(member.who);
                released = true;
            } else {
                at += 1;
            }
        }
        released
    }

    /// Whether nobody that has a client is attached.
    fn nobody_here(&self) -> bool {
        self.members.iter().all(|m| m.suspended)
    }
}

/// What the write of one frame of input came to.
enum Wrote {
    /// The pane could not take it at all (it is ending): nothing was written.
    Gone,
    /// The frame was taken: the paste gate and the pane's backlog rule did what they do. `dropped` says that the backlog rule
    /// refused some of it.
    Done { dropped: bool },
}

/// Writes `bytes` of the member at `at` through its paste gate to the pane: the bytes of a bracketed paste are held until its
/// end and written whole or not at all, the rest as it comes, and nothing is written while the program leaves more than
/// [`MAX_RAW_BACKLOG`] bytes of its input unread.
fn write_input(s: &mut Session, at: usize, bytes: &[u8]) -> Wrote {
    let room = MAX_RAW_BACKLOG.saturating_sub(s.pane.raw_backlog());
    let fed = s.members[at].paste.feed(bytes, MAX_INPUT_BYTES, room);
    let mut dropped = fed.dropped;
    for part in &fed.parts {
        match s.pane.write_raw_whole(part.bytes()) {
            Ok(()) => {}
            Err(PaneError::Pty(text)) if text == RAW_BACKLOG_FULL => dropped = true,
            Err(_) => return Wrote::Gone,
        }
    }
    Wrote::Done { dropped }
}

/// The sender of input that the backlog rule dropped is told, at most once per [`DROPPED_NOTE_MS`]: `Busy` asks the caller to
/// say so to the client, and the drops of the time in between answer `Ok(Input::Dropped)`.
fn told_dropped(member: &mut Member, now: u64) -> Result<Input, SesError> {
    if member.told_dropped.is_some_and(|at| now.saturating_sub(at) < DROPPED_NOTE_MS) {
        return Ok(Input::Dropped);
    }
    member.told_dropped = Some(now);
    Err(SesError::Busy)
}

#[derive(Default)]
struct Table {
    sessions: BTreeMap<u32, Arc<Mutex<Session>>>,
    /// The next attachment identity of the lease.
    next_who: u64,
}

type CountHook = Box<dyn Fn(usize) + Send + Sync>;

struct Shared {
    table: Mutex<Table>,
    /// The ids of sessions, never reused for the person (see [`SessionNumbers`]).
    numbers: SessionNumbers,
    spawner: Arc<dyn Spawner>,
    limits: SessionLimits,
    tap_queue_bytes: usize,
    clock: Arc<dyn Clock>,
    events: Sender<Event>,
    on_count: Mutex<Option<CountHook>>,
}

/// The sessions of one person's worker.
pub struct SessionHost {
    shared: Arc<Shared>,
}

/// Settings of a host that are not the four keys.
#[derive(Clone, Copy, Debug)]
pub struct HostSettings {
    pub limits: SessionLimits,
    /// The bytes that may wait for one attachment's reader ([`TAP_QUEUE_BYTES`]).
    pub tap_queue_bytes: usize,
}

impl Default for HostSettings {
    fn default() -> HostSettings {
        HostSettings { limits: SessionLimits::DEFAULT, tap_queue_bytes: TAP_QUEUE_BYTES }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What a failed attach of a tap is, as the client is told.
fn tap_error(error: &PaneError) -> SesError {
    match error {
        PaneError::Pty(text) if text == "pane busy" => SesError::Busy,
        PaneError::Pty(text) if text.starts_with("too many taps") => SesError::TooMany,
        PaneError::Pty(text) if text == "the pane is closed" => SesError::NotFound,
        _ => SesError::Refused,
    }
}

impl SessionHost {
    /// A host with the real clock and the default settings.
    pub fn new(spawner: Arc<dyn Spawner>, limits: SessionLimits) -> SessionHost {
        SessionHost::start(spawner, HostSettings { limits, ..HostSettings::default() }, Arc::new(MonotonicClock::new()))
    }

    /// A host with its own clock and settings, which is how a test steps time. Its numbers live in memory and start at 1.
    pub fn start(spawner: Arc<dyn Spawner>, settings: HostSettings, clock: Arc<dyn Clock>) -> SessionHost {
        SessionHost::with_numbers(spawner, settings, clock, SessionNumbers::memory())
    }

    /// A host whose session ids come from `numbers`: the worker's own host takes the record in its data folder, so that an id
    /// is never handed out twice for the person.
    pub fn with_numbers(
        spawner: Arc<dyn Spawner>,
        settings: HostSettings,
        clock: Arc<dyn Clock>,
        numbers: SessionNumbers,
    ) -> SessionHost {
        let (events, inbox) = mpsc::channel();
        let shared = Arc::new(Shared {
            table: Mutex::new(Table { sessions: BTreeMap::new(), next_who: 1 }),
            numbers,
            spawner,
            limits: settings.limits,
            tap_queue_bytes: settings.tap_queue_bytes,
            clock,
            events,
            on_count: Mutex::new(None),
        });
        let work = shared.clone();
        std::thread::Builder::new()
            .name("hw-sessions".into())
            .spawn(move || housekeeping(&work, &inbox))
            .expect("the housekeeping thread starts");
        SessionHost { shared }
    }

    /// Calls `hook` with the number of sessions whenever it changes (after a create, an end, a removal).
    pub fn set_count_hook(&self, hook: impl Fn(usize) + Send + Sync + 'static) {
        *lock(&self.shared.on_count) = Some(Box::new(hook));
    }

    /// How many sessions the host holds, ended ones that are still listed included.
    pub fn len(&self) -> usize {
        lock(&self.shared.table).sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The limits the host was started with.
    pub fn limits(&self) -> SessionLimits {
        self.shared.limits
    }

    /// The running sessions and the ended ones that are still listed, in the order of their ids.
    pub fn list(&self) -> Vec<SessionInfo> {
        let mut out = Vec::new();
        for session in self.shared.all() {
            let s = lock(&session);
            let meta = s.meta.lock();
            out.push(SessionInfo {
                id: s.id,
                title: meta.title.clone(),
                cwd: meta.cwd.clone(),
                cols: s.cols,
                rows: s.rows,
                started: s.started,
                attached: u16::try_from(s.members.iter().filter(|m| !m.suspended).count()).unwrap_or(u16::MAX),
                writer_held: s.lease.holder().is_some(),
            });
            if out.len() >= MAX_LISTED {
                break;
            }
        }
        out
    }

    /// Starts a session of `cols` x `rows` for `client` and makes `client` its writer. The creator is attached without a
    /// stream: it gets the screen and the bytes with its first [`SessionHost::attach`].
    pub fn create(&self, client: u64, att: Arc<dyn Attachment>, cols: u16, rows: u16) -> Result<u32, SesError> {
        self.shared.create(client, att, cols, rows)
    }

    /// Attaches `client` to `session` and brings it the screen and `tail` rows of scrollback (the configured default when
    /// `None`, clamped to the history cap and to the pane's own scrollback). `reply` is called exactly once, with the answer,
    /// and only after it has returned does the first chunk of the snapshot go to the attachment, so that the client reads the
    /// answer first. A client that is attached already and attaches again keeps its place in the lease and gets a new stream:
    /// that is how it loads older lines.
    pub fn attach(
        &self,
        client: u64,
        att: Arc<dyn Attachment>,
        session: u32,
        tail: Option<u32>,
        reply: impl FnOnce(Result<Attached, SesError>),
    ) {
        self.shared.attach(client, att, session, tail, None, reply);
    }

    /// [`SessionHost::attach`] with the token of an earlier attach. When the holder of the lease of `session` was given that
    /// token by its last answer and is inside its time, `client` takes that attachment over: the same lease identity and the
    /// same paste state, a sign of life, the old stream ended, and the answer says `Writing`; this holds when the host heard
    /// that the old socket ended (the holder is suspended) and when it did not. A token that is unknown, used, of another
    /// session, of an attachment that does not hold the lease, or too old is no token: the attach is the ordinary one. Every
    /// answer carries a new token.
    pub fn attach_resume(
        &self,
        client: u64,
        att: Arc<dyn Attachment>,
        session: u32,
        tail: Option<u32>,
        resume: Option<ResumeToken>,
        reply: impl FnOnce(Result<Attached, SesError>),
    ) {
        self.shared.attach(client, att, session, tail, resume, reply);
    }

    /// `client` leaves `session`. When it held the right to write the right is free and the others are told.
    pub fn detach(&self, client: u64, session: u32) -> Result<(), SesError> {
        let found = self.shared.find(session).ok_or(SesError::NotFound)?;
        self.shared.detach_member(&found, client);
        Ok(())
    }

    /// The stream of `client` in `session` could not be delivered and the client was told to attach again: the stream ends,
    /// and the client stays attached with its place in the lease, as when its own reader loses the stream. An attach of the
    /// client gives it a new one.
    pub fn drop_stream(&self, client: u64, session: u32) -> Result<(), SesError> {
        let found = self.shared.find(session).ok_or(SesError::NotFound)?;
        let mut guard = lock(&found);
        let s = &mut *guard;
        let Some(at) = s.position(client) else { return Ok(()) };
        if let Some(stream) = s.members[at].stream.take() {
            stream.stop.set();
            s.pane.detach_tap(stream.tap);
        }
        Ok(())
    }

    /// The socket of `client` ended. A watcher leaves every session it was attached to. A client that holds the right to write
    /// in a session is suspended there: it keeps the right until the holder's silence of the lease's timeout has passed, so
    /// that its app can come back with its token ([`SessionHost::attach_resume`]); a detach, not this, frees the right at once.
    pub fn gone(&self, client: u64) {
        for session in self.shared.all() {
            self.shared.gone_member(&session, client);
        }
    }

    /// Input of `client` for `session`: it reaches the program when `client` holds the right to write and is dropped when it
    /// does not. It is also dropped, whole, while the program leaves more than
    /// [`holzwave_core::pane::MAX_RAW_BACKLOG`] bytes of its input unread: the pane refuses it, so a sender cannot grow the
    /// worker's memory by writing to a program that does not read. That drop is not silent: the answer is
    /// `Err(SesError::Busy)`, at most once per [`DROPPED_NOTE_MS`] for one client, and the caller tells the client; the other
    /// drops of the same time answer `Ok(Input::Dropped)`. A bracketed paste is held until its end marker has come and is then
    /// written whole or dropped whole ([`crate::worker::paste`]), so the program never gets one of its markers without the other.
    pub fn input(&self, client: u64, session: u32, bytes: &[u8]) -> Result<Input, SesError> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(SesError::BadRequest);
        }
        let found = self.shared.find(session).ok_or(SesError::NotFound)?;
        let mut guard = lock(&found);
        let s = &mut *guard;
        let now = self.shared.clock.now_ms();
        let Some(at) = s.position(client) else { return Ok(Input::Dropped) };
        let who = s.members[at].who;
        if s.lease.input(who, now) == Input::Dropped || s.exited_at.is_some() {
            return Ok(Input::Dropped);
        }
        match write_input(s, at, bytes) {
            Wrote::Gone => Ok(Input::Dropped),
            Wrote::Done { dropped: false } => Ok(Input::Accepted),
            Wrote::Done { dropped: true } => told_dropped(&mut s.members[at], now),
        }
    }

    /// Numbered input of `client` for `session`: frame `seq` of its attachment, written under `epoch`. The rules are in the
    /// module's description. In short: it reaches the program, with the paste and backlog rules of [`SessionHost::input`], only
    /// when `epoch` is the lease's epoch now, `client` holds the lease and `seq` is the number the attachment expects, and it
    /// is then acknowledged through the attachment (also when the backlog rule drops it: the answer `Err(SesError::Busy)` says
    /// that, as for [`SessionHost::input`]). A number already applied is answered with the last applied number and not applied
    /// again, a number after a missing one is answered once with the last applied number and the gap flag and not applied, and
    /// a frame under another epoch or from a client that does not hold the lease is dropped without any answer. `Ok(Input::
    /// Dropped)` is every frame that did not reach the program, whatever was said about it.
    pub fn input_seq(
        &self,
        client: u64,
        session: u32,
        epoch: u32,
        seq: u32,
        bytes: &[u8],
    ) -> Result<Input, SesError> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(SesError::BadRequest);
        }
        let found = self.shared.find(session).ok_or(SesError::NotFound)?;
        let mut guard = lock(&found);
        let s = &mut *guard;
        let now = self.shared.clock.now_ms();
        let Some(at) = s.position(client) else { return Ok(Input::Dropped) };
        if seq == 0 {
            return Ok(Input::Dropped);
        }
        let who = s.members[at].who;
        let next = s.members[at].next_seq;
        if epoch != s.lease.epoch() || s.lease.holder() != Some(who) {
            // The right is elsewhere or the frame was written for a right that moved: nothing reaches the program and nobody
            // is told. The number of the frame that was next is used up, so the sender, which counts every frame it sends,
            // stays together with this host when the right comes back.
            if seq == next && next != u32::MAX {
                s.members[at].next_seq = next + 1;
            }
            return Ok(Input::Dropped);
        }
        let member = &mut s.members[at];
        if seq < next {
            member.att.ack(session, next - 1, false);
            return Ok(Input::Dropped);
        }
        if seq > next || next == u32::MAX {
            if !member.gap_told {
                member.gap_told = true;
                member.att.ack(session, next - 1, true);
            }
            return Ok(Input::Dropped);
        }
        if s.lease.input(who, now) == Input::Dropped || s.exited_at.is_some() {
            return Ok(Input::Dropped);
        }
        let dropped = match write_input(s, at, bytes) {
            Wrote::Gone => return Ok(Input::Dropped),
            Wrote::Done { dropped } => dropped,
        };
        let member = &mut s.members[at];
        member.next_seq = next + 1;
        member.gap_told = false;
        member.att.ack(session, seq, false);
        if dropped {
            return told_dropped(member, now);
        }
        Ok(Input::Accepted)
    }

    /// Resizes `session` to `cols` x `rows` for `client`, which must hold the right to write; every attachment is told.
    pub fn resize(&self, client: u64, session: u32, cols: u16, rows: u16) -> Result<(), SesError> {
        let found = self.shared.find(session).ok_or(SesError::NotFound)?;
        let mut s = lock(&found);
        let now = self.shared.clock.now_ms();
        let who = s.position(client).map(|at| s.members[at].who).ok_or(SesError::Refused)?;
        if !s.lease.resize_allowed(who) || s.exited_at.is_some() {
            return Err(SesError::Refused);
        }
        let (cols, rows) = (cols.clamp(MIN_COLS, MAX_DIM), rows.clamp(MIN_ROWS, MAX_DIM));
        s.pane.resize(cols, rows, (0, 0)).map_err(|_| SesError::Refused)?;
        s.cols = cols;
        s.rows = rows;
        s.lease.beat(who, now);
        for member in s.members.iter().filter(|m| !m.suspended) {
            member.att.size(session, cols, rows);
        }
        Ok(())
    }

    /// `client`, attached to `session`, takes the right to write; every attachment is told its own view.
    pub fn takeover(&self, client: u64, session: u32) -> Result<(), SesError> {
        let found = self.shared.find(session).ok_or(SesError::NotFound)?;
        let mut s = lock(&found);
        let now = self.shared.clock.now_ms();
        let who = s.position(client).map(|at| s.members[at].who).ok_or(SesError::Refused)?;
        let changes = match s.lease.takeover(who, now) {
            Ok(changes) => changes,
            Err(Refused::NotAttached) => return Err(SesError::Refused),
        };
        tell_writers(&s, &changes);
        // A holder that was only waiting for its app to come back has lost the right: its token dies with it.
        s.release_suspended();
        drop(s);
        let _ = self.shared.events.send(Event::Wake);
        Ok(())
    }

    /// A sign of life of `client` in `session`; only the holder's counts.
    pub fn beat(&self, client: u64, session: u32) -> Result<(), SesError> {
        let found = self.shared.find(session).ok_or(SesError::NotFound)?;
        let mut s = lock(&found);
        let now = self.shared.clock.now_ms();
        if let Some(who) = s.position(client).map(|at| s.members[at].who) {
            s.lease.beat(who, now);
        }
        Ok(())
    }

    /// Ends the program of `session`. The attachments hear `exited` when it has ended.
    pub fn end(&self, session: u32) -> Result<(), SesError> {
        let found = self.shared.find(session).ok_or(SesError::NotFound)?;
        lock(&found).pane.close();
        Ok(())
    }

    /// Frees the leases whose holder was silent for the whole time and removes the ended sessions whose grace is over, as
    /// of the host's clock now. The housekeeping thread does this by itself; a test calls it to step time.
    pub fn sweep(&self) {
        self.shared.sweep(self.shared.clock.now_ms());
    }

    /// Ends every program and forgets every session. Nothing is told to the attachments: the worker is ending.
    pub fn shutdown(&self) {
        let sessions: Vec<_> = {
            let mut table = lock(&self.shared.table);
            std::mem::take(&mut table.sessions).into_values().collect()
        };
        for session in &sessions {
            let s = lock(session);
            for member in &s.members {
                if let Some(stream) = &member.stream {
                    stream.stop.set();
                }
            }
            s.pane.close();
        }
        drop(sessions);
        self.shared.counted();
    }
}

impl Drop for SessionHost {
    fn drop(&mut self) {
        self.shutdown();
        let _ = self.shared.events.send(Event::Stop);
    }
}

/// Every attachment hears its own view of the change.
fn tell_writers(session: &Session, changes: &Changes) {
    for (who, state) in changes {
        // A suspended member has no socket to tell.
        if let Some(member) = session.members.iter().find(|m| m.who == *who && !m.suspended) {
            member.att.writer(session.id, *state, session.lease.epoch());
        }
    }
}

impl Shared {
    fn find(&self, id: u32) -> Option<Arc<Mutex<Session>>> {
        lock(&self.table).sessions.get(&id).cloned()
    }

    fn all(&self) -> Vec<Arc<Mutex<Session>>> {
        lock(&self.table).sessions.values().cloned().collect()
    }

    /// Tells the count hook how many sessions there are now.
    fn counted(&self) {
        let count = lock(&self.table).sessions.len();
        if let Some(hook) = &*lock(&self.on_count) {
            hook(count);
        }
    }

    fn create(&self, client: u64, att: Arc<dyn Attachment>, cols: u16, rows: u16) -> Result<u32, SesError> {
        let place = self.spawner.take_place().ok_or(SesError::TooMany)?;
        // The id is recorded before it is handed out; when it cannot be, the place goes back with the error and nothing starts.
        let id = self.numbers.take()?;
        let who = {
            let mut table = lock(&self.table);
            let who = Who(table.next_who);
            table.next_who += 1;
            who
        };
        let (cols, rows) = (cols.clamp(MIN_COLS, MAX_DIM), rows.clamp(MIN_ROWS, MAX_DIM));
        let mut spec = self.spawner.spec(cols, rows);
        spec.headless = true;
        let scrollback = spec.scrollback;
        let meta = Arc::new(Meta::default());
        let sink = {
            let meta = meta.clone();
            let events = self.events.clone();
            move |event: PaneEvent| match event {
                // Cleaned by the engine already; this is the same rule with the list's shorter cut.
                PaneEvent::Title(title) => meta.lock().title = safetext::clean_limited(&title, MAX_TITLE_BYTES, usize::MAX),
                PaneEvent::Cwd(cwd) => meta.lock().cwd = clean(&cwd, MAX_CWD_BYTES),
                PaneEvent::Exited { code } => {
                    meta.lock().exit = Some(code);
                    meta.changed.notify_all();
                    let _ = events.send(Event::Exited(id));
                }
                PaneEvent::Failed(_) => {
                    meta.lock().exit = Some(None);
                    meta.changed.notify_all();
                    let _ = events.send(Event::Exited(id));
                }
                _ => {}
            }
        };
        let pane = PaneHandle::spawn_ghostty(PANE_LABEL_BASE + PaneId::from(id), spec, sink).map_err(|_| SesError::Refused)?;
        let now = self.clock.now_ms();
        let mut lease = Lease::new(u64::from(self.limits.writer_timeout_ms));
        lease.attach(who, true, now);
        let session = Session {
            id,
            pane,
            lease,
            members: vec![Member {
                client,
                who,
                att,
                stream: None,
                told_dropped: None,
                paste: PasteGate::default(),
                token: None,
                next_seq: 1,
                gap_told: false,
                suspended: false,
            }],
            cols,
            rows,
            scrollback,
            started: unix_now(),
            meta,
            exited_at: None,
            _place: place,
        };
        lock(&self.table).sessions.insert(id, Arc::new(Mutex::new(session)));
        self.counted();
        let _ = self.events.send(Event::Wake);
        Ok(id)
    }

    fn attach(
        &self,
        client: u64,
        att: Arc<dyn Attachment>,
        id: u32,
        tail: Option<u32>,
        resume: Option<ResumeToken>,
        reply: impl FnOnce(Result<Attached, SesError>),
    ) {
        match self.attach_inner(client, att.clone(), id, tail, resume.as_ref()) {
            Ok((attached, start)) => {
                reply(Ok(attached));
                start.run(att, id);
            }
            Err(error) => reply(Err(error)),
        }
    }

    fn attach_inner(
        &self,
        client: u64,
        att: Arc<dyn Attachment>,
        id: u32,
        tail: Option<u32>,
        resume: Option<&ResumeToken>,
    ) -> Result<(Attached, StreamStart), SesError> {
        let found = self.find(id).ok_or(SesError::NotFound)?;
        let mut s = lock(&found);
        if s.exited_at.is_some() || s.meta.exit().is_some() {
            return Err(SesError::NotFound);
        }
        let now = self.clock.now_ms();
        let existing = s.position(client);
        // The attachment of an earlier socket that this attach takes over: only for a client that is not attached already, so
        // that two members never share a client; anything else is an ordinary attach, and no word says why.
        let resumed = if existing.is_none() { resume.and_then(|token| s.resumable(token, now)) } else { None };
        let known = existing.or(resumed);
        if known.is_none() && s.members.len() >= MAX_TAPS {
            return Err(SesError::TooMany);
        }
        let token = ResumeToken::generate().ok_or(SesError::Refused)?;
        let wanted = tail.unwrap_or(self.limits.attach_tail_lines).min(self.limits.history_max_lines);
        let tail_rows = usize::try_from(wanted).unwrap_or(usize::MAX).min(s.scrollback);
        // The old stream of this client (a reattach) ends first, so that it cannot hand a byte to the new one's place: once
        // `set` returns, its reader pushes nothing more, so nothing of it follows the answer below.
        if let Some(at) = known
            && let Some(stream) = s.members[at].stream.take()
        {
            stream.stop.set();
            s.pane.detach_tap(stream.tap);
        }
        let max_bytes = usize::try_from(self.limits.snapshot_max_bytes).unwrap_or(usize::MAX);
        let tap = s.pane.attach_tap(tail_rows, max_bytes, self.tap_queue_bytes).map_err(|e| tap_error(&e))?;
        let who = match (existing, resumed) {
            (Some(at), _) => {
                s.members[at].att = att;
                s.members[at].who
            }
            (None, Some(at)) => {
                // The same attachment on a new socket: the lease identity, the paste state and the right stay, and the
                // takeover is a sign of life of the holder.
                let who = s.members[at].who;
                let member = &mut s.members[at];
                member.client = client;
                member.att = att;
                member.suspended = false;
                member.told_dropped = None;
                s.lease.beat(who, now);
                who
            }
            (None, None) => {
                let who = {
                    let mut table = lock(&self.table);
                    let who = Who(table.next_who);
                    table.next_who += 1;
                    who
                };
                // The first entry of the change is the new attachment's own view, which the answer carries.
                let changes = s.lease.attach(who, false, now);
                s.members.push(Member {
                    client,
                    who,
                    att,
                    stream: None,
                    told_dropped: None,
                    paste: PasteGate::default(),
                    token: None,
                    next_seq: 1,
                    gap_told: false,
                    suspended: false,
                });
                let others: Changes = changes.into_iter().filter(|(w, _)| *w != who).collect();
                tell_writers(&s, &others);
                who
            }
        };
        let stream = Stream {
            tap: tap.id,
            stop: Arc::new(Halt::default()),
            done: Arc::new(AtomicBool::new(false)),
            told_exit: Arc::new(AtomicBool::new(false)),
        };
        let start = StreamStart {
            snapshot: tap.snapshot,
            rx: tap.rx,
            tap: tap.id,
            pane: s.pane.clone(),
            meta: s.meta.clone(),
            stop: stream.stop.clone(),
            done: stream.done.clone(),
            told_exit: stream.told_exit.clone(),
        };
        let at = s.members.iter().position(|m| m.who == who).ok_or(SesError::NotFound)?;
        s.members[at].stream = Some(stream);
        // A gap that was told on the stream that ended is told again if it still exists: the client may have missed it.
        s.members[at].gap_told = false;
        // The token the client was given by its last answer is used up; the new one is the only one that works.
        s.members[at].token = Some(token.clone());
        let attached = Attached {
            cols: tap.size.0,
            rows: tap.size.1,
            writer: s.lease.view(who).unwrap_or(WriterState::Free),
            more: tap.history_rows > tail_rows,
            snapshot_bytes: u32::try_from(start.snapshot.len()).map_err(|_| SesError::Refused)?,
            resume: token,
            epoch: s.lease.epoch(),
            next: s.members[at].next_seq,
        };
        Ok((attached, start))
    }

    /// `client` leaves one session, if it is attached to it.
    fn detach_member(&self, found: &Arc<Mutex<Session>>, client: u64) {
        let mut s = lock(found);
        let Some(at) = s.position(client) else { return };
        let member = s.members.remove(at);
        if let Some(stream) = member.stream {
            stream.stop.set();
            s.pane.detach_tap(stream.tap);
        }
        let changes = s.lease.detach(member.who);
        tell_writers(&s, &changes);
        let remove = s.exited_at.is_some() && s.nobody_here();
        let id = s.id;
        drop(s);
        if remove {
            self.remove(&[id]);
        }
    }

    /// The socket of `client` ended in one session. A watcher leaves as by a detach. The holder of the lease is suspended
    /// instead: its stream ends and its client number no longer finds it, and the right stays with it until the sweep after
    /// the lease's timeout (or a takeover by another attachment) ends it. Nobody is told: the others keep seeing `Watching`.
    fn gone_member(&self, found: &Arc<Mutex<Session>>, client: u64) {
        let mut guard = lock(found);
        let s = &mut *guard;
        let Some(at) = s.position(client) else { return };
        let who = s.members[at].who;
        if s.lease.holder() != Some(who) {
            drop(guard);
            self.detach_member(found, client);
            return;
        }
        if let Some(stream) = s.members[at].stream.take() {
            stream.stop.set();
            s.pane.detach_tap(stream.tap);
        }
        let member = &mut s.members[at];
        member.suspended = true;
        member.att = Arc::new(Away);
        let changes = s.lease.gone(who);
        tell_writers(s, &changes);
        let remove = s.exited_at.is_some() && s.nobody_here();
        let id = s.id;
        drop(guard);
        if remove {
            self.remove(&[id]);
        }
    }

    /// The program of session `id` ended: every attachment is told, and a session nobody is attached to leaves at once.
    fn session_exited(&self, id: u32) {
        let Some(found) = self.find(id) else { return };
        let mut s = lock(&found);
        if s.exited_at.is_some() {
            return;
        }
        s.exited_at = Some(self.clock.now_ms());
        let code = s.meta.exit().flatten();
        for member in s.members.iter().filter(|m| !m.suspended) {
            match &member.stream {
                // The reader of a running stream tells its attachment itself, after the last byte it delivers.
                Some(stream) if !stream.done.load(Ordering::SeqCst) => {}
                Some(stream) => {
                    if !stream.told_exit.swap(true, Ordering::SeqCst) {
                        member.att.exited(id, code);
                    }
                }
                None => member.att.exited(id, code),
            }
        }
        let empty = s.nobody_here();
        drop(s);
        if empty {
            self.remove(&[id]);
        }
    }

    fn remove(&self, ids: &[u32]) {
        let removed: Vec<_> = {
            let mut table = lock(&self.table);
            ids.iter().filter_map(|id| table.sessions.remove(id)).collect()
        };
        if removed.is_empty() {
            return;
        }
        // Dropping the sessions gives their places back; the panes of ended sessions are gone already.
        drop(removed);
        self.counted();
    }

    /// The leases whose holder was silent for the whole time are free, and the ended sessions past their grace are removed.
    fn sweep(&self, now: u64) {
        let mut gone = Vec::new();
        for found in self.all() {
            let mut s = lock(&found);
            let changes = s.lease.sweep(now);
            if !changes.is_empty() {
                tell_writers(&s, &changes);
            }
            // A holder that was waiting for its app and was freed by the silence is gone, its token with it.
            s.release_suspended();
            if let Some(at) = s.exited_at
                && (now.saturating_sub(at) >= EXITED_GRACE_MS || s.nobody_here())
            {
                gone.push(s.id);
            }
        }
        if !gone.is_empty() {
            self.remove(&gone);
        }
    }

    /// How long the housekeeping thread may sleep: until the earliest deadline of a lease or of a grace.
    fn next_wait(&self, now: u64) -> Duration {
        let mut earliest: Option<u64> = None;
        for found in self.all() {
            let s = lock(&found);
            let deadlines = [s.lease.deadline(), s.exited_at.map(|at| at.saturating_add(EXITED_GRACE_MS))];
            for deadline in deadlines.into_iter().flatten() {
                earliest = Some(earliest.map_or(deadline, |e| e.min(deadline)));
            }
        }
        match earliest {
            None => LONGEST_SLEEP,
            Some(deadline) => Duration::from_millis(deadline.saturating_sub(now)).clamp(SHORTEST_SLEEP, LONGEST_SLEEP),
        }
    }
}

/// What the reader of a new stream owns.
struct StreamStart {
    snapshot: Vec<u8>,
    rx: TapReceiver,
    tap: TapId,
    pane: PaneHandle,
    meta: Arc<Meta>,
    stop: Arc<Halt>,
    done: Arc<AtomicBool>,
    told_exit: Arc<AtomicBool>,
}

impl StreamStart {
    /// Starts the reader thread: the snapshot in chunks, then every byte the tap delivers.
    fn run(self, att: Arc<dyn Attachment>, session: u32) {
        let (pane, tap, meta) = (self.pane.clone(), self.tap, self.meta.clone());
        let (stop, done, told_exit) = (self.stop.clone(), self.done.clone(), self.told_exit.clone());
        let told = att.clone();
        let spawned = std::thread::Builder::new().name(format!("hw-stream-{session}")).spawn(move || self.read(&*att, session));
        if spawned.is_err() {
            // No thread, no stream (the worker may be at its limit of threads): the tap ends, and the attachment is told to
            // attach again, as when a push could not be taken. The stream is done, so the end of the program reaches the
            // attachment from the host; one that has ended already is told here.
            pane.detach_tap(tap);
            stop.unless(|| told.resync(session));
            done.store(true, Ordering::SeqCst);
            if let Some(exit) = meta.exit() {
                stop.unless(|| {
                    if !told_exit.swap(true, Ordering::SeqCst) {
                        told.exited(session, exit);
                    }
                });
            }
        }
    }

    /// Every push to the attachment, and every word about the stream, happens inside [`Halt::unless`]: a stream that was ended
    /// on purpose (a reattach, a detach) says nothing more, not even a `resync` that would undo the new attach.
    fn read(self, att: &dyn Attachment, session: u32) {
        let lost = |start: &StreamStart| {
            start.pane.detach_tap(start.tap);
            start.stop.unless(|| att.resync(session));
        };
        let mut seq: u32 = 0;
        let mut healthy = true;
        for chunk in self.snapshot.chunks(CHUNK_BYTES) {
            match self.stop.unless(|| att.snapshot_chunk(session, seq, chunk)) {
                None => {
                    self.finish(att, session);
                    return;
                }
                Some(true) => seq = seq.wrapping_add(1),
                Some(false) => {
                    lost(&self);
                    healthy = false;
                    break;
                }
            }
        }
        loop {
            // A snapshot that could not be sent ends the stream before it starts; so does a stream ended on purpose.
            if !healthy || self.stop.is_set() {
                break;
            }
            match self.rx.recv(Duration::from_millis(250)) {
                Some(TapMsg::Bytes(bytes)) => match self.stop.unless(|| att.live(session, seq, &bytes)) {
                    None => break,
                    Some(true) => seq = seq.wrapping_add(1),
                    Some(false) => {
                        lost(&self);
                        break;
                    }
                },
                Some(TapMsg::End(TapEnd::Overflow)) => {
                    self.stop.unless(|| att.resync(session));
                    break;
                }
                Some(TapMsg::End(TapEnd::Closed)) => {
                    // The pane ended after the last byte it delivered, unless this stream was ended on purpose; the status of
                    // the program arrives from the pane's own thread a moment later.
                    if !self.stop.is_set() {
                        let _ = self.meta.wait_exit(EXIT_STATUS_WAIT);
                    }
                    break;
                }
                None => {}
            }
        }
        self.finish(att, session);
    }

    /// The last act of the reader: it is done, and an attachment that was not told that the program ended is told now.
    fn finish(&self, att: &dyn Attachment, session: u32) {
        self.done.store(true, Ordering::SeqCst);
        if let Some(exit) = self.meta.exit() {
            self.stop.unless(|| {
                if !self.told_exit.swap(true, Ordering::SeqCst) {
                    att.exited(session, exit);
                }
            });
        }
    }
}

/// The housekeeping thread: events of the panes and deadlines of the leases.
fn housekeeping(shared: &Shared, inbox: &Receiver<Event>) {
    loop {
        let wait = shared.next_wait(shared.clock.now_ms());
        match inbox.recv_timeout(wait) {
            Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(Event::Exited(id)) => shared.session_exited(id),
            Ok(Event::Wake) | Err(RecvTimeoutError::Timeout) => {}
        }
        shared.sweep(shared.clock.now_ms());
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicUsize;

    use super::*;

    /// A folder for one test, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str) -> Folder {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let mut random = [0u8; 6];
            getrandom::fill(&mut random).expect("random bytes");
            let random: String = random.iter().map(|b| format!("{b:02x}")).collect();
            let path = std::env::temp_dir().join(format!("hw-numbers-{tag}-{}-{n}-{random}", std::process::id()));
            fs::create_dir(&path).expect("a new folder");
            Folder(path)
        }

        fn record(&self) -> PathBuf {
            self.0.join(NUMBERS_FILE)
        }

        fn bad(&self) -> PathBuf {
            persist::bad_path(&self.record())
        }

        fn recorded(&self) -> String {
            fs::read_to_string(self.record()).expect("the record is there")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A spawner that runs a shell that waits, and counts the places it gave and the programs it was asked to start.
    struct Shells {
        places: Arc<AtomicUsize>,
        started: AtomicUsize,
    }

    struct Held(Arc<AtomicUsize>);

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Shells {
        fn new() -> Arc<Shells> {
            Arc::new(Shells { places: Arc::new(AtomicUsize::new(0)), started: AtomicUsize::new(0) })
        }

        fn places(&self) -> usize {
            self.places.load(Ordering::SeqCst)
        }

        fn started(&self) -> usize {
            self.started.load(Ordering::SeqCst)
        }
    }

    impl Spawner for Shells {
        fn spec(&self, cols: u16, rows: u16) -> PaneSpec {
            self.started.fetch_add(1, Ordering::SeqCst);
            PaneSpec::new("/bin/sh", cols, rows).args(["-c", "sleep 60"])
        }

        fn take_place(&self) -> Option<Place> {
            self.places.fetch_add(1, Ordering::SeqCst);
            Some(Box::new(Held(self.places.clone())))
        }
    }

    /// An attachment that takes everything and keeps nothing.
    struct Quiet;

    impl Attachment for Quiet {
        fn snapshot_chunk(&self, _: u32, _: u32, _: &[u8]) -> bool {
            true
        }
        fn live(&self, _: u32, _: u32, _: &[u8]) -> bool {
            true
        }
        fn writer(&self, _: u32, _: WriterState, _: u32) {}
        fn size(&self, _: u32, _: u16, _: u16) {}
        fn exited(&self, _: u32, _: Option<u32>) {}
        fn resync(&self, _: u32) {}
        fn ack(&self, _: u32, _: u32, _: bool) {}
    }

    fn quiet() -> Arc<dyn Attachment> {
        Arc::new(Quiet)
    }

    fn host_in(folder: &Folder, shells: &Arc<Shells>, log: &WorkerLog) -> SessionHost {
        SessionHost::with_numbers(
            shells.clone(),
            HostSettings::default(),
            Arc::new(MonotonicClock::new()),
            SessionNumbers::in_folder(&folder.0, log),
        )
    }

    fn silent() -> WorkerLog {
        WorkerLog::new(Some(Arc::new(Mutex::new(Vec::new()))))
    }

    #[test]
    fn a_missing_session_number_record_starts_at_one_and_a_second_host_on_the_same_folder_goes_on() {
        let folder = Folder::new("absent");
        let shells = Shells::new();
        let host = host_in(&folder, &shells, &silent());
        assert_eq!(host.create(1, quiet(), 80, 24), Ok(1), "the first number of a person");
        assert_eq!(folder.recorded(), r#"{"version":1,"next":2}"#, "recorded before it was handed out");
        assert_eq!(host.create(1, quiet(), 80, 24), Ok(2));
        drop(host);

        // The worker ended by its idle limit and started again on the same home.
        let again = host_in(&folder, &shells, &silent());
        assert_eq!(again.create(1, quiet(), 80, 24), Ok(3), "the numbers go on, never from 1");
        assert_eq!(folder.recorded(), r#"{"version":1,"next":4}"#);
    }

    #[test]
    fn a_damaged_session_number_record_is_put_aside_and_the_numbers_go_on_from_two_to_the_thirty_first() {
        let secret = "hw-content-7f3a";
        let damaged: Vec<(&str, Box<dyn Fn(&Path)>)> = vec![
            ("not json", Box::new(move |p: &Path| fs::write(p, format!("{secret} not json")).expect("write"))),
            ("another version", Box::new(|p: &Path| fs::write(p, r#"{"version":2,"next":5}"#).expect("write"))),
            ("an unknown member", Box::new(|p: &Path| fs::write(p, r#"{"version":1,"next":5,"x":1}"#).expect("write"))),
            ("next 0", Box::new(|p: &Path| fs::write(p, r#"{"version":1,"next":0}"#).expect("write"))),
            ("next beyond u32", Box::new(|p: &Path| fs::write(p, r#"{"version":1,"next":4294967296}"#).expect("write"))),
            (
                "more than 256 bytes",
                Box::new(|p: &Path| fs::write(p, format!(r#"{{"version":1,"next":5}}{}"#, " ".repeat(240))).expect("write")),
            ),
            ("1 MiB", Box::new(|p: &Path| fs::write(p, vec![b'1'; 1024 * 1024]).expect("write"))),
            ("a directory", Box::new(|p: &Path| fs::create_dir(p).expect("a directory"))),
            ("a link", Box::new(|p: &Path| {
                let target = p.with_file_name("elsewhere.json");
                fs::write(&target, r#"{"version":1,"next":5}"#).expect("write");
                symlink(&target, p).expect("a link");
            })),
        ];
        for (what, make) in damaged {
            let folder = Folder::new("damaged");
            make(&folder.record());
            let lines = Arc::new(Mutex::new(Vec::new()));
            let log = WorkerLog::new(Some(lines.clone()));
            let numbers = SessionNumbers::in_folder(&folder.0, &log);
            assert_eq!(numbers.next(), NUMBERS_AFTER_DAMAGE, "{what}: the numbers go on from 2^31");
            assert_eq!(NUMBERS_AFTER_DAMAGE, 2_147_483_648);
            assert!(fs::symlink_metadata(folder.bad()).is_ok(), "{what}: the damaged record is put aside, not deleted");
            assert_eq!(folder.recorded(), r#"{"version":1,"next":2147483648}"#, "{what}: the start is recorded at once");
            let lines = lines.lock().unwrap_or_else(PoisonError::into_inner).clone();
            assert_eq!(lines.len(), 1, "{what}: one line: {lines:?}");
            let line = &lines[0];
            assert!(line.contains(NUMBERS_DAMAGED_EVENT), "{what}: {line}");
            assert!(!line.contains(secret) && !line.contains("elsewhere"), "{what}: nothing of the content: {line}");
            assert!(!line.contains(&*folder.0.to_string_lossy()), "{what}: no path but the file name: {line}");
            // The record is now whole: a second host reads it and goes on.
            let shells = Shells::new();
            let host = host_in(&folder, &shells, &silent());
            assert_eq!(host.create(1, quiet(), 80, 24), Ok(NUMBERS_AFTER_DAMAGE), "{what}");
        }
    }

    #[test]
    fn an_unwritable_session_number_record_refuses_the_session_and_hands_out_no_number() {
        let folder = Folder::new("unwritable");
        let shells = Shells::new();
        let host = host_in(&folder, &shells, &silent());
        assert_eq!(host.create(1, quiet(), 80, 24), Ok(1));
        assert_eq!((host.len(), shells.places(), shells.started()), (1, 1, 1));

        // A link that leads nowhere in place of the folder: nobody can write there, not even root (the container test run),
        // whom a read-only folder does not stop.
        let aside = folder.0.with_extension("aside");
        fs::rename(&folder.0, &aside).expect("the folder aside");
        symlink(folder.0.with_extension("nowhere"), &folder.0).expect("a link to nothing");
        let refused = host.create(1, quiet(), 80, 24);
        fs::remove_file(&folder.0).expect("the link away");
        fs::rename(&aside, &folder.0).expect("the folder back");
        assert_eq!(refused, Err(SesError::Refused));
        assert_eq!(refused.map_err(SesError::word), Err("refused"), "the fixed word");
        assert_eq!(host.len(), 1, "no session was added");
        assert_eq!(shells.places(), 1, "the place it took is given back");
        assert_eq!(shells.started(), 1, "no program was started");
        assert_eq!(folder.recorded(), r#"{"version":1,"next":2}"#, "the record is as it was");

        assert_eq!(host.create(1, quiet(), 80, 24), Ok(2), "the number that was never handed out");
        assert_eq!(folder.recorded(), r#"{"version":1,"next":3}"#);
    }

    #[test]
    fn a_session_number_record_at_the_top_of_the_range_refuses_with_too_many_and_stays_as_it_was() {
        let folder = Folder::new("top");
        let top = format!(r#"{{"version":1,"next":{}}}"#, u32::MAX);
        fs::write(folder.record(), &top).expect("write");
        let shells = Shells::new();
        let host = host_in(&folder, &shells, &silent());
        assert_eq!(host.create(1, quiet(), 80, 24), Err(SesError::TooMany));
        assert_eq!((host.len(), shells.places(), shells.started()), (0, 0, 0), "nothing taken, nothing started");
        assert_eq!(folder.recorded(), top, "the record is as it was");
        assert!(fs::symlink_metadata(folder.bad()).is_err(), "a record at the top is not damaged");
    }

    #[test]
    fn session_numbers_in_memory_start_at_one_for_every_host_a_test_builds() {
        let numbers = SessionNumbers::memory();
        assert_eq!((numbers.take(), numbers.take(), numbers.next()), (Ok(1), Ok(2), 3));
        let shells = Shells::new();
        let host = SessionHost::start(shells.clone(), HostSettings::default(), Arc::new(MonotonicClock::new()));
        assert_eq!(host.create(1, quiet(), 80, 24), Ok(1));
        assert_eq!(host.create(1, quiet(), 80, 24), Ok(2));
    }
}
