// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The first contact with a host: an unknown key is shown to the person and remembered only after a yes, against the
//! in-process SSH server of `common::ssh_server`.
//!
//! Every case starts from saved connections and a scripted person, the way the program does it, so the question carries
//! the id of the connection that was saved and never anything the server says.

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
use russh::keys::HashAlg;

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
        let (connections, _) = Connections::load(&dir.0, Arc::new(MemoryStore::default()), None, &[]);
        connections.set_prompter(person);
        World { dir, connections }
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
    assert!(error.why.contains("CHANGED"), "{error}");
    assert!(person.rounds().is_empty(), "nobody is asked about a changed key");
    assert_eq!(read(&world.known()), before);
    assert_eq!(logins(&server), 0);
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
    assert_eq!(error.why, format!("{NOT_SAVED}the file did not keep it"));
    assert_eq!(logins(&server), 0);
}
