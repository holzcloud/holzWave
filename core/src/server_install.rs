// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The identity of this installation towards the servers it signs in to: a random seed kept in `server_install.json` in the
//! data directory, and the value derived from it for one server.
//!
//! The reason: a person who signs in again from the same computer should have one device on the server, not one per sign-in.
//! The server cannot tell two sign-ins of one computer apart by name or address, so the app sends a value that stays the same
//! for this installation and this server, and the server replaces the earlier device that carried the same value once the
//! app has kept the new sign-in (see [`crate::server_signin`]).
//!
//! What the seed is and is not:
//!
//! * It is an **identifier, not a credential**: knowing it authenticates nothing, and the server only ever sees a hash of a
//!   value derived from it. So it lives in a file the data directory's owner alone can read (mode 0600 on Unix, the per-user
//!   folder's access list on Windows), not in the keychain, which would add prompts for no gain.
//! * It is **never synced** (the sync names its files one by one and this is not among them), never logged and never printed:
//!   neither [`Seed`] nor [`InstallValue`] has a `Debug` that shows anything, and every error is a fixed word.
//! * It is **256 bits from the operating system's randomness** and is wiped from memory when dropped.
//! * What leaves the computer is `hex(SHA-256(label, 0, origin, 0, seed))`, so the seed itself never does, and two servers
//!   get unrelated values: they cannot tell from the sign-ins that they come from the same computer.
//!
//! A file that is missing, damaged or too big is replaced by a new seed, which only means that this installation is a new one
//! to the servers (nothing is replaced for it once). A file that cannot be read or written gives no value, and a sign-in then
//! simply goes out without one.

use std::fmt;
use std::path::Path;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::persist::{read_limited, write_atomic_private};
use crate::server_link::Origin;

/// The file name inside the app data directory.
pub const FILE: &str = "server_install.json";

/// The format version that is written and read.
pub const VERSION: u32 = 1;

/// The largest file that is read. The file is about 50 bytes; a bigger one is not ours.
pub const MAX_BYTES: u64 = 512;

/// The bytes of the seed.
const SEED_LEN: usize = 32;

/// The length of the value that is sent: the hexadecimal text of 32 bytes.
pub const VALUE_LEN: usize = 64;

/// What starts the hash, so no other use of the seed can make the same value.
const LABEL: &[u8] = b"holzwave-install-v1";

/// Why there is no seed to use. The words say nothing the person could act on; the sign-in goes on without a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallError {
    /// The file exists and cannot be read (not a regular file, no access, an error of the disk).
    Unreadable,
    /// A new seed could not be written.
    NotWritten,
    /// The operating system gave no random numbers.
    NoRandom,
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            InstallError::Unreadable => "The install file could not be read.",
            InstallError::NotWritten => "The install file could not be written.",
            InstallError::NoRandom => "No random numbers are available.",
        })
    }
}

impl std::error::Error for InstallError {}

/// The 256-bit seed of this installation. Wiped on drop; its `Debug` prints a marker.
pub struct Seed(Zeroizing<[u8; SEED_LEN]>);

impl fmt::Debug for Seed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Seed(..)")
    }
}

/// The value one server is sent for this installation: 64 lowercase hexadecimal characters. Its `Debug` prints a marker, so a
/// log line or a panic message cannot carry it by accident.
pub struct InstallValue(Zeroizing<String>);

impl fmt::Debug for InstallValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InstallValue(..)")
    }
}

impl InstallValue {
    /// Reads a value: exactly 64 characters of `0-9a-f` (the shape the server accepts), else `None`.
    pub fn parse(text: &str) -> Option<InstallValue> {
        let ok = text.len() == VALUE_LEN && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        ok.then(|| InstallValue(Zeroizing::new(text.to_owned())))
    }

    /// The text for the body of a request. Call it only to build one.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Seed {
    /// A new seed from the operating system's randomness.
    fn make() -> Result<Seed, InstallError> {
        let mut bytes = Zeroizing::new([0u8; SEED_LEN]);
        getrandom::fill(&mut *bytes).map_err(|_| InstallError::NoRandom)?;
        Ok(Seed(bytes))
    }

    /// The value for the server at `origin`: lowercase hex of SHA-256 over a fixed label, a zero byte, the origin's text, a
    /// zero byte and the seed. The same seed and origin always give the same value; another origin gives an unrelated one.
    pub fn value_for(&self, origin: &Origin) -> InstallValue {
        let mut hasher = Sha256::new();
        hasher.update(LABEL);
        hasher.update([0u8]);
        hasher.update(origin.to_text().as_bytes());
        hasher.update([0u8]);
        hasher.update(*self.0);
        InstallValue(hex(&hasher.finalize()))
    }

    /// The file's text: the version and the seed as 64 hex characters.
    fn to_json(&self) -> Zeroizing<String> {
        let mut out = Zeroizing::new(String::with_capacity(96));
        out.push_str(&format!("{{\n  \"version\": {VERSION},\n  \"seed\": \""));
        out.push_str(&hex(&*self.0));
        out.push_str("\"\n}\n");
        out
    }

    /// Reads the file's text. Anything but its own small shape is `None` (damaged).
    fn from_json(bytes: &[u8]) -> Option<Seed> {
        // The text is borrowed from the bytes: no copy of the seed is made outside the zeroizing ones.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Shape<'a> {
            version: u32,
            #[serde(borrow)]
            seed: &'a str,
        }
        let shape: Shape<'_> = serde_json::from_slice(bytes).ok()?;
        if shape.version != VERSION || shape.seed.len() != SEED_LEN * 2 {
            return None;
        }
        let mut out = Zeroizing::new([0u8; SEED_LEN]);
        let (pairs, _) = shape.seed.as_bytes().as_chunks::<2>();
        for (slot, [high, low]) in out.iter_mut().zip(pairs) {
            *slot = (nibble(*high)? << 4) | nibble(*low)?;
        }
        Some(Seed(out))
    }
}

/// The seed in `<dir>/server_install.json`; a new one is made and written when the file is missing, damaged or too big. A
/// file that cannot be read, or a new seed that cannot be written, is an error and nothing is left half done. The content of
/// a file is never echoed.
pub fn load_or_make(dir: &Path) -> Result<Seed, InstallError> {
    let path = dir.join(FILE);
    match read_limited(&path, MAX_BYTES) {
        Ok(Some(bytes)) => {
            let bytes = Zeroizing::new(bytes);
            if let Some(seed) = Seed::from_json(&bytes) {
                return Ok(seed);
            }
        }
        Ok(None) => {}
        // Larger than the limit: not our file.
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {}
        Err(_) => return Err(InstallError::Unreadable),
    }
    let seed = Seed::make()?;
    write_atomic_private(&path, seed.to_json().as_bytes()).map_err(|_| InstallError::NotWritten)?;
    Ok(seed)
}

/// The value for the server at `origin` from the seed in `dir` (see [`load_or_make`] and [`Seed::value_for`]).
pub fn value_for(dir: &Path, origin: &Origin) -> Result<InstallValue, InstallError> {
    load_or_make(dir).map(|seed| seed.value_for(origin))
}

/// Lowercase hexadecimal text of `bytes`, wiped when dropped.
fn hex(bytes: &[u8]) -> Zeroizing<String> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = Zeroizing::new(String::with_capacity(bytes.len() * 2));
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    out
}

/// The value of one lowercase hexadecimal digit.
fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hw-install-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn origin(text: &str) -> Origin {
        Origin::parse(text).expect("an origin")
    }

    fn text_of(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(FILE)).expect("the file")
    }

    #[test]
    fn a_fresh_directory_gets_a_file_with_a_seed_of_32_bytes_and_a_second_load_returns_the_same_one() {
        let dir = scratch("fresh");
        assert!(!dir.join(FILE).exists());
        let first = load_or_make(&dir).expect("a seed");
        let text = text_of(&dir);
        let parsed: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(parsed["version"], 1);
        let seed_text = parsed["seed"].as_str().expect("a seed");
        assert_eq!(seed_text.len(), 64);
        assert!(seed_text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(parsed.as_object().unwrap().len(), 2, "only a version and a seed");
        let second = load_or_make(&dir).expect("the same seed");
        assert_eq!(*first.0, *second.0);
        assert_eq!(text, text_of(&dir), "a load does not rewrite the file");
        assert_ne!(*first.0, [0u8; 32], "the seed is not all zero");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_value_is_64_lowercase_hex_stable_and_unrelated_across_servers_and_directories() {
        let (a, b) = (scratch("va"), scratch("vb"));
        let one = origin("https://one.example");
        let two = origin("https://two.example:8443");
        let v1 = value_for(&a, &one).unwrap();
        assert_eq!(v1.as_str().len(), 64);
        assert!(InstallValue::parse(v1.as_str()).is_some(), "it has the shape the server takes");
        assert_eq!(v1.as_str(), value_for(&a, &one).unwrap().as_str(), "stable");
        assert_ne!(v1.as_str(), value_for(&a, &two).unwrap().as_str(), "another server, another value");
        assert_ne!(v1.as_str(), value_for(&b, &one).unwrap().as_str(), "another directory, another value");
        // The seed is not in the value.
        let seed_text = text_of(&a);
        assert!(!seed_text.contains(v1.as_str()));
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    /// The layout of the hash is part of the format: label, zero, origin, zero, seed. Worked out with `printf` and `shasum`
    /// outside this code for the seed of 32 bytes of 0x01 and the origin `https://hw.example`.
    #[test]
    fn the_value_is_the_hash_of_the_label_the_origin_and_the_seed_in_that_order() {
        let seed = Seed(Zeroizing::new([1u8; 32]));
        let value = seed.value_for(&origin("https://hw.example"));
        assert_eq!(value.as_str(), "6bbec76fad08ad31534183d7196d03c8eda0efa3ee81866ab16c0d0e9eaab631");
        // A trailing slash is the same origin.
        assert_eq!(seed.value_for(&origin("https://hw.example/")).as_str(), value.as_str());
        // The default port is the same origin; another port is another one.
        assert_eq!(seed.value_for(&origin("https://hw.example:443")).as_str(), value.as_str());
        assert_ne!(seed.value_for(&origin("https://hw.example:444")).as_str(), value.as_str());
    }

    #[test]
    fn a_damaged_or_oversized_or_foreign_file_is_replaced_and_its_content_is_never_echoed() {
        let dir = scratch("damaged");
        let origin = origin("https://hw.example");
        let first = value_for(&dir, &origin).unwrap();
        let good = text_of(&dir);
        let planted = "PLANTED-TEXT-THAT-MUST-NOT-COME-BACK";
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("not json", format!("{planted} {{").into_bytes()),
            ("empty", Vec::new()),
            ("a wrong version", good.replace("\"version\": 1", "\"version\": 2").into_bytes()),
            ("a short seed", format!("{{\"version\":1,\"seed\":\"{planted}\"}}").into_bytes()),
            ("upper case", good.to_uppercase().replace("VERSION", "version").replace("SEED", "seed").into_bytes()),
            ("an unknown member", good.replace("\"version\"", &format!("\"{planted}\": 1, \"version\"")).into_bytes()),
            ("a number for the seed", b"{\"version\":1,\"seed\":5}".to_vec()),
            ("not utf-8", vec![0xff, 0xfe, 0x00, 0x01]),
            ("too big", vec![b' '; MAX_BYTES as usize + 1]),
        ];
        let mut seen = vec![first.as_str().to_owned()];
        for (what, bytes) in cases {
            std::fs::write(dir.join(FILE), &bytes).unwrap();
            let value = value_for(&dir, &origin).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(!seen.iter().any(|s| s == value.as_str()), "{what}: a new seed gives a new value");
            seen.push(value.as_str().to_owned());
            let now = text_of(&dir);
            assert!(!now.contains(planted), "{what}: the old content is gone");
            assert!(Seed::from_json(now.as_bytes()).is_some(), "{what}: a good file is written");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_a_file_or_a_place_that_cannot_be_written_gives_an_error_and_no_value() {
        let dir = scratch("blocked");
        // A directory where the file belongs.
        std::fs::create_dir_all(dir.join(FILE)).unwrap();
        assert_eq!(load_or_make(&dir).unwrap_err(), InstallError::Unreadable);
        std::fs::remove_dir_all(dir.join(FILE)).unwrap();
        // A directory that is really a file: nothing can be read or written below it.
        let under = dir.join("plain");
        std::fs::write(&under, b"x").unwrap();
        assert!(load_or_make(&under).is_err());
        assert!(!InstallError::NotWritten.to_string().contains(dir.to_str().unwrap()), "no path in the words");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_that_cannot_be_written_gives_not_written_and_leaves_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("readonly");
        let set = |mode: u32| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
        set(0o500);
        // The superuser writes here anyway (the container test run): there is then nothing to refuse.
        if std::fs::File::create(dir.join("probe")).is_ok() {
            // Say so in the test output: a pass here means that nothing was tested.
            eprintln!("SKIPPED a_directory_that_cannot_be_written: the superuser can write to a 0o500 directory");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let made = load_or_make(&dir);
        set(0o700);
        assert_eq!(made.unwrap_err(), InstallError::NotWritten);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing was left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_by_its_owner_alone_even_where_an_older_wider_file_was() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("mode");
        load_or_make(&dir).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.join(FILE)), 0o600);
        // A wider damaged file is replaced by a private one.
        std::fs::write(dir.join(FILE), b"junk").unwrap();
        std::fs::set_permissions(dir.join(FILE), std::fs::Permissions::from_mode(0o644)).unwrap();
        load_or_make(&dir).unwrap();
        assert_eq!(mode(&dir.join(FILE)), 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_prints_the_seed_or_the_value_and_no_temporary_file_is_left() {
        let dir = scratch("quiet");
        let seed = load_or_make(&dir).unwrap();
        let seed_hex = hex(&*seed.0);
        let value = seed.value_for(&origin("https://hw.example"));
        for shown in [format!("{seed:?}"), format!("{value:?}"), format!("{:?}", InstallError::Unreadable), InstallError::NotWritten.to_string()] {
            assert!(!shown.contains(seed_hex.as_str()) && !shown.contains(value.as_str()), "{shown}");
        }
        assert_eq!(format!("{seed:?}"), "Seed(..)");
        assert_eq!(format!("{value:?}"), "InstallValue(..)");
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, [FILE], "no other file, no temporary file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_value_is_read_only_in_the_shape_the_server_takes() {
        let good = "0123456789abcdef".repeat(4);
        assert!(InstallValue::parse(&good).is_some());
        for bad in [&good[..63], &format!("{good}0"), &good.to_uppercase(), &"g".repeat(64), "", &"é".repeat(32)] {
            assert!(InstallValue::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn the_sync_does_not_carry_the_file() {
        // The synced files are named one by one in the engine; this file must not be one of them.
        let source = include_str!("sync/engine/mod.rs");
        assert!(!source.contains(FILE), "the install seed is never synced");
        assert!(!source.contains("server_install"), "the sync engine does not know the module");
    }
}
