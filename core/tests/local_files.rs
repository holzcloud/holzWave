// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The local files of the browser and the editor where they are not ordinary: a pipe where a file is expected, and a
//! save of a file only its owner may read.

#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use holzwave_core::files::{FileSource, LocalSource};

#[test]
fn a_pipe_is_refused_instead_of_waited_for() {
    let dir = common::scratch_dir("local-pipe");
    let pipe = dir.join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status().expect("mkfifo runs");
    assert!(made.success());
    let (tx, rx) = std::sync::mpsc::channel();
    let path = pipe.to_str().unwrap().to_owned();
    std::thread::spawn(move || {
        let files = LocalSource::new(None);
        let _ = tx.send((files.read(&path, 16).is_err(), files.read_range(&path, 0, 16).is_err()));
    });
    let refused = rx.recv_timeout(Duration::from_secs(10)).expect("an answer, not a wait for a writer");
    assert_eq!(refused, (true, true), "a pipe is no file");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_private_file_is_never_wider_while_it_is_saved() {
    let dir = common::scratch_dir("local-private");
    let secret = dir.join("secret.txt");
    std::fs::write(&secret, "old").unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    let done = AtomicBool::new(false);
    let seen = std::thread::scope(|scope| {
        let watch = scope.spawn(|| {
            let mut seen = Vec::new();
            while !done.load(Ordering::SeqCst) {
                for item in std::fs::read_dir(&dir).unwrap().flatten() {
                    if item.file_name() != "secret.txt" && let Ok(meta) = item.metadata() {
                        seen.push(meta.permissions().mode() & 0o7777);
                    }
                }
            }
            seen
        });
        LocalSource::new(None).write(secret.to_str().unwrap(), &vec![b'x'; 32 << 20]).unwrap();
        done.store(true, Ordering::SeqCst);
        watch.join().unwrap()
    });
    assert!(!seen.is_empty(), "the file written aside was seen");
    assert!(seen.iter().all(|mode| mode & 0o077 == 0), "a wider mode while writing: {:o}", seen.iter().fold(0, |a, b| a | b));
    assert_eq!(std::fs::metadata(&secret).unwrap().permissions().mode() & 0o7777, 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}
