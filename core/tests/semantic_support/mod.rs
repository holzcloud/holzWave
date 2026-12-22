// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What the probe of the semantic-prompt callback is made of: a terminal of the binding that records what the callback
//! reports, the engine-independent scanner ([`CommandMarks`]) run over the same bytes, and a shell in a PTY whose every
//! byte is kept.
//!
//! The marks are the semantic prompts (OSC 133) of FinalTerm as Per Bothner's proposal describes them; the callback that
//! is recorded here is the one of libghostty-vt, by the Ghostty authors.
//!
//! Include it with `mod common;` and `mod semantic_support;`. Each test crate uses only a part, so dead code is allowed.
#![allow(dead_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use holzwave_core::attention::CommandMarks;
use holzwave_core::pty::{Pty, SpawnOptions};
use libghostty_vt::Terminal;
use libghostty_vt::effect::{OnSemanticPrompt, PromptKind, SemanticPrompt, SemanticPromptKind};

use crate::common;

/// One call of the callback, as numbers. The command line and the error text are program-controlled bytes that are only
/// valid during the call; only their lengths are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub kind: Option<SemanticPromptKind>,
    pub prompt_kind: Option<PromptKind>,
    pub exit_code: Option<i32>,
    pub command_len: usize,
    pub error_len: usize,
}

/// The callback. A panic inside it would abort the process: a plain push, no unwrap, no panic path.
struct Sink(Rc<RefCell<Vec<Seen>>>);

impl OnSemanticPrompt for Sink {
    fn on_semantic_prompt<'t>(&mut self, _terminal: &'t Terminal<'_>, event: SemanticPrompt<'t>) {
        if let Ok(mut seen) = self.0.try_borrow_mut() {
            seen.push(Seen {
                kind: event.kind().ok(),
                prompt_kind: event.prompt_kind().ok(),
                exit_code: event.exit_code(),
                command_len: event.command().len(),
                error_len: event.error().len(),
            });
        }
    }
}

/// A terminal of 80 by 24 cells made from the binding, with the semantic-prompt callback registered (or not, to
/// measure what the callback adds). The product's engine is not used and not changed.
pub struct Recorder {
    terminal: Terminal<'static>,
    seen: Rc<RefCell<Vec<Seen>>>,
}

impl Recorder {
    pub fn new() -> Self {
        let mut recorder = Self::silent();
        let sink = Sink(recorder.seen.clone());
        recorder.terminal.register_effects(sink).expect("effects").with_on_semantic_prompt().expect("semantic prompt");
        recorder
    }

    /// The same terminal without the callback.
    pub fn silent() -> Self {
        let mut terminal = Terminal::new(80, 24).expect("terminal");
        terminal.resize(80, 24, 8, 16).expect("resize");
        Self { terminal, seen: Rc::default() }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.terminal.vt_write(bytes);
    }

    pub fn events(&self) -> Vec<Seen> {
        self.seen.borrow().clone()
    }
}

/// What a fresh recorder reports for `bytes` fed in pieces of `piece` bytes.
pub fn new_events(bytes: &[u8], piece: usize) -> Vec<Seen> {
    let mut recorder = Recorder::new();
    for chunk in bytes.chunks(piece.max(1)) {
        recorder.feed(chunk);
    }
    recorder.events()
}

/// The exit codes of the command ends among `events`, in order.
pub fn command_ends(events: &[Seen]) -> Vec<Option<i32>> {
    events.iter().filter(|e| e.kind == Some(SemanticPromptKind::CommandEnd)).map(|e| e.exit_code).collect()
}

/// How many of `events` are of `kind`.
pub fn count_kind(events: &[Seen], kind: SemanticPromptKind) -> usize {
    events.iter().filter(|e| e.kind == Some(kind)).count()
}

/// What a fresh [`CommandMarks`] reports for `bytes`.
pub fn old_marks(bytes: &[u8]) -> Vec<Option<u32>> {
    let mut scanner = CommandMarks::new();
    let mut out = Vec::new();
    scanner.feed(bytes, |status| out.push(status));
    out
}

/// How long a session waits for something the shell was asked to write.
const DEADLINE: Duration = Duration::from_secs(60);

/// The most a session keeps of what a shell wrote.
const RAW_LIMIT: usize = 4 * 1024 * 1024;

/// The mark that a prompt is shown.
pub const MARK_A: &[u8] = b"\x1b]133;A";

/// The first file `name` (on Windows `name.exe`) on PATH or in the usual package directories.
pub fn find_program(name: &str) -> Option<PathBuf> {
    find_programs(name).into_iter().next()
}

/// Every distinct file `name` on PATH or in the usual package directories, in search order.
pub fn find_programs(name: &str) -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/bin", "/usr/bin"] {
        dirs.push(PathBuf::from(dir));
    }
    let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    let mut found: Vec<PathBuf> = Vec::new();
    for candidate in dirs.into_iter().map(|d| d.join(&file)).filter(|p| p.is_file()) {
        if !found.contains(&candidate) {
            found.push(candidate);
        }
    }
    found
}

/// How often `needle` occurs in `hay`.
pub fn count(hay: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || hay.len() < needle.len() {
        return 0;
    }
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}

/// A real shell in a PTY of 80 by 24 and every byte it wrote.
pub struct Session {
    pty: Option<Pty>,
    rx: Receiver<Vec<u8>>,
    raw: Vec<u8>,
    /// How far `raw` was searched for terminal queries.
    answered: usize,
    dir: PathBuf,
    /// The `wsh` stand-in the hooks call, so that no real `wsh` records the commands of a test.
    #[cfg(unix)]
    _stub: std::sync::Arc<common::shell_stub::ShellStub>,
}

impl Session {
    /// Start `program` with `args`. `HOME` and the working directory are a fresh scratch directory. On Unix the stub is
    /// first on `PATH` and `HOLZWAVE_IPC` is set, which is what arms the hooks of `wsh/hooks`; elsewhere both
    /// `HOLZWAVE_IPC` and `HOLZWAVE_TOKEN` are empty, so the PowerShell wrapper reports no history.
    pub fn start(program: &std::path::Path, args: &[String], extra_env: &[(&str, &str)]) -> Self {
        let dir = common::scratch_dir("semantic");
        let text = |p: &std::path::Path| p.to_string_lossy().into_owned();
        let mut options = SpawnOptions::new(text(program), 80, 24)
            .args(args.iter().cloned())
            .cwd(&dir)
            .env("HOME", text(&dir))
            .env("HOLZWAVE_IPC", "")
            .env("HOLZWAVE_TOKEN", "")
            .env("PROMPT_COMMAND", "")
            .env("PS0", "")
            .env("HISTFILE", text(&dir.join(".history")));
        #[cfg(unix)]
        let stub = common::shell_stub::ShellStub::shared();
        #[cfg(unix)]
        {
            let path = format!("{}:{}", stub.dir().display(), std::env::var("PATH").unwrap_or_default());
            options = options.env("PATH", path).env("HOLZWAVE_IPC", text(&dir));
        }
        for (key, value) in extra_env {
            options = options.env(*key, *value);
        }
        let mut pty = Pty::spawn_with(&options).expect("spawn the shell");
        let mut reader = pty.take_reader().expect("reader");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    return;
                }
            }
        });
        Self {
            pty: Some(pty),
            rx,
            raw: Vec::new(),
            answered: 0,
            dir,
            #[cfg(unix)]
            _stub: stub,
        }
    }

    /// Everything the shell wrote, in order.
    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// Write `line` and a carriage return.
    pub fn send(&mut self, line: &str) {
        let pty = self.pty.as_mut().expect("pty");
        pty.write(line.as_bytes()).expect("write");
        pty.write(b"\r").expect("write");
    }

    /// Keep a chunk and answer the queries a shell sends before it prompts (cursor position, device attributes).
    fn take(&mut self, chunk: &[u8]) {
        assert!(self.raw.len() + chunk.len() <= RAW_LIMIT, "the shell wrote more than {RAW_LIMIT} bytes");
        self.raw.extend_from_slice(chunk);
        let queries: [(&[u8], &[u8]); 3] =
            [(b"\x1b[6n", b"\x1b[1;1R"), (b"\x1b[c", b"\x1b[?62;c"), (b"\x1b[0c", b"\x1b[?62;c")];
        // A query may be split between two chunks: search from a few bytes before the new ones, and count only the
        // queries that end in the new ones.
        let from = self.answered.saturating_sub(3);
        for (query, reply) in queries {
            for at in from..self.raw.len().saturating_sub(query.len() - 1) {
                if &self.raw[at..at + query.len()] == query
                    && at + query.len() > self.answered
                    && let Some(pty) = self.pty.as_mut()
                {
                    let _ = pty.write(reply);
                }
            }
        }
        self.answered = self.raw.len();
    }

    /// Read for `span`.
    pub fn pump(&mut self, span: Duration) {
        let end = Instant::now() + span;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match self.rx.recv_timeout(left.min(Duration::from_millis(20))) {
                Ok(chunk) => self.take(&chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Read until `needle` occurred `n` times, then a little longer for what follows it.
    pub fn wait_count(&mut self, needle: &[u8], n: usize, what: &str) {
        let end = Instant::now() + DEADLINE;
        while count(&self.raw, needle) < n {
            let tail = common::ascii(&self.raw[self.raw.len().saturating_sub(600)..]);
            let Some(left) = end.checked_duration_since(Instant::now()) else {
                panic!("timed out waiting for {what}; the last bytes: {tail}");
            };
            match self.rx.recv_timeout(left.min(Duration::from_millis(20))) {
                Ok(chunk) => self.take(&chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => panic!("the shell ended while the test waited for {what}; the last bytes: {tail}"),
            }
        }
        self.pump(Duration::from_millis(200));
    }

    /// Send `line` and read until the next prompt was marked.
    pub fn run(&mut self, line: &str) {
        let n = count(&self.raw, MARK_A) + 1;
        self.send(line);
        self.wait_count(MARK_A, n, &format!("the prompt mark after the line {line:?}"));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(pty) = self.pty.take() {
            let _ = pty.close();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
