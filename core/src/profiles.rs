// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! `connections.json`: the saved connections (SSH hosts, WSL distributions, Docker containers), typed and validated.
//!
//! A profile holds everything that is not secret: the host, the user, the path of a key file, the jump host, the
//! reconnect policy. The password or key passphrase is in the OS keychain ([`crate::secrets`]) under the account
//! [`Profile::secret_account`] and is never in this file, so the file can be synced and shared without leaking a login.
//! A stored secret is given only to the target it was saved for ([`crate::secret_targets`]).
//!
//! The file is read with a size limit and written atomically like the other documents ([`crate::persist`]). A
//! profile that does not validate is dropped on load with a note, and the file is kept as `.bad` first.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::engine::sanitize_program_text;
use crate::layout::LoadStatus;
use crate::persist::{backup_bad, bad_path, read_error_words, read_limited, write_atomic_private};
use crate::secret_targets::{MOVED_SECRET, SecretTargets};
use crate::secrets::SecretStore;
use crate::ssh::{HostKeyPolicy, Reconnect, SshAuth, SshTarget};
use crate::{Error, Result};

pub const FILE: &str = "connections.json";
pub const MAX_BYTES: u64 = 1024 * 1024;
pub const MAX_PROFILES: usize = 256;
/// The most jump hosts in a chain.
pub const MAX_JUMPS: usize = 3;
const MAX_TEXT: usize = 256;
const VERSION: u32 = 1;

/// The embeddings, overrides and isolates of the text direction, and the line and paragraph separators: no command and no
/// file name needs one, and with one a field reads as another text than it holds.
fn reorders(c: char) -> bool {
    matches!(u32::from(c), 0x2028..=0x202E | 0x2066..=0x2069)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A shell on another machine over SSH.
    #[default]
    Ssh,
    /// A WSL distribution on this machine (Windows).
    Wsl,
    /// A shell in a running Docker container.
    Docker,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    /// A private key file, with a passphrase from the keychain if it has one.
    #[default]
    Key,
    /// A password from the keychain.
    Password,
    /// The user's ssh-agent signs the login. Nothing is stored for the connection; `key_path` may name a public key file
    /// that picks one of the agent's keys. Never a fallback: a connection uses the login it names.
    Agent,
    /// The server asks the questions (a password prompt of PAM, a one-time code, a token's challenge) and the person answers
    /// each time they connect. Nothing is stored for the connection.
    Interactive,
}

fn default_port() -> u16 {
    22
}
fn default_attempts() -> u32 {
    5
}
fn default_delay() -> u32 {
    3
}
fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// A stable id: lowercase letters, digits, `-` and `_`.
    pub id: String,
    /// What the user calls it.
    pub name: String,
    #[serde(default)]
    pub kind: Kind,
    /// SSH: the host name or address. WSL: the distribution. Docker: the container name or id.
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub auth: Auth,
    /// The private key file (SSH with a key). A `~/` start is the home directory. With the agent login it may name a public
    /// key file that picks one of the agent's keys.
    #[serde(default)]
    pub key_path: String,
    /// The id of the profile to go through first.
    #[serde(default)]
    pub jump: Option<String>,
    /// A line typed into the shell once it runs.
    #[serde(default)]
    pub startup: String,
    #[serde(default = "default_attempts")]
    pub reconnect_attempts: u32,
    #[serde(default = "default_delay")]
    pub reconnect_delay_secs: u32,
    /// Docker: the shell to start in the container; empty is `sh`.
    #[serde(default)]
    pub shell: String,
    /// SSH: the person allows the `wsh` tunnel on this host. Off unless ticked, and left out of the file when off, so
    /// an older file and its sync read the same as before.
    #[serde(default, skip_serializing_if = "is_false")]
    pub wsh: bool,
}

impl Profile {
    pub fn new(id: impl Into<String>, name: impl Into<String>, host: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind: Kind::Ssh,
            host: host.into(),
            port: 22,
            user: String::new(),
            auth: Auth::Key,
            key_path: String::new(),
            jump: None,
            startup: String::new(),
            reconnect_attempts: 5,
            reconnect_delay_secs: 3,
            shell: String::new(),
            wsh: false,
        }
    }

    /// Remove from the name, which is only ever shown, what hides or reorders text. Returns whether it changed. The other
    /// fields are what a connection is made with and are never rewritten; [`Profile::problem`] refuses controls in them,
    /// and what hides or reorders text where a person has to read it.
    pub fn clean_name(&mut self) -> bool {
        let name = sanitize_program_text(&self.name);
        let changed = name != self.name;
        self.name = name;
        changed
    }

    /// The keychain account of this profile's password or passphrase.
    pub fn secret_account(&self) -> String {
        format!("ssh:{}", self.id)
    }

    /// Why this profile cannot be used, or `None`. Does not look at other profiles (see [`Profiles::validate`]).
    pub fn problem(&self) -> Option<String> {
        if let Some(p) = id_problem(&self.id)
            .or_else(|| text_problem("the name", &self.name, true))
            .or_else(|| host_problem(&self.host))
            .or_else(|| user_problem(&self.user))
        {
            return Some(p);
        }
        for (label, value) in [("the key path", &self.key_path), ("the startup line", &self.startup), ("the shell", &self.shell)] {
            if let Some(p) = text_problem(label, value, false) {
                return Some(p);
            }
        }
        for (label, value) in [("the startup line", &self.startup), ("the shell", &self.shell), ("the key path", &self.key_path)] {
            if value.chars().any(reorders) {
                return Some(format!("{label} holds a character that reorders text"));
            }
        }
        // `docker exec` takes it as the command; refused all the same, so that does not rest on how it reads its options.
        if self.shell.starts_with('-') {
            return Some("the shell starts with a dash".into());
        }
        if self.wsh && self.kind != Kind::Ssh {
            return Some("wsh only applies to SSH".into());
        }
        match self.kind {
            Kind::Ssh => {
                if let Some(p) = login_problem(self.port, &self.user) {
                    return Some(p);
                }
                if self.auth == Auth::Key && self.key_path.trim().is_empty() {
                    return Some("a login with a key needs the key file".into());
                }
                if self.reconnect_attempts > 100 || self.reconnect_delay_secs > 3600 {
                    return Some("the reconnect policy is out of range (100 attempts, 3600 seconds)".into());
                }
            }
            Kind::Wsl | Kind::Docker => {
                if self.jump.is_some() {
                    return Some("a jump host only applies to SSH".into());
                }
            }
        }
        None
    }
}

fn text_problem(label: &str, value: &str, required: bool) -> Option<String> {
    if required && value.trim().is_empty() {
        return Some(format!("{label} is empty"));
    }
    if value.len() > MAX_TEXT || value.chars().any(char::is_control) {
        return Some(format!("{label} is longer than {MAX_TEXT} bytes or holds a control character"));
    }
    None
}

fn id_problem(id: &str) -> Option<String> {
    let usable = (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    (!usable).then(|| "the id must be 1 to 64 characters of a-z, 0-9, - and _".into())
}

/// The person is asked about the host and the user by these very words, so they must read as what they are.
fn hides(label: &str, value: &str) -> Option<String> {
    (sanitize_program_text(value) != value).then(|| format!("{label} holds a character that hides or reorders text"))
}

fn host_problem(host: &str) -> Option<String> {
    text_problem("the host", host, true)
        .or_else(|| {
            (host.chars().any(char::is_whitespace) || host.starts_with('-')).then(|| "the host has a blank or starts with a dash".into())
        })
        .or_else(|| hides("the host", host))
}

fn user_problem(user: &str) -> Option<String> {
    text_problem("the user", user, false).or_else(|| hides("the user", user))
}

/// What an SSH login needs besides the host.
fn login_problem(port: u16, user: &str) -> Option<String> {
    if port == 0 {
        return Some("the port is 0".into());
    }
    user.trim().is_empty().then(|| "the user is empty".into())
}

/// Whether a list of connections could hold an SSH connection with this id, host, port and user: the same rules as
/// [`Profile::problem`], for a place that names a connection and is not one.
pub(crate) fn is_ssh_place(id: &str, host: &str, port: u16, user: &str) -> bool {
    id_problem(id).or_else(|| host_problem(host)).or_else(|| user_problem(user)).or_else(|| login_problem(port, user)).is_none()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profiles {
    pub version: u32,
    pub items: Vec<Profile>,
}

impl Default for Profiles {
    fn default() -> Self {
        Self { version: VERSION, items: Vec::new() }
    }
}

/// What a target needs to know of the computer it is made on.
#[derive(Clone, Copy)]
struct Computer<'a> {
    home: Option<&'a Path>,
    known_hosts: &'a Path,
    /// Whether a path is read by the rules of Windows.
    windows: bool,
}

/// The program and arguments that open a WSL or Docker profile in a local PTY, or `None` for SSH.
pub struct LocalCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl Profiles {
    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.items.iter().find(|p| p.id == id)
    }

    /// Why the list cannot be used, or `None`: every profile valid, ids unique, jumps existing, no loop, not too deep.
    pub fn validate(&self) -> Option<String> {
        if self.items.len() > MAX_PROFILES {
            return Some(format!("more than {MAX_PROFILES} connections"));
        }
        let mut seen = HashSet::new();
        for p in &self.items {
            if let Some(why) = p.problem() {
                return Some(format!("{}: {why}", p.id));
            }
            if !seen.insert(p.id.as_str()) {
                return Some(format!("{}: the id is used twice", p.id));
            }
        }
        for p in &self.items {
            let mut depth = 0;
            let mut at = p;
            while let Some(next) = &at.jump {
                depth += 1;
                if depth > MAX_JUMPS {
                    return Some(format!("{}: more than {MAX_JUMPS} jump hosts, or a loop", p.id));
                }
                match self.get(next) {
                    Some(n) if n.kind == Kind::Ssh => at = n,
                    Some(_) => return Some(format!("{}: the jump host {next} is not an SSH connection", p.id)),
                    None => return Some(format!("{}: the jump host {next} does not exist", p.id)),
                }
            }
        }
        None
    }

    /// Add or replace a profile. The list is left as it was when the result would not validate.
    pub fn upsert(&mut self, mut profile: Profile) -> Result<()> {
        profile.clean_name();
        let before = self.clone();
        match self.items.iter_mut().find(|p| p.id == profile.id) {
            Some(slot) => *slot = profile,
            None => self.items.push(profile),
        }
        match self.validate() {
            None => Ok(()),
            Some(why) => {
                *self = before;
                Err(Error::Unsupported(why))
            }
        }
    }

    /// Remove a profile. Profiles that use it as a jump host lose that jump; it is the caller's call to confirm first.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|p| p.id != id);
        for p in &mut self.items {
            if p.jump.as_deref() == Some(id) {
                p.jump = None;
            }
        }
        self.items.len() != before
    }

    /// An id for a new profile made from `name`: lowercase, dashes, and a number if it is taken.
    pub fn fresh_id(&self, name: &str) -> String {
        let mut base: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() { c } else { '-' })
            .collect();
        base = base.trim_matches('-').chars().take(48).collect();
        if base.is_empty() {
            base = "host".into();
        }
        let mut id = base.clone();
        let mut n = 2;
        while self.get(&id).is_some() {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    }

    /// The SSH target of profile `id`, with its login resolved through `secrets` and its jump hosts, or the reason it
    /// cannot be made. `home` is what a `~/` at the start of a key path means and where the person's own known hosts are
    /// (read only); `known_hosts` is the file of host keys that holzWave writes.
    ///
    /// A stored password or passphrase is used only when `records` says that it was saved for exactly this target; a jump
    /// host's against the jump host's own.
    ///
    /// On Windows a key file on a network share is refused here, before anything has touched it (see
    /// [`on_a_network_share`]).
    pub fn ssh_target(
        &self,
        id: &str,
        secrets: &dyn SecretStore,
        records: &SecretTargets,
        home: Option<&Path>,
        known_hosts: &Path,
    ) -> Result<SshTarget> {
        self.target_behind(0, id, secrets, records, Computer { home, known_hosts, windows: cfg!(windows) })
    }

    /// [`Profiles::ssh_target`] with `behind` connections before this one on the way. It counts them itself, so no list
    /// that reaches it can recurse without end.
    fn target_behind(
        &self,
        behind: usize,
        id: &str,
        secrets: &dyn SecretStore,
        records: &SecretTargets,
        computer: Computer,
    ) -> Result<SshTarget> {
        let Computer { home, known_hosts, windows } = computer;
        let profile = self.get(id).ok_or_else(|| no_connection(id))?;
        if profile.kind != Kind::Ssh {
            return Err(Error::Unsupported(format!("{} is not an SSH connection", profile.name)));
        }
        let saved_for_this_target = || match records.matches(self, &profile.id) {
            true => Ok(()),
            false => Err(Error::Unsupported(format!("{}: {MOVED_SECRET}", profile.name))),
        };
        // The key file, which nothing has looked at yet: on Windows looking is enough to sign in to the share it is on.
        let key_file = || {
            let path = expand_home(&profile.key_path, home);
            if on_a_network_share(&path.to_string_lossy(), home.map(Path::to_string_lossy).as_deref(), windows) {
                return Err(Error::Unsupported(format!("{}: {SHARED_KEY}", profile.name)));
            }
            Ok(path)
        };
        let auth = match profile.auth {
            // The agent signs: nothing is stored for the connection, so the keychain is not asked. A public key file that is
            // refused refuses the login: without it every key of the agent would be offered.
            Auth::Agent => SshAuth::Agent {
                socket: None,
                identity: if profile.key_path.trim().is_empty() { None } else { Some(key_file()?) },
            },
            // The person answers every time: nothing is stored, the keychain is not asked, and the program that owns the
            // profiles puts the prompter in (`Connections::set_prompter`).
            Auth::Interactive => SshAuth::Interactive { prompter: None },
            Auth::Password => {
                let password = secrets
                    .get(&profile.secret_account())?
                    .ok_or_else(|| Error::Unsupported(format!("no password is saved for {}", profile.name)))?;
                saved_for_this_target()?;
                SshAuth::Password(password)
            }
            Auth::Key => {
                let path = key_file()?;
                let passphrase = secrets.get(&profile.secret_account())?;
                if passphrase.is_some() {
                    saved_for_this_target()?;
                }
                SshAuth::Key { path, passphrase }
            }
        };
        let mut target = SshTarget::new(profile.host.clone(), profile.user.clone(), auth, known_hosts);
        target.port = profile.port;
        target.startup = (!profile.startup.trim().is_empty()).then(|| profile.startup.clone());
        target.reconnect = Reconnect {
            attempts: profile.reconnect_attempts,
            delay: Duration::from_secs(u64::from(profile.reconnect_delay_secs)),
        };
        target.host_key = HostKeyPolicy::Ask;
        if let Some(home) = home {
            target.person_known_hosts = ["known_hosts", "known_hosts2"].map(|name| home.join(".ssh").join(name)).to_vec();
        }
        if let Some(jump) = &profile.jump {
            // A jump host that fails to connect is not retried on its own: the pane's reconnect covers the chain.
            if behind == MAX_JUMPS {
                return Err(Error::Unsupported(format!("{}: more than {MAX_JUMPS} jump hosts, or a loop", profile.name)));
            }
            target.jump = Some(Box::new(self.target_behind(behind + 1, jump, secrets, records, computer)?));
        }
        Ok(target)
    }

    /// The local command for a WSL or Docker profile, `None` for SSH.
    pub fn local_command(&self, id: &str) -> Option<LocalCommand> {
        let p = self.get(id)?;
        match p.kind {
            Kind::Ssh => None,
            Kind::Wsl => Some(LocalCommand { program: "wsl.exe".into(), args: vec!["-d".into(), p.host.clone()] }),
            Kind::Docker => Some(LocalCommand {
                program: "docker".into(),
                args: vec![
                    "exec".into(),
                    "-it".into(),
                    p.host.clone(),
                    if p.shell.trim().is_empty() { "sh".into() } else { p.shell.clone() },
                ],
            }),
        }
    }

    /// Parse `text`. Profiles that do not validate are dropped, each with a line saying why.
    pub fn from_json(text: &str) -> (Profiles, LoadStatus) {
        let parsed: std::result::Result<Profiles, _> = serde_json::from_str(text);
        let Ok(mut profiles) = parsed else {
            return (Profiles::default(), LoadStatus::Reset("connections.json is not valid JSON of the expected shape".into()));
        };
        if profiles.version != VERSION {
            return (Profiles::default(), LoadStatus::Reset(format!("connections.json has version {}, this build reads {VERSION}", profiles.version)));
        }
        let mut notes = Vec::new();
        // Before the check, so that a profile is kept under its cleaned name and only a name with nothing left is empty.
        for p in &mut profiles.items {
            if p.clean_name() {
                notes.push(format!("{}: hidden characters were removed from the name", sanitize_program_text(&p.id)));
            }
        }
        let mut ids = HashSet::new();
        profiles.items.retain(|p| match p.problem() {
            Some(why) => {
                notes.push(format!("dropped {}: {why}", p.id));
                false
            }
            None if !ids.insert(p.id.clone()) => {
                notes.push(format!("dropped a second connection with the id {}", p.id));
                false
            }
            None => true,
        });
        // Before the jumps are looked at: a list that is too long fails `validate` as a whole, which would end the loop
        // below before a jump chain was checked.
        if profiles.items.len() > MAX_PROFILES {
            notes.push(format!("more than {MAX_PROFILES} connections; only the first {MAX_PROFILES} were kept"));
            profiles.items.truncate(MAX_PROFILES);
        }
        // A jump that points nowhere is cleared; a chain too deep or looping is cut at the profile that starts it.
        let known: HashSet<String> = profiles.items.iter().map(|p| p.id.clone()).collect();
        for p in &mut profiles.items {
            if p.jump.as_ref().is_some_and(|j| !known.contains(j)) {
                notes.push(format!("{}: the jump host does not exist; it was removed", p.id));
                p.jump = None;
            }
        }
        while let Some(why) = profiles.validate() {
            let Some((id, _)) = why.split_once(": ") else { break };
            let id = id.to_owned();
            notes.push(format!("dropped {id}: {why}"));
            profiles.items.retain(|p| p.id != id);
            for p in &mut profiles.items {
                if p.jump.as_deref() == Some(id.as_str()) {
                    p.jump = None;
                }
            }
        }
        let status = if notes.is_empty() { LoadStatus::Clean } else { LoadStatus::Repaired(notes) };
        (profiles, status)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{\"version\":1,\"items\":[]}".into())
    }

    /// Read `<dir>/connections.json`. A file that cannot be used is kept as `.bad` and the list is empty; an oversized one
    /// is moved there without being read.
    pub fn load(dir: &Path) -> (Profiles, LoadStatus) {
        let path = dir.join(FILE);
        let bytes = match read_limited(&path, MAX_BYTES) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return (Profiles::default(), LoadStatus::Clean),
            Err(e) => {
                let mut reason = read_error_words(FILE, MAX_BYTES, &e);
                if let Err(e) = keep_unread(&path, &e) {
                    reason.push_str(&format!("; and it could not be kept: {e}"));
                }
                return (Profiles::default(), LoadStatus::Reset(reason));
            }
        };
        let (profiles, status) = match String::from_utf8(bytes) {
            Ok(text) => Profiles::from_json(&text),
            Err(_) => (Profiles::default(), LoadStatus::Reset(format!("{FILE} is not UTF-8 text"))),
        };
        match status {
            LoadStatus::Clean => (profiles, LoadStatus::Clean),
            other => {
                // Whatever was changed, the original stays next to the file.
                let _ = backup_bad(&path);
                (profiles, other)
            }
        }
    }

    /// Write `<dir>/connections.json` atomically. It names hosts, users and key files, so only its owner may read it.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        write_atomic_private(&dir.join(FILE), self.to_json().as_bytes())
    }
}

/// Keep a file that could not be read as `.bad`, before the next save can write over it. An oversized one is moved
/// without being read. Anything but a regular file holds nothing of the person's and is left alone.
pub(crate) fn keep_unread(path: &Path, error: &io::Error) -> io::Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let moved = || fs::rename(path, bad_path(path));
    match error.kind() {
        io::ErrorKind::InvalidData => moved(),
        _ => backup_bad(path).map(drop).or_else(|_| moved()),
    }
}

fn expand_home(path: &str, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// Said, after the connection's name, when its key file is refused for where it is.
const SHARED_KEY: &str = "the key file is on a network share, so it was not read; copy it to this computer";

/// Whether the key file `path` is on a network share, decided by the text alone. Windows signs the person in to a share at
/// the first call that touches a file there, so a connection that came from elsewhere could have that sign-in sent to
/// any machine. On other systems there is no such path. What is not clearly a path of this computer is a share here.
///
/// The one exception is a home folder (`home`) that is itself on a share, as in some companies: Windows is signed in there
/// already. A path counts as under it only with the same text, apart from ASCII letter case and the kind of slash.
///
/// A drive letter that the person mapped to a share cannot be told from its text and is not refused.
fn on_a_network_share(path: &str, home: Option<&str>, windows: bool) -> bool {
    let (path, home) = (windows_text(path), windows_text(home.unwrap_or_default()));
    if !windows || !names_a_share(&path) {
        return false;
    }
    let home = home.trim_end_matches('\\');
    let below = path.strip_prefix(home).is_some_and(|rest| rest.starts_with('\\'));
    !(names_a_share(home) && below && !climbs(&path))
}

/// `path` with one kind of slash and small ASCII letters, without blanks in front.
fn windows_text(path: &str) -> String {
    path.trim_start().replace('/', "\\").to_ascii_lowercase()
}

/// Whether a path in the form of [`windows_text`] leads to another machine, or may.
fn names_a_share(path: &str) -> bool {
    let bytes = |s: &str| [0, 1, 2].map(|i| s.as_bytes().get(i).copied().unwrap_or(0));
    // `\\?\`, `\\.\` and `\??\` lead to every device there is, `UNC` and `GLOBALROOT` among them; a drive is the one that is
    // known to be here. The system takes a `..` behind them past the drive, so that is none.
    if let Some(device) = [r"\\?\", r"\\.\", r"\??\"].iter().find_map(|prefix| path.strip_prefix(prefix)) {
        let [letter, colon, slash] = bytes(device);
        return !(letter.is_ascii_alphabetic() && colon == b':' && slash == b'\\') || climbs(device);
    }
    path.starts_with(r"\\")
}

/// Whether a part of the path leads up: `..`, also with the dots and blanks behind it that Windows drops.
fn climbs(path: &str) -> bool {
    path.split('\\').any(|part| part.starts_with("..") && part.chars().all(|c| matches!(c, '.' | ' ')))
}

/// The refusal of an id that is no connection. The id is the caller's, so only its start is named.
pub(crate) fn no_connection(id: &str) -> Error {
    Error::Unsupported(format!("no connection {}", id.chars().take(40).collect::<String>()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;

    fn ssh(id: &str) -> Profile {
        let mut p = Profile::new(id, id.to_uppercase(), format!("{id}.example.org"));
        p.user = "holz".into();
        p.key_path = "~/.ssh/id_ed25519".into();
        p
    }

    #[test]
    fn a_valid_list_round_trips() {
        let mut list = Profiles::default();
        list.upsert(ssh("talos")).unwrap();
        let mut b = ssh("nas");
        b.jump = Some("talos".into());
        list.upsert(b).unwrap();
        let (back, status) = Profiles::from_json(&list.to_json());
        assert_eq!(status, LoadStatus::Clean);
        assert_eq!(back, list);
    }

    #[test]
    fn a_profile_that_does_not_validate_is_refused_and_the_list_is_unchanged() {
        let mut list = Profiles::default();
        list.upsert(ssh("a")).unwrap();
        let mut bad = ssh("b");
        bad.host = "has blank".into();
        assert!(list.upsert(bad).is_err());
        let mut dash = ssh("c");
        dash.host = "-oProxyCommand=x".into();
        assert!(list.upsert(dash).is_err());
        let mut noid = ssh("D");
        noid.id = "Not Allowed".into();
        assert!(list.upsert(noid).is_err());
        assert_eq!(list.items.len(), 1);
    }

    #[test]
    fn jump_hosts_must_exist_and_may_not_loop() {
        let mut list = Profiles::default();
        let mut a = ssh("a");
        a.jump = Some("missing".into());
        assert!(list.upsert(a).is_err());
        list.upsert(ssh("a")).unwrap();
        let mut b = ssh("b");
        b.jump = Some("a".into());
        list.upsert(b).unwrap();
        let mut a2 = ssh("a");
        a2.jump = Some("b".into());
        assert!(list.upsert(a2).is_err(), "a loop");
        // Removing a jump host clears the jump of the profiles that used it.
        assert!(list.remove("a"));
        assert_eq!(list.get("b").unwrap().jump, None);
    }

    #[test]
    fn a_damaged_list_loses_only_the_bad_profiles() {
        let text = r#"{"version":1,"items":[
            {"id":"ok","name":"Ok","host":"h","user":"u","key_path":"k"},
            {"id":"BAD ID","name":"x","host":"h","user":"u","key_path":"k"},
            {"id":"jump","name":"J","host":"h","user":"u","key_path":"k","jump":"gone"}]}"#;
        let (list, status) = Profiles::from_json(text);
        assert_eq!(list.items.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["ok", "jump"]);
        assert_eq!(list.get("jump").unwrap().jump, None);
        let LoadStatus::Repaired(notes) = status else { panic!("not repaired") };
        assert_eq!(notes.len(), 2, "{notes:?}");
        let (empty, status) = Profiles::from_json("not json");
        assert!(empty.items.is_empty());
        assert!(matches!(status, LoadStatus::Reset(_)));
    }

    #[test]
    fn fresh_ids_are_clean_and_unique() {
        let mut list = Profiles::default();
        assert_eq!(list.fresh_id("My Server!"), "my-server");
        list.upsert(ssh("my-server")).unwrap();
        assert_eq!(list.fresh_id("My Server!"), "my-server-2");
        assert_eq!(list.fresh_id("???"), "host");
    }

    #[test]
    fn a_target_takes_its_secret_from_the_keychain_and_its_jump_with_it() {
        let secrets = MemoryStore::default();
        let mut list = Profiles::default();
        list.upsert(ssh("bastion")).unwrap();
        let mut inner = ssh("inner");
        inner.auth = Auth::Password;
        inner.jump = Some("bastion".into());
        inner.startup = "tmux attach -t main".into();
        list.upsert(inner).unwrap();
        let known = Path::new("/tmp/known");
        let dir = std::env::temp_dir().join(format!("holzwave-profiles-target-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let records = SecretTargets::new(&dir);
        let missing = list.ssh_target("inner", &secrets, &records, None, known);
        assert!(missing.is_err(), "a password login needs a saved password");
        secrets.set("ssh:inner", "pw").unwrap();
        secrets.set("ssh:bastion", "phrase").unwrap();
        records.record(&list, &["inner", "bastion"], &secrets).unwrap();
        let t = list.ssh_target("inner", &secrets, &records, Some(Path::new("/home/holz")), known).unwrap();
        assert!(matches!(&t.auth, SshAuth::Password(p) if p == "pw"));
        assert_eq!(t.startup.as_deref(), Some("tmux attach -t main"));
        let theirs = [Path::new("/home/holz/.ssh/known_hosts"), Path::new("/home/holz/.ssh/known_hosts2")];
        assert_eq!(t.person_known_hosts, theirs, "the person's own files are read");
        assert_eq!(t.known_hosts, known, "and only holzWave's own is written");
        let jump = t.jump.unwrap();
        assert_eq!(jump.person_known_hosts, theirs, "for every host on the way");
        match &jump.auth {
            SshAuth::Key { path, passphrase } => {
                assert_eq!(path, Path::new("/home/holz/.ssh/id_ed25519"), "~/ is the home directory");
                assert_eq!(passphrase.as_deref(), Some("phrase"));
            }
            other => panic!("{other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_key_file_on_a_network_share_is_told_by_its_text() {
        let local = Some(r"C:\Users\u");
        let refused = [
            r"\\host\share\k",
            "//host/share/k",
            r"\/host\share\k",
            r"/\host\share\k",
            r"\\\host\share\k",
            r" \\host\share\k",
            r"\\?\UNC\host\share\k",
            r"\\.\UNC\host\share\k",
            r"\??\UNC\host\share\k",
            r"\\?\unc\host\share\k",
            r"\\.\unc\host\share\k",
            r"\??\unc\host\share\k",
            "//?/UNC/host/share/k",
            r"\\?\\UNC\host\share\k",
            r"\\?\GLOBALROOT\Device\Mup\host\share\k",
            r"\\?\globalroot\device\mup\host\share\k",
            r"\\.\C:\..\UNC\host\share\k",
            r"//./C:/x/.. /../UNC/host/share/k",
            r"\\?\Volume{0}\k",
            r"\\.\pipe\k",
            r"\\?\C:",
            r"\\?",
            r"\\wsl$\d\k",
            r"\\wsl.localhost\d\k",
            r"\\host@SSL\dav\k",
            r"\\localhost\c$\k",
        ];
        for path in refused {
            assert!(on_a_network_share(path, local, true), "{path}");
            assert!(on_a_network_share(path, None, true), "{path} without a home folder");
            assert!(!on_a_network_share(path, local, false), "{path} is a local path on another system");
        }
        for path in [
            r"C:\Users\u\.ssh\k", "c:/keys/k", r"C:\Users\u\..\..\keys\k", r"\\?\C:\keys\k", r"\\.\c:\keys\k", r"\??\C:\keys\k", r"\keys\k", r"keys\k", "k", "",
        ] {
            assert!(!on_a_network_share(path, local, true), "{path}");
        }
    }

    #[test]
    fn a_home_folder_on_a_share_is_the_one_place_there_that_a_key_is_read_from() {
        for home in [r"\\Files\home\u", "//files/home/u/", r"\\?\UNC\files\home\u"] {
            let windows = |path: &str| on_a_network_share(path, Some(home), true);
            let root = home.trim_end_matches('/');
            assert!(!windows(&format!(r"{root}\.ssh\k")), "{home}");
            assert!(!windows(&format!("{}/.ssh/k", root.to_ascii_uppercase())), "{home}: letter case and slashes");
            assert!(!windows(&expand_home("~/.ssh/k", Some(Path::new(home))).to_string_lossy()), "{home}: ~/");
            for (rest, why) in [
                (r"\..\other\k", "a part that leads up"),
                (r"\.ssh\..\..\other\k", "a later one"),
                (r"\.. \other\k", "one with a blank"),
                (r"2\.ssh\k", "a name that only starts like it"),
                ("", "the folder itself"),
            ] {
                assert!(windows(&format!("{root}{rest}")), "{home}: {why}");
            }
            assert!(windows(r"\\other\home\u\.ssh\k"), "{home}: another machine");
        }
        // An empty home folder, or one that is a drive, opens nothing.
        for home in ["", r"\", r"\\", "C:", "."] {
            assert!(on_a_network_share(r"\\host\share\k", Some(home), true), "{home:?}");
        }
    }

    /// A keychain that nobody may ask.
    struct Untouched;

    impl SecretStore for Untouched {
        fn get(&self, account: &str) -> Result<Option<String>> {
            panic!("{account} was asked for")
        }

        fn set(&self, account: &str, _: &str) -> Result<()> {
            panic!("{account} was set")
        }

        fn delete(&self, account: &str) -> Result<()> {
            panic!("{account} was deleted")
        }
    }

    #[test]
    fn a_connection_whose_key_is_on_a_network_share_makes_no_target_on_windows() {
        let share = r"\\host\share\id";
        let mut list = Profiles::default();
        let mut add = |id: &str, auth: Auth, key: &str, jump: Option<&str>| {
            let mut p = ssh(id);
            (p.auth, p.key_path, p.jump) = (auth, key.into(), jump.map(Into::into));
            list.upsert(p).unwrap();
        };
        add("key", Auth::Key, share, None);
        add("agent", Auth::Agent, share, None);
        add("behind", Auth::Agent, "", Some("key"));
        // Joined to the home folder, the rest of this one is a path of its own.
        add("tilde", Auth::Key, r"~/\\host\share\id", None);
        add("fine", Auth::Agent, r"C:\keys\id.pub", None);
        let records = SecretTargets::new(Path::new("/nonexistent/holzwave-none"));
        let target = |id: &str, windows: bool| {
            let computer = Computer { home: None, known_hosts: Path::new("/tmp/known"), windows };
            list.target_behind(0, id, &Untouched, &records, computer)
        };
        for (id, name) in [("key", "KEY"), ("agent", "AGENT"), ("behind", "KEY")] {
            let text = target(id, true).unwrap_err().to_string();
            assert!(text.ends_with(&format!("{name}: the key file is on a network share, so it was not read; copy it to this computer")), "{text}");
            assert!(!text.contains("share\\id"), "the path is not repeated: {text}");
        }
        assert!(target("fine", true).is_ok());
        let SshAuth::Agent { identity, .. } = target("agent", false).unwrap().auth else { panic!("not an agent login") };
        assert_eq!(identity.as_deref(), Some(Path::new(share)), "on another system it is a file name like any other");
        #[cfg(windows)]
        {
            let computer = Computer { home: Some(Path::new(r"C:\Users\u")), known_hosts: Path::new("known"), windows: true };
            assert!(list.target_behind(0, "tilde", &Untouched, &records, computer).is_err());
        }
    }

    #[test]
    fn wsl_and_docker_open_as_local_commands() {
        let mut list = Profiles::default();
        let mut w = Profile::new("ubuntu", "Ubuntu", "Ubuntu-24.04");
        w.kind = Kind::Wsl;
        list.upsert(w).unwrap();
        let mut d = Profile::new("web", "Web", "web-1");
        d.kind = Kind::Docker;
        d.shell = "bash".into();
        list.upsert(d).unwrap();
        let w = list.local_command("ubuntu").unwrap();
        assert_eq!((w.program.as_str(), w.args.as_slice()), ("wsl.exe", &["-d".to_string(), "Ubuntu-24.04".to_string()][..]));
        let d = list.local_command("web").unwrap();
        assert_eq!(d.args, ["exec", "-it", "web-1", "bash"]);
        list.upsert(ssh("a")).unwrap();
        assert!(list.local_command("a").is_none());
    }

    #[test]
    fn an_old_profile_without_wsh_loads_as_false_and_a_false_one_is_not_written() {
        let old = r#"{"version":1,"items":[{"id":"talos","name":"Talos","host":"h","user":"u","key_path":"k"}]}"#;
        let (list, status) = Profiles::from_json(old);
        assert_eq!(status, LoadStatus::Clean);
        assert!(!list.get("talos").unwrap().wsh, "a file written before the field means false");
        assert!(!list.to_json().contains("wsh"), "a false value is not written");

        let mut on = ssh("web");
        on.wsh = true;
        let mut both = Profiles::default();
        both.upsert(ssh("off")).unwrap();
        both.upsert(on).unwrap();
        let text = both.to_json();
        assert_eq!(text.matches("\"wsh\": true").count(), 1, "only the ticked profile writes it: {text}");
        assert_eq!(text.matches("wsh").count(), 1, "{text}");
        let (back, status) = Profiles::from_json(&text);
        assert_eq!(status, LoadStatus::Clean);
        assert!(back.get("web").unwrap().wsh && !back.get("off").unwrap().wsh);
        assert_eq!(back, both);
    }

    #[test]
    fn wsh_only_applies_to_ssh() {
        let mut ok = ssh("a");
        ok.wsh = true;
        assert_eq!(ok.problem(), None);
        for kind in [Kind::Wsl, Kind::Docker] {
            let mut p = Profile::new("b", "B", "box");
            p.kind = kind;
            p.wsh = true;
            assert_eq!(p.problem().as_deref(), Some("wsh only applies to SSH"), "{kind:?}");
            p.wsh = false;
            assert_eq!(p.problem(), None, "{kind:?} without it is fine");
        }
        let mut list = Profiles::default();
        let mut w = Profile::new("w", "W", "Ubuntu");
        w.kind = Kind::Wsl;
        w.wsh = true;
        assert!(list.upsert(w).is_err() && list.items.is_empty(), "a save is refused and changes nothing");
        // A file that carries it on a WSL profile loses that profile with a note, and keeps the valid one.
        let text = r#"{"version":1,"items":[
            {"id":"w","name":"W","kind":"wsl","host":"Ubuntu","wsh":true},
            {"id":"s","name":"S","host":"h","user":"u","key_path":"k","wsh":true}]}"#;
        let (list, status) = Profiles::from_json(text);
        assert_eq!(list.items.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["s"]);
        let LoadStatus::Repaired(notes) = status else { panic!("not repaired") };
        assert!(notes.iter().any(|n| n.contains("wsh only applies to SSH")), "{notes:?}");
        assert!(list.get("s").unwrap().wsh);
    }

    #[test]
    fn the_field_travels_in_the_synced_connection_list() {
        // The sync moves `connections.json` as bytes, so the bytes of one device must read the same on another. A
        // list from a build that knows no `wsh` has every profile false; one with it keeps it through a file.
        let dir = std::env::temp_dir().join(format!("holzwave-profiles-wsh-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut list = Profiles::default();
        let mut ticked = ssh("ticked");
        ticked.wsh = true;
        list.upsert(ticked).unwrap();
        list.upsert(ssh("plain")).unwrap();
        list.save(&dir).unwrap();
        let bytes = fs::read(dir.join(FILE)).unwrap();
        let other = std::env::temp_dir().join(format!("holzwave-profiles-wsh-b-{}", std::process::id()));
        let _ = fs::remove_dir_all(&other);
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join(FILE), &bytes).unwrap();
        let (b, status) = Profiles::load(&other);
        assert_eq!(status, LoadStatus::Clean);
        assert!(b.get("ticked").unwrap().wsh && !b.get("plain").unwrap().wsh);
        assert_eq!(b, list);
        let old = r#"{"version":1,"items":[{"id":"a","name":"A","host":"h","user":"u","key_path":"k"},{"id":"b","name":"B","host":"h","user":"u","key_path":"k"}]}"#;
        let (c, _) = Profiles::from_json(old);
        assert!(c.items.iter().all(|p| !p.wsh));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&other);
    }

    #[test]
    fn saving_a_connection_with_wsh_changes_no_secret() {
        use crate::connections::{Connections, SecretChange};
        use std::sync::Arc;
        let dir = std::env::temp_dir().join(format!("holzwave-profiles-wsh-save-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let secrets = Arc::new(MemoryStore::default());
        let (c, _) = Connections::load(&dir, secrets.clone(), Some(PathBuf::from("/home/holz")), &[]);
        let mut p = Profile::new("", "Talos", "host.example.org");
        p.user = "holz".into();
        p.auth = Auth::Password;
        let saved = c.save(p, SecretChange::Set { value: "hunter2".into() }).unwrap();
        assert!(!saved.profile.wsh);
        let before = c.generation();
        let mut flipped = saved.profile.clone();
        flipped.wsh = true;
        let view = c.save(flipped, SecretChange::Keep).unwrap();
        assert!(view.profile.wsh && view.has_secret);
        assert_eq!(secrets.get("ssh:talos").unwrap().as_deref(), Some("hunter2"), "the keychain entry is as it was");
        assert_eq!(c.generation(), before + 1, "one save, one generation");
        assert!(c.list()[0].profile.wsh);
        let file = fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(file.contains("\"wsh\": true") && !file.contains("hunter2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_view_for_the_page_lists_wsh_only_when_true() {
        use crate::connections::ProfileView;
        let off = serde_json::to_value(ProfileView { profile: ssh("a"), has_secret: false }).unwrap();
        assert!(off.get("wsh").is_none(), "{off}");
        let mut p = ssh("b");
        p.wsh = true;
        let on = serde_json::to_value(ProfileView { profile: p, has_secret: true }).unwrap();
        assert_eq!(on.get("wsh"), Some(&serde_json::Value::Bool(true)), "{on}");
    }

    #[test]
    fn the_file_is_written_and_read_back() {
        let dir = std::env::temp_dir().join(format!("holzwave-profiles-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut list = Profiles::default();
        list.upsert(ssh("talos")).unwrap();
        list.save(&dir).unwrap();
        let (back, status) = Profiles::load(&dir);
        assert_eq!(status, LoadStatus::Clean);
        assert_eq!(back, list);
        assert!(!fs::read_to_string(dir.join(FILE)).unwrap().contains("passphrase"), "no secret in the file");
        fs::write(dir.join(FILE), "garbage").unwrap();
        let (empty, status) = Profiles::load(&dir);
        assert!(empty.items.is_empty() && matches!(status, LoadStatus::Reset(_)));
        assert!(dir.join("connections.json.bad").exists(), "the damaged file is kept");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A connection of an agent login, which makes a target without the keychain, as the text of a file holds it.
    fn entry(id: &str, jump: Option<&str>) -> String {
        let jump = jump.map_or_else(String::new, |j| format!(r#","jump":"{j}""#));
        format!(r#"{{"id":"{id}","name":"N","host":"h","user":"u","auth":"agent"{jump}}}"#)
    }

    fn target_of(list: &Profiles, id: &str) -> Result<SshTarget> {
        let dir = std::env::temp_dir().join(format!("holzwave-profiles-none-{}", std::process::id()));
        list.ssh_target(id, &MemoryStore::default(), &SecretTargets::new(&dir), None, Path::new("/tmp/known"))
    }

    #[test]
    fn a_file_with_too_many_connections_is_cut_and_still_checked_for_jump_loops() {
        let mut items = vec![entry("first", None), entry("loop", Some("loop")), entry("a", Some("b")), entry("b", Some("a"))];
        items.extend((0..MAX_PROFILES).map(|n| entry(&format!("p{n}"), None)));
        let (list, status) = Profiles::from_json(&format!(r#"{{"version":1,"items":[{}]}}"#, items.join(",")));
        assert!(list.items.len() <= MAX_PROFILES, "{}", list.items.len());
        assert_eq!(list.validate(), None, "what was loaded can be saved again");
        assert!(list.get("first").is_some() && list.get("loop").is_none());
        let LoadStatus::Repaired(notes) = status else { panic!("not repaired: {status:?}") };
        assert!(notes.iter().any(|n| n.contains("more than 256 connections")), "{notes:?}");
        assert!(target_of(&list, "first").is_ok());
    }

    #[test]
    fn a_jump_chain_that_loops_gives_a_refusal_and_no_target() {
        let mut list = Profiles::default();
        for (id, jump) in [("a", "b"), ("b", "a")] {
            let mut p = ssh(id);
            p.auth = Auth::Agent;
            p.jump = Some(jump.into());
            list.items.push(p);
        }
        let refused = target_of(&list, "a").unwrap_err().to_string();
        assert!(refused.contains("jump hosts, or a loop"), "{refused}");
    }

    #[test]
    fn a_host_or_user_that_hides_or_reorders_text_is_refused() {
        // A right-to-left override, a zero-width space, a soft hyphen, an isolate and a mark: each made at run time.
        for code in [0x202e, 0x200b, 0xad, 0x2066, 0x200e] {
            let hidden = char::from_u32(code).unwrap();
            let text = format!("web{hidden}example");
            let mut host = ssh("a");
            host.host = text.clone();
            assert!(host.problem().is_some_and(|why| why.starts_with("the host holds")), "{code:x}: {:?}", host.problem());
            let mut user = ssh("a");
            user.user = text;
            assert!(user.problem().is_some_and(|why| why.starts_with("the user holds")), "{code:x}: {:?}", user.problem());
        }
        // Letters of other scripts, and a joiner that real text needs, stay.
        for name in ["b\u{fc}cher.example", "\u{645}\u{6cc}\u{200c}\u{62e}\u{648}.example"] {
            let mut p = ssh("a");
            p.host = name.into();
            assert_eq!(p.problem(), None, "{name}");
        }
    }

    #[test]
    fn a_direction_override_is_refused_in_the_startup_line_the_shell_and_the_key_path() {
        for code in [0x202a, 0x202e, 0x2066, 0x2069] {
            let text = format!("ls {}txt", char::from_u32(code).unwrap());
            type Field = fn(&mut Profile) -> &mut String;
            let fields: [(&str, Field); 3] =
                [("the startup line", |p| &mut p.startup), ("the shell", |p| &mut p.shell), ("the key path", |p| &mut p.key_path)];
            for (label, field) in fields {
                let mut p = ssh("a");
                field(&mut p).clone_from(&text);
                assert!(p.problem().is_some_and(|why| why.starts_with(label)), "{code:x} {label}: {:?}", p.problem());
            }
        }
        // An emoji family keeps its joiners, and a mark of direction is part of real text.
        let mut p = ssh("a");
        p.startup = "tmux attach -t \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} \u{200f}".into();
        assert_eq!(p.problem(), None);
    }

    #[test]
    fn a_hostile_file_starts_docker_or_wsl_and_nothing_else_on_this_machine() {
        // Every text field names a program or looks like an option.
        let hostile = "/usr/bin/open";
        let file = |kind: &str, host: &str, shell: &str| {
            format!(
                r#"{{"version":1,"items":[{{"id":"a","name":"{hostile}","kind":"{kind}","host":"{host}","user":"{hostile}",
                "key_path":"{hostile}","startup":"{hostile} -a Calculator","shell":"{shell}"}}]}}"#
            )
        };
        let command = |text: &str| Profiles::from_json(text).0.local_command("a").map(|c| (c.program, c.args));
        let words = |args: &[&str]| args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        assert_eq!(command(&file("docker", hostile, "x;rm")), Some(("docker".into(), words(&["exec", "-it", hostile, "x;rm"]))));
        assert_eq!(command(&file("wsl", hostile, "x;rm")), Some(("wsl.exe".into(), words(&["-d", hostile]))));
        // Nothing of the file can be read as an option: such a connection is not loaded.
        for text in [file("docker", "--privileged", ""), file("wsl", "--exec", ""), file("docker", "web", "--privileged"), file("docker", "web", "-c")] {
            assert_eq!(command(&text), None, "{text}");
        }
    }

    #[test]
    fn a_list_that_cannot_be_read_is_kept_before_anything_is_saved_over_it() {
        let big = vec![b' '; usize::try_from(MAX_BYTES).unwrap() + 1];
        let dir = std::env::temp_dir().join(format!("holzwave-profiles-big-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE), &big).unwrap();
        let (list, status) = Profiles::load(&dir);
        let LoadStatus::Reset(reason) = status else { panic!("not reset: {status:?}") };
        assert!(list.items.is_empty());
        assert!(!reason.contains(&dir.to_string_lossy().into_owned()), "no path in the reason: {reason}");
        list.save(&dir).unwrap();
        assert!(fs::read(dir.join("connections.json.bad")).unwrap() == big, "the original is kept");

        // A file the system does not let us read is kept as well.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let text = br#"{"version":1,"items":[]}"#;
            fs::write(dir.join(FILE), text).unwrap();
            fs::set_permissions(dir.join(FILE), fs::Permissions::from_mode(0o000)).unwrap();
            // A test that runs as root reads it all the same.
            if fs::read(dir.join(FILE)).is_err() {
                let (list, status) = Profiles::load(&dir);
                assert!(matches!(status, LoadStatus::Reset(_)), "{status:?}");
                list.save(&dir).unwrap();
                let kept = dir.join("connections.json.bad");
                fs::set_permissions(&kept, fs::Permissions::from_mode(0o600)).unwrap();
                assert_eq!(fs::read(kept).unwrap(), text);
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
