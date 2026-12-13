// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! `holzwave-engine-verify <pin> <file> <file.minisig>`
//!
//! Exit status 0 when the file passes every check of [`holzwave_engine_verify::verify`], 1 when it does not or cannot be
//! read, 2 for wrong arguments. It prints one line. The name that is checked is the last component of `<file>`, so a
//! file must be checked under its pinned name.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use holzwave_engine_verify::{Pin, verify};

/// The largest pin file and signature file that are read.
const PIN_LIMIT: u64 = 64 * 1024;
const SIGNATURE_LIMIT: u64 = 4 * 1024;

fn main() -> ExitCode {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let [pin, file, signature] = arguments.as_slice() else {
        eprintln!("usage: holzwave-engine-verify <pin> <file> <file.minisig>");
        return ExitCode::from(2);
    };
    match check(Path::new(pin), Path::new(file), Path::new(signature)) {
        Ok(line) => {
            println!("holzwave-engine-verify: ok: {line}");
            ExitCode::SUCCESS
        }
        Err(sentence) => {
            eprintln!("holzwave-engine-verify: FAILED: {sentence}");
            ExitCode::FAILURE
        }
    }
}

fn check(pin: &Path, file: &Path, signature: &Path) -> Result<String, String> {
    let pin = Pin::parse(&read_text(pin, PIN_LIMIT)?).map_err(|error| error.to_string())?;
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("the path {} must end in a file name", file.display()))?;
    // The pinned size is the bound of the read, so a file that is not pinned is refused before it is opened.
    let archive = pin.archive(name).map_err(|error| error.to_string())?;
    let data = read_bounded(file, archive.bytes)?;
    let signature = read_text(signature, SIGNATURE_LIMIT)?;
    verify(&pin, name, &data, &signature).map_err(|error| error.to_string())?;
    Ok(format!("{name}, {} bytes, matches the pinned SHA-256 and the upstream signature", data.len()))
}

/// The whole file, if it holds at most `limit` bytes. No more than one byte past the limit is read.
fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let cannot = |error: std::io::Error| format!("cannot read {}: {error}", path.display());
    let mut data = Vec::new();
    File::open(path).map_err(cannot)?.take(limit + 1).read_to_end(&mut data).map_err(cannot)?;
    if data.len() as u64 > limit {
        return Err(format!("the size of {} must be at most {limit} bytes, it is larger", path.display()));
    }
    Ok(data)
}

fn read_text(path: &Path, limit: u64) -> Result<String, String> {
    String::from_utf8(read_bounded(path, limit)?).map_err(|_| format!("{} must be UTF-8 text", path.display()))
}
