// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The real `wsh` binary for the history key: `wsh hist open` against a real socket with a test handler, and what
//! `wsh init` prints with and without `--ctrl-r`.

#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use holzwave_ipc::{Cmd, Handler, PaneTokens, Server, serve};

const TOKEN: &str = "test-token";

/// A socket folder below the temporary directory, with a short name (the path of a socket is limited). Each call gives a
/// new one: a server that was dropped removes its socket file from a thread of its own, which must not meet the next one.
#[cfg(unix)]
fn folder(tag: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!("hw-wsh-r-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// A handler that records what it was asked and answers what the test configured.
struct Rec {
    seen: Mutex<Vec<(Option<u64>, Cmd)>>,
    answer: Result<String, String>,
}

impl Rec {
    fn new(answer: Result<String, String>) -> Arc<Rec> {
        Arc::new(Rec { seen: Mutex::default(), answer })
    }

    fn seen(&self) -> Vec<(Option<u64>, Cmd)> {
        self.seen.lock().unwrap().clone()
    }
}

impl Handler for Rec {
    fn handle(&self, pane: Option<u64>, cmd: Cmd) -> Result<String, String> {
        self.seen.lock().unwrap().push((pane, cmd));
        self.answer.clone()
    }
}

/// A running server and its handler.
#[cfg(unix)]
struct Rig {
    dir: PathBuf,
    rec: Arc<Rec>,
    _server: Server,
}

#[cfg(unix)]
fn rig(tag: &str, answer: Result<String, String>) -> Rig {
    let dir = folder(tag);
    let rec = Rec::new(answer);
    let server = serve(&dir, Arc::new(PaneTokens::fixed_for_tests([(7, TOKEN)])), rec.clone()).unwrap();
    Rig { dir, rec, _server: server }
}

/// What a run of the binary left.
struct Run {
    status: i32,
    out: String,
    err: String,
}

/// Run `wsh` with the pane variables of `rig` set (pane 7) and no input.
#[cfg(unix)]
fn run_in(rig: &Rig, args: &[&str]) -> Run {
    run_with(args, Some(&rig.dir))
}

fn run_with(args: &[&str], ipc: Option<&PathBuf>) -> Run {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wsh"));
    cmd.args(args).stdin(Stdio::null()).env_remove("HOLZWAVE_IPC").env_remove("HOLZWAVE_TOKEN").env_remove("HOLZWAVE_PANE");
    if let Some(dir) = ipc {
        cmd.env("HOLZWAVE_IPC", dir).env("HOLZWAVE_TOKEN", TOKEN).env("HOLZWAVE_PANE", "7");
    }
    let out = cmd.output().unwrap();
    Run {
        status: out.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&out.stdout).into_owned(),
        err: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

#[cfg(unix)]
#[test]
fn wsh_hist_open_sends_the_command_with_the_pane() {
    let rig = rig("open", Ok(String::new()));
    let run = run_in(&rig, &["hist", "open"]);
    assert_eq!((run.status, run.out.as_str(), run.err.as_str()), (0, "", ""));
    assert_eq!(rig.rec.seen(), [(Some(7), Cmd::HistOpen)]);
}

#[cfg(unix)]
#[test]
fn wsh_hist_open_prints_the_refusal_of_the_app() {
    let rig = rig("refused", Err("this pane is not the one in focus".into()));
    let run = run_in(&rig, &["hist", "open"]);
    assert_eq!(run.status, 1);
    assert_eq!(run.out, "");
    assert_eq!(run.err.trim_end(), "wsh: this pane is not the one in focus");
    assert_eq!(rig.rec.seen(), [(Some(7), Cmd::HistOpen)]);
}

#[cfg(unix)]
#[test]
fn wsh_hist_open_with_an_argument_sends_nothing() {
    let rig = rig("args", Ok(String::new()));
    let run = run_in(&rig, &["hist", "open", "x"]);
    assert_eq!(run.status, 2);
    assert!(run.err.starts_with("usage: wsh"), "{}", run.err);
    assert!(rig.rec.seen().is_empty());
}

#[test]
fn wsh_init_adds_the_binding_only_with_the_flag() {
    // The hook of each shell (none for PowerShell: holzWave starts its own) and the binding text.
    let shells = [
        ("bash", include_str!("../hooks/bash.sh"), include_str!("../hooks/bash-ctrl-r.sh")),
        ("zsh", include_str!("../hooks/zsh.zsh"), include_str!("../hooks/zsh-ctrl-r.zsh")),
        ("fish", include_str!("../hooks/fish.fish"), include_str!("../hooks/fish-ctrl-r.fish")),
        ("powershell", "", include_str!("../hooks/powershell-ctrl-r.ps1")),
    ];
    for (shell, hook, binding) in shells {
        let plain = run_with(&["init", shell], None);
        assert_eq!((plain.status, plain.err.as_str()), (0, ""), "{shell}");
        let expect_plain = if hook.is_empty() { String::new() } else { format!("{hook}\n") };
        assert_eq!(plain.out, expect_plain, "{shell}: the hook and the newline main prints after every message (PowerShell: nothing)");
        let with_key = run_with(&["init", shell, "--ctrl-r"], None);
        assert_eq!((with_key.status, with_key.err.as_str()), (0, ""), "{shell}");
        assert!(with_key.out.len() > plain.out.len() && with_key.out.starts_with(hook), "{shell}");
        assert_eq!(with_key.out, format!("{hook}{binding}\n"), "{shell}");
        assert!(with_key.out.contains("hist open"), "{shell}");
        let twice = run_with(&["init", shell, "--ctrl-r", "--ctrl-r"], None);
        assert_eq!(twice.status, 2, "{shell}");
        assert_eq!(twice.out, "", "{shell}");
    }
}

#[cfg(unix)]
#[test]
fn wsh_hist_add_b64_sends_the_decoded_command() {
    let rig = rig("b64", Ok(String::new()));
    let run = run_in(&rig, &["hist", "add", "--b64", "1", "Qzpc", "ZWNobyAicXVvdGVkIHdvcmRzIg=="]);
    assert_eq!((run.status, run.out.as_str(), run.err.as_str()), (0, "", ""));
    assert_eq!(
        rig.rec.seen(),
        [(Some(7), Cmd::Hist { line: "echo \"quoted words\"".into(), cwd: "C:\\".into(), exit: Some(1) })],
        "the quotes and the trailing backslash arrive as they were typed"
    );
}

#[cfg(unix)]
#[test]
fn wsh_hist_add_b64_with_bad_text_sends_nothing() {
    let rig = rig("b64bad", Ok(String::new()));
    for (dir, cmd) in [("Qzpc", "ZWNobyAicXVvdGVkIHdvcmRzIg"), ("Qzpc\n", "Zm9v"), ("Qzpc", "/w=="), ("Qzpc", "Zm-v"), ("Zh==", "Zm9v")] {
        let run = run_in(&rig, &["hist", "add", "--b64", "0", dir, cmd]);
        assert_eq!(run.status, 2, "{dir:?} {cmd:?}");
        assert_eq!(run.out, "");
        assert_eq!(run.err.trim_end(), "the command or the directory is not valid base64 text");
    }
    assert!(rig.rec.seen().is_empty(), "no socket was opened for text that is not base64");
}

/// Run `wsh hist add --stdin` in the pane of `rig` and write `record` to it.
#[cfg(unix)]
fn record_in(rig: &Rig, record: &[u8]) -> Run {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_wsh"))
        .args(["hist", "add", "--stdin"])
        .env_remove("HOLZWAVE_SOCKET")
        .env("HOLZWAVE_IPC", &rig.dir)
        .env("HOLZWAVE_TOKEN", TOKEN)
        .env("HOLZWAVE_PANE", "7")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A record that is too long is refused before it was read whole: the write may fail then.
    let _ = child.stdin.take().unwrap().write_all(record);
    let out = child.wait_with_output().unwrap();
    Run {
        status: out.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&out.stdout).into_owned(),
        err: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

#[cfg(unix)]
#[test]
fn wsh_hist_add_takes_the_command_on_standard_input() {
    let rig = rig("stdin", Ok(String::new()));
    let run = record_in(&rig, b"2\0/tmp/a b\0echo \"two  words\" | wc -l\0");
    assert_eq!((run.status, run.out.as_str(), run.err.as_str()), (0, "", ""));
    assert_eq!(
        rig.rec.seen(),
        [(Some(7), Cmd::Hist { line: "echo \"two  words\" | wc -l".into(), cwd: "/tmp/a b".into(), exit: Some(2) })]
    );
}

#[cfg(unix)]
#[test]
fn wsh_hist_add_refuses_a_record_that_is_not_three_texts_of_the_allowed_size() {
    let rig = rig("stdinbad", Ok(String::new()));
    let long = format!("0\0/\0{}\0", "x".repeat(holzwave_ipc::MAX_HIST + 1)).into_bytes();
    let endless = vec![b'x'; holzwave_ipc::MAX_PATH + holzwave_ipc::MAX_HIST + 1024];
    for record in [
        &b""[..],
        b"0\0/\0ls",
        b"0\0/\0",
        b"0\0ls\0",
        b"0\0/\0ls\0more\0",
        b"0\0/\0\xff\0",
        b"0\0/\0\0",
        &long,
        &endless,
    ] {
        let run = record_in(&rig, record);
        assert_eq!(run.status, 2, "{} bytes: {}", record.len(), run.err);
        assert_eq!(run.err.trim_end(), "wsh: the history record on standard input is not valid");
    }
    assert!(rig.rec.seen().is_empty(), "nothing was sent");
}

#[cfg(unix)]
#[test]
fn an_argument_that_is_not_text_is_refused_with_a_sentence() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    for args in [&["view"][..], &["ai"], &["setmeta", "title"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_wsh"))
            .args(args)
            .arg(OsStr::from_bytes(b"caf\xe9"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(String::from_utf8_lossy(&out.stderr), "wsh: an argument is not valid text\n", "{args:?}");
    }
}
