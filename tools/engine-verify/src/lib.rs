// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Checks a downloaded archive of the terminal engine's source release against the pin of this repository
//! (`packaging/engine/pin.txt`) and against the upstream minisign signature, before anything unpacks or builds it.
//!
//! The library reads no file and prints nothing: the caller hands it the text of the pin, the bytes of the archive and
//! the text of the signature. All three are treated as untrusted.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;

use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};

/// The largest archive a pin may name.
pub const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;

/// Every key a pin holds, each exactly once.
const KEYS: [&str; 14] = [
    "version",
    "tag",
    "commit",
    "base-url",
    "source-file",
    "source-bytes",
    "source-sha256",
    "deps-file",
    "deps-bytes",
    "deps-sha256",
    "minisign-key",
    "optimize",
    "zig",
    "binding-revision",
];

/// One archive of the source release, as the pin names it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Archive {
    pub file_name: String,
    pub bytes: u64,
    /// 64 lower-case hex digits.
    pub sha256: String,
}

/// The pinned values of the engine's source release.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pin {
    pub version: String,
    pub tag: String,
    pub commit: String,
    pub base_url: String,
    pub source: Archive,
    pub deps: Archive,
    pub minisign_key: PublicKey,
    pub optimize: String,
    pub zig: String,
    /// The revision of the Rust binding that links this release, 40 lower-case hex digits.
    pub binding_revision: String,
}

/// What did not match. Each variant displays as one sentence that names the expectation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    PinLine { line: usize },
    PinUnknownKey { line: usize },
    PinDuplicateKey { key: &'static str },
    PinMissingKey { key: &'static str },
    PinValue { key: &'static str, expected: &'static str },
    UnknownFile { name: String, source: String, deps: String },
    Size { name: String, expected: u64, found: u64 },
    Sha256 { name: String, expected: String, found: String },
    SignatureFormat,
    SignatureKind,
    WrongKey,
    SignatureMismatch,
    TrustedComment { name: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PinLine { line } => {
                write!(f, "line {line} of the pin must be a comment that starts with # or a key=value line")
            }
            Error::PinUnknownKey { line } => {
                write!(f, "line {line} of the pin has an unknown key, the keys of a pin are {}", KEYS.join(", "))
            }
            Error::PinDuplicateKey { key } => write!(f, "the pin must give the key {key} once, it gives it twice"),
            Error::PinMissingKey { key } => write!(f, "the pin must give a value for the key {key}"),
            Error::PinValue { key, expected } => write!(f, "the value of {key} in the pin must be {expected}"),
            Error::UnknownFile { name, source, deps } => {
                write!(f, "the file name {name:?} is not one of the pinned names {source} and {deps}")
            }
            Error::Size { name, expected, found } => {
                write!(f, "the size of {name} must be {expected} bytes as pinned, it is {found} bytes")
            }
            Error::Sha256 { name, expected, found } => {
                write!(f, "the SHA-256 of {name} must be {expected} as pinned, it is {found}")
            }
            Error::SignatureFormat => write!(f, "the signature must be a minisign signature, it cannot be decoded"),
            Error::SignatureKind => {
                write!(
                    f,
                    "the signature must be a prehashed signature of the same algorithm as the pinned key; a legacy signature, or one of another algorithm than the key, is refused"
                )
            }
            Error::WrongKey => write!(f, "the signature must be made by the pinned minisign key, it names another key"),
            Error::SignatureMismatch => {
                write!(f, "the signature must verify with the pinned minisign key, it does not")
            }
            Error::TrustedComment { name } => {
                write!(f, "the trusted comment of the signature must name file:{name}, it does not")
            }
        }
    }
}

impl std::error::Error for Error {}

impl Pin {
    /// Reads a pin: empty lines, comment lines that start with `#` and one `key=value` line for every key. An unknown,
    /// repeated or missing key is refused, and so is a value that does not have its form.
    pub fn parse(text: &str) -> Result<Pin, Error> {
        let mut values: BTreeMap<&'static str, &str> = BTreeMap::new();
        for (index, line) in text.lines().enumerate() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let number = index + 1;
            let (key, value) = line.split_once('=').ok_or(Error::PinLine { line: number })?;
            let key = KEYS.into_iter().find(|known| *known == key).ok_or(Error::PinUnknownKey { line: number })?;
            if values.insert(key, value).is_some() {
                return Err(Error::PinDuplicateKey { key });
            }
        }
        // The scripts put these values into paths and command lines, so no space and no control character gets through.
        let text_of = |key: &'static str| -> Result<String, Error> {
            let value = values.get(key).filter(|value| !value.is_empty()).ok_or(Error::PinMissingKey { key })?;
            if !value.bytes().all(|byte| byte.is_ascii_graphic()) {
                return Err(Error::PinValue { key, expected: "printable ASCII without spaces" });
            }
            Ok((*value).to_owned())
        };
        let hex_of = |key: &'static str, digits: usize, expected: &'static str| -> Result<String, Error> {
            let value = text_of(key)?;
            if value.len() != digits || !value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
                return Err(Error::PinValue { key, expected });
            }
            Ok(value)
        };
        let archive = |file_key: &'static str, bytes_key: &'static str, sha_key: &'static str| {
            let file_name = text_of(file_key)?;
            if !is_plain_file_name(&file_name) {
                return Err(Error::PinValue {
                    key: file_key,
                    expected: "a plain file name of letters, digits, dots, hyphens and underscores",
                });
            }
            let count = text_of(bytes_key)?;
            let bytes = count
                .bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| count.parse::<u64>().ok())
                .flatten()
                .filter(|bytes| (1..=MAX_ARCHIVE_BYTES).contains(bytes))
                .ok_or(Error::PinValue { key: bytes_key, expected: "a byte count from 1 to 67108864" })?;
            let sha256 = hex_of(sha_key, 64, "64 lower-case hex digits")?;
            Ok(Archive { file_name, bytes, sha256 })
        };
        let source = archive("source-file", "source-bytes", "source-sha256")?;
        let deps = archive("deps-file", "deps-bytes", "deps-sha256")?;
        if source.file_name == deps.file_name {
            return Err(Error::PinValue { key: "deps-file", expected: "another name than source-file" });
        }
        let minisign_key = PublicKey::from_base64(&text_of("minisign-key")?)
            .map_err(|_| Error::PinValue { key: "minisign-key", expected: "a minisign public key in base64" })?;
        Ok(Pin {
            version: text_of("version")?,
            tag: text_of("tag")?,
            commit: hex_of("commit", 40, "40 lower-case hex digits")?,
            base_url: text_of("base-url")?,
            source,
            deps,
            minisign_key,
            optimize: text_of("optimize")?,
            zig: text_of("zig")?,
            binding_revision: hex_of("binding-revision", 40, "40 lower-case hex digits")?,
        })
    }

    /// The pinned archive with this file name.
    pub fn archive(&self, file_name: &str) -> Result<&Archive, Error> {
        [&self.source, &self.deps].into_iter().find(|archive| archive.file_name == file_name).ok_or_else(|| {
            Error::UnknownFile {
                name: file_name.to_owned(),
                source: self.source.file_name.clone(),
                deps: self.deps.file_name.clone(),
            }
        })
    }
}

fn is_plain_file_name(name: &str) -> bool {
    !name.starts_with(['.', '-']) && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// Checks one downloaded archive: in this order its name, its size, its SHA-256, the signature (prehashed, made by the
/// pinned key) and the file name in the signature's trusted comment. The first check that fails ends it.
pub fn verify(pin: &Pin, file_name: &str, data: &[u8], signature_text: &str) -> Result<(), Error> {
    let archive = pin.archive(file_name)?;
    let name = || archive.file_name.clone();
    if data.len() as u64 != archive.bytes {
        return Err(Error::Size { name: name(), expected: archive.bytes, found: data.len() as u64 });
    }
    let found: String = Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect();
    if found != archive.sha256 {
        return Err(Error::Sha256 { name: name(), expected: archive.sha256.clone(), found });
    }
    let signature = Signature::decode(signature_text).map_err(|_| Error::SignatureFormat)?;
    // `false`: a legacy signature, one that is not prehashed, is refused. The library reports the same error for a signature of
    // another algorithm than the pinned key, so the message of `SignatureKind` names both.
    pin.minisign_key.verify(data, &signature, false).map_err(|error| match error {
        minisign_verify::Error::UnexpectedKeyId => Error::WrongKey,
        minisign_verify::Error::UnexpectedAlgorithm => Error::SignatureKind,
        _ => Error::SignatureMismatch,
    })?;
    // The comment is signed, so it is read only after the signature held. It stops a validly signed other file of the
    // same publisher from standing in for this one.
    let token = format!("file:{file_name}");
    if !signature.trusted_comment().split_ascii_whitespace().any(|word| word == token) {
        return Err(Error::TrustedComment { name: name() });
    }
    Ok(())
}
