// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The shell of a pane on the pooled connection of a saved profile, against the shared in-process SSH server: one login
//! for a pane, a file listing and a command; closing a pane; two panes; reconnect; a refused login; a changed host key;
//! a server that limits its channels; and a pane that cannot keep up with a flood.
//!
//! Every wait is bounded. No test needs Zig except the one pane-level test behind the `ghostty` feature.

mod common;

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use common::ssh_server::{self, Options, Out, Server};
use holzwave_core::conn::{ConnState, Link};
use holzwave_core::connections::{Connections, KNOWN_HOSTS_FILE, SecretChange};
use holzwave_core::files::{FileSource, SftpSource};
use holzwave_core::pane::PaneSpec;
use holzwave_core::pool::Connection;
use holzwave_core::profiles::{Auth, Profile};
use holzwave_core::secrets::MemoryStore;
use holzwave_core::ssh::{ExecCancel, ExecLimits, HIGH_WATER, MAX_BACKLOG, STALL_LIMIT, SshExec, SshLink, learn_host_key};

/// A scratch directory that is removed when the test ends, also when it fails.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A server with an SFTP root of two files and a saved profile `talos` that points at it (password `pw` unless a test
/// says otherwise), one reconnect delay of one second and three attempts.
struct World {
    dir: Scratch,
    root: PathBuf,
    server: Server,
    connections: Connections,
}

impl World {
    /// `tune` shapes the server; `learn` puts the server's host key into the known hosts file, as a pane would have.
    fn new(tag: &str, tune: impl FnOnce(Options) -> Options, learn: bool, password: &str) -> Self {
        let dir = Scratch(common::scratch_dir(tag));
        let root = dir.0.join("root");
        std::fs::create_dir(&root).unwrap();
        // The server speaks canonical paths (on a Mac the temporary folder is behind a link).
        let root = root.canonicalize().unwrap();
        std::fs::write(root.join("a.txt"), "alpha").unwrap();
        std::fs::write(root.join("b.txt"), "beta").unwrap();
        let server = ssh_server::start(tune(Options::password().sftp(root.clone())));
        if learn {
            server.trust(&dir.0.join(KNOWN_HOSTS_FILE));
        } else {
            std::fs::write(dir.0.join(KNOWN_HOSTS_FILE), "").unwrap();
        }
        let (connections, _) = Connections::load(&dir.0, Arc::new(MemoryStore::default()), None, &[1, 2, 3]);
        let profile = Profile {
            port: server.addr.port(),
            user: "holz".into(),
            auth: Auth::Password,
            reconnect_attempts: 3,
            reconnect_delay_secs: 1,
            ..Profile::new("talos", "Talos", "127.0.0.1")
        };
        connections.save(profile, SecretChange::Set { value: password.into() }).unwrap();
        World { dir, root, server, connections }
    }

    fn plain(tag: &str) -> Self {
        Self::new(tag, |o| o, true, "pw")
    }

    fn connection(&self) -> Arc<Connection> {
        self.connections.session("talos").unwrap()
    }

    fn root(&self) -> &str {
        self.root.to_str().unwrap()
    }

    fn known(&self) -> PathBuf {
        self.dir.0.join(KNOWN_HOSTS_FILE)
    }

    fn files(&self) -> SftpSource {
        SftpSource::on(self.connection())
    }

    fn exec(&self) -> SshExec {
        SshExec::on(self.connection()).unwrap()
    }

    fn pane(&self) -> Pane {
        Pane::new(SshLink::attach(self.connection(), 80, 24).unwrap())
    }

    fn count(&self, counter: impl Fn(&ssh_server::Seen) -> &AtomicUsize) -> usize {
        counter(&self.server.seen).load(Ordering::SeqCst)
    }

    fn logins(&self) -> usize {
        self.count(|s| &s.logins)
    }
}

/// A pane's link with its output read by a helper thread and its input at hand.
struct Pane {
    link: SshLink,
    out: Out,
    input: Box<dyn Write + Send>,
}

impl Pane {
    fn new(mut link: SshLink) -> Self {
        let out = Out::new(link.take_reader().unwrap());
        let input = link.take_writer().unwrap();
        Pane { link, out, input }
    }

    fn type_in(&mut self, text: &str) {
        self.input.write_all(text.as_bytes()).unwrap();
    }

    fn close(self) -> u32 {
        Box::new(self.link).close().unwrap()
    }
}

fn run(exec: &SshExec, command: &str) -> String {
    let result = exec.exec(command, &ExecLimits::default(), &ExecCancel::new()).unwrap();
    assert_eq!(result.status, Some(0), "{command}");
    String::from_utf8_lossy(&result.stdout).trim().to_owned()
}

fn names(files: &SftpSource, root: &str) -> Vec<String> {
    files.list(root).unwrap().entries.into_iter().map(|e| e.name).collect()
}

fn wait_until(what: &str, secs: u64, condition: impl FnMut() -> bool) {
    assert!(common::wait_until(Duration::from_secs(secs), condition), "no {what} within {secs} s");
}

/// How long the files and commands of a login may take while a pane of the same login is paused.
const AT_ONCE: Duration = Duration::from_secs(5);

/// What `ask` returns, which must be there within [`AT_ONCE`].
fn at_once<T: Send + 'static>(what: &str, ask: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(ask());
    });
    rx.recv_timeout(AT_ONCE).unwrap_or_else(|e| panic!("{what} was not answered within {AT_ONCE:?}: {e}"))
}

/// Ask for a listing and a command `rounds` times in turn behind a paused pane; each is answered at once.
fn files_and_commands_go_on(files: &Arc<SftpSource>, exec: &Arc<SshExec>, root: &str, rounds: usize) {
    for round in 0..rounds {
        let (source, folder) = (files.clone(), root.to_owned());
        assert_eq!(at_once(&format!("listing {round}"), move || names(&source, &folder).len()), 2);
        let (exec, command) = (exec.clone(), format!("echo {round}"));
        let expected = format!("ran:{command}");
        assert_eq!(at_once(&format!("command {round}"), move || run(&exec, &command)), expected);
        std::thread::sleep(Duration::from_millis(100));
    }
}

// ---- the tracer -------------------------------------------------------------------------------------------------

#[test]
fn a_pane_a_listing_and_a_command_share_one_login() {
    let w = World::plain("one-login");
    let mut pane = w.pane();
    pane.out.until("welcome 0", 10);
    assert_eq!(names(&w.files(), w.root()), ["a.txt", "b.txt"]);
    assert_eq!(run(&w.exec(), "echo ok"), "ran:echo ok");

    let seen = &w.server.seen;
    assert_eq!(seen.connections.load(Ordering::SeqCst), 1, "one TCP connection");
    assert_eq!(w.logins(), 1, "one login for the pane, the files and the command");
    assert_eq!(seen.shells.load(Ordering::SeqCst), 1);
    assert_eq!(seen.ptys.load(Ordering::SeqCst), 1);
    assert_eq!(seen.sftp_sessions.load(Ordering::SeqCst), 1);
    assert_eq!(seen.commands(), ["echo ok"]);
    assert_eq!(pane.link.state(), ConnState::Connected);
    pane.close();
}

#[test]
fn closing_a_pane_leaves_the_session_to_the_others() {
    let w = World::plain("close-pane");
    let files = w.files();
    let mut pane = w.pane();
    pane.out.until("welcome 0", 10);
    assert_eq!(names(&files, w.root()).len(), 2);
    assert_eq!(pane.close(), 0, "a pane closed by the person ends with code 0");

    // The session stays: no new login and no disconnect.
    assert_eq!(names(&files, w.root()).len(), 2, "a listing after the pane closed");
    assert_eq!(run(&w.exec(), "echo after"), "ran:echo after");
    assert_eq!(w.logins(), 1, "no new login after the pane closed");
    assert_eq!(w.count(|s| &s.connections), 1);
    assert_eq!(w.count(|s| &s.disconnects), 0, "closing a pane never disconnects the session");
}

#[test]
fn two_panes_of_one_profile_share_the_connection() {
    let w = World::plain("two-panes");
    w.connections.assign(1, "talos").unwrap();
    w.connections.assign(2, "talos").unwrap();
    let (mut one, mut two) = (PaneSpec::new("sh", 80, 24), PaneSpec::new("sh", 80, 24));
    w.connections.apply(1, &mut one).unwrap();
    w.connections.apply(2, &mut two).unwrap();
    let (a, b) = (one.ssh_connection.clone().unwrap(), two.ssh_connection.clone().unwrap());
    assert!(Arc::ptr_eq(&a, &b), "every pane of one profile gets the same connection");
    assert!(Arc::ptr_eq(&a, &w.connection()));

    let mut first = Pane::new(SshLink::attach(a, 80, 24).unwrap());
    let mut second = Pane::new(SshLink::attach(b, 100, 30).unwrap());
    first.out.until("welcome 0", 10);
    second.out.until("welcome 0", 10);
    assert_eq!(w.count(|s| &s.shells), 2, "two shells");
    assert_eq!(w.logins(), 1, "one login");
    assert_eq!(w.count(|s| &s.connections), 1);
    first.type_in("one");
    first.out.until("echo:one", 10);
    second.type_in("two");
    second.out.until("echo:two", 10);
    assert!(!first.out.seen.contains("echo:two") && !second.out.seen.contains("echo:one"), "each shell has its own channel");
    // Closing one leaves the other running.
    first.close();
    second.type_in("still");
    second.out.until("echo:still", 10);
    second.close();
}

// ---- reconnect and the words of today ---------------------------------------------------------------------------

#[test]
fn a_lost_session_is_replaced_once_for_the_pane_the_files_and_the_commands() {
    let w = World::new("lost", |o| o.cut_shell_after(1000), true, "pw");
    let files = w.files();
    let exec = w.exec();
    let mut pane = w.pane();
    pane.out.until("welcome 0", 10);
    assert_eq!(names(&files, w.root()).len(), 2, "before the cut");
    assert_eq!(w.logins(), 1);

    // The server cuts the connection; the pane says so and waits its second before it tries again.
    pane.out.until("Retrying 1/3", 10);
    // The files do not wait for the pane: whoever comes first makes the new login, the other uses it.
    assert_eq!(names(&files, w.root()).len(), 2, "a listing after the cut");
    pane.out.until("welcome 1", 10);
    assert_eq!(run(&exec, "echo again"), "ran:echo again", "a command after the cut");
    assert_eq!(w.count(|s| &s.connections), 2, "exactly one new connection");
    assert_eq!(w.logins(), 2, "one login before the cut and one after it, for all three users");
    assert_eq!(pane.link.state(), ConnState::Connected);
    pane.close();
}

#[test]
fn the_typing_between_the_cut_and_the_new_shell_is_kept() {
    let w = World::new("typing", |o| o.cut_shell_after(300), true, "pw");
    let mut pane = w.pane();
    pane.out.until("welcome 0", 10);
    pane.out.until("Retrying 1/3", 10);
    // 40 KiB fit. The next 30 KiB do not fit whole, so they are left out, and so is what follows, though it would fit:
    // an Enter must not run a line with a piece missing.
    pane.type_in(&"x".repeat(40 * 1024));
    pane.type_in(&"y".repeat(30 * 1024));
    pane.type_in("z\r");
    pane.out.until("welcome 1", 10);
    // The kept input arrives in the new shell, echoed in pieces; only the output after the new greeting counts.
    let echoed = |out: &Out, greeting: &str, byte: char| {
        out.seen.split_once(greeting).map_or(0, |(_, rest)| rest.matches(byte).count())
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while echoed(&pane.out, "welcome 1", 'x') < 40 * 1024 && Instant::now() < deadline {
        pane.out.quiet(Duration::from_millis(100), Duration::from_secs(1));
    }
    pane.out.quiet(Duration::from_millis(500), Duration::from_secs(5));
    assert_eq!(echoed(&pane.out, "welcome 1", 'x'), 40 * 1024, "the write that fitted arrives whole");
    assert_eq!(echoed(&pane.out, "welcome 1", 'y'), 0, "a write that does not fit is left out whole");
    assert_eq!(echoed(&pane.out, "welcome 1", 'z'), 0, "nothing is kept after a gap");
    let not_kept = |out: &Out| out.seen.matches("Not everything you typed was kept.").count();
    assert_eq!(not_kept(&pane.out), 1, "the pane says so, once");
    pane.type_in("later");
    pane.out.until("echo:later", 10);

    // The next outage starts empty, keeps again and has nothing to say.
    w.server.cut();
    let deadline = Instant::now() + Duration::from_secs(10);
    while pane.out.seen.matches("Retrying 1/3").count() < 2 && Instant::now() < deadline {
        pane.out.quiet(Duration::from_millis(100), Duration::from_secs(1));
    }
    pane.type_in(&"q".repeat(40 * 1024));
    pane.out.until("welcome 2", 10);
    let deadline = Instant::now() + Duration::from_secs(10);
    while echoed(&pane.out, "welcome 2", 'q') < 40 * 1024 && Instant::now() < deadline {
        pane.out.quiet(Duration::from_millis(100), Duration::from_secs(1));
    }
    assert_eq!(echoed(&pane.out, "welcome 2", 'q'), 40 * 1024, "the next outage keeps again");
    assert_eq!(not_kept(&pane.out), 1, "everything was kept, so nothing is said");
    pane.close();
}

#[test]
fn a_refused_login_keeps_the_pane_open_and_enter_tries_again_without_the_cooldown() {
    let w = World::new("refused", |o| o, true, "wrong");
    let mut pane = w.pane();
    pane.out.until("refused the login. Press Enter to try again.", 10);
    assert!(pane.out.seen.contains("Connection to 127.0.0.1 failed: holz@127.0.0.1 refused the login."), "{:?}", pane.out.seen);
    assert_eq!(pane.link.state(), ConnState::Failed);
    assert_eq!(pane.link.try_wait().unwrap(), None, "the pane is not ended: the reason stays on the screen");
    assert_eq!(w.count(|s| &s.refused_logins), 1);

    // A command runner in the same second is answered from the cooldown, without a login.
    let why = w.exec().exec("echo no", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
    assert!(why.contains("refused the login"), "{why}");
    assert_eq!(w.count(|s| &s.refused_logins), 1, "a background open waits after a refused login");

    // A person's Enter is never held back by it.
    pane.type_in("\r");
    wait_until("a second attempt at once", 5, || w.count(|s| &s.refused_logins) == 2);
    // The first refusal already printed this line, so wait for the second one: closing while the second attempt is still under
    // way ends the pane with 0, not with the failure's 255 (a race that showed on a loaded machine).
    let deadline = Instant::now() + Duration::from_secs(10);
    while pane.out.seen.matches("Press Enter to try again").count() < 2 && Instant::now() < deadline {
        pane.out.quiet(Duration::from_millis(100), Duration::from_secs(1));
    }
    assert_eq!(pane.out.seen.matches("Press Enter to try again").count(), 2, "the second refusal is shown: {:?}", pane.out.seen);
    assert_eq!(pane.link.state(), ConnState::Failed);
    assert_eq!(pane.close(), 255);
}

#[test]
fn a_changed_host_key_is_loud_on_the_pane() {
    let w = World::new("changed-key", |o| o, false, "pw");
    // The file knows another key for this very host and port.
    learn_host_key("127.0.0.1", w.server.addr.port(), ssh_server::ed25519().public_key(), &w.known()).unwrap();
    let mut pane = w.pane();
    pane.out.until("CHANGED", 10);
    pane.out.until("Press Enter to try again", 10);
    assert!(pane.out.seen.contains("Connection to 127.0.0.1 failed:"), "{:?}", pane.out.seen);
    assert_eq!(pane.link.state(), ConnState::Failed);
    assert_eq!(w.logins(), 0, "nobody logged in to a host whose key changed");
    pane.close();
}

#[test]
fn a_listing_and_a_read_take_turns_when_the_server_allows_no_third_channel() {
    // The pane takes one channel; listings and files have the one place that is left.
    let w = World::new("two-channels", |o| o.max_channels(2), true, "pw");
    let mut pane = w.pane();
    pane.out.until("welcome 0", 10);
    let files = w.files();
    for _ in 0..2 {
        assert_eq!(names(&files, w.root()), ["a.txt", "b.txt"]);
        assert_eq!(files.read(&format!("{}/a.txt", w.root()), 64).unwrap(), b"alpha");
    }
    assert_eq!(w.logins(), 1, "one login");
    pane.close();
}

const REFUSED_CHANNEL: &str = "the server refuses another channel on this connection; it limits how many can be open at once";

#[test]
fn a_server_that_refuses_another_channel_is_told_in_words() {
    // The pane takes the one channel; a listing needs a second one.
    let w = World::new("max-channels", |o| o.max_channels(1), true, "pw");
    let mut pane = w.pane();
    pane.out.until("welcome 0", 10);
    let why = w.files().list(w.root()).unwrap_err().to_string();
    assert!(why.contains(REFUSED_CHANNEL), "{why}");
    assert!(!why.contains("ChannelOpenFailure"), "no raw protocol error: {why}");
    let why = w.exec().exec("echo no", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
    assert!(why.contains(REFUSED_CHANNEL), "{why}");
    // The pane keeps running.
    pane.type_in("hi");
    pane.out.until("echo:hi", 10);
    assert_eq!(pane.link.state(), ConnState::Connected);
    pane.close();

    // The other way round: a listing holds the one channel, and the pane says so on its screen and goes on retrying.
    let w = World::new("max-channels-pane", |o| o.max_channels(1), true, "pw");
    let files = w.files();
    assert_eq!(names(&files, w.root()).len(), 2);
    let mut pane = w.pane();
    pane.out.until(REFUSED_CHANNEL, 10);
    pane.out.until("Retrying 1/3", 10);
    pane.out.until("Retrying 2/3", 10);
    assert_eq!(w.count(|s| &s.shells), 0, "the shell was never opened");
    assert_eq!(w.logins(), 1, "the retries use the one login");
    pane.close();
}

// ---- the backlog ------------------------------------------------------------------------------------------------

/// The bytes of a flood of `n` bytes as the server sends it, from the welcome line to the end line.
fn flood_text(n: usize) -> Vec<u8> {
    let mut text = b"welcome 0\r\n".to_vec();
    text.extend((0..n).map(|i| b'a' + (i % 26) as u8));
    text.extend_from_slice(b"flood done\r\n");
    text
}

/// Read raw output until `needle` has been seen, in a thread, and return how many bytes were read and the last of them.
/// (The `Out` helper searches the whole text on every chunk, which is too slow for 16 MiB.)
fn read_until(mut reader: Box<dyn Read + Send>, needle: &str, secs: u64) -> (usize, String) {
    let (tx, rx) = mpsc::channel();
    let wanted = needle.to_owned();
    std::thread::spawn(move || {
        let needle = wanted;
        let (mut total, mut tail) = (0usize, Vec::new());
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    total += n;
                    tail.extend_from_slice(&buf[..n]);
                    let keep = needle.len() + 2 * buf.len();
                    if tail.len() > keep {
                        tail.drain(..tail.len() - keep);
                    }
                    if String::from_utf8_lossy(&tail).contains(&needle) {
                        break;
                    }
                }
            }
        }
        let _ = tx.send((total, String::from_utf8_lossy(&tail).into_owned()));
    });
    rx.recv_timeout(Duration::from_secs(secs)).unwrap_or_else(|_| panic!("no {needle:?} within {secs} s"))
}

#[test]
fn a_pane_that_reads_normally_is_not_cut() {
    const SIZE: usize = 4 * 1024 * 1024;
    let w = World::new("flood-normal", |o| o.shell_flood(SIZE), true, "pw");
    let mut link = SshLink::attach(w.connection(), 80, 24).unwrap();
    let mut reader = link.take_reader().unwrap();
    let mut input = link.take_writer().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let mut buf = vec![0u8; 8192];
        while !all.ends_with(b"flood done\r\n") {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => all.extend_from_slice(&buf[..n]),
            }
        }
        let _ = tx.send(all);
    });
    input.write_all(b"flood\n").unwrap();
    let all = rx.recv_timeout(Duration::from_secs(60)).expect("the flood was read to its end");
    assert!(all == flood_text(SIZE), "every byte arrived, in order ({} bytes of {})", all.len(), flood_text(SIZE).len());
    assert!(!all.contains(&0x1b), "no notice: the pane was not cut");
    assert_eq!(link.state(), ConnState::Connected);
    assert_eq!(link.backlog_bytes(), 0, "everything that was read is gone from the backlog");
    Box::new(link).close().unwrap();
}

#[test]
fn the_backlog_counter_is_exact() {
    const SIZE: usize = 2 * 1024 * 1024;
    let w = World::new("flood-counter", |o| o.shell_flood(SIZE), true, "pw");
    let mut link = SshLink::attach(w.connection(), 80, 24).unwrap();
    let mut reader = link.take_reader().unwrap();
    let mut input = link.take_writer().unwrap();
    input.write_all(b"flood\n").unwrap();
    let total = flood_text(SIZE).len();
    // Nothing is read: wait until the whole flood is queued, and then the count is exactly its size.
    wait_until("the whole flood queued", 30, || link.backlog_bytes() == total);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(link.backlog_bytes(), total, "bytes queued, nothing read");

    // Read in pieces of every size: queued minus read is the count at every sample.
    let mut read = 0usize;
    let mut buf = vec![0u8; 70_000];
    for step in 0..2000usize {
        let want = 1 + (step * 7919) % buf.len();
        let n = reader.read(&mut buf[..want]).unwrap();
        read += n;
        assert_eq!(link.backlog_bytes(), total - read, "after {read} bytes read");
        if read == total {
            break;
        }
    }
    while read < total {
        read += reader.read(&mut buf).unwrap();
        assert_eq!(link.backlog_bytes(), total - read);
    }
    assert_eq!(link.backlog_bytes(), 0, "after the reader drained everything");
    Box::new(link).close().unwrap();
}

/// A pane on `w` whose reader is not read, paused by the flood of its shell.
fn paused_by_a_flood(w: &World) -> (SshLink, Box<dyn Read + Send>, Box<dyn Write + Send>) {
    let mut link = SshLink::attach(w.connection(), 80, 24).unwrap();
    let reader = link.take_reader().unwrap();
    let mut input = link.take_writer().unwrap();
    wait_until("the shell", 10, || link.backlog_bytes() > 0);
    input.write_all(b"flood\n").unwrap();
    wait_until("the pause", 20, || link.backlog_bytes() >= HIGH_WATER);
    (link, reader, input)
}

/// Read raw output in a thread until it ends with `end`, and return all of it.
fn read_all(mut reader: Box<dyn Read + Send>, end: &'static [u8], secs: u64) -> Vec<u8> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut all, mut buf) = (Vec::new(), vec![0u8; 64 * 1024]);
        while !all.ends_with(end) {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => all.extend_from_slice(&buf[..n]),
            }
        }
        let _ = tx.send(all);
    });
    rx.recv_timeout(Duration::from_secs(secs)).unwrap_or_else(|_| panic!("the output did not end within {secs} s"))
}

/// Read raw output in a thread until `len` bytes came, and return them.
fn read_exactly(mut reader: Box<dyn Read + Send>, len: usize, secs: u64) -> Vec<u8> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut all = vec![0u8; len];
        let read = reader.read_exact(&mut all);
        let _ = tx.send(read.map(|()| all));
    });
    rx.recv_timeout(Duration::from_secs(secs)).unwrap_or_else(|_| panic!("no {len} bytes within {secs} s")).unwrap()
}

#[test]
fn the_files_and_commands_go_on_while_a_pane_catches_up_and_the_flood_arrives_whole() {
    const SIZE: usize = 12 * 1024 * 1024;
    let w = World::new("flood-catch-up", |o| o.shell_flood(SIZE), true, "pw");
    let (files, exec) = (Arc::new(w.files()), Arc::new(w.exec()));
    assert_eq!(names(&files, w.root()).len(), 2);
    let (link, reader, _input) = paused_by_a_flood(&w);

    files_and_commands_go_on(&files, &exec, w.root(), 10);
    assert!(link.backlog_bytes() >= HIGH_WATER, "the pane is still paused");
    assert!(link.backlog_bytes() < MAX_BACKLOG / 2, "the server was not slowed down: {}", link.backlog_bytes());

    let all = read_all(reader, b"flood done\r\n", 60);
    assert!(all == flood_text(SIZE), "every byte arrived, in order ({} bytes of {})", all.len(), flood_text(SIZE).len());
    assert_eq!(link.state(), ConnState::Connected);
    assert_eq!(w.logins(), 1);
    Box::new(link).close().unwrap();
}

/// This one takes [`STALL_LIMIT`] to run: it is the real bound that is checked.
#[test]
fn a_pane_that_never_reads_ends_its_shell_at_the_stall_limit_and_holds_nobody() {
    let w = World::new("flood-never", |o| o.shell_flood(64 * 1024 * 1024), true, "pw");
    let (files, exec) = (Arc::new(w.files()), Arc::new(w.exec()));
    assert_eq!(names(&files, w.root()).len(), 2);
    let (mut link, reader, _input) = paused_by_a_flood(&w);

    let paused = Instant::now();
    while link.state() != ConnState::Failed {
        assert!(paused.elapsed() < STALL_LIMIT + Duration::from_secs(15), "the shell was not ended");
        files_and_commands_go_on(&files, &exec, w.root(), 1);
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(paused.elapsed() + Duration::from_secs(2) >= STALL_LIMIT, "ended early, after {:?}", paused.elapsed());
    assert_eq!(link.try_wait().unwrap(), None, "the pane stays open and waits for Enter");
    assert!(link.backlog_bytes() < MAX_BACKLOG / 2, "ended by the stall, not by the cap: {}", link.backlog_bytes());
    // The session stays up for the files.
    files_and_commands_go_on(&files, &exec, w.root(), 1);
    assert_eq!(w.logins(), 1);
    assert_eq!(w.count(|s| &s.disconnects), 0);

    // The reader resumes: the screen holds the sentence, after what was already queued.
    let sentence = "Connection to 127.0.0.1 failed: the output arrived faster than the pane could show it. Press Enter to try again.";
    let (seen, tail) = read_until(reader, sentence, 30);
    assert!(seen >= HIGH_WATER, "the reader got the whole backlog first: {seen} bytes");
    assert!(tail.contains(sentence), "the sentence is missing: {tail:?}");
    assert_eq!(link.backlog_bytes(), 0, "the reader drained the backlog");
    Box::new(link).close().unwrap();
}

/// The first request of a kind opens a channel of its own, and the answer to that open does not wait for the pane either.
#[test]
fn a_first_file_request_behind_a_paused_pane_is_answered_during_the_pause() {
    let w = World::new("flood-first", |o| o.shell_flood(64 * 1024 * 1024), true, "pw");
    let (link, _reader, _input) = paused_by_a_flood(&w);
    // Long enough for the server to send all it may behind the pause.
    std::thread::sleep(Duration::from_millis(500));
    // Nothing was asked of the files before: the listing and the request about one file open their channels now.
    let (listed, root) = (w.files(), w.root().to_owned());
    assert_eq!(at_once("the first listing", move || names(&listed, &root).len()), 2);
    let (asked, root) = (w.files(), w.root().to_owned());
    at_once("the first request about a file", move || asked.stat(&root).map(drop)).expect("a request behind a paused pane");
    assert!(link.backlog_bytes() >= HIGH_WATER, "the pane is still paused");
    assert_eq!(link.state(), ConnState::Connected);
    assert_eq!(w.logins(), 1);
}

/// `n` bytes of letters and digits that do not repeat with a packet, so a lost or swapped piece shows.
fn paste_of(n: usize) -> Vec<u8> {
    (0..n).map(|i| b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxy"[(i + i / 61) % 61]).collect()
}

/// A person who types into a pane that is paused by a flood that goes on keeps the shell, and every key arrives.
#[test]
fn typing_into_a_paused_pane_reaches_the_server_and_never_ends_the_shell() {
    let w = World::new("flood-typing", |o| o.shell_flood(64 * 1024 * 1024), true, "pw");
    let (link, _reader, mut input) = paused_by_a_flood(&w);
    let keys = paste_of(200);
    for key in &keys {
        input.write_all(std::slice::from_ref(key)).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    wait_until("the typed bytes at the server", 10, || w.server.seen.typed.lock().unwrap().len() >= keys.len());
    assert!(*w.server.seen.typed.lock().unwrap() == keys, "every key, in order");
    assert_eq!(link.state(), ConnState::Connected);
    assert!(link.backlog_bytes() < MAX_BACKLOG / 2, "typing let {} bytes through", link.backlog_bytes());
    Box::new(link).close().unwrap();
}

/// Paste 4 MiB into a pane that is paused by a flood of `flood` bytes, at a server that grants 16 KiB at a time and sends
/// everything back. Every piece that the server takes comes with a notice of its new window, and the paused pane reads none
/// of them: they must not fill the queue of its channel, because then the whole login stands still.
fn a_paste_into_a_paused_pane_arrives_whole(tag: &str, flood: usize, ended: bool) {
    const PASTE: usize = 4 * 1024 * 1024;
    let w = World::new(tag, |o| o.shell_flood(flood).window(16 * 1024).shell_sends_back(), true, "pw");
    let (files, exec) = (Arc::new(w.files()), Arc::new(w.exec()));
    assert_eq!(names(&files, w.root()).len(), 2);
    let (link, reader, mut input) = paused_by_a_flood(&w);
    if ended {
        wait_until("the end of the flood", 10, || w.count(|s| &s.floods_done) == 1);
    } else {
        // Long enough for the flood to use up its window.
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(w.count(|s| &s.floods_done), 0, "the flood goes on");
    }

    let paste = paste_of(PASTE);
    let pasted = paste.clone();
    std::thread::spawn(move || {
        for piece in pasted.chunks(4096) {
            if input.write_all(piece).is_err() {
                return;
            }
        }
    });
    let started = Instant::now();
    loop {
        files_and_commands_go_on(&files, &exec, w.root(), 1);
        let arrived = w.server.seen.typed.lock().unwrap().len();
        if arrived >= PASTE {
            break;
        }
        assert!(started.elapsed() < STALL_LIMIT, "{arrived} bytes of the paste arrived, the shell is {:?}", link.state());
    }
    assert!(*w.server.seen.typed.lock().unwrap() == paste, "every byte of the paste, in order");
    assert_eq!(link.state(), ConnState::Connected);
    assert!(link.backlog_bytes() < MAX_BACKLOG / 2, "{} bytes wait", link.backlog_bytes());

    let all = read_exactly(reader, flood_text(flood).len() + PASTE, 60);
    assert!(all[..flood_text(flood).len()] == flood_text(flood), "the flood arrived whole");
    assert!(all[flood_text(flood).len()..] == paste, "and what the server sent back after it");
    assert_eq!(link.state(), ConnState::Connected);
    assert_eq!(w.logins(), 1);
    Box::new(link).close().unwrap();
}

#[test]
fn a_paste_into_a_pane_paused_by_a_flood_that_has_ended_arrives_whole() {
    a_paste_into_a_paused_pane_arrives_whole("paste-ended", 4 * 1024 * 1024 + 64 * 1024, true);
}

#[test]
fn a_paste_into_a_pane_paused_by_a_flood_that_goes_on_arrives_whole() {
    a_paste_into_a_paused_pane_arrives_whole("paste-running", 24 * 1024 * 1024, false);
}

#[test]
fn the_pane_attach_and_the_standalone_connect_both_work() {
    // `connect` makes a connection of its own and ends its login when the pane closes; `attach` leaves the login.
    let w = World::plain("standalone");
    let mut target = w.server.target(holzwave_core::ssh::SshAuth::Password("pw".into()));
    target.known_hosts = w.known();
    let mut link = SshLink::connect(target, 80, 24).unwrap();
    let mut out = Out::new(link.take_reader().unwrap());
    out.until("welcome 0", 10);
    Box::new(link).close().unwrap();
    wait_until("the login of a standalone pane to end", 10, || w.count(|s| &s.disconnects) == 1);
    assert_eq!(w.logins(), 1);
}

// ---- the pane itself (needs the terminal engine, so Zig) --------------------------------------------------------

#[cfg(feature = "ghostty")]
mod pane {
    use super::*;
    use std::sync::Mutex;

    use holzwave_core::pane::{PaneEvent, PaneHandle};
    use holzwave_core::wire::{FrameMsg, RowMsg};

    fn row_text(row: &RowMsg) -> String {
        row.runs.iter().flat_map(|run| run.0.chars()).filter(|c| *c != '\0').collect()
    }

    #[test]
    fn a_pane_with_a_pooled_connection_shows_the_remote_shell() {
        let w = World::plain("pane-level");
        w.connections.assign(1, "talos").unwrap();
        let mut spec = PaneSpec::new("sh", 80, 24);
        w.connections.apply(1, &mut spec).unwrap();
        assert!(spec.ssh_connection.is_some() && spec.ssh.is_some());

        let frames: Arc<Mutex<Vec<FrameMsg>>> = Arc::default();
        let sink = {
            let frames = frames.clone();
            move |event: PaneEvent| {
                if let PaneEvent::Frame(frame) = event {
                    frames.lock().unwrap().push(frame);
                }
            }
        };
        let pane = PaneHandle::spawn_ghostty(1, spec, sink).expect("the pane starts");
        let shows = |text: &str| frames.lock().unwrap().iter().any(|f| f.changed.iter().any(|r| row_text(r).contains(text)));
        assert!(common::wait_until(Duration::from_secs(10), || shows("welcome 0")), "the first frame shows the remote shell");
        // The file browser of the same profile costs no second login.
        assert_eq!(names(&w.files(), w.root()).len(), 2);
        assert_eq!(w.logins(), 1);
        pane.close();
        assert!(pane.join(Duration::from_secs(5)));
        assert_eq!(w.count(|s| &s.disconnects), 0, "closing the pane leaves the login");
    }
}
