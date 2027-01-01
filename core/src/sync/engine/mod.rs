// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The sync itself: which local files go to the server and back, and what happens when both sides changed.
//!
//! One run looks at every synced name. A side has *changed* when it differs from what the last run left behind (the local
//! content by its SHA-256, the server file by its ETag). Only one side changed: it is copied to the other. Both changed:
//! the higher version stamp wins (counter first, the writer's clock only to break a tie), and the version that lost is
//! kept: a lost server version in `backups/` on the server, a lost local version in `sync-conflicts/` next to the files
//! (never for the secrets, which are never written to a file). A download is staged and applied at the next start; a
//! live file the person changed after the download was staged is copied to `sync-conflicts/` first, and the first run
//! after that start lists it among the conflicts.
//!
//! A deletion is a version like any other: the device that deleted a theme or a widget uploads a *tombstone*, the sealed
//! payload [`TOMBSTONE`], and a device that finds one over a file it has not changed copies the file to `sync-conflicts/`
//! and removes it. Tombstones exist for the folders that hold one file per item (`themes/`, `widgets/`) and nowhere else;
//! an edit beats a delete on either side; a file that is merely not found counts as deleted, an error or a missing
//! folder never does; and a run sends at most [`MAX_DELETES_SENT`] and applies at most [`MAX_DELETES_APPLIED`].
//!
//! The name `layout.json` carries a *layout unit*: the layout together with the pane assignments that make sense on
//! another computer (see [`Unit`]). Pane ids are small per-device counters, so a layout adopted without the assignments
//! that belong to it would meet the other device's own pane files; an adoption replaces them as one step.
//!
//! `settings.json` holds members that are each computer's own choice ([`LOCAL_SETTINGS`]): what is started there and what
//! may go to an AI from there. They are not part of what is compared, and a download never sets them: an applied file keeps
//! this computer's own, and a download the loader could not read is not applied over them.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::crypto::{self, Kdf, Key, Stamp};
use super::webdav::{Backend, CONFLICT, Cond, MAX_SEGMENT, safe_segment, sha256_hex};
use crate::blocks::{self, BLOCKS_FILE, Block};
use crate::connections::PANES_FILE;
use crate::integrate::args::{EnvName, ProfileId};
use crate::integrate::profiles::{self, IntegrationProfiles};
use crate::layout::{LoadStatus, PaneId};
use crate::persist::{backup_bad, read_limited, write_atomic, write_atomic_private};
use crate::profiles::Profiles;
use crate::secret_targets::{SecretTargets, Target};
use crate::secrets::SecretStore;
use crate::settings::MAX_SETTINGS_BYTES;
use crate::{Error, Result};

/// The folder on the server holding the encrypted files, and the one holding replaced versions.
const FILES: &str = "files";
const BACKUPS: &str = "backups";
const META: &str = "meta.json";
/// The most a synced file may weigh.
const MAX_FILE: u64 = 4 * 1024 * 1024;
/// The name of the virtual file that carries the connection secrets.
pub const SECRETS: &str = "secrets.json";
/// The synced names that are not in a folder. The sixth is the profile file of the integrations, named from the module
/// that reads it so the two cannot drift; the machine-local integration files are deliberately not here.
const FIXED: [&str; 6] = ["layout.json", "settings.json", "connections.json", "widget_notes.json", INTEGRATIONS, SECRETS];
/// The synced name of the integration profiles.
const INTEGRATIONS: &str = profiles::FILE;
/// The names whose older version is never taken: an old list would bring back a removed host or a profile without its
/// production mark, and old secrets would undo a changed password.
const NEVER_OLDER: [&str; 3] = [CONNECTIONS, INTEGRATIONS, SECRETS];
/// The folders whose `<name>.json` files are synced one by one.
const DIRS: [&str; 2] = ["themes", "widgets"];
const STATE: &str = "sync_state.json";
/// The synced name whose payload is a layout unit.
const LAYOUT: &str = "layout.json";
/// The synced name of the saved connections.
const CONNECTIONS: &str = "connections.json";
/// The synced name of the settings, and its members that stay on each computer: the program a new pane starts, the kinds
/// of link a click hands to the system, and the three that say what may go to an AI and what a chat file keeps.
const SETTINGS: &str = crate::settings::SETTINGS_FILE;
const LOCAL_SETTINGS: [&str; 5] = ["shell", "link_schemes", "ai_local_only", "ai_local_context", "ai_persist_context"];
/// The members that were left out of the comparison by an earlier build, whose record holds the digest of that form.
const LOCAL_SETTINGS_BEFORE: [&str; 2] = ["shell", "link_schemes"];
/// The version of the layout unit, and the most entries one of its two maps may hold.
const UNIT_VERSION: u32 = 1;
const MAX_UNIT_ENTRIES: usize = 4096;
/// The most files of one folder whose names are too long to sync that one run names; the rest are counted.
const MAX_UNSYNCABLE_SHOWN: usize = 5;
/// The most a pane file is read at, as everywhere else.
const PANE_FILE_LIMIT: u64 = 256 * 1024;
/// The longest connection id or block source a unit may name, and the longest block path.
const MAX_ID: usize = 64;
const MAX_BLOCK_PATH: usize = 4096;
/// The plaintext of a deleted file: a NUL byte and a fixed word. It is sealed like any file, so the blob format does not
/// change, and it is not valid JSON, so a client that does not know it sees an invalid theme or widget file and ignores it.
pub const TOMBSTONE: &[u8] = b"\0holzwave:deleted";
/// The most tombstones one run sends, and the most files one run removes because another device deleted them.
pub const MAX_DELETES_SENT: usize = 5;
pub const MAX_DELETES_APPLIED: usize = 20;

/// Whether a payload is the marker of a deleted file.
fn is_tombstone(plain: &[u8]) -> bool {
    plain == TOMBSTONE
}

/// Whether a deletion can be synced for `name`: only the folders that hold one file per item.
fn deletable(name: &str) -> bool {
    allowed(name) && name.split_once('/').is_some_and(|(dir, _)| DIRS.contains(&dir))
}

/// The folder (`themes` or `widgets`) of a deletable name.
fn folder_of(name: &str) -> &str {
    name.split_once('/').map_or(name, |(dir, _)| dir)
}

fn err(m: impl Into<String>) -> Error {
    Error::Io(io::Error::other(m.into()))
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn digest(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}

// ---- what stays on each computer -------------------------------------------------------------------------------

fn object(bytes: &[u8]) -> Option<serde_json::Map<String, serde_json::Value>> {
    serde_json::from_slice(bytes).ok()
}

/// `bytes` of `name` as two computers compare them: the settings without the members that stay local, in canonical form.
/// Every other file, and a settings text that is not an object, is its own bytes.
fn compared<'a>(name: &str, bytes: &'a [u8]) -> Cow<'a, [u8]> {
    without(name, bytes, &LOCAL_SETTINGS)
}

/// `bytes` of `name`, the settings without the members of `left_out`.
fn without<'a>(name: &str, bytes: &'a [u8], left_out: &[&str]) -> Cow<'a, [u8]> {
    let shared = (name == SETTINGS).then(|| object(bytes)).flatten().map(|mut map| {
        map.retain(|key, _| !left_out.contains(&key.as_str()));
        serde_json::to_vec(&sorted(serde_json::Value::Object(map))).unwrap_or_default()
    });
    shared.map_or(Cow::Borrowed(bytes), Cow::Owned)
}

fn compared_digest(name: &str, bytes: &[u8]) -> String {
    digest(&compared(name, bytes))
}

/// Whether `recorded`, the hash a run or a staged download noted for `name`, is that of `bytes`: as they are compared, or
/// as an earlier build noted them (the whole file, the settings without fewer members, or the secrets in the flat form).
fn is_recorded(name: &str, recorded: &str, bytes: &[u8]) -> bool {
    recorded == compared_digest(name, bytes)
        || recorded == digest(bytes)
        || is_flat_record(name, recorded, bytes)
        || (name == SETTINGS && recorded == digest(&without(name, bytes, &LOCAL_SETTINGS_BEFORE)))
}

/// What becomes of a downloaded settings file on this computer.
enum SettingsDownload {
    /// It is moved into place as it is: neither side holds a local member.
    AsItIs,
    /// Its members, but for the local ones, which are the ones of the live file, or none.
    Merged(Vec<u8>),
    /// The loader could not read it, so it would reset the members this computer holds: it is not applied.
    Refused,
}

/// The members of `bytes` as the settings loader reads them: an object within its size limit.
fn readable_settings(bytes: &[u8]) -> Option<serde_json::Map<String, serde_json::Value>> {
    (bytes.len() as u64 <= MAX_SETTINGS_BYTES).then(|| object(bytes)).flatten()
}

fn with_local_settings(incoming: &[u8], live: Option<&[u8]>) -> SettingsDownload {
    let mut own = live.and_then(object).unwrap_or_default();
    own.retain(|key, _| LOCAL_SETTINGS.contains(&key.as_str()));
    let Some(mut merged) = readable_settings(incoming) else {
        return if own.is_empty() { SettingsDownload::AsItIs } else { SettingsDownload::Refused };
    };
    if own.is_empty() && !LOCAL_SETTINGS.iter().any(|key| merged.contains_key(*key)) {
        return SettingsDownload::AsItIs;
    }
    merged.retain(|key, _| !LOCAL_SETTINGS.contains(&key.as_str()));
    merged.extend(own);
    let merged = serde_json::Value::Object(merged);
    // Line by line, as this computer writes it, unless that no longer fits what the loader reads.
    let fits = |bytes: &Vec<u8>| bytes.len() as u64 <= MAX_SETTINGS_BYTES;
    let written = serde_json::to_vec_pretty(&merged).ok().filter(fits).or_else(|| serde_json::to_vec(&merged).ok().filter(fits));
    written.map_or(SettingsDownload::Refused, SettingsDownload::Merged)
}

// ---- names -------------------------------------------------------------------------------------------------------

/// What follows the folder name and a dot in the server's file name of a themes or widgets file: `.json` and `.hwx`.
const REMOTE_TAIL: &str = ".json.hwx";

/// The longest file name stem (the name without `.json`) that a file of the folder `dir` may have: the server's file is
/// `<dir>.<stem>.json.hwx` and one name on the server is at most [`MAX_SEGMENT`] characters, so this is derived from the
/// transport's limit (112 for `themes`, 111 for `widgets`) and never typed. Every accepted name can be written, read and
/// lose a conflict.
pub fn max_stem(dir: &str) -> usize {
    MAX_SEGMENT.saturating_sub(dir.len() + 1 + REMOTE_TAIL.len())
}

/// The characters a file name stem may hold: letters, digits, `-` and `_`.
fn stem_chars(stem: &str) -> bool {
    !stem.is_empty() && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Whether `name` is a file the sync handles: a fixed one, or `themes/<stem>.json` and `widgets/<stem>.json` with a stem
/// of the allowed characters and at most [`max_stem`] of them.
pub fn allowed(name: &str) -> bool {
    FIXED.contains(&name)
        || name.split_once('/').is_some_and(|(dir, file)| {
            DIRS.contains(&dir) && file.strip_suffix(".json").is_some_and(|stem| stem_chars(stem) && stem.len() <= max_stem(dir))
        })
}

/// Read a synced file of the data folder. An error names the logical file and never the absolute path, which a person
/// should not have to read in a popover (and which tells a reader of a log where the data folder is).
fn read_local(path: &Path, name: &str) -> Result<Option<Vec<u8>>> {
    read_limited(path, MAX_FILE).map_err(|e| {
        err(match e.kind() {
            io::ErrorKind::InvalidData => format!("{name} is larger than the limit of {MAX_FILE} bytes"),
            io::ErrorKind::InvalidInput => format!("{name} is not a regular file"),
            _ => format!("{name}: {e}"),
        })
    })
}

/// The server's file name for a logical name: `themes/dark.json` is `themes.dark.json.hwx`, `widgets/a.json` is
/// `widgets.a.json.hwx`.
fn remote_file(name: &str) -> String {
    format!("{}.hwx", name.replace('/', "."))
}

fn logical_name(remote: &str) -> Option<String> {
    let stem = remote.strip_suffix(".hwx")?;
    let name = match DIRS.iter().find_map(|d| stem.strip_prefix(*d).and_then(|r| r.strip_prefix('.')).map(|rest| format!("{d}/{rest}"))) {
        Some(n) => n,
        None => stem.to_owned(),
    };
    allowed(&name).then_some(name)
}

// ---- the local side ----------------------------------------------------------------------------------------------

/// The local files of the sync.
pub trait Source: Send {
    /// The synced names that exist now.
    fn names(&self) -> Result<Vec<String>>;
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>>;
    fn write(&self, name: &str, bytes: &[u8]) -> Result<()>;
    /// Remove the local file of `name` (a name under `themes/` or `widgets/`) after a copy of it was kept; fails without
    /// removing anything when the copy cannot be written.
    fn delete(&self, name: &str) -> Result<()>;
    /// Whether the folder `folder` (`themes` or `widgets`) exists here. A missing folder is not a deletion of its files.
    fn folder_exists(&self, folder: &str) -> bool;
    /// Local files the sync cannot carry, as a name and a sentence that says why. Reported by every run; the other files
    /// still sync. The default has none.
    fn unsyncable(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

/// Where downloaded files wait until the next start. The running app owns its files (it rewrites the layout, the settings
/// and the connection list from memory), so a download must not land in them: [`promote_incoming`] moves it into place
/// before anything is read.
const INCOMING: &str = "sync-incoming";

/// The live hashes recorded when a download was first staged (inside `sync-incoming/`), and the names kept at the last
/// start (inside the data folder). Both are local state of the sync, read bounded; damaged content counts as empty.
const STAGE_BASE: &str = ".live-at-stage.json";
const KEPT: &str = "sync-kept.json";
const NOTE_LIMIT: u64 = 256 * 1024;
const NOTE_NAMES: usize = 256;

/// What [`promote_incoming_with_report`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Promoted {
    /// The names moved into place, sorted.
    pub applied: Vec<String>,
    /// The applied names whose live file had been changed since the download was staged and was copied first.
    pub kept: Vec<String>,
    /// The names left staged because the copy of the live file could not be written; the next start tries again.
    pub skipped: Vec<String>,
    /// The ids of the saved connections that the replaced `connections.json` held and the new one does not, sorted. Empty
    /// when the new file did not read as a connection list: a corrupt or hostile file never drops anything. The caller
    /// deletes the keychain entries of these profiles ([`crate::connections::Connections::forget_secrets`]).
    pub dropped_profiles: Vec<String>,
}

/// Move what the sync downloaded into place. Called once at start, before the configuration is read. Returns the names
/// that were applied. A file that is not a synced name is removed, not applied. A live file the person changed after
/// the download was staged is copied to `sync-conflicts/` first and comes back as a conflict of the next run; see
/// [`promote_incoming_with_report`].
pub fn promote_incoming(dir: &Path) -> Vec<String> {
    promote_incoming_with_report(dir).applied
}

/// [`promote_incoming`] with what else happened: every staged name, see [`promote_where`].
pub fn promote_incoming_with_report(dir: &Path) -> Promoted {
    promote_where(dir, &|_| true)
}

/// Whether the running app leaves `name` alone: the themes and the widgets (it only reads them) and the note texts (one
/// writer, which shares a lock with the promote). The layout, the settings and the connections are rewritten from memory
/// by the running app, so they wait for the next start.
pub fn is_unowned(name: &str) -> bool {
    allowed(name) && (name == "widget_notes.json" || name.split_once('/').is_some_and(|(dir, _)| dir == "themes" || dir == "widgets"))
}

/// Move the staged files `wanted` accepts into place; every other staged file stays staged, with its record. For each
/// staged name the live file is compared with the hash recorded when the download was staged: a live file that changed
/// since (or that did not exist then) is written to `sync-conflicts/<name with / as .>.<time>` before the download
/// replaces it. When that copy cannot be written the name is skipped: the staged file and the live file stay as they
/// are. The kept names are noted in `sync-kept.json` for the next run. The staging folder is removed last, and only when
/// no staged name is left and nothing was skipped. `wanted` only ever sees synced names other than the secrets.
pub fn promote_where(dir: &Path, wanted: &dyn Fn(&str) -> bool) -> Promoted {
    let root = dir.join(INCOMING);
    let mut staged = Vec::new();
    let mut stack = vec![(root.clone(), String::new())];
    while let Some((path, prefix)) = stack.pop() {
        let Ok(read) = fs::read_dir(&path) else { continue };
        for entry in read.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            let name = format!("{prefix}{file}");
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() && prefix.is_empty() && DIRS.contains(&file.as_str()) {
                stack.push((entry.path(), format!("{file}/")));
            } else if kind.is_file() && allowed(&name) && name != SECRETS {
                staged.push((name, entry.path()));
            }
        }
    }
    staged.sort();
    let bases = load_bases(&root);
    let mut out = Promoted::default();
    let mut waiting = Vec::new();
    for (name, path) in staged {
        if !wanted(&name) {
            waiting.push(name);
            continue;
        }
        if name == LAYOUT {
            match adopt_layout(dir, &path, bases.get(&name)) {
                Adopted::Applied { edited } => {
                    if edited {
                        out.kept.push(name.clone());
                    }
                    out.applied.push(name);
                }
                Adopted::Skipped => out.skipped.push(name),
                Adopted::Refused => {
                    let _ = fs::remove_file(&path);
                }
            }
            continue;
        }
        let live_path = dir.join(&name);
        let staged_bytes = read_limited(&path, MAX_FILE).ok().flatten();
        let settings = staged_bytes.as_deref().filter(|_| name == SETTINGS).map(|b| {
            let live = read_limited(&live_path, MAX_FILE).ok().flatten();
            with_local_settings(b, live.as_deref())
        });
        if matches!(settings, Some(SettingsDownload::Refused)) {
            let _ = fs::remove_file(&path);
            continue;
        }
        let incoming = staged_bytes.as_deref().map(|b| compared_digest(&name, b));
        let mut old_connections = None;
        let edited = match read_limited(&live_path, MAX_FILE) {
            Ok(None) => false,
            Ok(Some(live)) => {
                let hash = compared_digest(&name, &live);
                if name == CONNECTIONS {
                    old_connections = Some(live.clone());
                }
                let edited = incoming.as_deref() != Some(hash.as_str())
                    && !matches!(bases.get(&name), Some(Some(base)) if is_recorded(&name, base, &live));
                // A download the loader will not take (another version, a damaged one) must not be all that is left.
                let lost = usable(&name, &live) && staged_bytes.as_deref().is_some_and(|b| !usable(&name, b));
                let changed = edited || lost;
                if changed && !copy_edit(dir, &name, &live) {
                    out.skipped.push(name);
                    continue;
                }
                changed
            }
            // Present but unreadable (too large, not a file): it cannot be copied, so it is not replaced.
            Err(_) => {
                out.skipped.push(name);
                continue;
            }
        };
        if let Some(parent) = live_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let placed = match settings {
            Some(SettingsDownload::Merged(bytes)) => write_atomic(&live_path, &bytes).and_then(|()| fs::remove_file(&path)),
            _ => fs::rename(&path, &live_path),
        };
        if placed.is_ok() {
            if edited {
                out.kept.push(name.clone());
            }
            if let (Some(old), Some(new)) = (&old_connections, &staged_bytes) {
                out.dropped_profiles = dropped_profiles(old, new);
            }
            out.applied.push(name);
        } else {
            out.skipped.push(name);
        }
    }
    if !out.kept.is_empty() {
        let mut names = load_kept(dir);
        names.extend(out.kept.iter().cloned());
        names.sort();
        names.dedup();
        names.truncate(NOTE_NAMES);
        let note = serde_json::json!({ "kept": names });
        let _ = write_atomic(&dir.join(KEPT), &serde_json::to_vec_pretty(&note).unwrap_or_default());
    }
    if out.skipped.is_empty() && waiting.is_empty() {
        let _ = fs::remove_dir_all(&root);
    } else {
        // The staged files that wait keep their own base; the entries of what was applied go.
        let mut left = bases;
        left.retain(|name, _| out.skipped.contains(name) || waiting.contains(name));
        save_bases(&root, &left);
    }
    out
}

/// The ids of the profiles the connection list `old` holds and the list `new` does not. Nothing when `new` is not a
/// connection list (it would be reset by the loader, not emptied) and nothing for a profile that is still named in it,
/// however invalid its other fields are: only a profile that is really gone counts, so a corrupt or hostile file cannot
/// make the app delete a keychain entry.
fn dropped_profiles(old: &[u8], new: &[u8]) -> Vec<String> {
    let read = |bytes: &[u8]| std::str::from_utf8(bytes).ok().map(Profiles::from_json).filter(|(_, status)| !matches!(status, LoadStatus::Reset(_)));
    let (Some((before, _)), Some((after, _))) = (read(old), read(new)) else { return Vec::new() };
    // The ids the new file names, including those a repair left out.
    let mut named: BTreeSet<String> = after.items.iter().map(|p| p.id.clone()).collect();
    if let Ok(serde_json::Value::Object(map)) = serde_json::from_slice::<serde_json::Value>(new) {
        if let Some(serde_json::Value::Array(items)) = map.get("items") {
            // A list in which no profile is usable is a broken file, not the deletion of everything.
            if after.items.is_empty() && !items.is_empty() {
                return Vec::new();
            }
            named.extend(items.iter().filter_map(|i| i.get("id").and_then(serde_json::Value::as_str)).map(str::to_owned));
        }
    }
    let mut gone: Vec<String> = before.items.iter().map(|p| p.id.clone()).filter(|id| !named.contains(id)).collect();
    gone.sort();
    gone.dedup();
    gone
}

/// Whether the loader of `name` would take `bytes`: a connection list, a profile file, or for the others a JSON object.
fn usable(name: &str, bytes: &[u8]) -> bool {
    match name {
        CONNECTIONS => usable_list(bytes).is_some(),
        INTEGRATIONS => usable_profiles(bytes).is_some(),
        _ => object(bytes).is_some(),
    }
}

/// Write the live file `bytes` of `name` to `sync-conflicts/` before it is replaced. Whether that worked.
fn copy_edit(dir: &Path, name: &str, bytes: &[u8]) -> bool {
    let copy = dir.join("sync-conflicts").join(format!("{}.{}", name.replace('/', "."), now()));
    // Owner only: what is copied may be a private file.
    write_atomic_private(&copy, bytes).is_ok()
}

fn load_bases(root: &Path) -> BTreeMap<String, Option<String>> {
    let read = read_limited(&root.join(STAGE_BASE), NOTE_LIMIT).ok().flatten();
    let mut bases: BTreeMap<String, Option<String>> = read.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    bases.retain(|name, _| allowed(name) && name != SECRETS);
    while bases.len() > NOTE_NAMES {
        bases.pop_last();
    }
    bases
}

fn save_bases(root: &Path, bases: &BTreeMap<String, Option<String>>) {
    let _ = write_atomic(&root.join(STAGE_BASE), &serde_json::to_vec(bases).unwrap_or_default());
}

/// The names `sync-kept.json` holds: only allowed names, no duplicates, at most [`NOTE_NAMES`].
fn load_kept(dir: &Path) -> Vec<String> {
    #[derive(Deserialize)]
    struct Note {
        kept: Vec<String>,
    }
    let read = read_limited(&dir.join(KEPT), NOTE_LIMIT).ok().flatten();
    let mut names = read.and_then(|b| serde_json::from_slice::<Note>(&b).ok()).map(|n| n.kept).unwrap_or_default();
    names.retain(|n| allowed(n) && n != SECRETS);
    names.sort();
    names.dedup();
    names.truncate(NOTE_NAMES);
    names
}

/// The synced names that are staged in `root`.
fn promote_names(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for fixed in FIXED.iter().filter(|n| **n != SECRETS) {
        if root.join(fixed).is_file() {
            out.push((*fixed).to_owned());
        }
    }
    for d in DIRS {
        if let Ok(read) = fs::read_dir(root.join(d)) {
            for entry in read.flatten() {
                let name = format!("{d}/{}", entry.file_name().to_string_lossy());
                if allowed(&name) && entry.path().is_file() {
                    out.push(name);
                }
            }
        }
    }
    out
}

// ---- the layout unit ---------------------------------------------------------------------------------------------

/// The payload of the name `layout.json`. A layout names panes by small per-device counters, and what runs in a pane
/// (a saved connection, a file browser, the monitor) is kept in two machine-local files keyed by the same numbers. So the
/// layout travels with the part of those files that makes sense on another computer, and an adoption replaces both as
/// one step. The unit is built from the live files without changing them.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Unit {
    unit: u32,
    layout: serde_json::Value,
    /// Pane id to the id of a saved connection.
    #[serde(default)]
    connections: BTreeMap<String, String>,
    /// Pane id to its block; only blocks that [`blocks::portable`] accepts.
    #[serde(default)]
    blocks: BTreeMap<String, Block>,
}

/// What a downloaded `layout.json` is: a unit, or the plain layout an older build uploaded.
enum Download {
    Unit(Unit),
    Plain(serde_json::Value),
}

/// A connection id or a block source that names a saved connection.
fn named_id(s: &str) -> bool {
    s.len() <= MAX_ID && safe_segment(s)
}

/// A block the unit may hold: a source (this computer or a saved connection) and a bounded path.
fn block_fits(block: &Block) -> bool {
    !block.source.is_empty()
        && (block.source == blocks::LOCAL || named_id(&block.source))
        && block.path.len() <= MAX_BLOCK_PATH
        && !block.path.contains('\0')
}

/// A pane id as the app writes it: decimal digits without a sign or a leading zero, so one pane has one spelling.
fn is_pane_key(key: &str) -> bool {
    key.parse::<PaneId>().is_ok_and(|pane| pane.to_string() == key)
}

/// The value with every object's keys in sorted order, so the same content always gives the same bytes.
fn sorted(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            let ordered: BTreeMap<String, Value> = map.into_iter().map(|(k, v)| (k, sorted(v))).collect();
            Value::Object(ordered.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// The two pane files of the data folder, each as the entries that are fit for a unit: a numeric pane key and a value
/// that passes the bounds. A missing or unreadable file is empty; one entry that does not fit is left out.
fn live_assignments(dir: &Path) -> (BTreeMap<String, String>, BTreeMap<String, Block>) {
    let read = |file: &str| -> serde_json::Map<String, serde_json::Value> {
        match read_limited(&dir.join(file), PANE_FILE_LIMIT).ok().flatten().and_then(|b| serde_json::from_slice(&b).ok()) {
            Some(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        }
    };
    let mut connections = BTreeMap::new();
    for (key, value) in read(PANES_FILE) {
        let (true, Some(id)) = (is_pane_key(&key), value.as_str().filter(|id| named_id(id))) else { continue };
        if connections.len() < MAX_UNIT_ENTRIES {
            connections.insert(key, id.to_owned());
        }
    }
    let mut shared = BTreeMap::new();
    for (key, value) in read(BLOCKS_FILE) {
        let (true, Ok(block)) = (is_pane_key(&key), serde_json::from_value::<Block>(value)) else { continue };
        if blocks::portable(&block) && block_fits(&block) && shared.len() < MAX_UNIT_ENTRIES {
            shared.insert(key, block);
        }
    }
    (connections, shared)
}

/// The unit of this device, as its canonical bytes (sorted keys, no whitespace), built from `layout.json` and the two
/// pane files. `None` when there is no layout. A layout that is not a JSON object is an error that names it: it would
/// be refused by every other device.
fn live_unit(dir: &Path) -> Result<Option<Vec<u8>>> {
    let Some(bytes) = read_local(&dir.join(LAYOUT), LAYOUT)? else { return Ok(None) };
    let layout: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| err(format!("{LAYOUT} is not valid JSON: {e}")))?;
    if !layout.is_object() {
        return Err(err(format!("{LAYOUT} is not a layout (not a JSON object)")));
    }
    let (connections, blocks) = live_assignments(dir);
    let unit = Unit { unit: UNIT_VERSION, layout: sorted(layout), connections, blocks };
    Ok(Some(serde_json::to_vec(&unit).map_err(|e| err(e.to_string()))?))
}

/// Check the bytes of a downloaded `layout.json` before anything is staged or applied: a unit of this version with
/// nothing but the members it names, a layout that is an object, numeric pane keys, safe connection ids and bounded
/// maps; or a plain layout object (no `unit` member). Anything else is refused.
fn check_download(bytes: &[u8]) -> Result<Download> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(err("the synced layout is too large"));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| err(format!("the synced layout is not valid JSON: {e}")))?;
    let Some(object) = value.as_object() else { return Err(err("the synced layout is not a JSON object")) };
    if !object.contains_key("unit") {
        return Ok(Download::Plain(value));
    }
    let unit: Unit = serde_json::from_value(value).map_err(|e| err(format!("the synced layout unit is not valid: {e}")))?;
    if unit.unit != UNIT_VERSION {
        return Err(err("the synced layout unit is of another version; update holzWave"));
    }
    if !unit.layout.is_object() {
        return Err(err("the synced layout unit holds a layout that is not an object"));
    }
    if unit.connections.len() > MAX_UNIT_ENTRIES || unit.blocks.len() > MAX_UNIT_ENTRIES {
        return Err(err("the synced layout unit holds too many pane assignments"));
    }
    for (pane, id) in &unit.connections {
        if !is_pane_key(pane) || !named_id(id) {
            return Err(err("the synced layout unit names a pane or a connection that is not valid"));
        }
    }
    for (pane, block) in &unit.blocks {
        if !is_pane_key(pane) || !block_fits(block) {
            return Err(err("the synced layout unit holds a block that is not valid"));
        }
    }
    Ok(Download::Unit(unit))
}

/// How the promote of `layout.json` ended.
enum Adopted {
    /// Applied; whether the live unit had been changed since the download was staged (its layout was copied first).
    Applied { edited: bool },
    /// Left staged, nothing live touched: a backup copy could not be written, or a write failed.
    Skipped,
    /// Not a unit or layout (a planted file): removed, not applied.
    Refused,
}

/// Whether the live pane file `file` holds something a replacement would lose: it exists, is not an empty object and
/// does not say what `target` says. `Err` when it cannot be read (so it cannot be copied either).
fn pane_file_needs_copy(dir: &Path, file: &str, target: &serde_json::Value) -> io::Result<Option<Vec<u8>>> {
    let Some(live) = read_limited(&dir.join(file), PANE_FILE_LIMIT)? else { return Ok(None) };
    let same = serde_json::from_slice::<serde_json::Value>(&live).is_ok_and(|v| v == *target || v.as_object().is_some_and(serde_json::Map::is_empty));
    Ok((!same).then_some(live))
}

/// Adopt the staged `layout.json` at `staged` as one step: copy what is replaced to `sync-conflicts/`, write the two pane
/// files, then the layout, then remove the staged file. The order makes a crash in between repeat the whole step at the
/// next start. A backup that cannot be written stops the adoption before anything live is touched.
fn adopt_layout(dir: &Path, staged: &Path, base: Option<&Option<String>>) -> Adopted {
    let Ok(Some(bytes)) = read_limited(staged, MAX_FILE) else { return Adopted::Refused };
    let Ok(download) = check_download(&bytes) else { return Adopted::Refused };
    let (layout, connections, blocks) = match download {
        Download::Unit(unit) => {
            // What a unit shares is what `portable` accepts, whoever built it.
            let shared: BTreeMap<String, Block> = unit.blocks.into_iter().filter(|(_, b)| blocks::portable(b)).collect();
            (unit.layout, unit.connections, shared)
        }
        Download::Plain(layout) => (layout, BTreeMap::new(), BTreeMap::new()),
    };
    let (Ok(connections_target), Ok(blocks_target)) = (serde_json::to_value(&connections), serde_json::to_value(&blocks)) else {
        return Adopted::Skipped;
    };
    // The live layout counts as edited like any synced file (see `promote_where`), judged on the unit it makes.
    let live_layout = match read_limited(&dir.join(LAYOUT), MAX_FILE) {
        Ok(live) => live,
        Err(_) => return Adopted::Skipped,
    };
    let live_hash = match live_layout {
        Some(_) => live_unit(dir).ok().flatten().map(|u| digest(&u)),
        None => None,
    };
    let edited = live_hash.as_deref().is_some_and(|hash| {
        hash != digest(&bytes) && !matches!(base, Some(Some(recorded)) if recorded == hash)
    });
    // Backups first: nothing live changes unless every copy is written.
    let mut copies: Vec<(String, Vec<u8>)> = Vec::new();
    for (file, target) in [(PANES_FILE, &connections_target), (BLOCKS_FILE, &blocks_target)] {
        match pane_file_needs_copy(dir, file, target) {
            Ok(Some(live)) => copies.push((file.to_owned(), live)),
            Ok(None) => {}
            Err(_) => return Adopted::Skipped,
        }
    }
    if edited {
        if let Some(live) = live_layout {
            copies.push((LAYOUT.to_owned(), live));
        }
    }
    for (name, live) in &copies {
        if !copy_edit(dir, name, live) {
            return Adopted::Skipped;
        }
    }
    let pretty = |v: &serde_json::Value| serde_json::to_vec_pretty(v).unwrap_or_default();
    let written = write_atomic_private(&dir.join(PANES_FILE), &pretty(&connections_target))
        .and_then(|()| write_atomic(&dir.join(BLOCKS_FILE), &pretty(&blocks_target)))
        .and_then(|()| write_atomic(&dir.join(LAYOUT), &pretty(&layout)))
        .and_then(|()| fs::remove_file(staged));
    if written.is_ok() { Adopted::Applied { edited } } else { Adopted::Skipped }
}

/// The configuration folder, plus the connection secrets as the virtual file [`SECRETS`]. Downloads are staged, see
/// [`promote_incoming`]; what is staged counts as the local version, and the live hash at staging is recorded.
pub struct ConfigSource {
    dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
}

impl ConfigSource {
    pub fn new(dir: impl Into<PathBuf>, secrets: Arc<dyn SecretStore>) -> Self {
        Self { dir: dir.into(), secrets }
    }

    /// Note the live hash of `name` the first time a download is staged for it (a second download before the start
    /// keeps the first value). No entry, or no room for one, means the next promote treats a differing live file as
    /// changed, which only ever costs a copy.
    fn record_live(&self, name: &str) {
        let root = self.dir.join(INCOMING);
        let mut bases = load_bases(&root);
        if bases.contains_key(name) || bases.len() >= NOTE_NAMES {
            return;
        }
        // The layout is judged as the unit it makes with the pane files, like everything the sync reads of it.
        let live = if name == LAYOUT {
            live_unit(&self.dir).ok().flatten()
        } else {
            read_limited(&self.dir.join(name), MAX_FILE).ok().flatten()
        };
        bases.insert(name.to_owned(), live.as_deref().map(|b| compared_digest(name, b)));
        save_bases(&root, &bases);
    }

    /// The keychain accounts of the connection profiles whose secrets the sync carries. A downloaded `connections.json`
    /// waits in `sync-incoming/` until the next start and counts as the local version of its name (see [`Source::read`]),
    /// so its profiles are the ones that are meant: the live list would still name a profile that another computer
    /// removed, and a run before the start would upload the stale `ssh:<id>` secret. A staged file that does not read as
    /// a connection list is not used.
    fn accounts(&self) -> Vec<String> {
        let mut accounts: Vec<String> = self.connection_list().items.iter().map(|p| p.secret_account()).collect();
        accounts.extend(self.integration_accounts());
        accounts
    }

    /// The connection list that is meant: the staged one when it is usable, else the live one.
    fn connection_list(&self) -> Profiles {
        let staged = read_limited(&self.dir.join(INCOMING).join(CONNECTIONS), MAX_FILE).ok().flatten().and_then(|b| usable_list(&b));
        staged.unwrap_or_else(|| Profiles::load(&self.dir).0)
    }

    /// Put checked synced secrets into the keychain. A password or passphrase goes where the computer that sent it says it
    /// was saved for, and that is what is recorded ([`crate::secret_targets`]). The connection list is not asked: it is
    /// another file, and a server can serve an old one beside the newest secrets. One that comes without a target keeps its
    /// record when the value is the one this computer has; a new value has none then, so the connection asks for it again.
    fn apply_secrets(&self, map: &BTreeMap<String, Synced>) -> Result<()> {
        let records = SecretTargets::new(&self.dir);
        let (live, status) = Profiles::load(&self.dir);
        if !matches!(status, LoadStatus::Reset(_)) {
            records.record_earlier(&live, self.secrets.as_ref());
        }
        let known = records.targets()?;
        let mut targets: BTreeMap<&str, Option<&Target>> = BTreeMap::new();
        for (account, synced) in map {
            let Some(id) = account.strip_prefix("ssh:") else { continue };
            let target = match &synced.target {
                Some(target) => Some(target),
                None if self.secrets.get(account)?.as_ref() == Some(&synced.value) => known.get(id),
                None => None,
            };
            targets.insert(id, target);
        }
        // A record that will not hold goes before the new value comes: whatever fails below, no new value stands beside an
        // old target.
        let stale: BTreeMap<&str, Option<&Target>> =
            targets.iter().filter(|(id, target)| known.contains_key(**id) && known.get(**id) != **target).map(|(id, _)| (*id, None)).collect();
        if !stale.is_empty() {
            records.replace(&stale, self.secrets.as_ref())?;
        }
        let mut failed = None;
        for (account, synced) in map {
            if let Err(e) = self.secrets.set(account, &synced.value) {
                failed = Some((account, e));
                break;
            }
        }
        // Also after a failure: what did reach the keychain has its record, and what was not tried keeps the one it had.
        if let Some((account, _)) = &failed {
            for (id, target) in &mut targets {
                let own = format!("ssh:{id}");
                if own == **account {
                    *target = known.get(*id).filter(|_| !stale.contains_key(id));
                } else if own > **account {
                    *target = known.get(*id);
                }
            }
        }
        if !targets.is_empty() {
            records.replace(&targets, self.secrets.as_ref())?;
        }
        failed.map_or(Ok(()), |(_, e)| Err(e))
    }

    /// The keychain accounts (`int:<profile id>:<NAME>`) of the secret variables that the integration profiles declare.
    /// They come from the profile file and never from the keychain's own listing, so an entry that no profile names is
    /// never read or sent. Like the connection list, a downloaded `integrations.json` that waits in `sync-incoming/` is the
    /// local version of its name and decides, when it passes the loader's validation; otherwise the live file does, and a
    /// file that fails validation names nothing. The file is only read here: the loader's own entry point would keep a
    /// `.bad` copy of a damaged file, and a sync must not be what writes that.
    fn integration_accounts(&self) -> Vec<String> {
        let read = |path: PathBuf| read_limited(&path, profiles::MAX_BYTES).ok().flatten().and_then(|b| usable_profiles(&b));
        let set = read(self.dir.join(INCOMING).join(INTEGRATIONS)).or_else(|| read(self.dir.join(INTEGRATIONS))).unwrap_or_default();
        set.items
            .iter()
            .flat_map(|profile| {
                profile.secret_env.iter().filter_map(|listed| EnvName::parse(listed).ok()).map(|name| profiles::secret_account(&profile.id, &name))
            })
            .collect()
    }
}

/// The profiles `bytes` holds when the loader's whole-file validation accepts them; `None` otherwise (not text, not valid,
/// empty). Nothing is written, whatever the bytes are.
fn usable_profiles(bytes: &[u8]) -> Option<IntegrationProfiles> {
    IntegrationProfiles::parse(std::str::from_utf8(bytes).ok()?).ok()
}

// ---- the secrets as they travel --------------------------------------------------------------------------------

/// The version of the secrets payload that is written. The flat map of account to value that earlier builds wrote has no
/// version member.
const SECRETS_VERSION: u64 = 2;

/// One synced secret: the value, and for a connection what it was saved for, as the computer that sent it has it recorded.
/// No `Debug`: nothing of it belongs in a log.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Synced {
    value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<Target>,
}

/// The plain text of the synced secrets. The accounts are sorted, so the same secrets give the same bytes.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretsPayload {
    version: u64,
    secrets: BTreeMap<String, Synced>,
}

/// The version member of a payload, whatever else it holds. No account is called `version`, so a flat map has none.
#[derive(Deserialize)]
struct SecretsVersion {
    version: Option<serde_json::Value>,
}

/// Read the synced secrets of this or an earlier version, each entry of the earlier one without a target. Nothing is
/// checked beyond the shape. An error says where, never what: serde's own text may quote a value.
fn parse_secrets(bytes: &[u8]) -> Result<BTreeMap<String, Synced>> {
    let damaged = |e: serde_json::Error| err(format!("the synced secrets are damaged (line {}, column {})", e.line(), e.column()));
    let Some(version) = serde_json::from_slice::<SecretsVersion>(bytes).map_err(damaged)?.version else {
        let flat: BTreeMap<String, String> = serde_json::from_slice(bytes).map_err(damaged)?;
        return Ok(flat.into_iter().map(|(account, value)| (account, Synced { value, target: None })).collect());
    };
    match version.as_u64() {
        Some(SECRETS_VERSION) => Ok(serde_json::from_slice::<SecretsPayload>(bytes).map_err(damaged)?.secrets),
        Some(newer) if newer > SECRETS_VERSION => Err(err("the synced secrets were written by a newer holzWave; update this computer")),
        _ => Err(err("the synced secrets are damaged (their version is not one)")),
    }
}

/// Whether `recorded` is the hash of the secrets in `bytes` as an earlier build wrote them, the flat map without targets.
fn is_flat_record(name: &str, recorded: &str, bytes: &[u8]) -> bool {
    name == SECRETS
        && parse_secrets(bytes).is_ok_and(|secrets| {
            let flat: BTreeMap<&str, &str> = secrets.iter().map(|(account, synced)| (account.as_str(), synced.value.as_str())).collect();
            serde_json::to_vec(&flat).is_ok_and(|flat| recorded == digest(&flat))
        })
}

/// What a refused account says. The sentences name no account and no value.
const NOT_AN_ACCOUNT: &str = "the synced secrets name an account that is not a connection";
const BAD_VALUE: &str = "the synced secrets hold an integration value that is empty, larger than 1024 bytes or not text";
const TOO_LONG: &str = "the synced secrets hold a value that is longer than the keychain takes";
const TOO_MANY: &str = "the synced secrets name more integration variables than the profiles can declare";
const TOO_MANY_CONNECTIONS: &str = "the synced secrets name more connections than a list can hold";
const BAD_TARGET: &str = "the synced secrets name a target that no connection can have";
/// The most `int:` accounts one payload may hold: 64 profiles of 8 secret names, the most a profile file can declare.
const MAX_INT_ACCOUNTS: usize = profiles::MAX_PROFILES * profiles::MAX_SECRET_NAMES;

/// Whether every entry of a payload from another device is one this device accepts, before any of them is applied. Exactly
/// two account shapes exist: `ssh:<safe segment>` (a saved connection) and `int:<profile id>:<ENV NAME>` (a secret variable
/// of an integration profile, parsed by the validators of the integrate module), the latter with a value of 1 to 1024
/// bytes without a NUL and at most [`MAX_INT_ACCOUNTS`] of them. Only the first shape can have a target, and it must be one
/// for that connection ([`Target::is_for`]). Anything else refuses the whole payload, so a mixed one
/// applies nothing and no other keychain entry (a provider key, a kubeconfig token) can be reached from a synced file.
fn check_secrets(map: &BTreeMap<String, Synced>) -> Result<()> {
    let (mut integration, mut connections) = (0usize, 0usize);
    for (account, Synced { value, target }) in map {
        if let Some(id) = account.strip_prefix("ssh:") {
            if !safe_segment(id) {
                return Err(err(NOT_AN_ACCOUNT));
            }
            connections += 1;
            if connections > crate::profiles::MAX_PROFILES {
                return Err(err(TOO_MANY_CONNECTIONS));
            }
            if target.as_ref().is_some_and(|target| !target.is_for(id)) {
                return Err(err(BAD_TARGET));
            }
            // The keychain would refuse it after the entries before it were written.
            if value.len() > crate::secrets::MAX_LEN {
                return Err(err(TOO_LONG));
            }
        } else if let Some((profile, name)) = account.strip_prefix("int:").and_then(|rest| rest.split_once(':')) {
            if ProfileId::parse(profile).is_err() || EnvName::parse(name).is_err() {
                return Err(err(NOT_AN_ACCOUNT));
            }
            if target.is_some() {
                return Err(err(BAD_TARGET));
            }
            integration += 1;
            if integration > MAX_INT_ACCOUNTS {
                return Err(err(TOO_MANY));
            }
            if value.is_empty() || value.len() > profiles::MAX_SECRET || value.contains('\0') {
                return Err(err(BAD_VALUE));
            }
        } else {
            return Err(err(NOT_AN_ACCOUNT));
        }
    }
    Ok(())
}

/// The connection list `bytes` holds, or `None` when it is not one the loader would use: not text, not a list of this
/// version, or a list that names profiles of which none is usable (a broken file, not the removal of every profile).
fn usable_list(bytes: &[u8]) -> Option<Profiles> {
    let (profiles, status) = Profiles::from_json(std::str::from_utf8(bytes).ok()?);
    if matches!(status, LoadStatus::Reset(_)) {
        return None;
    }
    if profiles.items.is_empty() {
        let raw: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        if raw.get("items").and_then(serde_json::Value::as_array).is_some_and(|items| !items.is_empty()) {
            return None;
        }
    }
    Some(profiles)
}

impl Source for ConfigSource {
    fn names(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for name in FIXED.iter().filter(|n| **n != SECRETS) {
            if self.dir.join(name).is_file() {
                out.push((*name).to_owned());
            }
        }
        for d in DIRS {
            if let Ok(read) = fs::read_dir(self.dir.join(d)) {
                for entry in read.flatten() {
                    let name = format!("{d}/{}", entry.file_name().to_string_lossy());
                    if allowed(&name) && entry.path().is_file() {
                        out.push(name);
                    }
                }
            }
        }
        for staged in promote_names(&self.dir.join(INCOMING)) {
            if !out.contains(&staged) {
                out.push(staged);
            }
        }
        if !self.accounts().is_empty() {
            out.push(SECRETS.to_owned());
        }
        out.sort();
        Ok(out)
    }

    fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        if !allowed(name) {
            return Err(err("not a synced file"));
        }
        if name == SECRETS {
            let mut secrets = BTreeMap::new();
            for account in self.accounts() {
                if let Some(value) = self.secrets.get(&account)? {
                    secrets.insert(account, Synced { value, target: None });
                }
            }
            if secrets.is_empty() {
                return Ok(None);
            }
            // A record that cannot be read for now is an error: sent without it, every other computer would ask again. One
            // that the other computers would refuse is not sent.
            let mut targets = SecretTargets::new(&self.dir).targets()?;
            for (account, synced) in &mut secrets {
                let own = account.strip_prefix("ssh:").and_then(|id| targets.remove(id).filter(|target| target.is_for(id)));
                synced.target = own;
            }
            return Ok(Some(serde_json::to_vec(&SecretsPayload { version: SECRETS_VERSION, secrets }).unwrap_or_default()));
        }
        if let Some(staged) = read_local(&self.dir.join(INCOMING).join(name), name)? {
            return Ok(Some(staged));
        }
        if name == LAYOUT {
            return live_unit(&self.dir);
        }
        read_local(&self.dir.join(name), name)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        if !allowed(name) {
            return Err(err("not a synced file"));
        }
        if name == SECRETS {
            let map = parse_secrets(bytes)?;
            // Everything is checked before anything is applied: a hostile payload cannot reach any other entry, and a
            // payload with one bad entry applies none of them.
            check_secrets(&map)?;
            return self.apply_secrets(&map);
        }
        if name == LAYOUT {
            // Staged verbatim, so it counts as the local version; refused before anything is staged when it is not a layout.
            check_download(bytes)?;
        }
        self.record_live(name);
        // The staged file is renamed into place, so it has its mode: the connection list is private.
        let write = if name == CONNECTIONS { write_atomic_private } else { write_atomic };
        Ok(write(&self.dir.join(INCOMING).join(name), bytes)?)
    }

    fn delete(&self, name: &str) -> Result<()> {
        if !deletable(name) {
            return Err(err("the sync never deletes this file"));
        }
        let live = self.dir.join(name);
        // The copy comes first: when it cannot be written nothing is removed.
        if let Some(bytes) = read_local(&live, name)? {
            if !copy_edit(&self.dir, name, &bytes) {
                return Err(err("a copy of the file could not be kept in sync-conflicts, so it was not removed"));
            }
        }
        match fs::remove_file(&live) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let root = self.dir.join(INCOMING);
        match fs::remove_file(root.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut bases = load_bases(&root);
        if bases.remove(name).is_some() {
            save_bases(&root, &bases);
        }
        Ok(())
    }

    fn folder_exists(&self, folder: &str) -> bool {
        DIRS.contains(&folder) && fs::metadata(self.dir.join(folder)).is_ok_and(|m| m.is_dir())
    }

    /// The files of `themes/` and `widgets/` whose names have the right characters but too many of them to be a file on
    /// the server. At most [`MAX_UNSYNCABLE_SHOWN`] per folder are named; one more entry counts the rest.
    fn unsyncable(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for dir in DIRS {
            let Ok(read) = fs::read_dir(self.dir.join(dir)) else { continue };
            let max = max_stem(dir);
            let mut long: Vec<(String, usize)> = Vec::new();
            for entry in read.flatten().take(NOTE_NAMES) {
                let file = entry.file_name().to_string_lossy().into_owned();
                let Some(stem) = file.strip_suffix(".json") else { continue };
                let length = stem.len();
                if stem_chars(stem) && length > max && entry.path().is_file() {
                    long.push((file, length));
                }
            }
            long.sort();
            for (file, length) in long.iter().take(MAX_UNSYNCABLE_SHOWN) {
                out.push((
                    format!("{dir}/{file}"),
                    format!("the file name is too long to sync: at most {max} characters before .json in {dir}/, this one has {length}"),
                ));
            }
            if long.len() > MAX_UNSYNCABLE_SHOWN {
                out.push(((*dir).to_owned(), format!("{} more files in {dir}/ have names too long to sync", long.len() - MAX_UNSYNCABLE_SHOWN)));
            }
        }
        out
    }
}

// ---- what the last run left behind -------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Seen {
    counter: u64,
    etag: String,
    /// The hash of the content last in agreement; empty for a deleted name.
    hash: String,
    /// The SHA-256 of the sealed blob this device last wrote to the server or read from it: the identity of a server
    /// version (an ETag alone is not, see [`Remote`]). Empty in the record of an older build.
    #[serde(default)]
    blob: String,
    /// The name was deleted (the server holds a tombstone) and the local file is gone.
    #[serde(default, skip_serializing_if = "is_false")]
    deleted: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    /// This device, hex of 16 random bytes.
    device: String,
    /// The SHA-256 hex of the identity of the target this record was made against and of its folder's salt (see
    /// [`Syncer::with_target`]); never the address, the user name or the salt itself. Absent in the record of an older
    /// build, which adopts the target of its next run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    files: BTreeMap<String, Seen>,
}

impl State {
    fn load(dir: &Path) -> Result<State> {
        let mut state: State = match read_limited(&dir.join(STATE), 1 << 20)? {
            Some(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
                // The run starts without a record and writes one; what was there is kept.
                let _ = backup_bad(&dir.join(STATE));
                State::default()
            }),
            None => State::default(),
        };
        if unhex(&state.device).is_none_or(|d| d.len() != 16) {
            state.device = hex(&crypto::random::<16>()?);
        }
        Ok(state)
    }

    /// Bind the record to `target`. A record without one (an older build) takes it and is kept: `off()` always deleted
    /// the record of a previous account, so it can only be of this target. A record of another target is dropped
    /// whole but for the device id, because what it says about files (counters, ETags, hashes, deletions) is true of a
    /// folder that is not the one the run talks to: kept, it makes every unchanged file look in agreement with a target
    /// that does not have it, and nothing is uploaded. The local files are never touched here.
    fn adopt_target(&mut self, target: &str) {
        match self.target.as_deref() {
            Some(recorded) if recorded != target => {
                *self = State { device: std::mem::take(&mut self.device), target: Some(target.to_owned()), files: BTreeMap::new() };
            }
            Some(_) => {}
            None => self.target = Some(target.to_owned()),
        }
    }

    fn save(&self, dir: &Path) -> Result<()> {
        Ok(write_atomic(&dir.join(STATE), &serde_json::to_vec_pretty(self).unwrap_or_default())?)
    }

    fn device(&self) -> [u8; 16] {
        let mut d = [0u8; 16];
        if let Some(b) = unhex(&self.device) {
            d.copy_from_slice(&b);
        }
        d
    }
}

// ---- the server's meta file --------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Meta {
    format: u8,
    m_kib: u32,
    t: u32,
    p: u32,
    salt: String,
    /// A known text sealed with the key, so a wrong passphrase is told at the start and not file by file.
    check: String,
}

const CHECK_TEXT: &[u8] = b"holzwave sync";

// ---- a run -------------------------------------------------------------------------------------------------------

/// What the listing says about one server file. The ETag of a server like Nextcloud moves once per second, so two
/// writes of one name inside a second share it: it is a hint. The checksum (when the server reports one) is another
/// hint. What a server version *is* is the SHA-256 of its sealed blob ([`Seen::blob`]), which only a read can tell.
#[derive(Clone, Debug)]
struct Remote {
    etag: String,
    checksum: Option<String>,
}

/// A server file read in full: its blob, the ETag of that read, the version stamp and plaintext it opens to, and the
/// digest of the blob (the identity of the version).
struct Fetched {
    blob: Vec<u8>,
    etag: String,
    stamp: Stamp,
    plain: zeroize::Zeroizing<Vec<u8>>,
    blob_digest: String,
}

/// What one run did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub uploaded: Vec<String>,
    pub downloaded: Vec<String>,
    /// Names where both sides had changed; the version that lost is kept.
    pub conflicts: Vec<String>,
    /// A name and why it could not be synced; the others were.
    pub errors: Vec<(String, String)>,
    /// Files this device removed because another device deleted them (a copy is in `sync-conflicts/`).
    pub removed: Vec<String>,
    /// Files this device deleted, whose tombstones were sent.
    pub deleted: Vec<String>,
}

pub struct Syncer<B: Backend, S: Source> {
    backend: B,
    source: S,
    key: Key,
    dir: PathBuf,
    state: State,
    /// The salt of the folder's `meta.json` (hex), random for every folder made: what tells one folder from another behind
    /// the same address (two accounts on one server, or a folder deleted and made again).
    salt: String,
    /// The directory for the copies of local versions that lost (`None`: keep none).
    conflicts_dir: Option<PathBuf>,
    /// The names whose deletion this run may send (see [`Self::plan_deletions`]).
    sendable: BTreeSet<String>,
    /// The files this run removed because another device deleted them, and whether the limit was already reported.
    removed_now: usize,
    removal_limit_told: bool,
}

impl<B: Backend, S: Source> Syncer<B, S> {
    /// Open the sync folder on the server (creating it with a new key on the first use) and check the passphrase.
    /// `dir` is where `sync_state.json` lives.
    pub fn connect(backend: B, source: S, dir: &Path, passphrase: &str) -> Result<Self> {
        Self::connect_with(backend, source, dir, passphrase, Kdf::default())
    }

    /// [`Self::connect`] with the key derivation parameters a new folder is made with (an existing folder has its own).
    pub fn connect_with(backend: B, source: S, dir: &Path, passphrase: &str, kdf: Kdf) -> Result<Self> {
        backend.ensure("")?;
        backend.ensure(FILES)?;
        backend.ensure(BACKUPS)?;
        let state = State::load(dir)?;
        let (key, salt) = match backend.get(META)? {
            Some((bytes, _)) => Self::open_meta(&bytes, passphrase)?,
            None => match Self::create_meta(&backend, passphrase, kdf)? {
                Some(opened) => opened,
                // Another device made it a moment ago.
                None => {
                    let (bytes, _) = backend.get(META)?.ok_or_else(|| err("the sync folder disappeared"))?;
                    Self::open_meta(&bytes, passphrase)?
                }
            },
        };
        Ok(Self { backend, source, key, dir: dir.to_path_buf(), state, salt, conflicts_dir: Some(dir.join("sync-conflicts")),
            sendable: BTreeSet::new(),
            removed_now: 0,
            removal_limit_told: false,
        })
    }

    /// Name the target this run talks to, as the text `<transport>:<endpoint>|<user>` (the server: its origin and no user).
    /// The record is bound to that text and to the salt of the folder's `meta.json`, and only the SHA-256 of both is kept.
    /// The salt is random for every folder made, so it tells apart what the text cannot: two accounts on one server (the
    /// device does not know which account it signed in as), and a folder that was deleted or restored empty and made again.
    /// The same folder keeps its salt, so the same account again keeps its record. A record made against another target is
    /// discarded before the run (see [`State::adopt_target`]), so the new folder gets every file. Call it before
    /// [`Self::sync_once`]; a caller that never does keeps the record as it is.
    #[must_use]
    pub fn with_target(mut self, identity: &str) -> Self {
        let folder = format!("{identity}|{}", self.salt);
        self.state.adopt_target(&sha256_hex(folder.as_bytes()));
        self
    }

    /// The key and the salt (lower-case hex) of a folder's `meta.json`.
    fn open_meta(bytes: &[u8], passphrase: &str) -> Result<(Key, String)> {
        let meta: Meta = serde_json::from_slice(bytes).map_err(|_| err("the sync folder has no valid meta.json"))?;
        if meta.format != crypto::FORMAT {
            return Err(err("the sync folder is of a newer format; update holzWave"));
        }
        let salt = unhex(&meta.salt).ok_or_else(|| err("the sync folder has a damaged salt"))?;
        let key = Key::derive(passphrase, &salt, Kdf { m_kib: meta.m_kib, t: meta.t, p: meta.p })?;
        let check = unhex(&meta.check).ok_or_else(|| err("the sync folder has a damaged check"))?;
        match key.open(META, &check) {
            Ok((_, plain)) if *plain == CHECK_TEXT => Ok((key, hex(&salt))),
            _ => Err(err("the passphrase is wrong for this sync folder")),
        }
    }

    /// The key and the salt of a new folder; `None` when another device created the folder first.
    fn create_meta(backend: &B, passphrase: &str, kdf: Kdf) -> Result<Option<(Key, String)>> {
        let salt: [u8; 16] = crypto::random()?;
        let key = Key::derive(passphrase, &salt, kdf)?;
        let stamp = Stamp { counter: 0, time: now(), device: [0; 16] };
        let check = key.seal(META, stamp, CHECK_TEXT)?;
        let meta = Meta { format: crypto::FORMAT, m_kib: kdf.m_kib, t: kdf.t, p: kdf.p, salt: hex(&salt), check: hex(&check) };
        match backend.put(META, &serde_json::to_vec(&meta).unwrap_or_default(), &Cond::Absent) {
            Ok(_) => Ok(Some((key, meta.salt))),
            Err(e) if e.to_string().contains(CONFLICT) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Bring both sides level.
    pub fn sync_once(&mut self) -> Result<Report> {
        let remote: BTreeMap<String, Remote> = self
            .backend
            .list(FILES)?
            .into_iter()
            .filter_map(|e| logical_name(&e.name).map(|n| (n, Remote { etag: e.etag, checksum: e.checksum })))
            .collect();
        let mut names: Vec<String> = self.source.names()?;
        names.extend(remote.keys().cloned());
        // A local deletion is noticed even when the name is no longer among the local files.
        names.extend(self.state.files.iter().filter(|(n, s)| !s.deleted && deletable(n)).map(|(n, _)| n.clone()));
        names.sort();
        names.dedup();
        let kept = load_kept(&self.dir);
        let mut report = Report::default();
        self.plan_deletions(&remote, &names, &mut report);
        for name in names {
            if let Err(e) = self.one(&name, remote.get(&name).cloned(), &mut report) {
                report.errors.push((name, e.to_string()));
            }
        }
        // Files the transport cannot carry are told every run, until they are renamed; the others were synced above.
        report.errors.extend(self.source.unsyncable());
        self.state.save(&self.dir)?;
        // The names a start kept before replacing them come back as conflicts, once.
        for name in kept {
            if !report.conflicts.contains(&name) {
                report.conflicts.push(name);
            }
        }
        let _ = fs::remove_file(self.dir.join(KEPT));
        Ok(report)
    }

    /// Decide before the run which local deletions may be sent. A deletion is a name that is in agreement with the server
    /// (the server's file is the one this device last saw), whose local file is not found (any other result of the read
    /// is an error of that name, found later, and never a deletion). The deletions of a folder that does not exist are
    /// not sent (a missing folder is a mistake, reported once), and a run that would send more than
    /// [`MAX_DELETES_SENT`] sends none of them (reported once per folder), so a mass deletion stops whole.
    fn plan_deletions(&mut self, remote: &BTreeMap<String, Remote>, names: &[String], report: &mut Report) {
        self.sendable.clear();
        self.removed_now = 0;
        self.removal_limit_told = false;
        let mut gone: BTreeMap<&str, Vec<&String>> = BTreeMap::new();
        for name in names.iter().filter(|n| deletable(n)) {
            let agreed = self.state.files.get(name.as_str()).is_some_and(|s| !s.deleted && remote.get(name.as_str()).is_some_and(|r| r.etag == s.etag));
            if agreed && matches!(self.source.read(name), Ok(None)) {
                gone.entry(folder_of(name)).or_default().push(name);
            }
        }
        gone.retain(|folder, _| {
            let there = self.source.folder_exists(folder);
            if !there {
                report.errors.push(((*folder).to_owned(), format!("the folder {folder} is missing; no deletion was sent")));
            }
            there
        });
        let total: usize = gone.values().map(Vec::len).sum();
        if total > MAX_DELETES_SENT {
            for (folder, files) in &gone {
                report.errors.push((
                    (*folder).to_owned(),
                    format!(
                        "{} files of the folder {folder} are gone and {total} deletions in one run are too many: at most {MAX_DELETES_SENT} are sent per run, so none was sent",
                        files.len()
                    ),
                ));
            }
            return;
        }
        self.sendable = gone.values().flatten().map(|n| (*n).clone()).collect();
    }

    /// Bring one name level.
    ///
    /// *The server changed* means that the ETag differs from the record, or that the ETag is equal but the blob is not the
    /// one this device wrote or read last (a server that reports checksums says so in the listing; one that does not is
    /// found out by the read below). The ETag alone is not trusted: on a server whose ETag moves once per second, two
    /// writes of a name inside one second share it.
    ///
    /// Read before write: whenever this device is about to write over an existing server file (an edit, the winning side of
    /// a conflict, a tombstone) it reads that file first, even when the listing says it is unchanged, and takes the ETag
    /// of that read for its condition. A version this device has not seen turns the write into a change of the server, so
    /// the ordinary rules decide (the higher stamp wins, the loser is kept, an edit beats a delete). The cost is one read
    /// per upload and none for a quiet name. One race is left: another device's write that lands between this device's read
    /// and its write, inside the same server second as the previous version's write, is not seen; the window is one
    /// request round trip.
    fn one(&mut self, name: &str, mut remote: Option<Remote>, report: &mut Report) -> Result<()> {
        let seen = self.state.files.get(name).cloned();
        let local = self.source.read(name)?;
        // Changed against the record, in whichever form a build noted it.
        let local_changed = local.as_deref().is_some_and(|bytes| !seen.as_ref().is_some_and(|s| is_recorded(name, &s.hash, bytes)));
        // The secrets are the ones an earlier build sent, in its form: they are sent once more in today's, when the server
        // still has that version. Nobody changed them, so a version that has moved is taken like any other.
        let earlier_form = local.as_deref().is_some_and(|bytes| seen.as_ref().is_some_and(|s| is_flat_record(name, &s.hash, bytes)));
        // The record of an earlier build is written in today's form at once: later, a change of only what stays here
        // could no longer be told from one that is to be sent. That of the secrets stays until they were sent or taken, so
        // that a run that fails is made up for.
        if let (Some(bytes), false, false, Some(record)) = (local.as_deref(), local_changed, earlier_form, self.state.files.get_mut(name)) {
            record.hash = compared_digest(name, bytes);
        }
        let base = seen.as_ref().map_or(0, |s| s.counter);
        let was_live = seen.as_ref().is_some_and(|s| !s.deleted);
        for _ in 0..3 {
            let etag_moved = remote.as_ref().is_some_and(|r| Some(r.etag.as_str()) != seen.as_ref().map(|s| s.etag.as_str()));
            // The ETag is the same but the server reports another content than this device last wrote or read.
            let suspect = !etag_moved
                && seen.as_ref().zip(remote.as_ref()).is_some_and(|(s, r)| {
                    !s.blob.is_empty() && r.checksum.as_deref().is_some_and(|sum| sum != s.blob)
                });
            // The file is not found here, it was in agreement before and the server's ETag is the one this device saw: a
            // deletion, unless the read below finds another version.
            let deleting = local.is_none() && !etag_moved && deletable(name) && was_live;
            if deleting && remote.is_none() {
                // The server has no such file any more either: nothing to keep in step.
                self.state.files.remove(name);
                return Ok(());
            }
            let send_delete = deleting && self.sendable.contains(name);
            if deleting && !send_delete && !suspect {
                // Held back by the checks of the run (a missing folder, too many at once); already reported.
                return Ok(());
            }
            let resend = earlier_form && remote.is_some() && !etag_moved;
            let writes = local_changed || send_delete || resend;
            let must_read = remote.is_some() && (etag_moved || suspect || writes);
            if !must_read && !local_changed {
                return Ok(());
            }
            // Read the server's version when it is needed to decide, to apply or to verify.
            let mut fetched: Option<Fetched> = None;
            let mut verified: Option<String> = None;
            if let Some(listed) = remote.as_ref().filter(|_| must_read) {
                let Some((blob, etag)) = self.backend.get(&format!("{FILES}/{}", remote_file(name)))? else {
                    remote = None; // gone between the listing and now: treat as absent
                    continue;
                };
                let (stamp, plain) = self.key.open(name, &blob)?;
                if plain.len() as u64 > MAX_FILE {
                    return Err(err(format!("the server's {name} is larger than the limit of {MAX_FILE} bytes")));
                }
                let blob_digest = sha256_hex(&blob);
                // A server that sends no ETag with a read has the listing's.
                let etag = if etag.is_empty() { listed.etag.clone() } else { etag };
                // The same version as the record: the blob's digest, or, for a record of an older build, its counter.
                let same = !etag_moved
                    && seen.as_ref().is_some_and(|s| if s.blob.is_empty() { s.counter == stamp.counter } else { s.blob == blob_digest });
                if same {
                    verified = Some(etag);
                } else {
                    fetched = Some(Fetched { blob, etag, stamp, plain, blob_digest });
                }
            }
            // Nothing changed on the server and nothing is to be written: a wrong checksum cost this one read.
            if fetched.is_none() && !writes {
                return Ok(());
            }
            if let (true, None, Some(etag)) = (send_delete, &fetched, &verified) {
                match self.upload(name, TOMBSTONE, base.saturating_add(1), Some(etag)) {
                    Ok((new_etag, sum)) => {
                        self.remember_deleted(name, base.saturating_add(1), &new_etag, &sum);
                        report.deleted.push(name.to_owned());
                        report.uploaded.push(name.to_owned());
                        return Ok(());
                    }
                    Err(e) if e.to_string().contains(CONFLICT) => {
                        remote = self.fresh_remote(name)?;
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            if let Some(f) = &fetched {
                if is_tombstone(&f.plain) {
                    // Another device deleted the file.
                    if !deletable(name) {
                        return Err(err("a deletion for a file the sync never deletes"));
                    }
                    match &local {
                        // This device has none: record it and create nothing.
                        None => {}
                        // An unchanged file goes, after a copy, within the limit of the run.
                        Some(_) if !local_changed => {
                            if self.removed_now >= MAX_DELETES_APPLIED {
                                if self.removal_limit_told {
                                    return Ok(());
                                }
                                self.removal_limit_told = true;
                                return Err(err(format!(
                                    "at most {MAX_DELETES_APPLIED} files are removed per run; the rest of the folder {} waits for the next run",
                                    folder_of(name)
                                )));
                            }
                            self.source.delete(name)?;
                            self.removed_now += 1;
                            report.removed.push(name.to_owned());
                        }
                        // A file changed here beats the deletion: it goes back over the tombstone.
                        Some(bytes) => {
                            report.conflicts.push(name.to_owned());
                            let counter = f.stamp.counter.max(base).saturating_add(1);
                            match self.upload(name, bytes, counter, Some(&f.etag)) {
                                Ok((new_etag, sum)) => {
                                    self.remember(name, counter, &new_etag, &sum, &compared_digest(name, bytes));
                                    report.uploaded.push(name.to_owned());
                                    return Ok(());
                                }
                                Err(e) if e.to_string().contains(CONFLICT) => {
                                    report.conflicts.pop();
                                    remote = self.fresh_remote(name)?;
                                    continue;
                                }
                                Err(e) => return Err(e),
                            }
                        }
                    }
                    self.remember_deleted(name, f.stamp.counter, &f.etag, &f.blob_digest);
                    return Ok(());
                }
            }
            // A file that is not found here while the server holds a newer version of it: the edit beats the deletion.
            if local.is_none() && fetched.is_some() && deletable(name) && was_live {
                report.conflicts.push(name.to_owned());
            }
            match (&local, &fetched, local_changed) {
                // The two differ only in what stays on each computer: there is nothing to take and nothing to send.
                (Some(bytes), Some(f), _) if name == SETTINGS && compared(name, bytes) == compared(name, &f.plain) => {
                    self.remember(name, f.stamp.counter, &f.etag, &f.blob_digest, &compared_digest(name, bytes));
                    return Ok(());
                }
                // Only the server changed (or the local file is gone): take its version.
                (_, Some(f), false) | (None, Some(f), _) => {
                    // Every write counts past what its writer saw, so a version that does not count past the recorded one
                    // is one the server went back to (or wrote beside it): the file here is kept before it is replaced.
                    let went_back = seen.as_ref().is_some_and(|s| !s.deleted && f.stamp.counter <= s.counter);
                    // For some files it is not taken at all. Turning the sync off drops the record, so a folder that was
                    // restored on purpose is taken after it is turned on again.
                    let mut counter = f.stamp.counter;
                    if went_back && NEVER_OLDER.contains(&name) {
                        let other = seen.as_ref().is_some_and(|s| s.blob != f.blob_digest);
                        if other && local.as_deref() != Some(f.plain.as_slice()) {
                            return Err(err(format!(
                                "the server's {name} is not newer than the one this computer saw last; it was not taken. If the folder was restored on purpose, turn the sync off and on"
                            )));
                        }
                        // The same content: the record keeps counting from where it was.
                        counter = base;
                    }
                    if let Some(bytes) = local.as_deref().filter(|b| went_back && name != SECRETS && *b != f.plain.as_slice()) {
                        self.keep_local(name, bytes)?;
                        report.conflicts.push(name.to_owned());
                    }
                    self.source.write(name, &f.plain)?;
                    self.remember(name, counter, &f.etag, &f.blob_digest, &compared_digest(name, &f.plain));
                    report.downloaded.push(name.to_owned());
                    return Ok(());
                }
                // Only the local file changed: send it, over the version just read (or as a new name). The same for one
                // that is only to have today's form.
                (Some(bytes), None, changed) if changed || resend => {
                    let etag = verified.or_else(|| remote.as_ref().map(|r| r.etag.clone()));
                    match self.upload(name, bytes, base.saturating_add(1), etag.as_deref()) {
                        Ok((etag, sum)) => {
                            self.remember(name, base.saturating_add(1), &etag, &sum, &compared_digest(name, bytes));
                            report.uploaded.push(name.to_owned());
                            return Ok(());
                        }
                        Err(e) if e.to_string().contains(CONFLICT) => {
                            // Somebody wrote in between: look at the server again.
                            remote = self.fresh_remote(name)?;
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                }
                // Both changed: the higher stamp wins, the other version is kept.
                (Some(bytes), Some(f), true) if is_recorded(name, &digest(&f.plain), bytes) => {
                    // Both changed to the very same content (two devices that moved to the same unit): nothing to keep.
                    self.remember(name, f.stamp.counter, &f.etag, &f.blob_digest, &compared_digest(name, &f.plain));
                    return Ok(());
                }
                (Some(bytes), Some(f), true) => {
                    let mine = Stamp { counter: base.saturating_add(1), time: now(), device: self.state.device() };
                    let theirs_wins = (f.stamp.counter, f.stamp.time) > (mine.counter, mine.time);
                    report.conflicts.push(name.to_owned());
                    if theirs_wins {
                        self.keep_local(name, bytes)?;
                        self.source.write(name, &f.plain)?;
                        self.remember(name, f.stamp.counter, &f.etag, &f.blob_digest, &compared_digest(name, &f.plain));
                        report.downloaded.push(name.to_owned());
                        return Ok(());
                    }
                    self.backend.put(&format!("{BACKUPS}/{}", backup_file(name, &f.stamp)), &f.blob, &Cond::Any)?;
                    let counter = f.stamp.counter.max(base).saturating_add(1);
                    match self.upload(name, bytes, counter, Some(&f.etag)) {
                        Ok((new_etag, sum)) => {
                            self.remember(name, counter, &new_etag, &sum, &compared_digest(name, bytes));
                            report.uploaded.push(name.to_owned());
                            return Ok(());
                        }
                        Err(e) if e.to_string().contains(CONFLICT) => {
                            remote = self.fresh_remote(name)?;
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                }
                _ => return Ok(()),
            }
        }
        Err(err("the server kept changing while syncing; try again"))
    }

    /// Seal and write `bytes`. The new ETag, and the SHA-256 of the blob that was written (the identity of that version).
    fn upload(&self, name: &str, bytes: &[u8], counter: u64, etag: Option<&str>) -> Result<(String, String)> {
        let stamp = Stamp { counter, time: now(), device: self.state.device() };
        let blob = self.key.seal(name, stamp, bytes)?;
        let cond = etag.map_or(Cond::Absent, |e| Cond::Match(e.to_owned()));
        let new_etag = self.backend.put(&format!("{FILES}/{}", remote_file(name)), &blob, &cond)?;
        Ok((new_etag, sha256_hex(&blob)))
    }

    /// The listing's view of `name` now.
    fn fresh_remote(&self, name: &str) -> Result<Option<Remote>> {
        let file = remote_file(name);
        Ok(self.backend.list(FILES)?.into_iter().find(|e| e.name == file).map(|e| Remote { etag: e.etag, checksum: e.checksum }))
    }

    /// Note that `name` is in agreement at the version `counter`/`etag`, whose blob has the digest `blob`.
    fn remember(&mut self, name: &str, counter: u64, etag: &str, blob: &str, hash: &str) {
        self.state
            .files
            .insert(name.to_owned(), Seen { counter, etag: etag.to_owned(), hash: hash.to_owned(), blob: blob.to_owned(), deleted: false });
    }

    /// Note that `name` is deleted at the version `counter`/`etag`: no hash, the local file is gone.
    fn remember_deleted(&mut self, name: &str, counter: u64, etag: &str, blob: &str) {
        self.state
            .files
            .insert(name.to_owned(), Seen { counter, etag: etag.to_owned(), hash: String::new(), blob: blob.to_owned(), deleted: true });
    }

    /// Keep a local version that lost. Never for the secrets: they must not be written to a file.
    /// A copy that cannot be written is an error: the caller must not replace the local file then.
    fn keep_local(&self, name: &str, bytes: &[u8]) -> Result<()> {
        if name == SECRETS {
            return Ok(());
        }
        if let Some(dir) = &self.conflicts_dir {
            write_atomic_private(&dir.join(format!("{}.{}", name.replace('/', "."), now())), bytes)
                .map_err(|_| err(&format!("could not keep your copy of {name} before replacing it; nothing was changed")))?;
        }
        Ok(())
    }
}

/// The name of the server's copy of a replaced version: the flat file name, the version's counter and the writer, and
/// `.hwx`. The longest names the sync accepts would make that longer than a name on the server may be, so then (and only
/// then) it is the first 64 characters of the flat name, 16 hex characters of the SHA-256 of the long name, and `.hwx`.
fn backup_file(name: &str, stamp: &Stamp) -> String {
    let flat = name.replace('/', ".");
    let natural = format!("{flat}.{}.{}.hwx", stamp.counter, hex(&stamp.device[..4]));
    if natural.len() <= MAX_SEGMENT {
        return natural;
    }
    // A synced name is ASCII, so the cut is on a character boundary.
    let head = flat.get(..64).unwrap_or(&flat);
    let tag: String = sha256_hex(natural.as_bytes()).chars().take(16).collect();
    format!("{head}.{tag}.hwx")
}

#[cfg(test)]
mod tests;
