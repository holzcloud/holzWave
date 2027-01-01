// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What a pane talks to: the [`Link`] trait, one implementation per kind of connection.
//!
//! A pane does not care whether its bytes come from a shell on a pseudo terminal ([`crate::pty::Pty`]) or from a
//! shell on another machine ([`crate::ssh::SshLink`]): it reads output, writes input, tells the far side its size,
//! asks whether the far side has ended and, at the end, closes it. That is this trait. Everything else about a
//! connection (host, key, reconnect) is in the connection's own type and in its [`ConnState`].

use std::io::{Read, Write};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::Result;
use crate::remote::proto::WriterView;

/// The state of a connection as the user sees it (pane header, sidebar, status line).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConnState {
    /// A local shell, or a link that has no state of its own.
    #[default]
    Local,
    /// The first connection is being made.
    Connecting,
    /// Connected, and the shell is running.
    Connected,
    /// The connection was lost and is being made again: attempt `attempt` of `of`, the next one in `in_secs` seconds.
    Reconnecting { attempt: u32, of: u32, in_secs: u64 },
    /// The connection could not be made and the pane waits: Enter tries again.
    Failed,
    /// The connection ended and will not be made again.
    Closed,
}

/// A state shared between the thread that runs a connection and the code that shows it.
#[derive(Clone, Default)]
pub struct SharedState(Arc<State>);

#[derive(Default)]
struct State {
    now: Mutex<ConnState>,
    /// Told when what the pane shows about its connection changed; bound once by the pane.
    notify: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl std::fmt::Debug for SharedState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SharedState").field(&self.get()).finish()
    }
}

impl SharedState {
    pub fn new(state: ConnState) -> Self {
        Self(Arc::new(State { now: Mutex::new(state), notify: OnceLock::new() }))
    }

    pub fn get(&self) -> ConnState {
        self.0.now.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Set what hears of a change. Once; a second call is ignored. It is called with no lock of this state held, from the
    /// thread that made the change, and must not block. The link already runs when it is bound, so the binding calls it
    /// once itself: what changed before is not lost.
    pub fn bind(&self, notify: impl Fn() + Send + Sync + 'static) {
        if self.0.notify.set(Box::new(notify)).is_ok() {
            self.announce();
        }
    }

    /// Say that what the pane shows about its connection changed. A link calls it for what it shows besides the state.
    pub(crate) fn announce(&self) {
        if let Some(notify) = self.0.notify.get() {
            notify();
        }
    }

    pub fn set(&self, state: ConnState) {
        let changed = {
            let mut now = self.0.now.lock().unwrap_or_else(PoisonError::into_inner);
            let changed = *now != state;
            *now = state;
            changed
        };
        if changed {
            self.announce();
        }
    }
}

/// What a pane that runs on a session of a server shows besides its screen, apart from the state of its connection
/// ([`ConnState`]): who writes, the grid of the session, whether older lines exist and what the pane is busy with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteView {
    /// The session on the server.
    pub session: u32,
    /// This pane's own view of the right to write: `writing`, `watching` or `free`. `free` until the server has said.
    pub writer: WriterView,
    /// The grid of the session in cells, as the server last said it (the grid of the pane's spec until then).
    pub cols: u16,
    pub rows: u16,
    /// Whether the server holds lines older than the ones this pane has.
    pub more: bool,
    /// What the pane is busy with, in the words of the design record.
    pub state: RemoteState,
    /// How many bytes of typed input were dropped before they were sent, because this pane did not hold the right to write.
    pub dropped_input: u64,
    /// A key this pane typed was not sent, and it has not sent one since: the header says `Not sent`. Set by every typed byte
    /// the link could not send (while it attaches, reconnects, has no try left, watches or nobody writes), cleared by the next
    /// write that is sent. It is a lasting state, not a moment, and it never keeps the bytes.
    pub not_sent: bool,
}

/// The transient state of a remote pane, the part of the design record's table that is not a state of the connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RemoteState {
    /// Nothing: the pane shows the session.
    #[default]
    None,
    /// The first attach has not been answered.
    Attaching,
    /// An attach with a longer tail is on its way.
    LoadingOlder,
    /// The server asked for a fresh start, or this pane fell behind.
    Resyncing,
    /// Input this pane sent was dropped a moment ago, because the program in the session does not read its input. It lasts
    /// a few seconds after the server last said so.
    InputDropped,
}

/// What a link to a session on a server lets the rest of the program do. Every method returns at once.
pub trait RemoteControl: Send + Sync {
    /// The view now.
    fn view(&self) -> RemoteView;

    /// Take the right to write. The server tells every pane of the session; this pane's view changes when it has.
    fn takeover(&self) -> Result<()>;

    /// Ask the server for older lines (a longer tail) and keep the screen where it is. Does nothing while the server has no
    /// older lines or a request is on its way.
    fn load_older(&self) -> Result<()>;

    /// Record the size of the pane's tile in cells. It reaches the session only while this pane writes, and once when it
    /// takes over.
    fn tile(&self, cols: u16, rows: u16);
}

/// What the writer of a [`Link`] fails with when the shell a write waited for has ended: that write is gone, and the
/// pane drops what had queued up behind it, because it was for the same shell. The link goes on, and takes what is
/// written from then on.
#[derive(Debug)]
pub(crate) struct ShellEnded;

impl std::fmt::Display for ShellEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the shell this was written for has ended")
    }
}

impl std::error::Error for ShellEnded {}

/// The far side of a pane.
pub trait Link: Send {
    /// The read end, taken once to move it to the pane's reader thread. `None` after that.
    fn take_reader(&mut self) -> Option<Box<dyn Read + Send>>;

    /// The write end, taken once to move it to the pane's writer thread. `None` after that.
    fn take_writer(&mut self) -> Option<Box<dyn Write + Send>>;

    /// The operating system's id of the local process, if there is one. A remote link has none.
    fn process_id(&self) -> Option<u32>;

    /// Tell the far side the size of the grid in cells and, if known, in pixels.
    fn resize_px(&self, cols: u16, rows: u16, px_w: u32, px_h: u32) -> Result<()>;

    /// The exit code if the far side has ended, `None` while it runs. Does not block.
    fn try_wait(&mut self) -> Result<Option<u32>>;

    /// End the far side and release everything. Returns the exit code. May block for a short time.
    fn close(self: Box<Self>) -> Result<u32>;

    /// The state of the connection, for display.
    fn state(&self) -> ConnState {
        ConnState::Local
    }

    /// A call that sleeps until the far side's process has ended and answers whether it did, for a link whose output
    /// does not end then. `None` for every other link.
    fn exit_waiter(&self) -> Option<Box<dyn FnOnce() -> bool + Send>> {
        None
    }

    /// A handle on the state that outlives the link. `None` for a link that has no state of its own.
    fn shared_state(&self) -> Option<SharedState> {
        None
    }

    /// The control surface of a link to a session on a server. `None` for every other link.
    fn remote_control(&self) -> Option<Arc<dyn RemoteControl>> {
        None
    }
}

impl Link for crate::pty::Pty {
    fn exit_waiter(&self) -> Option<Box<dyn FnOnce() -> bool + Send>> {
        crate::pty::Pty::exit_waiter(self)
    }

    fn take_reader(&mut self) -> Option<Box<dyn Read + Send>> {
        crate::pty::Pty::take_reader(self)
    }

    fn take_writer(&mut self) -> Option<Box<dyn Write + Send>> {
        crate::pty::Pty::take_writer(self)
    }

    fn process_id(&self) -> Option<u32> {
        crate::pty::Pty::process_id(self)
    }

    fn resize_px(&self, cols: u16, rows: u16, px_w: u32, px_h: u32) -> Result<()> {
        crate::pty::Pty::resize_px(self, cols, rows, px_w, px_h)
    }

    fn try_wait(&mut self) -> Result<Option<u32>> {
        crate::pty::Pty::try_wait(self)
    }

    fn close(self: Box<Self>) -> Result<u32> {
        crate::pty::Pty::close(*self)
    }
}

/// A link with nothing behind it: a pane whose content the page draws itself (a file browser, a preview). Its output
/// never has a byte and ends only when the pane is closed; what is written to it is dropped.
pub struct NullLink {
    /// Held so the reader blocks; dropping it (on close) ends the reader.
    end: Option<std::sync::mpsc::Sender<()>>,
    reader: Option<Box<dyn Read + Send>>,
}

struct Silence(std::sync::mpsc::Receiver<()>);

impl Read for Silence {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        // Blocks until the sender is dropped, which is the end of the output.
        let _ = self.0.recv();
        Ok(0)
    }
}

struct Void;

impl Write for Void {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl NullLink {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { end: Some(tx), reader: Some(Box::new(Silence(rx))) }
    }
}

impl Default for NullLink {
    fn default() -> Self {
        Self::new()
    }
}

impl Link for NullLink {
    fn take_reader(&mut self) -> Option<Box<dyn Read + Send>> {
        self.reader.take()
    }

    fn take_writer(&mut self) -> Option<Box<dyn Write + Send>> {
        Some(Box::new(Void))
    }

    fn process_id(&self) -> Option<u32> {
        None
    }

    fn resize_px(&self, _cols: u16, _rows: u16, _px_w: u32, _px_h: u32) -> Result<()> {
        Ok(())
    }

    fn try_wait(&mut self) -> Result<Option<u32>> {
        Ok(None)
    }

    fn close(mut self: Box<Self>) -> Result<u32> {
        self.end.take();
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_null_link_is_silent_until_it_is_closed_and_then_its_output_ends() {
        let mut link = Box::new(NullLink::new());
        let mut reader = link.take_reader().unwrap();
        let mut writer = link.take_writer().unwrap();
        assert_eq!(writer.write(b"dropped").unwrap(), 7);
        assert_eq!(link.try_wait().unwrap(), None);
        let handle = std::thread::spawn(move || {
            let mut buf = [0u8; 8];
            reader.read(&mut buf).unwrap()
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!handle.is_finished(), "the reader waits while the link is open");
        assert_eq!(link.close().unwrap(), 0);
        assert_eq!(handle.join().unwrap(), 0, "closing ends the output");
    }

    #[test]
    fn the_shared_state_is_seen_by_every_clone() {
        let a = SharedState::new(ConnState::Connecting);
        let b = a.clone();
        b.set(ConnState::Reconnecting { attempt: 2, of: 5, in_secs: 3 });
        assert_eq!(a.get(), ConnState::Reconnecting { attempt: 2, of: 5, in_secs: 3 });
    }

    #[test]
    fn a_different_state_is_announced_once_with_no_lock_held_and_the_same_state_not() {
        let state = SharedState::new(ConnState::Connecting);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (seen, counted) = (state.clone(), calls.clone());
        state.bind(move || {
            // Asks for the state, as the pane does: a lock held by the caller would deadlock here.
            let _ = seen.get();
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        // The binding itself is heard (the next test); what is counted here are the changes after it.
        let count = || calls.load(std::sync::atomic::Ordering::SeqCst) - 1;
        state.clone().set(ConnState::Connecting);
        assert_eq!(count(), 0);
        state.set(ConnState::Connected);
        state.set(ConnState::Connected);
        assert_eq!(count(), 1);
        state.set(ConnState::Reconnecting { attempt: 1, of: 5, in_secs: 3 });
        state.set(ConnState::Reconnecting { attempt: 2, of: 5, in_secs: 3 });
        assert_eq!(count(), 3);
    }

    #[test]
    fn a_change_made_before_anyone_listened_is_heard_by_the_binding() {
        let state = SharedState::new(ConnState::Connecting);
        // The link runs before the pane binds: a failure as quick as this one must not stay unseen.
        state.set(ConnState::Closed);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for _ in 0..2 {
            let counted = calls.clone();
            state.bind(move || {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            });
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "once, by the first binding only");
    }
}
