// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The connection manager: the saved connections, their secrets, and which pane runs which connection.
//!
//! This is everything the app shell needs and nothing of Tauri. The shell holds one [`Connections`], answers the
//! page's calls with its methods and, when it starts a pane, asks [`Connections::apply`] to turn the spec into an
//! SSH, WSL or Docker pane.
//!
//! Which pane runs which connection is kept in `pane_connections.json` next to `layout.json`, so a restart opens the
//! same panes on the same hosts. The file holds pane ids and connection ids only.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::conn::{ConnState, RemoteState, RemoteView};
use crate::layout::{LoadStatus, PaneId};
use crate::pane::PaneSpec;
use crate::platform::Os;
use crate::pool::{Connection, SessionPool};
use crate::persist::{backup_bad, read_limited, write_atomic_private};
use crate::profiles::{Auth, Kind, MAX_JUMPS, Profile, Profiles, keep_unread, no_connection};
use crate::secret_targets::SecretTargets;
use crate::secrets::SecretStore;
use crate::ssh::{HostKeyAnswer, HostKeyRound, PromptAnswer, PromptRound, Prompter, SshAuth, SshTarget};
use crate::sync::webdav::safe_segment;
use crate::{Error, Result};

pub const PANES_FILE: &str = "pane_connections.json";
const MAX_PANES_BYTES: u64 = 256 * 1024;
pub const KNOWN_HOSTS_FILE: &str = "known_hosts";

/// What the page says about a connection's secret when it saves the connection.
#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SecretChange {
    /// Leave what is stored as it is.
    Keep,
    /// Store this password or passphrase.
    Set { value: String },
    /// Remove what is stored.
    Clear,
}

impl std::fmt::Debug for SecretChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretChange::Keep => f.write_str("Keep"),
            SecretChange::Set { .. } => f.write_str("Set(<secret>)"),
            SecretChange::Clear => f.write_str("Clear"),
        }
    }
}

/// A connection as the page sees it: the profile and whether a secret is saved. The secret itself never leaves.
#[derive(Clone, Debug, Serialize)]
pub struct ProfileView {
    #[serde(flatten)]
    pub profile: Profile,
    pub has_secret: bool,
}

/// The answer of a save: the connection as the page sees it in the list ([`ProfileView`]), and what the list does not say.
#[derive(Clone, Debug, Serialize)]
pub struct SavedConnection {
    #[serde(flatten)]
    pub profile: Profile,
    pub has_secret: bool,
    /// The connection has a login without a saved secret now, and the secret of the one before could not be removed from the
    /// secret store. What the store said is not passed on.
    pub secret_left: bool,
}

/// The answer of a delete.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DeletedConnection {
    /// The connection is gone, and its secret could not be removed from the secret store.
    pub secret_left: bool,
}

/// Whether the login of `profile` may have a secret in the store.
fn may_have_a_secret(profile: &Profile) -> bool {
    profile.kind == Kind::Ssh && matches!(profile.auth, Auth::Password | Auth::Key)
}

/// The state of one pane's connection, for the pane header, the sidebar and the status line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConnView {
    pub pane: PaneId,
    pub profile: String,
    pub name: String,
    /// `connecting`, `connected`, `reconnecting`, `failed` or `closed`.
    pub state: &'static str,
    /// While reconnecting: attempt, attempts in all, seconds until the next one. Else 0.
    pub attempt: u32,
    pub of: u32,
    pub secs: u64,
    /// Only for a pane that shows a session of a holzWave server; left out of the answer for every other pane.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteConn>,
}

/// What a pane that shows a session of a server adds to its [`ConnView`]: who writes, which session, its grid, whether the
/// server holds older lines, and what the pane is busy with. Nothing here is a secret and nothing is text the server wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RemoteConn {
    /// This pane's own view of the right to write: `writing`, `watching` or `free`.
    pub writer: &'static str,
    /// The number of the session on the server.
    pub session: u32,
    /// The grid of the session in cells.
    pub cols: u16,
    pub rows: u16,
    /// Whether the server holds lines older than the ones this pane has.
    pub more: bool,
    /// What the pane is busy with: `attaching`, `loading_older`, `resyncing`, `input_dropped`, or the empty text when it shows
    /// the session.
    pub phase: &'static str,
    /// A key this pane typed was not sent, and it has not sent one since: the header says `Not sent`, beside the phase.
    pub not_sent: bool,
}

impl RemoteConn {
    /// The member for what the pane's link says now.
    pub fn of(view: &RemoteView) -> Self {
        let phase = match view.state {
            RemoteState::None => "",
            RemoteState::Attaching => "attaching",
            RemoteState::LoadingOlder => "loading_older",
            RemoteState::Resyncing => "resyncing",
            RemoteState::InputDropped => "input_dropped",
        };
        Self { writer: view.writer.word(), session: view.session, cols: view.cols, rows: view.rows, more: view.more, phase, not_sent: view.not_sent }
    }
}

/// The word and the numbers of a connection state, or `None` for a pane that has no connection.
fn state_parts(state: &ConnState) -> Option<(&'static str, u32, u32, u64)> {
    Some(match state {
        ConnState::Local => return None,
        ConnState::Connecting => ("connecting", 0, 0, 0),
        ConnState::Connected => ("connected", 0, 0, 0),
        ConnState::Reconnecting { attempt, of, in_secs } => ("reconnecting", *attempt, *of, *in_secs),
        ConnState::Failed => ("failed", 0, 0, 0),
        ConnState::Closed => ("closed", 0, 0, 0),
    })
}

impl ConnView {
    pub fn new(pane: PaneId, profile: &Profile, state: &ConnState) -> Option<Self> {
        let (name, attempt, of, secs) = state_parts(state)?;
        Some(Self { pane, profile: profile.id.clone(), name: profile.name.clone(), state: name, attempt, of, secs, remote: None })
    }

    /// The view of a pane that shows a session of a server: `host` is the name of the server (its host and nothing more),
    /// the profile id is empty because a server is not a saved connection, and `remote` is what the pane's link says. A
    /// link that reports no state of its own yet reads as `connecting`.
    pub fn remote(pane: PaneId, host: &str, state: &ConnState, remote: RemoteConn) -> Self {
        let (name, attempt, of, secs) = state_parts(state).unwrap_or(("connecting", 0, 0, 0));
        Self { pane, profile: String::new(), name: host.to_owned(), state: name, attempt, of, secs, remote: Some(remote) }
    }
}

/// Said when a WSL connection is assigned or started anywhere but on Windows: `wsl.exe` exists there only.
pub const WSL_ONLY_ON_WINDOWS: &str = "WSL connections open on Windows only.";

/// Said when a Docker connection is assigned or started on Android: it starts the `docker` program, which a phone does
/// not have.
pub const DOCKER_NOT_ON_ANDROID: &str = "Docker connections are not available on Android.";

/// Said when a password or passphrase is saved for a connection that logs in through the ssh-agent.
pub const AGENT_HAS_NO_SECRET: &str = "an agent login has no password or passphrase";

/// Said when a password or code is saved for a connection whose login is answered by the person each time.
pub const INTERACTIVE_HAS_NO_SECRET: &str = "an interactive login has no saved password or code";

/// The assignments in the file at `path`. A file that cannot be used is kept as `.bad` before the next change writes it
/// anew; so is a usable one when `list_was_reset`, because every assignment is dropped then.
fn read_panes(path: &Path, list_was_reset: bool) -> HashMap<PaneId, String> {
    let (map, kept) = match read_limited(path, MAX_PANES_BYTES) {
        Ok(None) => return HashMap::new(),
        Ok(Some(bytes)) => match serde_json::from_slice::<HashMap<String, String>>(&bytes) {
            Ok(map) => (map, if list_was_reset { backup_bad(path).map(drop) } else { Ok(()) }),
            Err(_) => (HashMap::new(), backup_bad(path).map(drop)),
        },
        Err(e) => (HashMap::new(), keep_unread(path, &e)),
    };
    if let Err(e) = kept {
        eprintln!("holzwave: cannot keep a copy of {PANES_FILE}: {e}");
    }
    map.into_iter().filter_map(|(k, v)| k.parse::<PaneId>().ok().map(|k| (k, v))).collect()
}

/// The prompter of one saved connection: it puts the connection's id into every round before it goes on to the program's
/// prompter, so the dialog names the connection from the person's own list and never by what the server calls itself. A
/// jump host's login has its own, with the jump host's id.
struct ProfilePrompter {
    profile: String,
    inner: Arc<dyn Prompter>,
}

impl Prompter for ProfilePrompter {
    fn ask(&self, mut round: PromptRound) -> PromptAnswer {
        round.connection.clone_from(&self.profile);
        self.inner.ask(round)
    }

    fn confirm_host_key(&self, mut round: HostKeyRound) -> HostKeyAnswer {
        round.connection.clone_from(&self.profile);
        self.inner.confirm_host_key(round)
    }
}

pub struct Connections {
    dir: PathBuf,
    /// The OS the connections open on: a WSL connection is refused unless it is Windows. A field so a test can say it.
    os: Os,
    home: Option<PathBuf>,
    profiles: Mutex<Profiles>,
    secrets: Arc<dyn SecretStore>,
    /// What each saved secret was saved for.
    records: SecretTargets,
    /// `connections.json` could not be used at the start, so the list is not what the secrets were saved for.
    list_was_reset: bool,
    panes: Mutex<HashMap<PaneId, String>>,
    /// Numbers the snapshots of `panes`, taken under its lock: a later one has a larger number.
    snapshots: AtomicU64,
    /// The number of the newest snapshot that is on disk. Held while the file is written.
    save_gate: Mutex<u64>,
    /// Counts the saves and deletes, so what was made from a connection (a file source) knows when it is out of date.
    generation: AtomicU64,
    /// The SSH connection of each saved profile, shared by the file browser, the monitor and the agent's commands.
    pool: Arc<SessionPool>,
    /// Who asks the person when a login of an interactive connection has questions. Set once by the program.
    prompter: Mutex<Option<Arc<dyn Prompter>>>,
}

impl Connections {
    /// Read `connections.json` and `pane_connections.json` from `dir`. `live_panes` are the panes of the layout: an
    /// assignment of any other pane, or to a connection that no longer exists, is dropped.
    pub fn load(dir: &Path, secrets: Arc<dyn SecretStore>, home: Option<PathBuf>, live_panes: &[PaneId]) -> (Self, LoadStatus) {
        let (profiles, status) = Profiles::load(dir);
        let list_was_reset = matches!(status, LoadStatus::Reset(_));
        let mut panes = read_panes(&dir.join(PANES_FILE), list_was_reset);
        panes.retain(|pane, id| live_panes.contains(pane) && profiles.get(id).is_some());
        let records = SecretTargets::new(dir);
        let me = Self { dir: dir.to_path_buf(), os: Os::current(), home, profiles: Mutex::new(profiles), secrets, records, list_was_reset, panes: Mutex::new(panes), snapshots: AtomicU64::new(0), save_gate: Mutex::new(0), generation: AtomicU64::new(0), pool: SessionPool::new(), prompter: Mutex::new(None) };
        me.record_earlier(&me.profiles());
        (me, status)
    }

    /// The same connections as if they ran on `os` (the seam the tests use; [`load`](Self::load) takes the real OS).
    #[must_use]
    pub fn for_os(mut self, os: Os) -> Self {
        self.os = os;
        self
    }

    /// The refusal of a connection that cannot open on this OS: a WSL profile off Windows and a Docker profile on
    /// Android. The profile stays in the list and in the sync (one made on Windows must survive on a Mac); only opening
    /// it is refused.
    fn check_opens_here(&self, profile: &Profile) -> Result<()> {
        if profile.kind == Kind::Wsl && self.os != Os::Windows {
            return Err(Error::Unsupported(WSL_ONLY_ON_WINDOWS.into()));
        }
        if profile.kind == Kind::Docker && self.os == Os::Android {
            return Err(Error::Unsupported(DOCKER_NOT_ON_ANDROID.into()));
        }
        Ok(())
    }

    /// Whether connection `id` can be opened on this OS, said before a tab is made for it.
    pub fn ensure_opens_here(&self, id: &str) -> Result<()> {
        match self.profiles().get(id) {
            Some(profile) => self.check_opens_here(profile),
            None => Err(no_connection(id)),
        }
    }

    fn profiles(&self) -> std::sync::MutexGuard<'_, Profiles> {
        self.profiles.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Have the secrets of an earlier version recorded against `list`, before anything changes it or uses one of them. It
    /// does something once in the life of an installation, at the first call that finds the keychain open.
    fn record_earlier(&self, list: &Profiles) {
        if !self.list_was_reset {
            self.records.record_earlier(list, self.secrets.as_ref());
        }
    }

    fn panes(&self) -> std::sync::MutexGuard<'_, HashMap<PaneId, String>> {
        self.panes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Who asks the person: the questions of a keyboard-interactive login (a one-time code, a PAM prompt) and whether to
    /// trust a host key seen for the first time. Takes effect for the targets made after it; the program sets it once,
    /// before any connection is used. With none set such a login and such a key fail with a sentence instead of asking.
    pub fn set_prompter(&self, prompter: Arc<dyn Prompter>) {
        *self.prompter.lock().unwrap_or_else(PoisonError::into_inner) = Some(prompter);
    }

    /// Put a prompter that stamps its profile's id into `target` and into every host of its jump chain: for the question
    /// about a new host key, and for the login where it is interactive. `id` is the profile `target` was made from.
    fn stamp_prompters(&self, profiles: &Profiles, id: &str, target: &mut SshTarget) {
        let Some(inner) = self.prompter.lock().unwrap_or_else(PoisonError::into_inner).clone() else { return };
        let (mut id, mut target) = (id, target);
        loop {
            let stamped: Arc<dyn Prompter> = Arc::new(ProfilePrompter { profile: id.to_owned(), inner: inner.clone() });
            if let SshAuth::Interactive { prompter } = &mut target.auth {
                *prompter = Some(stamped.clone());
            }
            target.host_key_prompter = Some(stamped);
            let Some(next) = profiles.get(id).and_then(|p| p.jump.as_deref()) else { return };
            let Some(jump) = target.jump.as_deref_mut() else { return };
            (id, target) = (next, jump);
        }
    }

    /// What the connection `id` is called and where it goes, as the person saved it: the name and the host for the title
    /// of a login dialog. Never from a server.
    pub fn identity_of(&self, id: &str) -> Option<(String, String)> {
        self.profiles().get(id).filter(|p| p.kind == Kind::Ssh).map(|p| (p.name.clone(), p.host.clone()))
    }

    fn view(&self, list: &Profiles, profile: &Profile) -> ProfileView {
        // An agent or interactive login has no secret and the keychain is not asked.
        if profile.kind == Kind::Ssh && matches!(profile.auth, Auth::Agent | Auth::Interactive) {
            return ProfileView { profile: profile.clone(), has_secret: false };
        }
        // A keychain that cannot be read counts as no secret: the list must still show. A secret that was saved for another
        // target counts as none too, so the form offers to type one.
        let has_secret = self.secrets.get(&profile.secret_account()).ok().flatten().is_some()
            && (profile.kind != Kind::Ssh || self.records.matches(list, &profile.id));
        ProfileView { profile: profile.clone(), has_secret }
    }

    /// Whether a connection with this id exists.
    pub fn contains(&self, id: &str) -> bool {
        self.profiles().get(id).is_some()
    }

    /// Changes whenever a connection is saved or deleted.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// The kind of connection `id`: the shell checks with it that a monitor of another computer names an SSH connection.
    pub fn kind_of(&self, id: &str) -> Option<Kind> {
        self.profiles().get(id).map(|p| p.kind)
    }

    /// The name of connection `id`.
    pub fn label_of(&self, id: &str) -> Option<String> {
        self.profiles().get(id).map(|p| p.name.clone())
    }

    /// The SSH target of connection `id`, with its login from the keychain and its jump hosts. For the file sources.
    pub fn ssh_target(&self, id: &str) -> Result<crate::ssh::SshTarget> {
        let profiles = self.profiles().clone();
        self.record_earlier(&profiles);
        let known = self.dir.join(KNOWN_HOSTS_FILE);
        let mut target = profiles.ssh_target(id, self.secrets.as_ref(), &self.records, self.home.as_deref(), &known)?;
        self.stamp_prompters(&profiles, id, &mut target);
        Ok(target)
    }

    /// The shared SSH connection of profile `id` for the current version of the connection list: the one login that the
    /// file browser, the monitor and the agent's commands use. A save or delete makes the next call build a new one.
    /// The keychain is read only when the pool has none for this version yet.
    pub fn session(&self, id: &str) -> Result<Arc<Connection>> {
        self.pool.connection(id, self.generation(), || {
            let label = self.label_of(id).unwrap_or_else(|| id.to_owned());
            Ok((label, self.ssh_target(id)?))
        })
    }

    /// Every saved connection.
    pub fn list(&self) -> Vec<ProfileView> {
        let profiles = self.profiles().clone();
        self.record_earlier(&profiles);
        profiles.items.iter().map(|p| self.view(&profiles, p)).collect()
    }

    /// Add or change a connection and its secret. An id that is empty is made from the name. Validated as a whole;
    /// nothing is written when it does not validate. The keychain is written before the file, and rolled back when the
    /// file cannot be written.
    ///
    /// An agent login has no secret: a password or passphrase for it is refused before anything is written, and the
    /// keychain entry an earlier login of the connection left is removed once the file is saved (the keychain is not read).
    /// The change stands when that entry cannot be removed, and the answer says so.
    pub fn save(&self, mut profile: Profile, secret: SecretChange) -> Result<SavedConnection> {
        // Before the id is made from the name and before the view goes back to the page.
        profile.clean_name();
        let mut profiles = self.profiles();
        self.record_earlier(&profiles);
        if profile.id.trim().is_empty() {
            profile.id = profiles.fresh_id(&profile.name);
        }
        let account = profile.secret_account();
        // An agent or an interactive login has no secret to keep.
        let agent = matches!(profile.auth, Auth::Agent | Auth::Interactive) && profile.kind == Kind::Ssh;
        if agent && matches!(secret, SecretChange::Set { .. }) {
            let why = if profile.auth == Auth::Agent { AGENT_HAS_NO_SECRET } else { INTERACTIVE_HAS_NO_SECRET };
            return Err(Error::Unsupported(why.into()));
        }
        let mut next = profiles.clone();
        next.upsert(profile.clone())?;
        if agent {
            next.save(&self.dir).map_err(Error::Io)?;
            // Not an error when it cannot be removed: the person is told and can clear it from the keychain. The record of its
            // target goes in both cases, so a secret that stays is never used again.
            let removed = self.secrets.delete(&account);
            let secret_left = removed.is_err() && profiles.get(&profile.id).is_some_and(may_have_a_secret);
            let _ = self.records.remove(&[&profile.id]);
            *profiles = next;
            drop(profiles);
            self.generation.fetch_add(1, Ordering::SeqCst);
            return Ok(SavedConnection { profile, has_secret: false, secret_left });
        }
        // With `Keep` the keychain is not touched, so there is nothing to read and nothing to put back.
        let changes = !matches!(secret, SecretChange::Keep);
        let previous_secret = if changes { self.secrets.get(&account).ok().flatten() } else { None };
        match &secret {
            SecretChange::Keep => {}
            SecretChange::Set { value } if !value.is_empty() => self.secrets.set(&account, value)?,
            SecretChange::Set { .. } | SecretChange::Clear => self.secrets.delete(&account)?,
        }
        if let Err(e) = next.save(&self.dir) {
            // Put the keychain back as it was. A secret that could not be read before is not put back and the new one does
            // not stay: it was typed for a connection that was not saved.
            if changes {
                let _ = match &previous_secret {
                    Some(old) => self.secrets.set(&account, old),
                    None => self.secrets.delete(&account),
                };
            }
            return Err(Error::Io(e));
        }
        // Only a new secret moves the record: with `Keep` the old one stays where it was saved for.
        let recorded = match &secret {
            SecretChange::Keep => Ok(()),
            SecretChange::Set { value } if !value.is_empty() => self.records.record(&next, &[&profile.id], self.secrets.as_ref()),
            SecretChange::Set { .. } | SecretChange::Clear => self.records.remove(&[&profile.id]),
        };
        let list = next.clone();
        *profiles = next;
        drop(profiles);
        self.generation.fetch_add(1, Ordering::SeqCst);
        recorded.map_err(Error::Io)?;
        let ProfileView { profile, has_secret } = self.view(&list, &profile);
        Ok(SavedConnection { profile, has_secret, secret_left: false })
    }

    /// Remove a connection, its secret and the assignment of its panes (those panes keep running; they are local
    /// shells again after a restart). The connection is gone also when its secret could not be removed; the answer says so.
    pub fn delete(&self, id: &str) -> Result<DeletedConnection> {
        let mut profiles = self.profiles();
        // Before the connections that used this one as a jump host lose it: their secrets were saved for the old route.
        self.record_earlier(&profiles);
        let mut next = profiles.clone();
        if !next.remove(id) {
            return Err(no_connection(id));
        }
        next.save(&self.dir)?;
        let account = format!("ssh:{id}");
        let removed = self.secrets.delete(&account);
        let secret_left = removed.is_err() && profiles.get(id).is_some_and(may_have_a_secret);
        // In both cases: without a record of its target a secret that stays is never used again.
        let _ = self.records.remove(&[id]);
        *profiles = next;
        drop(profiles);
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.panes().retain(|_, v| v != id);
        self.save_panes();
        Ok(DeletedConnection { secret_left })
    }

    /// Delete the keychain entries `ssh:<id>` of the connections that went (another computer deleted them). Only an id
    /// that is a safe name of at most 64 bytes is used and only an account that starts with `ssh:` is touched; a missing
    /// entry is fine and any other error is left for the next start to try again.
    pub fn forget_secrets(&self, ids: &[String]) {
        for id in ids {
            if id.len() <= 64 && safe_segment(id) {
                let _ = self.secrets.delete(&format!("ssh:{id}"));
                let _ = self.records.remove(&[id]);
            }
        }
    }

    /// Say that `pane` runs connection `id`. Takes effect when the pane is started.
    pub fn assign(&self, pane: PaneId, id: &str) -> Result<()> {
        self.ensure_opens_here(id)?;
        self.panes().insert(pane, id.to_owned());
        self.save_panes();
        Ok(())
    }

    /// A pane is gone: its assignment goes with it.
    pub fn forget(&self, pane: PaneId) {
        if self.panes().remove(&pane).is_some() {
            self.save_panes();
        }
    }

    /// The connection `pane` runs, if it runs one.
    pub fn profile_of(&self, pane: PaneId) -> Option<Profile> {
        let id = self.panes().get(&pane).cloned()?;
        self.profiles().get(&id).cloned()
    }

    /// The connection `id` and the jump hosts in front of it, nearest first, as they are saved now. Empty for an unknown
    /// id and never longer than a login may be.
    pub fn route_of(&self, id: &str) -> Vec<Profile> {
        let profiles = self.profiles();
        let next = |p: &&Profile| p.jump.as_deref().and_then(|jump| profiles.get(jump));
        std::iter::successors(profiles.get(id), next).take(MAX_JUMPS + 1).cloned().collect()
    }

    /// Turn `spec` into the pane of connection `pane` is assigned to. A pane without one is left as it is. Fails when
    /// the connection cannot be made up (a jump host that is missing, a keychain that cannot be read).
    pub fn apply(&self, pane: PaneId, spec: &mut PaneSpec) -> Result<()> {
        let Some(profile) = self.profile_of(pane) else { return Ok(()) };
        let profiles = self.profiles().clone();
        self.check_opens_here(&profile)?;
        self.record_earlier(&profiles);
        match profile.kind {
            Kind::Ssh => {
                let known = self.dir.join(KNOWN_HOSTS_FILE);
                let mut target = profiles.ssh_target(&profile.id, self.secrets.as_ref(), &self.records, self.home.as_deref(), &known)?;
                self.stamp_prompters(&profiles, &profile.id, &mut target);
                spec.ssh = Some(target);
                // The pane's shell takes a channel of the profile's one login, shared with its files and commands.
                spec.ssh_connection = Some(self.session(&profile.id)?);
            }
            Kind::Wsl | Kind::Docker => {
                let command = profiles
                    .local_command(&profile.id)
                    .ok_or_else(|| Error::Unsupported(format!("{} has no command", profile.name)))?;
                spec.program = command.program;
                spec.args = command.args;
            }
        }
        Ok(())
    }

    /// The connection views of the panes that have one, from their current states.
    pub fn views(&self, states: impl IntoIterator<Item = (PaneId, ConnState)>) -> Vec<ConnView> {
        let panes = self.panes().clone();
        let profiles = self.profiles();
        let mut out: Vec<ConnView> = states
            .into_iter()
            .filter_map(|(pane, state)| {
                let profile = profiles.get(panes.get(&pane)?)?;
                ConnView::new(pane, profile, &state)
            })
            .collect();
        out.sort_by_key(|v| v.pane);
        out
    }

    /// Write the assignments as they are now. Panes close on threads of their own, so saves run at the same time: a
    /// snapshot that is older than the one on disk is dropped, and the file never goes back.
    fn save_panes(&self) {
        let (map, snapshot) = {
            let panes = self.panes();
            let map: HashMap<String, String> = panes.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
            (map, self.snapshots.fetch_add(1, Ordering::Relaxed) + 1)
        };
        let mut written = self.save_gate.lock().unwrap_or_else(PoisonError::into_inner);
        if snapshot <= *written {
            return;
        }
        let text = serde_json::to_string_pretty(&map).unwrap_or_else(|_| "{}".into());
        match fs::create_dir_all(&self.dir).and_then(|()| write_atomic_private(&self.dir.join(PANES_FILE), text.as_bytes())) {
            Ok(()) => *written = snapshot,
            Err(e) => eprintln!("holzwave: cannot save {PANES_FILE}: {e}"),
        }
    }
}

/// The home directory for `~/` in key paths, from the environment.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::Auth;
    use crate::secrets::MemoryStore;
    use crate::ssh::SshAuth;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("holzwave-conns-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn profile(name: &str) -> Profile {
        let mut p = Profile::new("", name, "host.example.org");
        p.user = "holz".into();
        p.auth = Auth::Password;
        p
    }

    fn manager(d: &Path, live: &[PaneId]) -> (Connections, Arc<MemoryStore>) {
        let secrets = Arc::new(MemoryStore::default());
        let (c, _) = Connections::load(d, secrets.clone(), Some(PathBuf::from("/home/holz")), live);
        (c, secrets)
    }

    #[test]
    fn a_refusal_names_only_the_start_of_an_id_that_is_no_connection() {
        let d = dir("long-id");
        let (c, _) = manager(&d, &[]);
        let id = "x".repeat(10_000);
        for refusal in [c.ensure_opens_here(&id).unwrap_err(), c.delete(&id).unwrap_err()] {
            let text = refusal.to_string();
            assert!(text.ends_with(&format!("no connection {}", "x".repeat(40))), "{} bytes", text.len());
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_new_connection_is_saved_under_its_cleaned_name_and_an_id_made_from_it() {
        let d = dir("clean-name");
        let (c, _) = manager(&d, &[]);
        let view = c.save(profile("My\u{200B}Server\u{202E}"), SecretChange::Keep).unwrap();
        assert_eq!((view.profile.name.as_str(), view.profile.id.as_str()), ("MyServer", "myserver"));
        assert_eq!(c.list()[0].profile.name, "MyServer");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn closing_many_panes_at_once_leaves_the_file_equal_to_the_map() {
        let d = dir("close-many");
        let panes: Vec<PaneId> = (1..=32).collect();
        for round in 0..20 {
            let (c, _) = manager(&d, &[]);
            c.panes().extend(panes.iter().map(|&pane| (pane, "talos".to_owned())));
            c.save_panes();
            // Each pane's own thread says that it is gone, as happens when a tab or a window closes.
            let start = std::sync::Barrier::new(panes.len());
            std::thread::scope(|scope| {
                for &pane in &panes {
                    let (c, start) = (&c, &start);
                    scope.spawn(move || {
                        start.wait();
                        c.forget(pane);
                    });
                }
            });
            let saved: HashMap<String, String> = serde_json::from_slice(&fs::read(d.join(PANES_FILE)).unwrap()).unwrap();
            assert!(saved.is_empty(), "round {round}: the file still names {} panes that are gone", saved.len());
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn forget_secrets_deletes_exactly_the_named_accounts() {
        let d = dir("forget");
        let (c, secrets) = manager(&d, &[]);
        for account in ["ssh:web", "ssh:db", "ai:key", "web", "ssh:a/b", "ssh:..", "ssh:x:y"] {
            secrets.set(account, "s3cret").unwrap();
        }
        c.forget_secrets(&["web".to_owned(), "gone".to_owned()]);
        assert_eq!(secrets.get("ssh:web").unwrap(), None, "the named account goes; a missing one is fine");
        assert_eq!(secrets.get("ssh:db").unwrap().as_deref(), Some("s3cret"));
        assert_eq!(secrets.get("ai:key").unwrap().as_deref(), Some("s3cret"), "an account that is not a connection is never touched");
        assert_eq!(secrets.get("web").unwrap().as_deref(), Some("s3cret"));
        // An id that is not a safe name is ignored, whatever account it would build.
        let long = "a".repeat(65);
        c.forget_secrets(&["a/b".into(), "..".into(), "x:y".into(), String::new(), long, "..".into()]);
        for account in ["ssh:a/b", "ssh:..", "ssh:x:y"] {
            assert_eq!(secrets.get(account).unwrap().as_deref(), Some("s3cret"), "{account}");
        }
        c.forget_secrets(&["db".into()]);
        assert_eq!(secrets.get("ssh:db").unwrap(), None);
    }

    #[test]
    fn a_saved_connection_gets_an_id_and_its_password_goes_to_the_keychain_only() {
        let d = dir("save");
        let (c, secrets) = manager(&d, &[]);
        let view = c.save(profile("My Server"), SecretChange::Set { value: "hunter2".into() }).unwrap();
        assert_eq!(view.profile.id, "my-server");
        assert!(view.has_secret);
        assert_eq!(secrets.get("ssh:my-server").unwrap().as_deref(), Some("hunter2"));
        assert!(!fs::read_to_string(d.join("connections.json")).unwrap().contains("hunter2"));
        // Keep leaves it, Clear removes it.
        assert!(c.save(view.profile.clone(), SecretChange::Keep).unwrap().has_secret);
        assert!(!c.save(view.profile, SecretChange::Clear).unwrap().has_secret);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_invalid_connection_changes_nothing() {
        let d = dir("invalid");
        let (c, secrets) = manager(&d, &[]);
        let mut bad = profile("Bad");
        bad.host = "has blank".into();
        assert!(c.save(bad, SecretChange::Set { value: "pw".into() }).is_err());
        assert!(c.list().is_empty());
        assert_eq!(secrets.get("ssh:bad").unwrap(), None, "no secret is stored for a connection that was refused");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_pane_runs_its_connection_and_it_survives_a_restart() {
        let d = dir("assign");
        let (c, _) = manager(&d, &[1, 2]);
        let id = c.save(profile("Talos"), SecretChange::Set { value: "pw".into() }).unwrap().profile.id;
        c.assign(2, &id).unwrap();
        assert!(c.assign(1, "missing").is_err());
        let mut spec = PaneSpec::new("sh", 80, 24);
        c.apply(1, &mut spec).unwrap();
        assert!(spec.ssh.is_none(), "an unassigned pane stays local");
        c.apply(2, &mut spec).unwrap();
        let target = spec.ssh.clone().unwrap();
        assert_eq!(target.host, "host.example.org");
        assert!(matches!(target.auth, SshAuth::Password(ref p) if p == "pw"));
        assert_eq!(target.known_hosts, d.join("known_hosts"));

        // A restart: the same panes, the same hosts; a pane that is not in the layout any more is dropped.
        let secrets = Arc::new(MemoryStore::default());
        let (again, _) = Connections::load(&d, secrets, None, &[2]);
        assert_eq!(again.profile_of(2).unwrap().id, id);
        let (fewer, _) = Connections::load(&d, Arc::new(MemoryStore::default()), None, &[1]);
        assert!(fewer.profile_of(2).is_none());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn deleting_a_connection_removes_its_secret_and_its_panes() {
        let d = dir("delete");
        let (c, secrets) = manager(&d, &[5]);
        let id = c.save(profile("Gone"), SecretChange::Set { value: "pw".into() }).unwrap().profile.id;
        c.assign(5, &id).unwrap();
        c.delete(&id).unwrap();
        assert!(c.list().is_empty());
        assert_eq!(secrets.get(&format!("ssh:{id}")).unwrap(), None);
        assert!(c.profile_of(5).is_none());
        assert!(c.delete(&id).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_views_follow_the_state_and_skip_local_panes() {
        let d = dir("views");
        let (c, _) = manager(&d, &[1, 2, 3]);
        let id = c.save(profile("Talos"), SecretChange::Keep).unwrap().profile.id;
        c.assign(2, &id).unwrap();
        c.assign(3, &id).unwrap();
        let views = c.views([
            (1, ConnState::Local),
            (2, ConnState::Reconnecting { attempt: 2, of: 5, in_secs: 3 }),
            (3, ConnState::Failed),
        ]);
        assert_eq!(views.len(), 2);
        assert_eq!((views[0].pane, views[0].state, views[0].attempt, views[0].of, views[0].secs), (2, "reconnecting", 2, 5, 3));
        assert_eq!(views[1].state, "failed");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn apply_sets_the_connection_and_the_target() {
        let d = dir("apply-conn");
        let (c, _) = manager(&d, &[1, 2, 3]);
        let id = c.save(profile("Talos"), SecretChange::Set { value: "pw".into() }).unwrap().profile.id;
        c.assign(2, &id).unwrap();
        c.assign(3, &id).unwrap();
        let (mut local, mut one, mut two) = (PaneSpec::new("sh", 80, 24), PaneSpec::new("sh", 80, 24), PaneSpec::new("sh", 80, 24));
        c.apply(1, &mut local).unwrap();
        assert!(local.ssh.is_none() && local.ssh_connection.is_none(), "an unassigned pane stays local");
        c.apply(2, &mut one).unwrap();
        c.apply(3, &mut two).unwrap();
        assert_eq!(one.ssh.as_ref().unwrap().host, "host.example.org", "the target is kept for every reader of `ssh`");
        let (a, b) = (one.ssh_connection.clone().unwrap(), two.ssh_connection.clone().unwrap());
        assert!(Arc::ptr_eq(&a, &b), "the panes of one profile share one connection");
        assert!(Arc::ptr_eq(&a, &c.session(&id).unwrap()), "and it is the one the files and the commands use");
        assert_eq!(a.target().host, "host.example.org");
        let shown = format!("{one:?}");
        assert!(!shown.contains("pw\""), "the Debug of a spec shows no password: {shown}");

        // A Docker profile gives neither a target nor a connection.
        let mut p = Profile::new("", "Web", "web-1");
        p.kind = Kind::Docker;
        let docker = c.save(p, SecretChange::Keep).unwrap().profile.id;
        c.assign(1, &docker).unwrap();
        let mut spec = PaneSpec::new("sh", 80, 24);
        c.apply(1, &mut spec).unwrap();
        assert!(spec.ssh.is_none() && spec.ssh_connection.is_none());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_docker_connection_changes_the_program_not_the_transport() {
        let d = dir("docker");
        let (c, _) = manager(&d, &[7]);
        let mut p = Profile::new("", "Web", "web-1");
        p.kind = Kind::Docker;
        let id = c.save(p, SecretChange::Keep).unwrap().profile.id;
        c.assign(7, &id).unwrap();
        let mut spec = PaneSpec::new("zsh", 80, 24);
        c.apply(7, &mut spec).unwrap();
        assert!(spec.ssh.is_none());
        assert_eq!(spec.program, "docker");
        assert_eq!(spec.args, ["exec", "-it", "web-1", "sh"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_kind_of_a_connection_is_known_by_its_id() {
        let d = dir("kind");
        let (c, _) = manager(&d, &[]);
        let ssh = c.save(profile("Talos"), SecretChange::Set { value: "pw".into() }).unwrap().profile.id;
        let mut wsl = Profile::new("", "Box", "Ubuntu");
        wsl.kind = Kind::Wsl;
        let wsl = c.save(wsl, SecretChange::Keep).unwrap().profile.id;
        assert_eq!(c.kind_of(&ssh), Some(Kind::Ssh));
        assert_eq!(c.kind_of(&wsl), Some(Kind::Wsl));
        assert_eq!(c.kind_of("nope"), None);
        let _ = fs::remove_dir_all(&d);
    }

    fn wsl_profile() -> Profile {
        let mut p = Profile::new("", "Box", "Ubuntu");
        p.kind = Kind::Wsl;
        p
    }

    #[test]
    fn a_wsl_connection_is_refused_off_windows() {
        for os in [Os::Macos, Os::Linux] {
            let d = dir(&format!("wsl-{}", os.name()));
            let (c, _) = manager(&d, &[3, 4]);
            let c = c.for_os(os);
            let id = c.save(wsl_profile(), SecretChange::Keep).unwrap().profile.id;
            let err = c.assign(3, &id).unwrap_err().to_string();
            assert!(err.contains(WSL_ONLY_ON_WINDOWS), "{os:?}: {err}");
            assert!(c.profile_of(3).is_none());
            assert!(!d.join(PANES_FILE).exists(), "nothing is written for a refused assignment");
            // The profile itself stays in the list.
            assert_eq!(c.list().len(), 1);

            // An older file (a profile that was assigned on Windows) is read, and applying it is refused.
            fs::write(d.join(PANES_FILE), format!("{{\"4\":\"{id}\"}}")).unwrap();
            let (again, _) = Connections::load(&d, Arc::new(MemoryStore::default()), None, &[3, 4]);
            let again = again.for_os(os);
            let mut spec = PaneSpec::new("sh", 80, 24);
            let err = again.apply(4, &mut spec).unwrap_err().to_string();
            assert!(err.contains(WSL_ONLY_ON_WINDOWS), "{os:?}: {err}");
            assert_eq!(spec.program, "sh", "the pane stays a local shell");
            let _ = fs::remove_dir_all(&d);
        }
        let d = dir("wsl-windows");
        let (c, _) = manager(&d, &[3]);
        let c = c.for_os(Os::Windows);
        let id = c.save(wsl_profile(), SecretChange::Keep).unwrap().profile.id;
        c.assign(3, &id).unwrap();
        let mut spec = PaneSpec::new("pwsh", 80, 24);
        c.apply(3, &mut spec).unwrap();
        assert_eq!(spec.program, "wsl.exe");
        assert_eq!(spec.args, ["-d", "Ubuntu"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn android_opens_neither_wsl_nor_docker_and_still_opens_ssh() {
        let d = dir("android-dropped");
        let (c, _) = manager(&d, &[1, 2, 3]);
        let c = c.for_os(Os::Android);
        let wsl = c.save(wsl_profile(), SecretChange::Keep).unwrap().profile.id;
        let mut docker = Profile::new("", "Web", "web-1");
        docker.kind = Kind::Docker;
        let docker = c.save(docker, SecretChange::Keep).unwrap().profile.id;
        let ssh = c.save(profile("Talos"), SecretChange::Set { value: "pw".into() }).unwrap().profile.id;
        let err = c.assign(1, &wsl).unwrap_err().to_string();
        assert!(err.contains(WSL_ONLY_ON_WINDOWS), "{err}");
        let err = c.assign(2, &docker).unwrap_err().to_string();
        assert!(err.contains(DOCKER_NOT_ON_ANDROID), "{err}");
        assert!(c.ensure_opens_here(&wsl).is_err() && c.ensure_opens_here(&docker).is_err());
        assert!(c.ensure_opens_here(&ssh).is_ok());
        // The profiles stay in the list and in the sync; only opening them is refused.
        assert_eq!(c.list().len(), 3);
        c.assign(3, &ssh).unwrap();
        let mut spec = PaneSpec::new("sh", 80, 24);
        c.apply(3, &mut spec).unwrap();
        assert!(spec.ssh.is_some());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn docker_and_ssh_connections_are_not_gated() {
        for os in [Os::Macos, Os::Linux, Os::Windows] {
            let d = dir(&format!("ungated-{}", os.name()));
            let (c, _) = manager(&d, &[1, 2]);
            let c = c.for_os(os);
            let ssh = c.save(profile("Talos"), SecretChange::Set { value: "pw".into() }).unwrap().profile.id;
            let mut docker = Profile::new("", "Web", "web-1");
            docker.kind = Kind::Docker;
            let docker = c.save(docker, SecretChange::Keep).unwrap().profile.id;
            c.assign(1, &ssh).unwrap();
            c.assign(2, &docker).unwrap();
            let mut spec = PaneSpec::new("sh", 80, 24);
            c.apply(1, &mut spec).unwrap();
            assert!(spec.ssh.is_some());
            let mut spec = PaneSpec::new("sh", 80, 24);
            c.apply(2, &mut spec).unwrap();
            assert_eq!(spec.program, "docker");
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_pane_file_that_cannot_be_used_is_kept_before_it_is_written_again() {
        let too_big = vec![b' '; usize::try_from(MAX_PANES_BYTES).unwrap() + 1];
        for (tag, content) in [("garbage", b"not json".to_vec()), ("oversized", too_big)] {
            let d = dir(&format!("panes-{tag}"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join(PANES_FILE), &content).unwrap();
            let (c, _) = manager(&d, &[1]);
            let id = c.save(profile("Talos"), SecretChange::Keep).unwrap().profile.id;
            c.assign(1, &id).unwrap();
            assert!(fs::read(d.join("pane_connections.json.bad")).unwrap() == content, "{tag}: the original is kept");
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn the_assignments_are_kept_when_the_connection_list_was_reset() {
        let d = dir("panes-reset");
        let (c, _) = manager(&d, &[1]);
        let id = c.save(profile("Talos"), SecretChange::Keep).unwrap().profile.id;
        c.assign(1, &id).unwrap();
        let assigned = fs::read(d.join(PANES_FILE)).unwrap();
        fs::write(d.join("connections.json"), "not json").unwrap();
        let (again, _) = manager(&d, &[1]);
        let other = again.save(profile("Other"), SecretChange::Keep).unwrap().profile.id;
        again.assign(1, &other).unwrap();
        assert_eq!(fs::read(d.join("pane_connections.json.bad")).unwrap(), assigned, "the list's copy has its assignments beside it");
        let _ = fs::remove_dir_all(&d);
    }

    /// A store whose next read can be refused, as a keychain does when the person does not allow it.
    #[derive(Default)]
    struct RefusesARead {
        refuse: std::sync::atomic::AtomicBool,
        inner: MemoryStore,
    }

    impl SecretStore for RefusesARead {
        fn get(&self, account: &str) -> Result<Option<String>> {
            if self.refuse.swap(false, Ordering::SeqCst) {
                return Err(Error::Unsupported("refused".into()));
            }
            self.inner.get(account)
        }

        fn set(&self, account: &str, secret: &str) -> Result<()> {
            self.inner.set(account, secret)
        }

        fn delete(&self, account: &str) -> Result<()> {
            self.inner.delete(account)
        }
    }

    #[test]
    fn a_save_that_cannot_write_the_file_leaves_a_secret_it_did_not_change() {
        for refuse in [false, true] {
            let d = dir(&format!("rollback-{refuse}"));
            let secrets = Arc::new(RefusesARead::default());
            let (c, _) = Connections::load(&d, secrets.clone(), None, &[]);
            let saved = c.save(profile("Talos"), SecretChange::Set { value: "pw".into() }).unwrap().profile;
            // The file cannot be written: a folder stands in its place.
            fs::remove_file(d.join("connections.json")).unwrap();
            fs::create_dir_all(d.join("connections.json").join("in-the-way")).unwrap();
            secrets.refuse.store(refuse, Ordering::SeqCst);
            assert!(c.save(saved, SecretChange::Keep).is_err());
            assert_eq!(secrets.inner.get("ssh:talos").unwrap().as_deref(), Some("pw"), "refuse={refuse}");
            let _ = fs::remove_dir_all(&d);
        }
    }

    /// A store that removes nothing, as a locked keychain does.
    #[derive(Default)]
    struct KeepsEverything {
        unlocked: std::sync::atomic::AtomicBool,
        inner: MemoryStore,
    }

    impl SecretStore for KeepsEverything {
        fn get(&self, account: &str) -> Result<Option<String>> {
            self.inner.get(account)
        }

        fn set(&self, account: &str, secret: &str) -> Result<()> {
            self.inner.set(account, secret)
        }

        fn delete(&self, account: &str) -> Result<()> {
            if self.unlocked.load(Ordering::SeqCst) {
                return self.inner.delete(account);
            }
            Err(Error::Unsupported("the words of the store about hunter2".into()))
        }
    }

    fn with_login(id: &str, auth: Auth) -> Profile {
        let key_path = if auth == Auth::Key { "/home/holz/.ssh/id" } else { "" };
        Profile { id: id.into(), auth, key_path: key_path.into(), ..profile(id) }
    }

    #[test]
    fn a_secret_that_cannot_be_removed_is_said_and_the_change_stands() {
        let d = dir("secret-left");
        let secrets = Arc::new(KeepsEverything::default());
        let (c, _) = Connections::load(&d, secrets.clone(), None, &[]);
        let pw = || SecretChange::Set { value: "hunter2".into() };
        for auth in [Auth::Password, Auth::Key] {
            for next in [Auth::Agent, Auth::Interactive] {
                c.save(with_login("web", auth), pw()).unwrap();
                let saved = c.save(with_login("web", next), SecretChange::Keep).unwrap();
                assert_eq!((saved.secret_left, saved.has_secret, saved.profile.auth), (true, false, next), "{auth:?}");
                let said = format!("{saved:?}{}", serde_json::to_string(&saved).unwrap());
                assert!(!said.contains("hunter2") && !said.contains("the words of the store"), "{said}");
                // What stayed is not the secret of a login that comes back.
                assert!(!c.save(with_login("web", auth), SecretChange::Keep).unwrap().has_secret);
            }
            c.save(with_login("web", auth), pw()).unwrap();
            assert_eq!(c.delete("web").unwrap(), DeletedConnection { secret_left: true }, "{auth:?}");
            assert!(!c.contains("web"));
            assert_eq!(secrets.inner.get("ssh:web").unwrap().as_deref(), Some("hunter2"));
            assert!(!c.save(with_login("web", auth), SecretChange::Keep).unwrap().has_secret, "{auth:?}: a new connection of that name");
            c.delete("web").unwrap();
        }

        // `Clear` and `Set` report the store's refusal, as they always did, and change nothing.
        c.save(with_login("web", Auth::Password), pw()).unwrap();
        assert!(c.save(with_login("web", Auth::Password), SecretChange::Clear).is_err());
        assert!(c.list()[0].has_secret);
        // The list does not have the member.
        assert!(serde_json::to_value(c.list()).unwrap()[0].get("secret_left").is_none());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn no_secret_is_said_to_be_left_when_there_was_none_or_it_was_removed() {
        let d = dir("secret-not-left");
        let secrets = Arc::new(KeepsEverything::default());
        let (c, _) = Connections::load(&d, secrets.clone(), None, &[]);
        // The store refuses, and the connection had no login with a secret.
        for auth in [Auth::Agent, Auth::Interactive] {
            assert!(!c.save(with_login("new", auth), SecretChange::Keep).unwrap().secret_left, "a new connection");
            assert!(!c.save(with_login("new", auth), SecretChange::Keep).unwrap().secret_left, "{auth:?} before");
            assert!(!c.delete("new").unwrap().secret_left);
        }
        for kind in [Kind::Wsl, Kind::Docker] {
            let other = Profile { kind, ..Profile::new("box", "Box", "web-1") };
            assert!(!c.save(other, SecretChange::Keep).unwrap().secret_left, "{kind:?}");
            assert!(!c.delete("box").unwrap().secret_left, "{kind:?}");
        }

        // The store removes what it is asked to, or has nothing to remove.
        secrets.unlocked.store(true, Ordering::SeqCst);
        for secret in [SecretChange::Set { value: "pw".into() }, SecretChange::Keep] {
            assert!(!c.save(with_login("web", Auth::Password), secret.clone()).unwrap().secret_left);
            assert!(!c.save(with_login("web", Auth::Agent), SecretChange::Keep).unwrap().secret_left);
            assert_eq!(secrets.inner.get("ssh:web").unwrap(), None);
            c.save(with_login("web", Auth::Password), secret).unwrap();
            assert!(!c.delete("web").unwrap().secret_left);
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn the_connection_files_are_readable_by_their_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("modes");
        fs::create_dir_all(&d).unwrap();
        // Files an earlier version left readable by everyone are replaced by private ones at the next write.
        for file in ["connections.json", PANES_FILE] {
            fs::write(d.join(file), if file == PANES_FILE { "{}" } else { "{\"version\":1,\"items\":[]}" }).unwrap();
            fs::set_permissions(d.join(file), fs::Permissions::from_mode(0o644)).unwrap();
        }
        let (c, _) = manager(&d, &[1]);
        let id = c.save(profile("Talos"), SecretChange::Keep).unwrap().profile.id;
        c.assign(1, &id).unwrap();
        for file in ["connections.json", PANES_FILE] {
            assert_eq!(fs::metadata(d.join(file)).unwrap().permissions().mode() & 0o777, 0o600, "{file}");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_secret_change_never_prints_the_secret() {
        let change = SecretChange::Set { value: "hunter2".into() };
        assert!(!format!("{change:?}").contains("hunter2"));
    }

    #[test]
    fn the_view_of_a_saved_connection_has_no_remote_member_and_its_json_is_what_it_was() {
        let profile = Profile::new("web-1", "Web", "web.example.org");
        let view = ConnView::new(4, &profile, &ConnState::Connected).unwrap();
        assert_eq!(view.remote, None);
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            serde_json::json!({ "pane": 4, "profile": "web-1", "name": "Web", "state": "connected", "attempt": 0, "of": 0, "secs": 0 })
        );
        assert!(ConnView::new(4, &profile, &ConnState::Local).is_none(), "a local pane has no view");
    }

    #[test]
    fn the_view_of_a_pane_of_a_server_session_names_the_host_and_says_who_writes() {
        use crate::remote::proto::WriterView;
        let seen = |writer, state| RemoteView { session: 7, writer, cols: 120, rows: 40, more: true, state, dropped_input: 3, not_sent: false };
        let view =
            ConnView::remote(9, "hw.example.test", &ConnState::Connected, RemoteConn::of(&seen(WriterView::Writing, RemoteState::None)));
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            serde_json::json!({
                "pane": 9, "profile": "", "name": "hw.example.test", "state": "connected", "attempt": 0, "of": 0, "secs": 0,
                "remote": { "writer": "writing", "session": 7, "cols": 120, "rows": 40, "more": true, "phase": "", "not_sent": false }
            })
        );
        // A key this pane could not send is a member of its own beside the phase, so the header can say it together with a state.
        let mut typed = seen(WriterView::Watching, RemoteState::Attaching);
        typed.not_sent = true;
        let remote = RemoteConn::of(&typed);
        assert!(remote.not_sent, "the member copies what the link says");
        assert_eq!(remote.phase, "attaching");
        let json = serde_json::to_value(ConnView::remote(9, "h", &ConnState::Connecting, remote)).unwrap();
        assert_eq!(json["remote"]["not_sent"], serde_json::json!(true));
        assert_eq!(json["remote"]["phase"], serde_json::json!("attaching"));
        // Every word of the member, and the states of the connection it rides on.
        let words: Vec<(&str, &str)> = [
            (WriterView::Watching, RemoteState::Attaching),
            (WriterView::Free, RemoteState::LoadingOlder),
            (WriterView::Writing, RemoteState::Resyncing),
            (WriterView::Writing, RemoteState::InputDropped),
        ]
        .into_iter()
        .map(|(writer, state)| {
            let remote = RemoteConn::of(&seen(writer, state));
            (remote.writer, remote.phase)
        })
        .collect();
        assert_eq!(
            words,
            [("watching", "attaching"), ("free", "loading_older"), ("writing", "resyncing"), ("writing", "input_dropped")]
        );
        let remote = RemoteConn::of(&seen(WriterView::Free, RemoteState::None));
        let states: Vec<(&str, u32, u32, u64)> = [
            ConnState::Local,
            ConnState::Connecting,
            ConnState::Reconnecting { attempt: 2, of: 5, in_secs: 3 },
            ConnState::Failed,
            ConnState::Closed,
        ]
        .iter()
        .map(|state| {
            let view = ConnView::remote(9, "h", state, remote.clone());
            (view.state, view.attempt, view.of, view.secs)
        })
        .collect();
        assert_eq!(
            states,
            [("connecting", 0, 0, 0), ("connecting", 0, 0, 0), ("reconnecting", 2, 5, 3), ("failed", 0, 0, 0), ("closed", 0, 0, 0)],
            "a link that has said nothing yet reads as connecting, never as a local pane"
        );
    }

    // ---- a saved secret stays with its target ----------------------------------------------------------------

    use crate::secret_targets::{FILE as TARGETS_FILE, MOVED_SECRET};

    /// `inner` behind the jump host `bastion`, both with a saved password; `spare` is a third host that looks like the jump
    /// host in every field but its id.
    fn chain(name: &str) -> (PathBuf, Connections, Arc<MemoryStore>) {
        let d = dir(name);
        let (c, secrets) = manager(&d, &[]);
        let host = |name: &str, host: &str| {
            let mut p = profile(name);
            p.host = host.into();
            p
        };
        for (name, address) in [("bastion", "bastion.example"), ("spare", "bastion.example")] {
            c.save(host(name, address), SecretChange::Set { value: format!("{name}-pw") }).unwrap();
        }
        let mut inner = host("inner", "inner.example");
        inner.jump = Some("bastion".into());
        inner.key_path = "/keys/id".into();
        c.save(inner, SecretChange::Set { value: "inner-pw".into() }).unwrap();
        (d, c, secrets)
    }

    /// Change the connection `id` in the file as an editor would, and load the folder again.
    fn edited(d: &Path, secrets: &Arc<MemoryStore>, id: &str, change: impl FnOnce(&mut Profile)) -> Connections {
        let mut list = Profiles::load(d).0;
        change(list.items.iter_mut().find(|p| p.id == id).unwrap());
        list.save(d).unwrap();
        Connections::load(d, secrets.clone(), None, &[]).0
    }

    fn refusal(c: &Connections, id: &str) -> String {
        c.ssh_target(id).expect_err("the saved secret does not go there").to_string()
    }

    fn has_secret(c: &Connections, id: &str) -> bool {
        c.list().iter().find(|v| v.profile.id == id).unwrap().has_secret
    }

    #[test]
    fn every_change_of_the_target_refuses_the_saved_secret() {
        type Change = fn(&mut Profile);
        let changes: [(&str, &str, Change); 8] = [
            ("host", "inner", |p| p.host = "other.example".into()),
            ("port", "inner", |p| p.port = 2222),
            ("user", "inner", |p| p.user = "root".into()),
            ("login", "inner", |p| p.auth = Auth::Key),
            ("jump-id", "inner", |p| p.jump = Some("spare".into())),
            ("jump-host", "bastion", |p| p.host = "other.example".into()),
            ("jump-port", "bastion", |p| p.port = 2222),
            ("jump-user", "bastion", |p| p.user = "root".into()),
        ];
        for (tag, id, change) in changes {
            let (d, c, secrets) = chain(&format!("moved-{tag}"));
            assert!(c.ssh_target("inner").is_ok() && has_secret(&c, "inner"), "{tag}: before the change");
            let again = edited(&d, &secrets, id, change);
            let text = refusal(&again, "inner");
            assert!(text.contains("inner: ") && text.contains(MOVED_SECRET), "{tag}: {text}");
            assert!(!text.contains("inner-pw"), "{tag}: {text}");
            assert!(!has_secret(&again, "inner"), "{tag}: the form offers to type one");
            assert_eq!(secrets.get("ssh:inner").unwrap().as_deref(), Some("inner-pw"), "{tag}: nothing is deleted");
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_passphrase_is_never_sent_as_a_password_after_the_login_method_changed() {
        let d = dir("passphrase");
        let (c, secrets) = manager(&d, &[]);
        let mut keyed = profile("keyed");
        keyed.auth = Auth::Key;
        keyed.key_path = "/keys/id".into();
        c.save(keyed, SecretChange::Set { value: "the-passphrase".into() }).unwrap();
        assert!(matches!(c.ssh_target("keyed").unwrap().auth, SshAuth::Key { passphrase: Some(_), .. }));
        let again = edited(&d, &secrets, "keyed", |p| p.auth = Auth::Password);
        assert!(refusal(&again, "keyed").contains(MOVED_SECRET));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_key_login_with_nothing_saved_is_not_held_back_by_a_change() {
        let d = dir("bare-key");
        let (c, secrets) = manager(&d, &[]);
        let mut keyed = profile("keyed");
        keyed.auth = Auth::Key;
        keyed.key_path = "/keys/id".into();
        c.save(keyed, SecretChange::Keep).unwrap();
        let again = edited(&d, &secrets, "keyed", |p| p.host = "other.example".into());
        assert!(matches!(again.ssh_target("keyed").unwrap().auth, SshAuth::Key { passphrase: None, .. }));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn keeping_the_secret_does_not_move_it_and_saving_it_again_does() {
        let (d, c, _) = chain("keep");
        let mut inner = c.list().into_iter().find(|v| v.profile.id == "inner").unwrap().profile;
        inner.host = "other.example".into();
        assert!(!c.save(inner.clone(), SecretChange::Keep).unwrap().has_secret);
        assert!(refusal(&c, "inner").contains(MOVED_SECRET));
        assert!(!c.save(inner.clone(), SecretChange::Keep).unwrap().has_secret, "a second save records nothing either");
        assert!(c.save(inner, SecretChange::Set { value: "new-pw".into() }).unwrap().has_secret);
        assert!(matches!(c.ssh_target("inner").unwrap().auth, SshAuth::Password(ref p) if p == "new-pw"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_jump_hosts_secret_is_checked_against_the_jump_hosts_own_record() {
        let (d, c, secrets) = chain("jump-own");
        // `inner` asks the store for nothing, so only the jump host's own record can speak.
        let mut inner = c.list().into_iter().find(|v| v.profile.id == "inner").unwrap().profile;
        inner.auth = Auth::Agent;
        inner.key_path = String::new();
        c.save(inner, SecretChange::Keep).unwrap();
        assert!(c.ssh_target("inner").is_ok());
        let again = edited(&d, &secrets, "bastion", |p| p.host = "other.example".into());
        let text = refusal(&again, "inner");
        assert!(text.contains("bastion: ") && text.contains(MOVED_SECRET), "{text}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_record_goes_with_the_secret() {
        type Removal = fn(&Connections, Profile);
        let removals: [(&str, Removal); 5] = [
            ("clear", |c, p| drop(c.save(p, SecretChange::Clear).unwrap())),
            ("delete", |c, p| assert!(!c.delete(&p.id).unwrap().secret_left)),
            ("forget", |c, p| c.forget_secrets(&[p.id])),
            ("agent", |c, mut p| {
                p.auth = Auth::Agent;
                p.key_path = String::new();
                drop(c.save(p, SecretChange::Keep).unwrap());
            }),
            ("interactive", |c, mut p| {
                p.auth = Auth::Interactive;
                drop(c.save(p, SecretChange::Keep).unwrap());
            }),
        ];
        for (tag, remove) in removals {
            let (d, c, _) = chain(&format!("gone-{tag}"));
            let recorded = |d: &Path| fs::read_to_string(d.join(TARGETS_FILE)).unwrap().contains("\"inner\": {");
            assert!(recorded(&d), "{tag}: before");
            let inner = c.list().into_iter().find(|v| v.profile.id == "inner").unwrap().profile;
            remove(&c, inner);
            assert!(!recorded(&d), "{tag}: the record is gone with the secret");
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn deleting_a_jump_host_asks_for_the_secrets_behind_it_again() {
        let (d, c, _) = chain("jump-deleted");
        c.delete("bastion").unwrap();
        assert!(refusal(&c, "inner").contains(MOVED_SECRET), "the password would now go there directly");
        let _ = fs::remove_dir_all(&d);
    }
}
