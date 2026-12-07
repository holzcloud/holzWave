// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Engine(String),
    Pty(String),
    Io(std::io::Error),
    /// The engine does not implement this capability.
    Unsupported(String),
    /// A refusal worded for the person: the page shows the sentence as it is, so its text has no prefix.
    Refused(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Engine(m) => write!(f, "terminal engine: {m}"),
            Error::Pty(m) => write!(f, "pty: {m}"),
            Error::Io(e) => e.fmt(f),
            Error::Unsupported(m) => write!(f, "unsupported: {m}"),
            Error::Refused(sentence) => f.write_str(sentence),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}
