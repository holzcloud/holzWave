// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What each saved password or passphrase was saved for.
//!
//! A secret is filed in the keychain under the connection's id alone, and the file that says where the connection goes
//! can be edited, replaced or synced. So the target is written down when a secret is saved (the login method, and the
//! id, host, port and user of the connection and of every jump host on the way), and [`Profiles::ssh_target`] gives a
//! stored secret only to exactly that target.
//!
//! The record is `secret_targets.json` in the data folder. It holds no secret and the file is never synced; the sync sends
//! the target of a secret beside the secret, inside the encrypted file, and the other computer records that target and
//! never one it reads from a connection list. It is made once from
//! the connections an earlier version saved; the keychain entry [`RECORDED_ACCOUNT`] says that this has happened, so
//! that removing the file does not make it again from a connection list that may have changed.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::persist::{backup_bad, read_limited, write_atomic_private};
use crate::profiles::{Auth, Kind, MAX_JUMPS, Profiles, is_ssh_place};
use crate::secrets::SecretStore;

pub const FILE: &str = "secret_targets.json";

/// The most bytes of the record that are read; a full list of connections with full jump chains stays below it.
pub const MAX_BYTES: u64 = 1024 * 1024;

const VERSION: u32 = 1;

/// The keychain account whose presence says that this installation has a record. It holds no secret, and the sync cannot
/// write it: it accepts `ssh:` and `int:` accounts only.
pub const RECORDED_ACCOUNT: &str = "targets:recorded";

/// Said, after the connection's name, when its saved secret was saved for another target.
pub const MOVED_SECRET: &str =
    "the saved password or passphrase was saved for another host, port, user, jump host or login method; save it again in the connection";

/// One lock for every change of the file: the app and the sync thread both write it.
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One machine on the way. No `Debug`, here and below: a host has no place in a log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hop {
    id: String,
    host: String,
    port: u16,
    user: String,
}

/// Where a secret goes: the login method and the connection itself first, then each jump host in order.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    login: Auth,
    route: Vec<Hop>,
}

impl Target {
    /// The target of connection `id` as `list` has it now. `None` for a connection that uses no saved secret (not SSH, an
    /// agent or interactive login), one that is not in the list and one whose jump chain does not resolve.
    fn of(list: &Profiles, id: &str) -> Option<Self> {
        let first = list.get(id)?;
        if first.kind != Kind::Ssh || !matches!(first.auth, Auth::Key | Auth::Password) {
            return None;
        }
        let mut route = Vec::new();
        let mut at = first;
        loop {
            route.push(Hop { id: at.id.clone(), host: at.host.clone(), port: at.port, user: at.user.clone() });
            let Some(next) = &at.jump else { break };
            if route.len() > MAX_JUMPS {
                return None;
            }
            at = list.get(next)?;
        }
        Some(Self { login: first.auth, route })
    }

    /// Whether this is a target that a secret of connection `id` can have: a login that uses a saved secret, the connection
    /// itself first, no more jump hosts than a list allows, and every place one that a list accepts. A target that comes
    /// from another computer is asked this before it is used.
    pub(crate) fn is_for(&self, id: &str) -> bool {
        matches!(self.login, Auth::Key | Auth::Password)
            && (1..=MAX_JUMPS + 1).contains(&self.route.len())
            && self.route[0].id == id
            && self.route.iter().all(|hop| is_ssh_place(&hop.id, &hop.host, hop.port, &hop.user))
    }
}

#[derive(Serialize, Deserialize)]
struct Document {
    version: u32,
    targets: BTreeMap<String, Target>,
}

/// Whether the file is so large that what is not needed has to go, well before it would be too large to be read back.
fn outgrown(targets: &BTreeMap<String, Target>) -> bool {
    serde_json::to_vec_pretty(targets).map_or(true, |b| b.len() as u64 > MAX_BYTES / 2)
}

/// The record of one data folder. It is read from the file at each question, so what the sync writes counts at once.
pub struct SecretTargets {
    dir: PathBuf,
}

impl SecretTargets {
    pub fn new(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf() }
    }

    fn path(&self) -> PathBuf {
        self.dir.join(FILE)
    }

    /// What the file holds. No file, and a file that cannot be used (damaged, too large, of another version), hold
    /// nothing, so every stored secret is refused; an unusable file is kept as `.bad` first. A file that the system does
    /// not let us read is an error: what it holds is not known, so nothing may be written over it.
    fn read(&self) -> io::Result<BTreeMap<String, Target>> {
        let path = self.path();
        let document = match read_limited(&path, MAX_BYTES) {
            Ok(None) => return Ok(BTreeMap::new()),
            Ok(Some(bytes)) => serde_json::from_slice::<Document>(&bytes).ok().filter(|d| d.version == VERSION),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => None,
            Err(e) => return Err(e),
        };
        Ok(match document {
            Some(document) => document.targets,
            None => {
                let _ = backup_bad(&path);
                BTreeMap::new()
            }
        })
    }

    fn write(&self, targets: BTreeMap<String, Target>) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&Document { version: VERSION, targets }).map_err(io::Error::other)?;
        fs::create_dir_all(&self.dir)?;
        write_atomic_private(&self.path(), &bytes)
    }

    /// Whether the secret saved for connection `id` was saved for where `list` sends it now.
    pub fn matches(&self, list: &Profiles, id: &str) -> bool {
        let Some(now) = Target::of(list, id) else { return false };
        self.read().is_ok_and(|targets| targets.get(id) == Some(&now))
    }

    /// Write down, once, where the secrets saved before there was a record go: every connection of `list` that logs in
    /// with a password or a key. No secret is read. Nothing is done when a file is there, or when the keychain says that
    /// there was one before or cannot be asked (a later call tries again).
    pub fn record_earlier(&self, list: &Profiles, secrets: &dyn SecretStore) {
        let _guard = lock();
        if fs::symlink_metadata(self.path()).is_ok() {
            return;
        }
        let targets: BTreeMap<String, Target> =
            list.items.iter().filter_map(|p| Some((p.id.clone(), Target::of(list, &p.id)?))).collect();
        if targets.is_empty() || !matches!(secrets.get(RECORDED_ACCOUNT), Ok(None)) {
            return;
        }
        // The mark first: a record that could not be marked could be made a second time.
        if secrets.set(RECORDED_ACCOUNT, "1").is_err() {
            return;
        }
        if let Err(e) = self.write(targets) {
            let _ = secrets.delete(RECORDED_ACCOUNT);
            eprintln!("holzwave: cannot save {FILE}: {e}");
        }
    }

    /// Write down where the secrets just saved for `ids` go, as `list` has them. An id that has no such target loses its
    /// record.
    pub fn record(&self, list: &Profiles, ids: &[&str], secrets: &dyn SecretStore) -> io::Result<()> {
        let _guard = lock();
        let mut targets = self.read()?;
        for &id in ids {
            match Target::of(list, id) {
                Some(target) => targets.insert(id.to_owned(), target),
                None => targets.remove(id),
            };
        }
        // Connections that went without a word (a list edited by hand) are dropped.
        if outgrown(&targets) {
            targets.retain(|id, _| list.get(id).is_some());
        }
        self.write(targets)?;
        self.mark(secrets);
        Ok(())
    }

    /// What is recorded, by connection id.
    pub(crate) fn targets(&self) -> io::Result<BTreeMap<String, Target>> {
        self.read()
    }

    /// Record the given target of each connection of `given`, and remove the record of one that is given without a target,
    /// all in one write. The records of other connections stay. Afterwards there is a file, also when nothing is recorded:
    /// without one, the next start would make the record from the connection list ([`Self::record_earlier`]), which is not
    /// what these secrets were saved for.
    pub(crate) fn replace(&self, given: &BTreeMap<&str, Option<&Target>>, secrets: &dyn SecretStore) -> io::Result<()> {
        let _guard = lock();
        let mut targets = self.read()?;
        let mut changed = fs::symlink_metadata(self.path()).is_err();
        for (&id, &target) in given {
            if targets.get(id) == target {
                continue;
            }
            changed = true;
            match target {
                Some(target) => targets.insert(id.to_owned(), target.clone()),
                None => targets.remove(id),
            };
        }
        if changed {
            if outgrown(&targets) {
                targets.retain(|id, _| given.contains_key(id.as_str()));
            }
            self.write(targets)?;
        }
        self.mark(secrets);
        Ok(())
    }

    /// Say in the keychain that there is a record.
    fn mark(&self, secrets: &dyn SecretStore) {
        if matches!(secrets.get(RECORDED_ACCOUNT), Ok(None)) {
            let _ = secrets.set(RECORDED_ACCOUNT, "1");
        }
    }

    /// Forget the records of `ids`: their secrets are gone.
    pub fn remove(&self, ids: &[&str]) -> io::Result<()> {
        let _guard = lock();
        let mut targets = self.read()?;
        let before = targets.len();
        targets.retain(|id, _| !ids.contains(&id.as_str()));
        if targets.len() == before { Ok(()) } else { self.write(targets) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;
    use crate::connections::{Connections, SecretChange};
    use crate::profiles::Profile;
    use crate::secrets::MemoryStore;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("holzwave-targets-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn list() -> Profiles {
        let mut list = Profiles::default();
        for id in ["one", "two"] {
            let mut p = Profile::new(id, id, "host.example");
            p.user = "u".into();
            p.auth = Auth::Password;
            list.upsert(p).unwrap();
        }
        list
    }

    /// A list and both passwords as an earlier version left them.
    fn earlier(name: &str) -> (PathBuf, Arc<MemoryStore>) {
        let d = dir(name);
        list().save(&d).unwrap();
        let secrets = Arc::new(MemoryStore::default());
        for id in ["ssh:one", "ssh:two"] {
            secrets.set(id, "pw").unwrap();
        }
        (d, secrets)
    }

    fn load(d: &Path, secrets: &Arc<MemoryStore>) -> Connections {
        Connections::load(d, secrets.clone(), None, &[]).0
    }

    #[test]
    fn a_file_that_cannot_be_used_refuses_every_secret_is_kept_and_is_not_made_again() {
        let oversized = vec![b' '; usize::try_from(MAX_BYTES).unwrap() + 1];
        let unknown = br#"{"version":2,"targets":{}}"#.to_vec();
        for (tag, content) in [("garbage", b"not json".to_vec()), ("version", unknown), ("oversized", oversized)] {
            let (d, secrets) = earlier(tag);
            load(&d, &secrets);
            fs::write(d.join(FILE), &content).unwrap();
            let c = load(&d, &secrets);
            for id in ["one", "two"] {
                assert!(c.ssh_target(id).unwrap_err().to_string().contains(MOVED_SECRET), "{tag}: {id}");
            }
            assert_eq!(fs::read(d.join(format!("{FILE}.bad"))).unwrap(), content, "{tag}: the original is kept");
            // A secret saved now gets its record; the others are not filled in from the list.
            let one = c.list().remove(0).profile;
            c.save(one, SecretChange::Set { value: "new".into() }).unwrap();
            let c = load(&d, &secrets);
            assert!(c.ssh_target("one").is_ok(), "{tag}");
            assert!(c.ssh_target("two").is_err(), "{tag}");
            let _ = fs::remove_dir_all(&d);
        }
    }

    /// A store that cannot be read until it is opened.
    #[derive(Default)]
    struct Locked {
        open: AtomicBool,
        inner: MemoryStore,
    }

    impl SecretStore for Locked {
        fn get(&self, account: &str) -> crate::Result<Option<String>> {
            if !self.open.load(Ordering::SeqCst) {
                return Err(Error::Unsupported("locked".into()));
            }
            self.inner.get(account)
        }

        fn set(&self, account: &str, secret: &str) -> crate::Result<()> {
            self.inner.set(account, secret)
        }

        fn delete(&self, account: &str) -> crate::Result<()> {
            self.inner.delete(account)
        }
    }

    #[test]
    fn a_keychain_that_is_closed_at_the_start_is_recorded_when_it_opens() {
        let d = dir("locked");
        list().save(&d).unwrap();
        let store = Arc::new(Locked::default());
        store.inner.set("ssh:one", "pw").unwrap();
        let (c, _) = Connections::load(&d, store.clone(), None, &[]);
        assert!(!d.join(FILE).exists());
        assert!(c.ssh_target("one").unwrap_err().to_string().contains("locked"), "the store's own words");
        store.open.store(true, Ordering::SeqCst);
        assert!(c.ssh_target("one").is_ok());
        assert!(d.join(FILE).is_file());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_connection_list_that_was_reset_is_not_recorded() {
        let (d, secrets) = earlier("reset");
        fs::write(d.join("connections.json"), "not json").unwrap();
        let c = load(&d, &secrets);
        assert!(c.list().is_empty() && !d.join(FILE).exists());
        // With the list back in place the secrets are recorded at the next start.
        list().save(&d).unwrap();
        assert!(load(&d, &secrets).ssh_target("one").is_ok());
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn a_record_that_cannot_be_read_for_now_is_not_written_over() {
        use std::os::unix::fs::PermissionsExt;
        let (d, secrets) = earlier("closed");
        load(&d, &secrets);
        let before = fs::read(d.join(FILE)).unwrap();
        fs::set_permissions(d.join(FILE), fs::Permissions::from_mode(0o000)).unwrap();
        // A test that runs as root reads it all the same.
        if fs::read(d.join(FILE)).is_err() {
            let records = SecretTargets::new(&d);
            assert!(!records.matches(&list(), "one"), "nothing is given out while it cannot be read");
            assert!(records.record(&list(), &["one"], secrets.as_ref()).is_err());
            assert!(records.remove(&["one"]).is_err());
        }
        fs::set_permissions(d.join(FILE), fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(fs::read(d.join(FILE)).unwrap(), before);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_record_holds_the_route_and_nothing_secret() {
        let (d, secrets) = earlier("shape");
        load(&d, &secrets);
        let text = fs::read_to_string(d.join(FILE)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value["targets"]["one"],
            serde_json::json!({ "login": "password", "route": [{ "id": "one", "host": "host.example", "port": 22, "user": "u" }] })
        );
        assert_eq!(value["version"], 1);
        assert!(!text.contains("pw"), "{text}");
        assert_eq!(secrets.get(RECORDED_ACCOUNT).unwrap().as_deref(), Some("1"));
        let _ = fs::remove_dir_all(&d);
    }
}
