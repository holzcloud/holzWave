// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Public-key login, the words of a key that cannot be used, and the jump-host path, against the in-process SSH server
//! of `common::ssh_server`. No Zig and no real host are needed.
//!
//! Every login test uses a server that knows the public key only (no password), so a password cannot be what let a
//! test pass. A key is generated at run time into a private folder that the test removes at its end.
//!
//! The key tests need no network beyond loopback and no agent. The RSA key is generated once, in the test that uses it;
//! it takes a few seconds in a dev build.
//!
//! The PEM formats (PKCS#1 and PKCS#8, with and without a passphrase) are not written here, because the crates that
//! write them are not dependencies of the core; `scripts/ssh-loopback-check.sh` proves them against a real OpenSSH.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::ssh_server::{self, Options, Out};
use holzwave_core::conn::{ConnState, Link};
use holzwave_core::connections::{Connections, KNOWN_HOSTS_FILE, SecretChange};
use holzwave_core::profiles::{Auth, Profile};
use holzwave_core::secrets::{MemoryStore, SecretStore};
use holzwave_core::ssh::{ExecCancel, ExecEnd, ExecLimits, SshAuth, SshExec, SshLink, learn_host_key};
use russh::keys::Algorithm;

/// A private folder (mode 0700 on Unix) that is removed when the test ends, also when it fails.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = common::scratch_dir(tag);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Connect a pane with `auth`; its output is read by a helper thread.
fn pane(server: &ssh_server::Server, auth: SshAuth) -> (SshLink, Out) {
    pane_to(server.target(auth))
}

fn pane_to(target: holzwave_core::ssh::SshTarget) -> (SshLink, Out) {
    let mut link = SshLink::connect(target, 80, 24).unwrap();
    let out = Out::new(link.take_reader().unwrap());
    (link, out)
}

fn key_auth(path: PathBuf, passphrase: Option<&str>) -> SshAuth {
    SshAuth::Key { path, passphrase: passphrase.map(str::to_string) }
}

#[test]
fn an_ed25519_key_logs_in_to_a_pane_and_to_exec() {
    let scratch = Scratch::new("auth-ed25519");
    let key = ssh_server::ed25519();
    let path = ssh_server::write_key(scratch.path(), "id_ed25519", &key, None);
    let server = ssh_server::start(Options::key(key.public_key().clone()));

    let (mut link, mut out) = pane(&server, key_auth(path.clone(), None));
    let mut writer = link.take_writer().unwrap();
    out.until("welcome 0", 10);
    assert_eq!(link.state(), ConnState::Connected);
    writer.write_all(b"hi").unwrap();
    out.until("echo:hi", 10);

    let known = scratch.path().join("known_hosts");
    server.trust(&known);
    let exec = SshExec::new("Key host", server.exec_target(key_auth(path, None), &known)).unwrap();
    let result = exec.exec("echo ok", &ExecLimits::default(), &ExecCancel::new()).unwrap();
    assert_eq!(result.stdout, b"ran:echo ok\r\n");
    assert_eq!((result.status, result.end), (Some(0), ExecEnd::Finished));

    assert_eq!(server.seen.refused_logins.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(server.seen.logins.load(std::sync::atomic::Ordering::SeqCst) >= 2, "the pane and the exec logged in");
    assert_eq!(server.seen.commands(), vec!["echo ok".to_string()]);
    Box::new(link).close().unwrap();
}

#[test]
fn a_host_whose_key_is_not_in_the_file_is_refused_before_any_login() {
    let scratch = Scratch::new("auth-unpinned");
    let known = scratch.path().join("known_hosts");
    let server = ssh_server::start(Options::password());
    // The file knows another server, at another port: nothing in it speaks for this one.
    let other = ssh_server::start(Options::password());
    other.trust(&known);
    let before = std::fs::read_to_string(&known).unwrap();

    let (link, mut out) = pane_to(server.exec_target(SshAuth::Password("pw".into()), &known));
    let line = failure_line(&mut out);
    assert!(line.contains("the host key of 127.0.0.1 is not known"), "{line:?}");
    assert_eq!(link.state(), ConnState::Failed);
    assert_no_login(&server);
    assert_eq!(std::fs::read_to_string(&known).unwrap(), before, "nothing was learned");
    Box::new(link).close().unwrap();
}

#[test]
fn a_key_the_server_does_not_know_is_refused_in_words() {
    let scratch = Scratch::new("auth-unknown");
    let known = ssh_server::ed25519();
    let other = ssh_server::ed25519();
    let path = ssh_server::write_key(scratch.path(), "id_other", &other, None);
    let server = ssh_server::start(Options::key(known.public_key().clone()));

    let (link, mut out) = pane(&server, key_auth(path, None));
    out.until("refused the login", 10);
    out.until("Press Enter to try again", 10);
    assert_eq!(link.state(), ConnState::Failed);
    assert_eq!(server.seen.logins.load(std::sync::atomic::Ordering::SeqCst), 0);
    Box::new(link).close().unwrap();
}

#[test]
fn the_password_login_still_works_on_the_shared_server() {
    let server = ssh_server::start(Options::password());
    let (link, mut out) = pane(&server, SshAuth::Password("pw".into()));
    out.until("welcome 0", 10);
    assert_eq!(link.state(), ConnState::Connected);
    Box::new(link).close().unwrap();
}

/// The text of the pane up to the line that waits for Enter: the whole reason a connection failed.
fn failure_line(out: &mut Out) -> String {
    out.until("Press Enter to try again", 10);
    out.seen.clone()
}

/// No login was tried: the key was refused on this side, before the server was asked anything.
fn assert_no_login(server: &ssh_server::Server) {
    use std::sync::atomic::Ordering::SeqCst;
    assert_eq!(server.seen.logins.load(SeqCst), 0);
    assert_eq!(server.seen.refused_logins.load(SeqCst), 0, "the server was never asked to judge a key");
}

#[test]
fn an_ed25519_key_with_a_passphrase_logs_in() {
    let scratch = Scratch::new("auth-passphrase");
    let key = ssh_server::ed25519();
    let path = ssh_server::write_key(scratch.path(), "id_ed25519", &key, Some("open sesame"));
    let server = ssh_server::start(Options::key(key.public_key().clone()));

    let (link, mut out) = pane(&server, key_auth(path, Some("open sesame")));
    out.until("welcome 0", 10);
    assert_eq!(link.state(), ConnState::Connected);
    Box::new(link).close().unwrap();
}

#[test]
fn a_key_that_needs_a_passphrase_and_gets_none_says_so() {
    let scratch = Scratch::new("auth-nopass");
    let key = ssh_server::ed25519();
    let path = ssh_server::write_key(scratch.path(), "id_ed25519", &key, Some("open sesame"));
    let server = ssh_server::start(Options::key(key.public_key().clone()));

    let (link, mut out) = pane(&server, key_auth(path.clone(), None));
    let line = failure_line(&mut out);
    assert!(line.contains("the key is protected by a passphrase; save the passphrase in the connection"), "{line:?}");
    assert!(line.contains(&path.display().to_string()), "the line names the key file: {line:?}");
    assert!(!line.contains("cryptographic error"), "{line:?}");
    assert_eq!(link.state(), ConnState::Failed);
    assert_no_login(&server);
    Box::new(link).close().unwrap();
}

#[test]
fn a_wrong_passphrase_says_the_passphrase_is_wrong() {
    let scratch = Scratch::new("auth-wrongpass");
    let key = ssh_server::ed25519();
    let path = ssh_server::write_key(scratch.path(), "id_ed25519", &key, Some("the right one"));
    let server = ssh_server::start(Options::key(key.public_key().clone()));

    let auth = key_auth(path.clone(), Some("the wrong one"));
    let target = server.target(auth);
    assert!(!format!("{target:?}").contains("the wrong one"), "the target never prints a passphrase");
    let (link, mut out) = pane_to(target);
    let line = failure_line(&mut out);
    assert!(
        line.contains(&format!("the key {} cannot be used: the passphrase is wrong or the key file is damaged", path.display())),
        "{line:?}"
    );
    assert!(!line.contains("cryptographic error"), "{line:?}");
    assert!(!line.contains("the wrong one") && !line.contains("the right one"), "no secret in the line: {line:?}");
    assert_eq!(link.state(), ConnState::Failed);
    assert_no_login(&server);
    Box::new(link).close().unwrap();
}

#[test]
fn an_rsa_key_in_openssh_format_logs_in() {
    let scratch = Scratch::new("auth-rsa");
    // Generated once: a few seconds in a dev build.
    let started = std::time::Instant::now();
    let key = ssh_server::rsa(2048);
    eprintln!("rsa 2048 generated in {:?}", started.elapsed());
    let path = ssh_server::write_key(scratch.path(), "id_rsa", &key, None);
    let server = ssh_server::start(Options::key(key.public_key().clone()));

    let (link, mut out) = pane(&server, key_auth(path, None));
    out.until("welcome 0", 30);
    assert_eq!(link.state(), ConnState::Connected);
    assert_eq!(server.seen.refused_logins.load(std::sync::atomic::Ordering::SeqCst), 0);
    Box::new(link).close().unwrap();
}

/// What an old server offers where the library's defaults are newer: the algorithms named here and nothing else of
/// their kind.
fn old_server(change: impl FnOnce(&mut russh::Preferred)) -> Option<russh::Preferred> {
    let mut preferred = russh::Preferred::default();
    change(&mut preferred);
    Some(preferred)
}

#[test]
fn an_rsa_key_never_signs_a_login_with_sha_1() {
    let scratch = Scratch::new("auth-rsa-hash");
    let key = ssh_server::rsa(2048);
    let path = ssh_server::write_key(scratch.path(), "id_rsa", &key, None);
    let mut options = Options::key(key.public_key().clone());
    // The server names only the SHA-1 form among the signatures it takes for a login.
    options.prefer = old_server(|p| p.key = vec![Algorithm::Ed25519, Algorithm::Rsa { hash: None }].into());
    let server = ssh_server::start(options);

    let (link, mut out) = pane(&server, key_auth(path, None));
    out.until("welcome 0", 30);
    assert_eq!(*server.seen.signatures.lock().unwrap(), ["rsa-sha2-512"]);
    Box::new(link).close().unwrap();
}

#[test]
fn a_host_that_can_only_sign_with_sha_1_is_refused() {
    let scratch = Scratch::new("auth-sha1-host");
    let key = ssh_server::rsa(2048);
    let mut options = Options::password();
    options.more_host_keys = vec![key.clone()];
    options.prefer = old_server(|p| p.key = vec![Algorithm::Rsa { hash: None }].into());
    let server = ssh_server::start(options);
    // Its key is known, so only the signature it offers can stand in the way.
    let known = scratch.path().join("known_hosts");
    learn_host_key("127.0.0.1", server.addr.port(), key.public_key(), &known).unwrap();

    let exec = SshExec::new("old", server.exec_target(SshAuth::Password("pw".into()), &known)).unwrap();
    let error = exec.exec("true", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
    assert!(error.contains("ssh-rsa"), "{error}");
    assert_no_login(&server);
}

#[test]
fn a_login_is_never_compressed() {
    let mut options = Options::password();
    options.prefer = old_server(|p| p.compression = vec![russh::compression::ZLIB].into());
    let server = ssh_server::start(options);
    let exec = SshExec::new("zlib", server.target(SshAuth::Password("pw".into()))).unwrap();
    let error = exec.exec("true", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
    assert!(error.to_lowercase().contains("compression"), "{error}");
    assert_no_login(&server);
}

#[test]
fn a_missing_key_file_and_a_damaged_key_file_are_told_apart() {
    let scratch = Scratch::new("auth-files");
    let server = ssh_server::start(Options::key(ssh_server::ed25519().public_key().clone()));

    let missing = scratch.path().join("no_such_key");
    let (link, mut out) = pane(&server, key_auth(missing, None));
    let line = failure_line(&mut out);
    assert!(line.contains("the key file cannot be read"), "{line:?}");
    Box::new(link).close().unwrap();

    let damaged = scratch.path().join("damaged");
    ssh_server::write_private(&damaged, b"this is text, not a key\n");
    let (link, mut out) = pane(&server, key_auth(damaged.clone(), None));
    let line = failure_line(&mut out);
    assert!(line.contains("the key file is damaged"), "{line:?}");
    assert!(!line.contains("passphrase"), "no passphrase was given, so none is mentioned: {line:?}");
    Box::new(link).close().unwrap();

    let (link, mut out) = pane(&server, key_auth(damaged, Some("some passphrase")));
    let line = failure_line(&mut out);
    assert!(line.contains("the passphrase is wrong or the key file is damaged"), "{line:?}");
    assert!(!line.contains("some passphrase"), "{line:?}");
    Box::new(link).close().unwrap();
    assert_no_login(&server);
}

// ---- the jump host ---------------------------------------------------------------------------------------------

use std::sync::atomic::Ordering::SeqCst;

/// A server that knows one key, and the key file for it written into `dir`.
fn keyed(dir: &Path, name: &str, jump: bool) -> (ssh_server::Server, SshAuth) {
    let key = ssh_server::ed25519();
    let path = ssh_server::write_key(dir, name, &key, None);
    let options = Options::key(key.public_key().clone());
    (ssh_server::start(if jump { options.jump() } else { options }), key_auth(path, None))
}

/// `target` reached through `jump` first.
fn behind(mut target: holzwave_core::ssh::SshTarget, jump: holzwave_core::ssh::SshTarget) -> holzwave_core::ssh::SshTarget {
    target.jump = Some(Box::new(jump));
    target
}

#[test]
fn a_pane_behind_a_jump_host_goes_through_the_jump_server() {
    let scratch = Scratch::new("jump-pane");
    let (jump, jump_auth) = keyed(scratch.path(), "id_jump", true);
    let (target, target_auth) = keyed(scratch.path(), "id_target", false);

    let (link, mut out) = pane_to(behind(target.target(target_auth), jump.target(jump_auth)));
    out.until("welcome 0", 10);
    assert_eq!(link.state(), ConnState::Connected);

    // The route is what the servers saw: the jump server was asked once for the target's port, the target server was
    // reached once (by the jump server, there is no other way to it), and both logged in with their own key.
    assert_eq!(jump.seen.direct_tcpip(), vec![("127.0.0.1".to_string(), target.addr.port())]);
    assert_eq!((jump.seen.connections.load(SeqCst), target.seen.connections.load(SeqCst)), (1, 1));
    assert_eq!((jump.seen.logins.load(SeqCst), target.seen.logins.load(SeqCst)), (1, 1));
    assert_eq!((jump.seen.shells.load(SeqCst), target.seen.shells.load(SeqCst)), (0, 1), "the shell is the target's");
    Box::new(link).close().unwrap();
}

#[test]
fn a_jump_host_that_refuses_the_login_fails_the_pane_with_its_own_reason() {
    let scratch = Scratch::new("jump-refused");
    // The jump host knows another key than the one the pane offers.
    let (jump, _) = keyed(scratch.path(), "id_known", true);
    let offered = ssh_server::ed25519();
    let offered_path = ssh_server::write_key(scratch.path(), "id_offered", &offered, None);
    let (target, target_auth) = keyed(scratch.path(), "id_target", false);

    // The jump host is named `localhost` so that its name in the line is not the target's.
    let mut jump_target = jump.target(key_auth(offered_path, None));
    jump_target.host = "localhost".into();
    holzwave_core::ssh::learn_host_key("localhost", jump.addr.port(), &jump.host_key, &jump_target.known_hosts).unwrap();
    let (link, mut out) = pane_to(behind(target.target(target_auth), jump_target));
    let line = failure_line(&mut out);
    assert!(line.contains("holz@localhost refused the login"), "{line:?}");
    assert_eq!(link.state(), ConnState::Failed);
    assert_eq!(target.seen.connections.load(SeqCst), 0, "the target was never reached");
    assert_eq!(jump.seen.refused_logins.load(SeqCst), 1);
    Box::new(link).close().unwrap();
}

#[test]
fn a_jump_host_whose_key_changed_is_refused() {
    let scratch = Scratch::new("jump-changed");
    let (jump, jump_auth) = keyed(scratch.path(), "id_jump", true);
    let (target, target_auth) = keyed(scratch.path(), "id_target", false);

    // The known hosts file holds another key for the jump host's address than the one the jump host presents.
    let known = scratch.path().join("known_hosts");
    let impostor = ssh_server::start(Options::password());
    holzwave_core::ssh::learn_host_key("127.0.0.1", jump.addr.port(), &impostor.host_key, &known).unwrap();
    let mut jump_target = jump.target(jump_auth);
    jump_target.known_hosts = known;

    let (link, mut out) = pane_to(behind(target.target(target_auth), jump_target));
    let line = failure_line(&mut out);
    assert!(line.contains("CHANGED"), "{line:?}");
    assert!(line.contains("127.0.0.1"), "the line names the host: {line:?}");
    assert_eq!(link.state(), ConnState::Failed);
    assert_eq!(target.seen.connections.load(SeqCst), 0, "the target was never reached");
    assert_eq!(jump.seen.logins.load(SeqCst), 0, "no login was offered to a host whose key changed");
    Box::new(link).close().unwrap();
}

#[test]
fn an_exec_through_a_jump_host_never_learns_the_jump_key() {
    let scratch = Scratch::new("jump-exec");
    let (jump, jump_auth) = keyed(scratch.path(), "id_jump", true);
    let (target, target_auth) = keyed(scratch.path(), "id_target", false);
    let known = scratch.path().join("known_hosts");
    let exec_target = || behind(target.exec_target(target_auth.clone(), &known), jump.exec_target(jump_auth.clone(), &known));

    // Neither host key is known: the jump host's key is refused and nothing is learned.
    let exec = SshExec::new("Behind a jump", exec_target()).unwrap();
    let error = exec.exec("echo ok", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
    assert!(error.contains("not known"), "{error}");
    assert_eq!(std::fs::read_to_string(&known).unwrap(), "", "a strict exec learns no key");
    assert_eq!(jump.seen.logins.load(SeqCst), 0);
    assert_eq!(target.seen.connections.load(SeqCst), 0);
    drop(exec);

    // The jump host is known, the target is not: the second hop is refused the same way.
    jump.trust(&known);
    let exec = SshExec::new("Behind a jump", exec_target()).unwrap();
    let error = exec.exec("echo ok", &ExecLimits::default(), &ExecCancel::new()).unwrap_err().to_string();
    assert!(error.contains("not known"), "{error}");
    assert!(!std::fs::read_to_string(&known).unwrap().contains(&target.addr.port().to_string()));
    drop(exec);

    // Both are known (by the user's own acts): the command runs through the jump host.
    target.trust(&known);
    let exec = SshExec::new("Behind a jump", exec_target()).unwrap();
    let result = exec.exec("echo ok", &ExecLimits::default(), &ExecCancel::new()).unwrap();
    assert_eq!(result.stdout, b"ran:echo ok\r\n");
    assert_eq!(jump.seen.direct_tcpip().last(), Some(&("127.0.0.1".to_string(), target.addr.port())));
    assert_eq!(target.seen.commands(), vec!["echo ok".to_string()]);
    assert!(jump.seen.commands().is_empty(), "the command ran on the target, not on the jump host");
}

#[test]
fn a_jump_chain_of_two_hosts_is_followed() {
    let scratch = Scratch::new("jump-chain");
    let (first, first_auth) = keyed(scratch.path(), "id_first", true);
    let (second, second_auth) = keyed(scratch.path(), "id_second", true);
    let (target, target_auth) = keyed(scratch.path(), "id_target", false);

    let chain = behind(second.target(second_auth), first.target(first_auth));
    let (link, mut out) = pane_to(behind(target.target(target_auth), chain));
    out.until("welcome 0", 10);
    assert_eq!(link.state(), ConnState::Connected);
    assert_eq!(first.seen.direct_tcpip(), vec![("127.0.0.1".to_string(), second.addr.port())]);
    assert_eq!(second.seen.direct_tcpip(), vec![("127.0.0.1".to_string(), target.addr.port())]);
    assert_eq!(target.seen.direct_tcpip(), vec![], "the target is not a jump host");
    assert_eq!(target.seen.shells.load(SeqCst), 1);
    assert_eq!((first.seen.shells.load(SeqCst), second.seen.shells.load(SeqCst)), (0, 0));
    Box::new(link).close().unwrap();
}

// ---- a saved secret stays with its target ------------------------------------------------------------------------

/// A data folder whose known hosts file holds the keys of `servers`, as after the person connected to each once.
fn data_folder(scratch: &Scratch, servers: &[&ssh_server::Server]) -> PathBuf {
    let data = scratch.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    for server in servers {
        server.trust(&data.join(KNOWN_HOSTS_FILE));
    }
    data
}

/// A password connection to `server`, not saved yet.
fn password_profile(name: &str, server: &ssh_server::Server) -> Profile {
    let mut profile = Profile::new("", name, "127.0.0.1");
    profile.port = server.addr.port();
    profile.user = "holz".into();
    profile.auth = Auth::Password;
    profile
}

/// Change the port of the saved connection from `from`'s to `to`'s by editing the file, as an editor or another program
/// would.
fn move_port(data: &Path, from: &ssh_server::Server, to: &ssh_server::Server) {
    let path = data.join("connections.json");
    let text = std::fs::read_to_string(&path).unwrap();
    let changed = text.replace(&format!("\"port\": {}", from.addr.port()), &format!("\"port\": {}", to.addr.port()));
    assert_ne!(text, changed, "the port is in the file: {text}");
    std::fs::write(path, changed).unwrap();
}

/// Build the target of connection `id` and run a command on it. The text of the refusal when no target is built.
fn connect_and_run(connections: &Connections, id: &str) -> Option<String> {
    match connections.ssh_target(id) {
        Ok(target) => {
            let exec = SshExec::new("Saved connection", target).unwrap();
            let _ = exec.exec("echo ok", &ExecLimits::default(), &ExecCancel::new());
            None
        }
        Err(e) => Some(e.to_string()),
    }
}

#[test]
fn a_saved_password_is_not_offered_to_a_connection_whose_port_changed_in_the_file() {
    let scratch = Scratch::new("auth-moved");
    let (first, second) = (ssh_server::start(Options::password()), ssh_server::start(Options::password()));
    let data = data_folder(&scratch, &[&first, &second]);
    let secrets = Arc::new(MemoryStore::default());
    let (connections, _) = Connections::load(&data, secrets.clone(), None, &[]);
    connections.save(password_profile("Moved", &first), SecretChange::Set { value: "pw".into() }).unwrap();

    assert_eq!(connect_and_run(&connections, "moved"), None, "the unchanged connection logs in");
    assert_eq!(first.seen.logins.load(SeqCst), 1);

    move_port(&data, &first, &second);
    let (again, _) = Connections::load(&data, secrets, None, &[]);
    let refusal = connect_and_run(&again, "moved");
    assert_eq!((second.seen.logins.load(SeqCst), second.seen.refused_logins.load(SeqCst)), (0, 0), "the other server saw no login");
    let refusal = refusal.expect("no target is built for the changed connection");
    assert!(refusal.contains("Moved: the saved password") && refusal.contains("save it again in the connection"), "{refusal}");
    assert!(!again.list()[0].has_secret, "the form offers to type one");
}

#[test]
fn a_password_an_earlier_version_saved_still_logs_in_without_being_typed_again() {
    let scratch = Scratch::new("auth-earlier");
    let (first, second) = (ssh_server::start(Options::password()), ssh_server::start(Options::password()));
    let data = data_folder(&scratch, &[&first, &second]);
    // What an earlier version left: the list and the keychain entry, and no record of the target.
    let mut list = holzwave_core::profiles::Profiles::default();
    let mut profile = password_profile("Earlier", &first);
    profile.id = "earlier".into();
    list.upsert(profile).unwrap();
    list.save(&data).unwrap();
    let secrets = Arc::new(MemoryStore::default());
    secrets.set("ssh:earlier", "pw").unwrap();

    let (connections, _) = Connections::load(&data, secrets.clone(), None, &[]);
    let record = std::fs::read_to_string(data.join(holzwave_core::secret_targets::FILE)).unwrap();
    assert!(!record.contains("\"pw\""), "the record holds no secret: {record}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(data.join(holzwave_core::secret_targets::FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert!(connections.list()[0].has_secret);
    assert_eq!(connect_and_run(&connections, "earlier"), None);
    assert_eq!(first.seen.logins.load(SeqCst), 1);

    // Removing the record while the list is changed does not get it made again from the changed list.
    std::fs::remove_file(data.join(holzwave_core::secret_targets::FILE)).unwrap();
    move_port(&data, &first, &second);
    let (again, _) = Connections::load(&data, secrets, None, &[]);
    let refusal = connect_and_run(&again, "earlier");
    assert_eq!((second.seen.logins.load(SeqCst), second.seen.refused_logins.load(SeqCst)), (0, 0), "the other server saw no login");
    assert!(refusal.is_some_and(|r| r.contains("save it again in the connection")));
}

// ---- what the key path names -----------------------------------------------------------------------------------

/// The reason a key login with `path` fails, with a server that would accept a login.
fn refused_key(server: &ssh_server::Server, path: PathBuf) -> String {
    let (link, mut out) = pane(server, key_auth(path.clone(), None));
    let line = failure_line(&mut out);
    assert!(line.contains(&format!("the key {} cannot be used: ", path.display())), "{line:?}");
    assert_eq!(link.state(), ConnState::Failed);
    Box::new(link).close().unwrap();
    line
}

#[cfg(unix)]
#[test]
fn a_pipe_as_the_key_file_fails_the_login_instead_of_waiting_for_a_writer() {
    let scratch = Scratch::new("auth-pipe");
    let server = ssh_server::start(Options::key(ssh_server::ed25519().public_key().clone()));
    let pipe = scratch.path().join("pipe");
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    // Should the login wait on the pipe after all, a writer ends the wait so that the test fails and does not hang.
    let writer = pipe.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(15));
        let _ = std::fs::OpenOptions::new().write(true).open(writer);
    });

    let line = refused_key(&server, pipe);
    assert!(line.contains("it is not a regular file"), "{line:?}");
    assert_no_login(&server);
}

#[test]
fn a_folder_as_the_key_file_is_refused_as_no_regular_file() {
    let scratch = Scratch::new("auth-folder");
    let server = ssh_server::start(Options::key(ssh_server::ed25519().public_key().clone()));
    let folder = scratch.path().join("folder");
    std::fs::create_dir(&folder).unwrap();
    let line = refused_key(&server, folder);
    assert!(line.contains("it is not a regular file"), "{line:?}");
    assert_no_login(&server);
}

#[test]
fn an_oversized_key_file_is_not_read() {
    let scratch = Scratch::new("auth-oversized");
    let key = ssh_server::ed25519();
    let server = ssh_server::start(Options::key(key.public_key().clone()));
    // A key the server knows, followed by more than the bound: it is not read, so it cannot log in.
    let padded = ssh_server::write_key(scratch.path(), "id_padded", &key, None);
    let mut text = std::fs::read(&padded).unwrap();
    text.resize(64 * 1024 + 1, b'\n');
    std::fs::write(&padded, text).unwrap();
    let line = refused_key(&server, padded);
    assert!(line.contains("it is larger than 64 KiB"), "{line:?}");
    assert_no_login(&server);
}

#[cfg(unix)]
#[test]
fn a_link_to_a_key_file_logs_in() {
    let scratch = Scratch::new("auth-link");
    let key = ssh_server::ed25519();
    let path = ssh_server::write_key(scratch.path(), "id_ed25519", &key, None);
    let link_path = scratch.path().join("linked");
    std::os::unix::fs::symlink(&path, &link_path).unwrap();
    let server = ssh_server::start(Options::key(key.public_key().clone()));

    let (link, mut out) = pane(&server, key_auth(link_path, None));
    out.until("welcome 0", 10);
    Box::new(link).close().unwrap();
}
