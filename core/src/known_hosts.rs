// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The reader of known hosts files: of the person's own `~/.ssh/known_hosts`, so that what they already verified with
//! OpenSSH counts here too, and of the file in which holzWave keeps what it learns ([`crate::ssh`]). It only ever reads.
//!
//! The lines are parsed by `ssh-key`. This module decides which of them speak about a host, by the rules OpenSSH
//! documents for the format (sshd(8), "SSH_KNOWN_HOSTS FILE FORMAT"):
//!
//! - the host is looked up as `host` on port 22 and as `[host]:port` on any other, whatever its case;
//! - `*` stands for any run of characters and `?` for one, and a matching pattern that starts with `!` takes the whole
//!   line out;
//! - a hashed name is the HMAC-SHA1 of the looked-up name under the line's salt;
//! - `@revoked` outweighs every other line, and `@cert-authority` is passed over (host certificates are not supported).
//!
//! A line that does not parse is passed over and never spoils the rest. A file that does not exist says nothing. A file
//! that exists and cannot be read is an error: a revoked or changed key in it must not go unnoticed.

use std::io;
use std::path::{Path, PathBuf};

use hmac::{Hmac, KeyInit, Mac};
use russh::keys::ssh_key::known_hosts::{Entry, HostPatterns, Marker};
use russh::keys::{Algorithm, PublicKey};
use sha1::Sha1;

use crate::persist::read_limited;

/// The largest known hosts file that is read: thousands of hosts fit many times over.
const MAX_BYTES: u64 = 4 * 1024 * 1024;

/// What known hosts files say about a key a host presents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// A line for this host holds exactly this key.
    Known,
    /// The lines for this host hold another key of the same kind, and none holds this one.
    Changed { file: PathBuf, line: usize },
    /// A `@revoked` line for this host holds this key.
    Revoked { file: PathBuf, line: usize },
    /// No line says anything about this host and this kind of key.
    Unknown,
}

/// A line that speaks about the host that was looked up.
struct Record {
    file: PathBuf,
    line: usize,
    revoked: bool,
    key: PublicKey,
}

/// What `files` say about the `key` that `host` presents on `port`. `Err` names the file that cannot be read, and why.
pub(crate) fn lookup(host: &str, port: u16, key: &PublicKey, files: &[PathBuf]) -> Result<Verdict, String> {
    let records = records(host, port, files)?;
    // The comment of a line is no part of the key.
    let same = |record: &&Record| record.key.key_data() == key.key_data();
    if let Some(record) = records.iter().filter(|r| r.revoked).find(same) {
        return Ok(Verdict::Revoked { file: record.file.clone(), line: record.line });
    }
    let mut trusting = records.iter().filter(|r| !r.revoked);
    if trusting.clone().any(|r| same(&r)) {
        return Ok(Verdict::Known);
    }
    Ok(match trusting.find(|r| r.key.algorithm() == key.algorithm()) {
        Some(record) => Verdict::Changed { file: record.file.clone(), line: record.line },
        None => Verdict::Unknown,
    })
}

/// The kinds of key that `files` hold for `host` on `port`. Empty when a file cannot be read: [`lookup`] says why.
pub(crate) fn algorithms(host: &str, port: u16, files: &[PathBuf]) -> Vec<Algorithm> {
    records(host, port, files).unwrap_or_default().iter().filter(|r| !r.revoked).map(|r| r.key.algorithm()).collect()
}

fn records(host: &str, port: u16, files: &[PathBuf]) -> Result<Vec<Record>, String> {
    // OpenSSH writes and hashes host names in lower case.
    let host = host.to_ascii_lowercase();
    let name = if port == 22 { host } else { format!("[{host}]:{port}") };
    let mut found = Vec::new();
    for file in files {
        let Some(bytes) = read(file)? else { continue };
        // A comment in another encoding must not cost the lines their keys.
        for (index, text) in String::from_utf8_lossy(&bytes).lines().enumerate() {
            let text = text.trim();
            if text.is_empty() || text.starts_with('#') {
                continue;
            }
            let Ok(entry) = text.parse::<Entry>() else { continue };
            let revoked = match entry.marker() {
                Some(Marker::CertAuthority) => continue,
                Some(Marker::Revoked) => true,
                None => false,
            };
            if names(entry.host_patterns(), &name) {
                found.push(Record { file: file.clone(), line: index + 1, revoked, key: entry.public_key().clone() });
            }
        }
    }
    Ok(found)
}

/// The bytes of `path`, `None` when there is no such file.
fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match read_limited(path, MAX_BYTES) {
        Ok(bytes) => Ok(bytes),
        // A home that is not a folder holds no `.ssh`.
        Err(e) if e.kind() == io::ErrorKind::NotADirectory => Ok(None),
        // A link to the null device is how a person keeps `ssh` from remembering anything: it says nothing.
        Err(_) if std::fs::canonicalize(path).is_ok_and(|real| real == Path::new("/dev/null")) => Ok(None),
        // The errors of the bounded read name the file themselves; the system's do not.
        Err(e) => Err(match e.get_ref() {
            Some(_) => e.to_string(),
            None => format!("{}: {e}", path.display()),
        }),
    }
}

/// Whether the names of a line include `name`.
fn names(patterns: &HostPatterns, name: &str) -> bool {
    match patterns {
        HostPatterns::HashedName { salt, hash } => Hmac::<Sha1>::new_from_slice(salt)
            // `verify_slice` compares in constant time.
            .is_ok_and(|mac| mac.chain_update(name.as_bytes()).verify_slice(hash).is_ok()),
        HostPatterns::Patterns(patterns) => {
            let mut named = false;
            for pattern in patterns {
                match pattern.strip_prefix('!') {
                    Some(excluded) if wildcard(excluded, name) => return false,
                    Some(_) => {}
                    None => named |= wildcard(pattern, name),
                }
            }
            named
        }
    }
}

/// `*` stands for any run of characters (also none) and `?` for one; everything else for itself, whatever its case. Only
/// the last `*` is ever gone back to, so a line full of stars costs no more than the product of the two lengths.
fn wildcard(pattern: &str, name: &str) -> bool {
    let (pattern, name) = (pattern.as_bytes(), name.as_bytes());
    let (mut at, mut read) = (0, 0);
    // The last `*` and how much of the name it has taken so far.
    let mut star: Option<(usize, usize)> = None;
    while read < name.len() {
        match pattern.get(at) {
            Some(b'*') => {
                star = Some((at, read));
                at += 1;
            }
            Some(&c) if c == b'?' || c.eq_ignore_ascii_case(&name[read]) => {
                at += 1;
                read += 1;
            }
            _ => {
                let Some((from, taken)) = star else { return false };
                star = Some((from, taken + 1));
                at = from + 1;
                read = taken + 1;
            }
        }
    }
    pattern[at..].iter().all(|&c| c == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_cover_runs_and_single_characters() {
        for (pattern, name) in [
            ("talos", "talos"),
            ("TALOS", "talos"),
            ("*", ""),
            ("*", "[127.0.0.1]:2222"),
            ("*.example.org", "nas.example.org"),
            ("10.0.?.*", "10.0.3.114"),
            ("[*.example.org]:2222", "[nas.example.org]:2222"),
            ("a*b*c", "axxbyyc"),
            ("a**", "a"),
        ] {
            assert!(wildcard(pattern, name), "{pattern} should cover {name}");
        }
        for (pattern, name) in [
            ("talos", "talos2"),
            ("talos2", "talos"),
            ("?", ""),
            ("*.example.org", "example.org"),
            ("10.0.?.1", "10.0.33.1"),
            ("[127.0.0.1]:22", "[127.0.0.1]:2222"),
            ("a*b*c", "axxbyy"),
        ] {
            assert!(!wildcard(pattern, name), "{pattern} should not cover {name}");
        }
    }

    #[test]
    fn many_stars_cost_little() {
        let pattern = "a*".repeat(100_000) + "b";
        let started = std::time::Instant::now();
        assert!(!wildcard(&pattern, &"a".repeat(255)));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn a_negation_takes_the_line_out_wherever_it_stands() {
        let list = |text: &str| text.parse::<HostPatterns>().unwrap();
        assert!(names(&list("*.example.org,!old.example.org"), "nas.example.org"));
        assert!(!names(&list("*.example.org,!old.example.org"), "old.example.org"));
        assert!(!names(&list("!old.*,*"), "old.example.org"));
        assert!(!names(&list("!nas"), "talos"), "a negation alone names nobody");
    }

    /// The two lines were written by `ssh-keygen -H` of OpenSSH 10.5 for `Talos.Example.org` and
    /// `[talos.example.org]:2222`, so the hashing is checked against OpenSSH and not against itself.
    #[test]
    fn names_hashed_by_openssh_are_found() {
        const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINqhYl4icyIHzwgwhvQBQfI0RpmXB33wDONR9hdESbNH";
        let dir = std::env::temp_dir().join(format!("holzwave-hashed-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("known_hosts");
        let text = format!(
            "|1|h2ixGiWIxFfnK1KcxlUuyJ43Kqo=|idq8rcffu21SJLp8mZ+koQjI9R4= {KEY}\n\
             |1|Z3XD75MJxk5+/PhfqOz52PVHzsc=|GpP0pWXuOx+g1P90820w3yriKLI= {KEY}\n"
        );
        std::fs::write(&file, text).unwrap();
        let key: PublicKey = KEY.parse().unwrap();
        let files = [file, dir.join("missing")];
        let said = |host: &str, port: u16| lookup(host, port, &key, &files).unwrap();
        assert_eq!(said("talos.example.org", 22), Verdict::Known);
        assert_eq!(said("TALOS.example.ORG", 22), Verdict::Known);
        assert_eq!(said("talos.example.org", 2222), Verdict::Known);
        assert_eq!(said("talos.example.org", 2223), Verdict::Unknown);
        assert_eq!(said("talos.example.net", 22), Verdict::Unknown);
        assert_eq!(algorithms("talos.example.org", 22, &files), [Algorithm::Ed25519]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
