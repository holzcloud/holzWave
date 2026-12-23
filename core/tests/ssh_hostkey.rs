// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The first contact with a host: an unknown key is shown to the person and remembered only after a yes, against the
//! in-process SSH server of `common::ssh_server`.
//!
//! Every case starts from saved connections and a scripted person, the way the program does it, so the question carries
//! the id of the connection that was saved and never anything the server says.
//!
//! The person's own `~/.ssh/known_hosts` is a file in a home folder of the test's own: no test reads the real one.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use common::ssh_server::{self, Options, Out, Server};
use holzwave_core::connections::{Connections, KNOWN_HOSTS_FILE, SecretChange};
use holzwave_core::conn::{ConnState, Link};
use holzwave_core::pool::{Connection, Open, OpenError, SessionPool};
use holzwave_core::profiles::{Auth, Profile};
use holzwave_core::secrets::MemoryStore;
use holzwave_core::ssh::{
    ExecCancel, ExecLimits, HostKeyAnswer, HostKeyRound, PromptAnswer, PromptRound, Prompter, SshExec, SshLink, learn_host_key,
};
use hmac::{Hmac, KeyInit, Mac};
use russh::keys::ssh_key::known_hosts::HostPatterns;
use russh::keys::{Algorithm, EcdsaCurve, HashAlg, PrivateKey, PublicKey};
use sha1::Sha1;

const NOT_TRUSTED: &str = "The host key was not trusted, so no connection was made.";
/// What a key that cannot be written says, up to the system's reason.
const NOT_SAVED: &str = "its host key could not be saved, so no connection was made: ";

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        Scratch(common::scratch_dir(tag))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Decide = dyn Fn(&HostKeyRound) -> HostKeyAnswer + Send + Sync;

/// The person: records every question and decides as the test says.
struct Person {
    rounds: Mutex<Vec<HostKeyRound>>,
    decide: Box<Decide>,
}

impl Person {
    fn new(decide: impl Fn(&HostKeyRound) -> HostKeyAnswer + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { rounds: Mutex::new(Vec::new()), decide: Box::new(decide) })
    }

    fn says(answer: HostKeyAnswer) -> Arc<Self> {
        Self::new(move |_| answer)
    }

    fn rounds(&self) -> Vec<HostKeyRound> {
        self.rounds.lock().unwrap().clone()
    }
}

impl Prompter for Person {
    fn ask(&self, _round: PromptRound) -> PromptAnswer {
        PromptAnswer::Cancelled
    }

    fn confirm_host_key(&self, round: HostKeyRound) -> HostKeyAnswer {
        self.rounds.lock().unwrap().push(round.clone());
        (self.decide)(&round)
    }
}

/// Saved connections in a folder of their own, asking `person`.
struct World {
    dir: Scratch,
    connections: Connections,
}

impl World {
    fn new(tag: &str, person: Arc<Person>) -> Self {
        let dir = Scratch::new(tag);
        let home = dir.0.join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let (connections, _) = Connections::load(&dir.0, Arc::new(MemoryStore::default()), Some(home), &[]);
        connections.set_prompter(person);
        World { dir, connections }
    }

    /// The person's own file in their `~/.ssh`.
    fn theirs(&self) -> PathBuf {
        self.dir.0.join("home/.ssh/known_hosts")
    }

    fn save(&self, id: &str, server: &Server, jump: Option<&str>) {
        let profile = Profile {
            port: server.addr.port(),
            user: "holz".into(),
            auth: Auth::Password,
            jump: jump.map(str::to_owned),
            ..Profile::new(id, id, "127.0.0.1")
        };
        self.connections.save(profile, SecretChange::Set { value: "pw".into() }).unwrap();
    }

    fn connection(&self, id: &str) -> Arc<Connection> {
        self.connections.session(id).unwrap()
    }

    fn known(&self) -> PathBuf {
        self.dir.0.join(KNOWN_HOSTS_FILE)
    }
}

fn pollster<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
}

/// A person's own open.
fn open(conn: &Arc<Connection>) -> Result<(), OpenError> {
    pollster(conn.session(Open::Interactive)).map(drop)
}

/// A background open.
fn open_pinned(conn: &Arc<Connection>) -> Result<(), OpenError> {
    pollster(conn.session(Open::Pinned)).map(drop)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn logins(server: &Server) -> usize {
    server.seen.logins.load(Ordering::SeqCst)
}

fn fingerprint(server: &Server) -> String {
    server.host_key.fingerprint(HashAlg::Sha256).to_string()
}

#[test]
fn an_unknown_key_is_asked_about_and_a_yes_learns_it_and_connects() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-yes", person.clone());
    world.save("talos", &server, None);
    std::fs::write(world.known(), "").unwrap();

    open(&world.connection("talos")).unwrap();

    let rounds = person.rounds();
    assert_eq!(rounds.len(), 1, "one question");
    assert_eq!(
        rounds[0],
        HostKeyRound {
            connection: "talos".into(),
            host: "127.0.0.1".into(),
            port: server.addr.port(),
            key_type: "ssh-ed25519".into(),
            fingerprint: fingerprint(&server),
            known_types: vec![],
        }
    );
    assert!(rounds[0].fingerprint.starts_with("SHA256:"));
    assert!(read(&world.known()).contains(&format!("[127.0.0.1]:{} ssh-ed25519 ", server.addr.port())), "learned");
    assert_eq!(logins(&server), 1);

    // The next login, on a new connection, finds the key and asks nothing.
    world.save("talos", &server, None);
    open(&world.connection("talos")).unwrap();
    assert_eq!(person.rounds().len(), 1);
}

#[test]
fn the_first_yes_makes_the_known_hosts_file() {
    let server = ssh_server::start(Options::password());
    let world = World::new("hostkey-fresh", Person::says(HostKeyAnswer::Trust));
    world.save("talos", &server, None);
    assert!(!world.known().exists());
    open(&world.connection("talos")).unwrap();
    assert!(read(&world.known()).contains("ssh-ed25519"));
}

#[test]
fn a_no_refuses_with_the_sentence_and_learns_nothing() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Refuse);
    let world = World::new("hostkey-no", person.clone());
    world.save("talos", &server, None);
    std::fs::write(world.known(), "").unwrap();

    let conn = world.connection("talos");
    let error = open(&conn).unwrap_err();
    assert!(error.fatal, "{error:?}");
    assert_eq!(error.why, NOT_TRUSTED);
    assert_eq!(read(&world.known()), "");
    assert_eq!(logins(&server), 0);
    assert_eq!(person.rounds().len(), 1);

    // A background use straight after says what it always says about an unknown key, not what the person answered.
    let background = open_pinned(&conn).unwrap_err();
    assert!(background.why.contains("is not known"), "{background}");
    assert_eq!(person.rounds().len(), 1, "a background use never asks");
}

#[test]
fn the_pane_says_the_sentence_and_enter_asks_again() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Refuse);
    let world = World::new("hostkey-pane", person.clone());
    world.save("talos", &server, None);

    let mut link = SshLink::attach(world.connection("talos"), 80, 24).unwrap();
    let mut out = Out::new(link.take_reader().unwrap());
    out.until("Press Enter to try again.", 10);
    assert!(out.seen.contains(&format!("{NOT_TRUSTED} Press Enter to try again.")), "{:?}", out.seen);
    assert!(!out.seen.contains("failed:"), "the sentence stands on its own: {:?}", out.seen);
    assert_eq!(link.state(), ConnState::Failed);

    let mut writer = link.take_writer().unwrap();
    writer.write_all(b"\r").unwrap();
    assert!(common::wait_until(Duration::from_secs(10), || person.rounds().len() == 2), "Enter asks again");
    Box::new(link).close().unwrap();
}

#[test]
fn no_answer_in_time_is_a_no() {
    let server = ssh_server::start(Options::password());
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    // The person says yes, but only long after the time ran out.
    let person = Person::new(move |_| {
        let _ = held.lock().unwrap().recv_timeout(Duration::from_secs(10));
        HostKeyAnswer::Trust
    });
    let world = World::new("hostkey-silent", person.clone());
    world.save("talos", &server, None);

    let conn = world.connection("talos");
    conn.set_prompt_wait(Duration::from_millis(200));
    let error = open(&conn).unwrap_err();
    assert_eq!(error.why, NOT_TRUSTED);
    let _ = release.send(());
    thread::sleep(Duration::from_millis(200));
    assert_eq!(read(&world.known()), "", "a late yes learns nothing");
    assert_eq!(logins(&server), 0);
}

#[test]
fn the_time_a_person_takes_does_not_count_against_the_login() {
    let server = ssh_server::start(Options::password());
    let person = Person::new(|_| {
        thread::sleep(Duration::from_millis(900));
        HostKeyAnswer::Trust
    });
    let world = World::new("hostkey-slow", person);
    world.save("talos", &server, None);
    let conn = world.connection("talos");
    conn.set_login_bound(Duration::from_millis(500));
    open(&conn).unwrap();
}

#[test]
fn a_command_runner_never_asks() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-runner", person.clone());
    world.save("talos", &server, None);
    std::fs::write(world.known(), "").unwrap();

    let exec = SshExec::on(world.connection("talos")).unwrap();
    let error = exec.exec("echo hi", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
    assert!(error.contains("is not known"), "{error}");
    assert!(person.rounds().is_empty());
    assert_eq!(read(&world.known()), "");
    assert_eq!(logins(&server), 0);
}

#[test]
fn a_background_use_does_not_wait_behind_the_question() {
    let server = ssh_server::start(Options::password());
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let person = Person::new(move |_| {
        let _ = held.lock().unwrap().recv_timeout(Duration::from_secs(30));
        HostKeyAnswer::Trust
    });
    let world = World::new("hostkey-behind", person.clone());
    world.save("talos", &server, None);
    let conn = world.connection("talos");
    let mine = conn.clone();
    let asking = thread::spawn(move || open(&mine));
    assert!(common::wait_until(Duration::from_secs(10), || !person.rounds().is_empty()), "the question");

    let started = Instant::now();
    let background = open_pinned(&conn).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5), "it waited behind the person");
    assert!(background.why.contains("is not known"), "{background}");

    release.send(()).unwrap();
    asking.join().unwrap().unwrap();
    open_pinned(&conn).unwrap();
    assert_eq!(person.rounds().len(), 1);
}

#[test]
fn a_changed_key_is_never_asked_about() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-changed", person.clone());
    world.save("talos", &server, None);
    learn_host_key("127.0.0.1", server.addr.port(), ssh_server::ed25519().public_key(), &world.known()).unwrap();
    let before = read(&world.known());

    let error = open(&world.connection("talos")).unwrap_err();
    // The sentence names holzWave's own file by its path, so the person can find the line it tells them to delete.
    assert_eq!(error.why, changed(&server, 2, &world.known()));
    assert!(person.rounds().is_empty(), "nobody is asked about a changed key");
    assert_eq!(read(&world.known()), before);
    assert_eq!(logins(&server), 0);
}

/// What a login says about a key that differs from line `line` of `file`: the change, and what the person can do.
fn changed(server: &Server, line: usize, file: &Path) -> String {
    let file = file.display();
    format!(
        "the host key of 127.0.0.1 CHANGED (line {line} of {file}). Someone may be intercepting the connection. If the \
         host's owner says its key is now {}, delete line {line} of {file} and connect again",
        fingerprint(server)
    )
}

#[test]
fn a_key_that_another_yes_replaced_while_the_person_decided_is_refused() {
    let server = ssh_server::start(Options::password());
    let known = Arc::new(Mutex::new(PathBuf::new()));
    let (path, port) = (known.clone(), server.addr.port());
    let person = Person::new(move |_| {
        learn_host_key("127.0.0.1", port, ssh_server::ed25519().public_key(), &path.lock().unwrap()).unwrap();
        HostKeyAnswer::Trust
    });
    let world = World::new("hostkey-race", person);
    *known.lock().unwrap() = world.known();
    world.save("talos", &server, None);

    let error = open(&world.connection("talos")).unwrap_err();
    assert!(error.why.contains("CHANGED"), "{error}");
    assert!(!read(&world.known()).contains(&server.host_key.to_openssh().unwrap()), "the second key is not added");
    assert_eq!(logins(&server), 0);
}

#[test]
fn a_jump_host_is_asked_about_with_its_own_connection() {
    let jump = ssh_server::start(Options::password().jump());
    let target = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-jump", person.clone());
    world.save("hop", &jump, None);
    world.save("inner", &target, Some("hop"));

    open(&world.connection("inner")).unwrap();

    let asked: Vec<(String, u16, String)> = person.rounds().into_iter().map(|r| (r.connection, r.port, r.fingerprint)).collect();
    assert_eq!(
        asked,
        [("hop".into(), jump.addr.port(), fingerprint(&jump)), ("inner".into(), target.addr.port(), fingerprint(&target))]
    );
}

#[test]
fn two_first_contacts_are_asked_about_side_by_side() {
    let first = ssh_server::start(Options::password());
    let second = ssh_server::start(Options::password());
    let both = Arc::new(Barrier::new(2));
    let ticks = Arc::new(AtomicUsize::new(0));
    let (together, counted) = (both.clone(), ticks.clone());
    // Each answer waits until both questions are open, and then until the runtime ticked five more times.
    let person = Person::new(move |_| {
        together.wait();
        let from = counted.load(Ordering::SeqCst);
        match common::wait_until(Duration::from_secs(5), || counted.load(Ordering::SeqCst) >= from + 5) {
            true => HostKeyAnswer::Trust,
            false => HostKeyAnswer::Refuse,
        }
    });
    let world = World::new("hostkey-two", person.clone());
    world.save("one", &first, None);
    world.save("two", &second, None);

    let pool = SessionPool::new();
    pool.set_workers(1);
    let pooled = |id: &str| pool.connection(id, 1, || Ok((id.to_owned(), world.connections.ssh_target(id)?))).unwrap();
    let (one, two) = (pooled("one"), pooled("two"));
    let ticking = ticks.clone();
    let timer = one.handle().spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(20)).await;
            ticking.fetch_add(1, Ordering::SeqCst);
        }
    });

    let (done, results) = mpsc::channel();
    for conn in [one.clone(), two.clone()] {
        let done = done.clone();
        thread::spawn(move || done.send(open(&conn)));
    }
    for _ in 0..2 {
        results.recv_timeout(Duration::from_secs(10)).expect("both connect within 10 s").unwrap();
    }
    timer.abort();
    assert_eq!(person.rounds().len(), 2);
    assert_eq!((logins(&first), logins(&second)), (1, 1));
}

// ---- a known hosts file that cannot be used is never taken for an empty one ---------------------------------------

/// Whether the file system lets this process past the permissions (it runs as root): the case cannot be made then.
#[cfg(unix)]
fn permissions_do_not_bind(path: &Path) -> bool {
    std::fs::File::open(path).is_ok()
}

#[test]
fn holzwaves_own_file_is_read_only_up_to_its_bound() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-own-oversized", person.clone());
    world.save("talos", &server, None);
    // The key of the server is in it, so only the size speaks against the file.
    server.trust(&world.known());
    let mut text = read(&world.known());
    text.push_str(&"# padding\n".repeat(500_000));
    std::fs::write(world.known(), text).unwrap();

    let conn = world.connection("talos");
    for error in [open(&conn).unwrap_err(), open_pinned(&conn).unwrap_err()] {
        assert!(error.fatal && error.why.contains("the known hosts file could not be read"), "{error}");
    }
    assert!(person.rounds().is_empty());
    assert_eq!(logins(&server), 0);
}

#[cfg(unix)]
#[test]
fn a_pipe_as_holzwaves_own_file_refuses_instead_of_waiting_for_a_writer() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-own-pipe", person.clone());
    world.save("talos", &server, None);
    assert!(std::process::Command::new("mkfifo").arg(world.known()).status().unwrap().success());

    let conn = world.connection("talos");
    let (done, said) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(open(&conn)));
    let result = said.recv_timeout(std::time::Duration::from_secs(10));
    // A writer lets a read that waits for one end, so a failure leaves no thread behind.
    if result.is_err() {
        let _ = std::fs::OpenOptions::new().write(true).open(world.known());
    }
    let error = result.expect("the login waits for a writer of the pipe").unwrap_err();
    assert!(error.why.contains("the known hosts file could not be read"), "{error}");
    assert_eq!(logins(&server), 0);
}

#[test]
fn a_host_written_in_another_case_does_not_hide_a_changed_key() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-own-case", person.clone());
    let profile = Profile {
        port: server.addr.port(),
        user: "holz".into(),
        auth: Auth::Password,
        ..Profile::new("talos", "talos", "LocalHost")
    };
    world.connections.save(profile, SecretChange::Set { value: "pw".into() }).unwrap();
    learn_host_key("localhost", server.addr.port(), ssh_server::ed25519().public_key(), &world.known()).unwrap();
    let before = read(&world.known());

    let conn = world.connection("talos");
    for error in [open(&conn).unwrap_err(), open_pinned(&conn).unwrap_err()] {
        assert!(error.fatal && error.why.contains("CHANGED (line "), "{error}");
    }
    assert!(person.rounds().is_empty(), "nobody is asked about a changed key");
    assert_eq!(logins(&server), 0);
    assert_eq!(read(&world.known()), before);
}

#[cfg(unix)]
#[test]
fn an_unreadable_known_hosts_file_refuses() {
    use std::os::unix::fs::PermissionsExt;
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-unreadable", person.clone());
    world.save("talos", &server, None);
    // The file holds another key for this host, which a check that cannot read it would not see.
    learn_host_key("127.0.0.1", server.addr.port(), ssh_server::ed25519().public_key(), &world.known()).unwrap();
    std::fs::set_permissions(world.known(), std::fs::Permissions::from_mode(0o000)).unwrap();
    if permissions_do_not_bind(&world.known()) {
        return;
    }

    let conn = world.connection("talos");
    for error in [open(&conn).unwrap_err(), open_pinned(&conn).unwrap_err()] {
        assert!(error.why.contains("the known hosts file could not be read"), "{error}");
    }
    assert!(person.rounds().is_empty());
    assert_eq!(logins(&server), 0);
}

#[test]
fn a_key_that_cannot_be_saved_refuses() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-readonly", person.clone());
    world.save("talos", &server, None);
    std::fs::write(world.known(), "").unwrap();
    let mut permissions = std::fs::metadata(world.known()).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(world.known(), permissions).unwrap();
    if std::fs::OpenOptions::new().append(true).open(world.known()).is_ok() {
        return;
    }

    let error = open(&world.connection("talos")).unwrap_err();
    assert!(error.why.starts_with(NOT_SAVED), "{error}");
    assert_eq!(person.rounds().len(), 1);
    assert_eq!(logins(&server), 0, "no login on a key that is not remembered");

    // The pane names the host once, in front of the sentence.
    let mut link = SshLink::attach(world.connection("talos"), 80, 24).unwrap();
    let mut out = Out::new(link.take_reader().unwrap());
    out.until("Press Enter to try again.", 10);
    let said = format!("Connection to 127.0.0.1 failed: {NOT_SAVED}");
    assert!(out.seen.contains(&said), "{:?}", out.seen);
    Box::new(link).close().unwrap();
}

/// A write that reports success and keeps nothing: the device that discards everything.
#[cfg(unix)]
#[test]
fn a_write_that_does_not_stay_refuses() {
    let server = ssh_server::start(Options::password());
    let mut target = server.target(holzwave_core::ssh::SshAuth::Password("pw".into()));
    target.known_hosts = "/dev/null".into();
    target.host_key = holzwave_core::ssh::HostKeyPolicy::Ask;
    target.host_key_prompter = Some(Person::says(HostKeyAnswer::Trust));
    let error = open(&Connection::standalone("x", target).unwrap()).unwrap_err();
    // On Linux the library already fails: it reads the last byte of the file before it appends, and there is none.
    // Elsewhere the write reports success and the read back finds nothing.
    // On Linux the reason is the wording of a dependency's io error, so only its presence is asserted; the other text is ours.
    if cfg!(target_os = "linux") {
        let reason = error.why.strip_prefix(NOT_SAVED).unwrap_or_else(|| panic!("not the not-saved sentence: {:?}", error.why));
        assert!(!reason.trim().is_empty(), "the refusal gives no reason: {:?}", error.why);
    } else {
        assert_eq!(error.why, format!("{NOT_SAVED}the file did not keep it"));
    }
    assert_eq!(logins(&server), 0);
}

// ---- the person's own known hosts, which are only ever read ------------------------------------------------------

/// The name a server on a loopback port has in a known hosts file.
fn named(server: &Server) -> String {
    format!("[127.0.0.1]:{}", server.addr.port())
}

/// A line of a known hosts file: the names, then the key as OpenSSH writes it.
fn line(names: &str, key: &PublicKey) -> String {
    format!("{names} {}\n", key.to_openssh().unwrap())
}

/// `name` hashed as `ssh-keygen -H` hashes it.
fn hashed(name: &str) -> String {
    let salt = b"holzwave-test-salt-1".to_vec();
    let mut mac = Hmac::<Sha1>::new_from_slice(&salt).unwrap();
    mac.update(name.as_bytes());
    let hash: [u8; 20] = mac.finalize().into_bytes().into();
    HostPatterns::HashedName { salt, hash }.to_string()
}

/// What happened when a person opened the saved connection of a new server over a file of their own.
struct Met {
    result: Result<(), OpenError>,
    asked: usize,
    rounds: Vec<HostKeyRound>,
    server: Server,
    world: World,
}

/// Open a new server with `text(server)` as the person's own file, and check what must hold for every case: the file is
/// byte for byte as it was, and a key that counts from it is not copied into holzWave's own. The person says no.
fn meet(tag: &str, text: impl FnOnce(&Server) -> String) -> Met {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Refuse);
    let world = World::new(tag, person.clone());
    world.save("talos", &server, None);
    let text = text(&server);
    std::fs::write(world.theirs(), &text).unwrap();

    let result = open(&world.connection("talos"));

    assert_eq!(std::fs::read(world.theirs()).unwrap(), text.as_bytes(), "the person's file is only read");
    assert!(!world.known().exists(), "nothing is written without a yes");
    Met { result, asked: person.rounds().len(), rounds: person.rounds(), server, world }
}

/// Connected, and nobody was asked.
fn counts(met: Met) {
    met.result.unwrap();
    assert_eq!(met.asked, 0, "no question");
    assert_eq!(logins(&met.server), 1);
}

/// The person was asked (and said no): the file said nothing about this key.
fn says_nothing(met: Met) {
    assert_eq!(met.result.unwrap_err().why, NOT_TRUSTED);
    assert_eq!(met.asked, 1);
    assert_eq!(logins(&met.server), 0);
}

/// Refused without a question, for a person's own open and for a background one. The reason of the first.
fn refused(met: Met) -> String {
    let error = met.result.unwrap_err();
    assert!(error.fatal, "{error:?}");
    let background = open_pinned(&met.world.connection("talos")).unwrap_err();
    assert!(!background.why.contains("is not known"), "{background}");
    assert_eq!(met.asked, 0, "nobody is asked");
    assert_eq!(logins(&met.server), 0);
    error.why
}

#[test]
fn a_key_in_the_persons_own_file_connects_without_a_question() {
    counts(meet("theirs-plain", |s| line(&format!("nas.example.org,{}", named(s)), &s.host_key)));
}

#[test]
fn a_key_with_a_comment_and_untidy_spacing_counts() {
    counts(meet("theirs-spacing", |s| {
        let key = s.host_key.to_openssh().unwrap().replacen(' ', "\t", 1);
        format!("# my hosts\r\n\r\n  {}   {key}  holz@laptop # the NAS\r\n", named(s))
    }));
}

#[test]
fn a_hashed_name_counts() {
    counts(meet("theirs-hashed", |s| line(&hashed(&named(s)), &s.host_key)));
}

#[test]
fn a_hashed_name_of_another_host_says_nothing() {
    says_nothing(meet("theirs-hashed-other", |s| line(&hashed("127.0.0.1"), &s.host_key)));
}

#[test]
fn a_pattern_counts() {
    counts(meet("theirs-pattern", |s| line(&format!("[127.0.0.?]:{}", s.addr.port()), &s.host_key)));
}

#[test]
fn a_name_without_the_port_says_nothing_about_another_port() {
    says_nothing(meet("theirs-portless", |s| line("127.0.0.1", &s.host_key)));
}

#[test]
fn a_negated_pattern_excludes_the_host() {
    says_nothing(meet("theirs-negated", |s| line(&format!("*,!{}", named(s)), &s.host_key)));
}

#[test]
fn lines_that_do_not_parse_and_certificate_authorities_are_passed_over() {
    counts(meet("theirs-garbage", |s| {
        let other = ssh_server::ed25519().public_key().clone();
        format!(
            "{name} ssh-ed25519 not-base64!\nnonsense\n@unknown-marker * x y\n|1|broken {name}\n{authority}{right}",
            name = named(s),
            authority = line(&format!("@cert-authority {}", named(s)), &other),
            right = line(&named(s), &s.host_key),
        )
    }));
}

#[test]
fn a_certificate_authority_with_the_hosts_key_does_not_vouch_for_it() {
    says_nothing(meet("theirs-authority", |s| line("@cert-authority *", &s.host_key)));
}

#[test]
fn a_different_key_in_the_persons_file_is_a_changed_key() {
    let met = meet("theirs-changed", |s| format!("# hosts\n{}", line(&named(s), ssh_server::ed25519().public_key())));
    let theirs = met.world.theirs();
    let expected = changed(&met.server, 2, &theirs);
    assert_eq!(refused(met), expected);
}

#[test]
fn one_matching_line_is_enough_beside_an_old_one() {
    counts(meet("theirs-two", |s| {
        format!("{}{}", line(&named(s), ssh_server::ed25519().public_key()), line(&named(s), &s.host_key))
    }));
}

#[test]
fn a_key_of_another_kind_is_not_a_change() {
    let ecdsa = PrivateKey::random(&mut rand::rng(), Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 }).unwrap();
    says_nothing(meet("theirs-kind", |s| line(&named(s), ecdsa.public_key())));
}

/// A host the person's file knows by keys of other kinds presents a key of a new kind: the question names the kinds that are
/// known, each once and sorted, so the person is not told that the host was never seen. A revoked key and a line of another
/// host name nothing. A background use still refuses, and the file is only read (`meet` checks it).
#[test]
fn a_key_of_another_kind_names_the_kinds_the_persons_file_knows() {
    let ecdsa = PrivateKey::random(&mut rand::rng(), Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 }).unwrap();
    let rsa = ssh_server::rsa(2048);
    let p384 = PrivateKey::random(&mut rand::rng(), Algorithm::Ecdsa { curve: EcdsaCurve::NistP384 }).unwrap();
    let met = meet("theirs-kind-named", |s| {
        [
            line(&named(s), rsa.public_key()),
            line(&hashed(&named(s)), ecdsa.public_key()),
            line(&named(s), ecdsa.public_key()),
            line(&format!("@revoked {}", named(s)), p384.public_key()),
            line("[127.0.0.1]:1", p384.public_key()),
        ]
        .concat()
    });
    assert_eq!(met.rounds.len(), 1);
    assert_eq!(met.rounds[0].key_type, "ssh-ed25519");
    assert_eq!(met.rounds[0].known_types, ["ecdsa-sha2-nistp256", "ssh-rsa"]);
    let background = open_pinned(&met.world.connection("talos")).unwrap_err();
    assert!(background.why.contains("is not known"), "{background}");
    says_nothing(met);
}

/// The same for a kind holzWave's own file knows. The person can still trust the new key after the check: it is learned
/// beside the other one, and nothing is written to `~/.ssh`. A background use before the question refuses and asks nothing.
#[test]
fn a_key_of_another_kind_names_the_kind_holzwave_knows_and_a_yes_still_learns_it() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-kind-own", person.clone());
    world.save("talos", &server, None);
    let ecdsa = PrivateKey::random(&mut rand::rng(), Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 }).unwrap();
    learn_host_key("127.0.0.1", server.addr.port(), ecdsa.public_key(), &world.known()).unwrap();

    let conn = world.connection("talos");
    let background = open_pinned(&conn).unwrap_err();
    assert!(background.why.contains("is not known"), "{background}");
    assert!(person.rounds().is_empty(), "a background use never asks");

    open(&conn).unwrap();
    let rounds = person.rounds();
    assert_eq!(rounds.len(), 1);
    assert_eq!(rounds[0].key_type, "ssh-ed25519");
    assert_eq!(rounds[0].known_types, ["ecdsa-sha2-nistp256"]);
    let known = read(&world.known());
    assert!(known.contains("ecdsa-sha2-nistp256") && known.contains("ssh-ed25519"), "{known}");
    assert!(!world.theirs().exists(), "nothing is written to the person's own files");
    assert_eq!(logins(&server), 1);
}

#[test]
fn a_revoked_key_is_refused_even_beside_a_line_that_trusts_it() {
    for (tag, names) in [("revoked-any", "*".to_owned()), ("revoked-hashed", String::new())] {
        let met = meet(tag, |s| {
            let names = if names.is_empty() { hashed(&named(s)) } else { names.clone() };
            format!("{}{}", line(&named(s), &s.host_key), line(&format!("@revoked {names}"), &s.host_key))
        });
        let theirs = met.world.theirs();
        let why = refused(met);
        assert_eq!(
            why,
            format!("the host key of 127.0.0.1 is marked as revoked (line 2 of {}), so no connection was made", theirs.display())
        );
    }
}

#[test]
fn a_revocation_of_another_key_changes_nothing() {
    says_nothing(meet("theirs-revoked-other", |_| line("@revoked *", ssh_server::ed25519().public_key())));
}

#[test]
fn the_second_file_of_openssh_counts_too() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Refuse);
    let world = World::new("theirs-second", person.clone());
    world.save("talos", &server, None);
    let second = world.theirs().with_file_name("known_hosts2");
    std::fs::write(&second, line(&named(&server), &server.host_key)).unwrap();
    open(&world.connection("talos")).unwrap();
    assert!(person.rounds().is_empty());
}

#[test]
fn a_command_runner_runs_on_a_host_the_person_knows() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Refuse);
    let world = World::new("theirs-runner", person.clone());
    world.save("talos", &server, None);
    std::fs::write(world.theirs(), line(&named(&server), &server.host_key)).unwrap();
    let exec = SshExec::on(world.connection("talos")).unwrap();
    exec.exec("echo hi", &ExecLimits::default(), &ExecCancel::new()).unwrap();
    assert!(person.rounds().is_empty());
    assert!(!world.known().exists(), "a command runner never learns");
}

#[test]
fn a_key_the_persons_file_contradicts_is_refused_even_when_holzwaves_own_has_it() {
    // An earlier version learned the presented key without asking; the person verified another one with `ssh`.
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("theirs-conflict", person.clone());
    world.save("talos", &server, None);
    server.trust(&world.known());
    let ours = read(&world.known());
    let theirs = format!("# verified with ssh\n{}", line(&named(&server), ssh_server::ed25519().public_key()));
    std::fs::write(world.theirs(), &theirs).unwrap();

    let conn = world.connection("talos");
    for error in [open(&conn).unwrap_err(), open_pinned(&conn).unwrap_err()] {
        assert!(error.fatal, "{error:?}");
        assert_eq!(error.why, changed(&server, 2, &world.theirs()));
    }
    assert!(person.rounds().is_empty(), "nobody is asked about a changed key");
    assert_eq!(logins(&server), 0);
    assert_eq!(read(&world.theirs()), theirs, "the person's file is only read");
    assert_eq!(read(&world.known()), ours, "holzWave's own file is as it was");

    // The person checked with the host's owner and deleted their old line, as the sentence says: the key connects.
    std::fs::write(world.theirs(), "# verified with ssh\n").unwrap();
    world.save("talos", &server, None);
    open(&world.connection("talos")).unwrap();
    assert!(person.rounds().is_empty());
}

#[test]
fn a_revocation_in_the_persons_file_outweighs_holzwaves_own() {
    let server = ssh_server::start(Options::password());
    let world = World::new("theirs-revoked-own", Person::says(HostKeyAnswer::Trust));
    world.save("talos", &server, None);
    server.trust(&world.known());
    std::fs::write(world.theirs(), line("@revoked *", &server.host_key)).unwrap();
    let error = open(&world.connection("talos")).unwrap_err();
    assert!(error.why.contains("is marked as revoked"), "{error}");
    assert_eq!(logins(&server), 0);
}

/// A host with keys of several kinds: holzWave's own file has one kind, the person's another, and neither contradicts the
/// other. The key the host presents is of the kind holzWave knows, and it connects without a question.
#[test]
fn a_host_with_keys_of_several_kinds_known_one_in_each_file_connects() {
    let ecdsa = PrivateKey::random(&mut rand::rng(), Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 }).unwrap();
    let mut options = Options::password();
    options.more_host_keys = vec![ecdsa.clone()];
    let server = ssh_server::start(options);
    let person = Person::says(HostKeyAnswer::Refuse);
    let world = World::new("theirs-several", person.clone());
    world.save("talos", &server, None);
    server.trust(&world.known());
    std::fs::write(world.theirs(), line(&named(&server), ecdsa.public_key())).unwrap();
    open(&world.connection("talos")).unwrap();

    // The person's file has both kinds of the host, holzWave's none: the known kinds are asked for and count.
    std::fs::remove_file(world.known()).unwrap();
    std::fs::write(world.theirs(), format!("{}{}", line(&named(&server), ecdsa.public_key()), line(&named(&server), &server.host_key)))
        .unwrap();
    world.save("talos", &server, None);
    open(&world.connection("talos")).unwrap();
    assert!(person.rounds().is_empty(), "{:?}", person.rounds());
    assert_eq!(logins(&server), 2);
}

/// A host with keys of two kinds is asked for the one the person already knows, as `ssh` does.
#[test]
fn the_kind_of_key_the_person_knows_is_the_one_asked_for() {
    for algorithm in [Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 }, Algorithm::Rsa { hash: None }] {
        let other = match algorithm {
            Algorithm::Rsa { .. } => ssh_server::rsa(2048),
            _ => PrivateKey::random(&mut rand::rng(), algorithm.clone()).unwrap(),
        };
        let mut options = Options::password();
        options.more_host_keys = vec![other.clone()];
        let server = ssh_server::start(options);
        let person = Person::says(HostKeyAnswer::Refuse);
        let world = World::new("theirs-prefer", person.clone());
        world.save("talos", &server, None);
        std::fs::write(world.theirs(), line(&named(&server), other.public_key())).unwrap();
        open(&world.connection("talos")).unwrap();
        assert!(person.rounds().is_empty(), "{algorithm:?}");
    }
}

#[test]
fn a_jump_host_the_person_knows_is_not_asked_about() {
    let jump = ssh_server::start(Options::password().jump());
    let target = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Refuse);
    let world = World::new("theirs-jump", person.clone());
    world.save("hop", &jump, None);
    world.save("inner", &target, Some("hop"));
    let text = format!("{}{}", line(&named(&jump), &jump.host_key), line(&named(&target), &target.host_key));
    std::fs::write(world.theirs(), text).unwrap();
    open(&world.connection("inner")).unwrap();
    assert!(person.rounds().is_empty());
}

#[cfg(unix)]
#[test]
fn a_file_of_the_person_that_cannot_be_read_refuses() {
    use std::os::unix::fs::PermissionsExt;
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("theirs-unreadable", person.clone());
    world.save("talos", &server, None);
    // The file revokes this key and holzWave's own trusts it: a check that took the file for empty would connect.
    server.trust(&world.known());
    std::fs::write(world.theirs(), line("@revoked *", &server.host_key)).unwrap();
    std::fs::set_permissions(world.theirs(), std::fs::Permissions::from_mode(0o000)).unwrap();
    if permissions_do_not_bind(&world.theirs()) {
        return;
    }

    let conn = world.connection("talos");
    for error in [open(&conn).unwrap_err(), open_pinned(&conn).unwrap_err()] {
        let said = format!("the known hosts file could not be read: {}: ", world.theirs().display());
        assert!(error.why.starts_with(&said), "{error}");
    }
    assert!(person.rounds().is_empty());
    assert_eq!(logins(&server), 0);
}

#[test]
fn a_file_of_the_person_that_is_not_a_file_or_is_far_too_large_refuses() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("theirs-odd", person.clone());
    world.save("talos", &server, None);

    std::fs::create_dir(world.theirs()).unwrap();
    let error = open(&world.connection("talos")).unwrap_err();
    assert!(error.why.contains("is not a regular file"), "{error}");

    std::fs::remove_dir(world.theirs()).unwrap();
    std::fs::File::create(world.theirs()).unwrap().set_len(4 * 1024 * 1024 + 1).unwrap();
    world.save("talos", &server, None);
    let error = open(&world.connection("talos")).unwrap_err();
    assert!(error.why.contains("is larger than the limit"), "{error}");
    assert!(person.rounds().is_empty());
    assert_eq!(logins(&server), 0);
}

#[cfg(unix)]
#[test]
fn a_file_of_the_person_linked_to_the_null_device_says_nothing() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("theirs-null", person.clone());
    world.save("talos", &server, None);
    std::os::unix::fs::symlink("/dev/null", world.theirs()).unwrap();
    open(&world.connection("talos")).unwrap();
    assert_eq!(person.rounds().len(), 1);
}

// ---- what stays refused, whatever the way in and the file ---------------------------------------------------------

#[test]
fn a_changed_or_revoked_key_is_refused_through_a_jump_host_under_each_policy() {
    for (bad_hop, marker, sentence) in [
        (true, "", "CHANGED"),
        (true, "@revoked ", "is marked as revoked"),
        (false, "", "CHANGED"),
        (false, "@revoked ", "is marked as revoked"),
    ] {
        let jump = ssh_server::start(Options::password().jump());
        let target = ssh_server::start(Options::password());
        let person = Person::says(HostKeyAnswer::Trust);
        let world = World::new("hostkey-jump-refused", person.clone());
        world.save("hop", &jump, None);
        world.save("inner", &target, Some("hop"));
        let other = ssh_server::ed25519();
        let entry = |server: &Server, bad: bool| {
            let names = named(server);
            match (bad, marker) {
                (false, _) => line(&names, &server.host_key),
                // A revoked key is the one the server presents; a changed one is another than the file holds.
                (true, "") => line(&names, other.public_key()),
                (true, _) => line(&format!("{marker}{names}"), &server.host_key),
            }
        };
        std::fs::write(world.theirs(), entry(&jump, bad_hop) + &entry(&target, !bad_hop)).unwrap();

        let conn = world.connection("inner");
        // The background open first: it records its failure, and a person's own open is never held back by one.
        for error in [open_pinned(&conn).unwrap_err(), open(&conn).unwrap_err()] {
            assert!(error.fatal && error.why.contains(sentence), "{bad_hop} {marker:?}: {error}");
        }
        assert!(person.rounds().is_empty(), "nobody is asked");
        assert_eq!(logins(&target), 0);
        assert!(!bad_hop || logins(&jump) == 0, "no login on a jump host with a refused key");
        assert!(!world.known().exists());
    }
}

/// A file that is too large, holds bytes that are no text or very many patterns never turns a refused key into one that
/// connects, and the answer comes in bounded time.
#[test]
fn a_hostile_known_hosts_file_never_turns_a_refused_key_into_an_accepted_one() {
    let server = ssh_server::start(Options::password());
    let person = Person::says(HostKeyAnswer::Trust);
    let world = World::new("hostkey-hostile-file", person.clone());
    world.save("talos", &server, None);
    let trusted = line(&named(&server), &server.host_key);
    let changed_line = line(&named(&server), ssh_server::ed25519().public_key());
    let revoked = line(&format!("@revoked {}", "*a".repeat(5_000) + ",*"), &server.host_key);
    let patterns = line(&"*.invalid,".repeat(50), &server.host_key).repeat(2_000);
    let junk: &[u8] = b"\x00\xff\xfe not a line\n@revoked\n|1|short|short ssh-ed25519 x\n";

    let started = std::time::Instant::now();
    for (bytes, sentence) in [
        ([trusted.as_bytes(), "#\n".repeat(3_000_000).as_bytes()].concat(), "the known hosts file could not be read"),
        ([junk, patterns.as_bytes(), trusted.as_bytes(), revoked.as_bytes()].concat(), "is marked as revoked"),
        ([junk, patterns.as_bytes(), changed_line.as_bytes()].concat(), "CHANGED"),
    ] {
        std::fs::write(world.theirs(), &bytes).unwrap();
        // A new generation of the connection, so no earlier refusal answers for this file.
        world.save("talos", &server, None);
        let conn = world.connection("talos");
        for error in [open_pinned(&conn).unwrap_err(), open(&conn).unwrap_err()] {
            assert!(error.why.contains(sentence), "{sentence}: {:.300}", error.why);
        }
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(60), "{:?}", started.elapsed());
    assert!(person.rounds().is_empty());
    assert_eq!(logins(&server), 0);
}
