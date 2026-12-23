// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! A pseudo-terminal running a child process, on top of `portable-pty`.
//!
//! [`Pty`] owns the master side and the child. A pane starts one with [`SpawnOptions`], moves the reader (and
//! usually the writer) to its own threads and, when the pane closes, calls [`Pty::close`], which really ends the
//! child. [`process_cwd`] reads where a running shell currently is, for the session file.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::platform::{Os, default_path, utf8_locale};
use crate::{Error, Result};

fn pty<E: std::fmt::Display>(e: E) -> Error {
    Error::Pty(e.to_string())
}

/// How the text of the library's error names XNU's `EREDRIVEOPEN`, errno -6, "redrive open". Opening `/dev/ptmx` on macOS
/// can meet a slot that another open or close (of any process) holds for a moment; the kernel means the open to be issued
/// again, but its request reaches the caller. Nothing was opened then. No other system has a negative errno.
const REDRIVE_OPEN: &str = "Os { code: -6,";

/// The most times one PTY is asked for. About one open in a thousand is redriven while many are opened and closed at once,
/// so this many in a row means something else is wrong.
const OPEN_ATTEMPTS: u32 = 32;

/// Run `open` again for as long as it fails with [`REDRIVE_OPEN`], at most [`OPEN_ATTEMPTS`] times. Every other error is
/// returned at once.
fn redrive<T, E: std::fmt::Display>(mut open: impl FnMut() -> std::result::Result<T, E>) -> Result<T> {
    let mut attempt = 1;
    loop {
        match open() {
            Err(error) if attempt < OPEN_ATTEMPTS && error.to_string().contains(REDRIVE_OPEN) => {
                attempt += 1;
                thread::yield_now();
            }
            outcome => return outcome.map_err(pty),
        }
    }
}

/// The status of an ended child as one number: its exit code, or for a child that a signal ended 128 plus the signal's
/// number, as a shell reports it. The library gives every such child the code 1, which cannot be told from `exit 1`; that
/// includes a child whose `exec` failed, which the library's start leaves to abort.
fn status_code(child: &mut (dyn portable_pty::Child + Send + Sync), status: &portable_pty::ExitStatus) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;

        let child: &mut dyn portable_pty::Child = child;
        // The child is reaped by now and the standard library keeps its status, so this does not wait.
        let signal = child
            .downcast_mut::<std::process::Child>()
            .and_then(|child| child.try_wait().ok().flatten())
            .and_then(|status| status.signal())
            .and_then(|signal| u32::try_from(signal).ok());
        if let Some(signal) = signal {
            return 128 + signal;
        }
    }
    #[cfg(not(unix))]
    let _ = child;
    status.exit_code()
}

/// How a pane's child process is started.
///
/// Built with [`SpawnOptions::new`] and the setters, then passed to [`Pty::spawn_with`]:
///
/// ```ignore
/// let options = SpawnOptions::new("/bin/zsh", 80, 24).args(["-l"]).cwd("/Users/me/project").cell_px(9, 18);
/// ```
#[derive(Clone)]
pub struct SpawnOptions {
    program: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    cols: u16,
    rows: u16,
    cell_px: (u32, u32),
    env: Vec<(String, String)>,
    env_remove: Vec<String>,
}

/// The variables of an environment as a debug print shows them: the names. A value can be a secret of a tool or the
/// token by which `wsh` reaches the app.
pub(crate) struct EnvNames<'a>(pub(crate) &'a [(String, String)]);

impl std::fmt::Debug for EnvNames<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.iter().map(|(name, _)| name)).finish()
    }
}

impl std::fmt::Debug for SpawnOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Taken apart, so that a new field cannot be left out unseen.
        let Self { program, args, cwd, cols, rows, cell_px, env, env_remove } = self;
        f.debug_struct("SpawnOptions")
            .field("program", program)
            .field("args", args)
            .field("cwd", cwd)
            .field("cols", cols)
            .field("rows", rows)
            .field("cell_px", cell_px)
            .field("env", &EnvNames(env))
            .field("env_remove", env_remove)
            .finish()
    }
}

impl SpawnOptions {
    /// Start `program` in a PTY of `cols` x `rows` cells, without arguments, in the parent's default directory.
    pub fn new(program: impl Into<String>, cols: u16, rows: u16) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            cols,
            rows,
            cell_px: (0, 0),
            env: Vec::new(),
            env_remove: Vec::new(),
        }
    }

    /// The program's arguments (not including the program itself). Replaces earlier arguments.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    /// The directory the child starts in. A directory that does not exist is not an error: the child then starts
    /// in the user's home directory (portable-pty's rule).
    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    /// The size of one cell in pixels. It is reported to the child as the PTY's pixel size (`cols * width` by
    /// `rows * height`), which programs that draw images read. Zero means unknown.
    pub fn cell_px(mut self, width: u32, height: u32) -> Self {
        self.cell_px = (width, height);
        self
    }

    /// An extra environment variable for the child. It is applied after the defaults of
    /// [`child_env`](Self::child_env), so it overrides them, and a later pair overrides an earlier one.
    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Names the child does not inherit from the parent's environment. Adds to earlier removals.
    ///
    /// A removal applies to what the child would inherit, before any variable is set: a name that is both removed and
    /// set ([`env`](Self::env), or a default of [`child_env`](Self::child_env)) is set. A name that is not present is
    /// not an error, and a name that cannot be a variable name (empty, or holding `=` or NUL) is skipped, so that a
    /// list from outside cannot make the start fail or touch another variable. [`child_env`](Self::child_env) is
    /// unchanged: it lists what is set, and a removal sets nothing. A host-spawn pane (`flatpak-spawn --host`) lists the
    /// child's variables itself and inherits nothing from the app, so there is nothing to remove there.
    pub fn env_remove<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.env_remove.extend(names.into_iter().map(Into::into));
        self
    }

    /// The variables set for the child on top of the parent's environment, in the order they are applied.
    ///
    /// `parent` looks up a variable of the parent process. The list is:
    ///
    /// 1. `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=holzWave` and `TERM_PROGRAM_VERSION` with
    ///    this crate's version;
    /// 2. a UTF-8 `LC_CTYPE` ([`utf8_locale`]: none on Windows), only when the parent has none of `LANG`, `LC_ALL`
    ///    and `LC_CTYPE` (unset or empty); a parent that has one is left alone;
    /// 3. a default `PATH` ([`default_path`]: Android only), only when the parent has none (unset or empty);
    /// 4. the caller's pairs from [`env`](Self::env), which therefore win.
    ///
    /// The rules are those of the OS this build runs on, see [`child_env_on`](Self::child_env_on).
    pub fn child_env(&self, parent: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
        self.child_env_on(Os::current(), parent)
    }

    /// [`child_env`](Self::child_env) with the rules of `os`, so that a test on any host can pin them.
    pub fn child_env_on(&self, os: Os, parent: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = vec![
            ("TERM".into(), "xterm-256color".into()),
            ("COLORTERM".into(), "truecolor".into()),
            ("TERM_PROGRAM".into(), "holzWave".into()),
            ("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into()),
        ];
        let has_locale = ["LANG", "LC_ALL", "LC_CTYPE"]
            .iter()
            .any(|key| parent(key).is_some_and(|value| !value.is_empty()));
        match utf8_locale(os) {
            Some(locale) if !has_locale => env.push(("LC_CTYPE".into(), locale.into())),
            _ => {}
        }
        if let Some(path) = default_path(os).filter(|_| parent("PATH").is_none_or(|value| value.is_empty())) {
            env.push(("PATH".into(), path.into()));
        }
        env.extend(self.env.iter().cloned());
        env
    }

    /// The PTY size: the grid in cells, and the pixel size derived from the cell size.
    fn pty_size(&self) -> PtySize {
        pty_size(
            self.cols,
            self.rows,
            self.cell_px.0.saturating_mul(u32::from(self.cols)),
            self.cell_px.1.saturating_mul(u32::from(self.rows)),
        )
    }
}

/// Whether `name` can be the name of an environment variable: not empty and without `=` or NUL.
fn usable_env_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['=', '\0'])
}

/// The variables `wsh` finds an app by. A child has only those set for it: what this process was started with belongs to
/// another app (the terminal it was started from), and `wsh` would send to that one.
const WSH_VARS: [&str; 4] = ["HOLZWAVE_IPC", "HOLZWAVE_SOCKET", "HOLZWAVE_TOKEN", "HOLZWAVE_PANE"];

/// The child's environment: what it inherits (the builder starts from the parent's) minus [`WSH_VARS`] and the usable
/// names of [`SpawnOptions::env_remove`], then the variables of [`SpawnOptions::child_env`] on top, so a set variable wins over a
/// removal of the same name. On Windows the builder compares names without case, so a removal does too.
fn apply_env(cmd: &mut CommandBuilder, options: &SpawnOptions, parent: impl Fn(&str) -> Option<String>) {
    for name in WSH_VARS {
        cmd.env_remove(name);
    }
    for name in options.env_remove.iter().filter(|name| usable_env_name(name)) {
        cmd.env_remove(name);
    }
    for (key, value) in options.child_env(parent) {
        cmd.env(key, value);
    }
}

fn pty_size(cols: u16, rows: u16, px_w: u32, px_h: u32) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: u16::try_from(px_w).unwrap_or(u16::MAX),
        pixel_height: u16::try_from(px_h).unwrap_or(u16::MAX),
    }
}

/// The current working directory of the process with this id, when it can be read.
///
/// Linux and Android read the `/proc/<pid>/cwd` link. macOS runs `/usr/sbin/lsof -a -p <pid> -d cwd -Fn` by absolute path,
/// as an argument vector without a shell, and takes the `n` line; the result is only ever used as a [`PathBuf`].
/// A process that does not exist, one that belongs to someone else (on Android: any process that is not a child of the
/// app, because every app runs as its own user), or any other platform gives `None`. Windows has
/// no lookup: a PowerShell does not even change its own process directory when it changes directory, so a pane
/// there learns where its shell is from the shell's own OSC 7 report.
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    // A pid_t is an i32; 0 would mean "the calling process group" to some tools. Neither is a real child.
    if pid == 0 || i32::try_from(pid).is_err() {
        return None;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
    #[cfg(target_os = "macos")]
    {
        // `-b` keeps lsof from calling stat and readlink on the files it reports: those block for good on a stale
        // network mount, which is where a shell's directory tends to be when something is wrong. The exit status
        // is not read: `-b` makes lsof warn about what it skipped, and a missing process gives no `n` line.
        let mut command = std::process::Command::new("/usr/sbin/lsof");
        // Nothing is inherited but a UTF-8 locale: without one `lsof` writes every byte outside ASCII as an escape.
        command.args(["-b", "-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"]).env_clear();
        command.envs(utf8_locale(Os::Macos).map(|locale| ("LC_CTYPE", locale)));
        parse_lsof_cwd(&output_within(command, LOOKUP_DEADLINE)?)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
    {
        None
    }
}

/// The longest a helper process of [`process_cwd`] may run before it is given up.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const LOOKUP_DEADLINE: Duration = Duration::from_millis(750);

/// The most output of a helper process that is read. It is far above what `lsof -Fn` of one directory prints.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const LOOKUP_OUTPUT_LIMIT: u64 = 64 * 1024;

/// Run `command` and return what it wrote to stdout, or `None` when it could not be started or did not end within
/// `deadline`. Stdin and stderr are closed.
///
/// A child that is over time is killed and reaped on a short-lived thread, so the caller never waits for it: a
/// process in an uninterruptible kernel call does not die on a signal, and waiting for it would be the hang this
/// function exists to avoid.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn output_within(mut command: Command, deadline: Duration) -> Option<Vec<u8>> {
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    let reader = thread::Builder::new().name("holzwave-lookup".into()).spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.take(LOOKUP_OUTPUT_LIMIT).read_to_end(&mut out);
        let _ = tx.send(out);
    });
    let output = match reader {
        Ok(_) => rx.recv_timeout(deadline).ok(),
        Err(_) => None,
    };
    // After the end of its output a child is gone or about to be; one that is not is killed like an overdue one.
    if output.is_none() || !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        // Reaped on its own thread. Without a thread the child stays a zombie until the app ends, which is the
        // lesser harm.
        let _ = thread::Builder::new().name("holzwave-reap".into()).spawn(move || {
            let _ = child.wait();
        });
    }
    output
}

/// The path from the first `n` line of `lsof -Fn` output: lines are tagged by their first byte (`p` pid, `f`
/// descriptor, `n` name). Only an absolute path counts.
#[cfg(target_os = "macos")]
fn parse_lsof_cwd(output: &[u8]) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    output
        .split(|b| *b == b'\n')
        .find(|line| line.starts_with(b"n/"))
        .map(|line| PathBuf::from(OsString::from_vec(unescape_lsof(&line[1..]))))
}

/// A name as `lsof` prints it, read back: it writes a backslash as two and what would break its lines as `\n`, `\t`,
/// `\r`, `\b`, `\f` or `\x7f`. Other control characters come as `^[`, which cannot be told from a caret in a name and
/// stays as printed.
#[cfg(target_os = "macos")]
fn unescape_lsof(mut name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    while let Some((&first, rest)) = name.split_first() {
        let (byte, used) = match (first, rest) {
            (b'\\', [b'\\', ..]) => (b'\\', 1),
            (b'\\', [b'b', ..]) => (0x08, 1),
            (b'\\', [b'f', ..]) => (0x0c, 1),
            (b'\\', [b'n', ..]) => (b'\n', 1),
            (b'\\', [b'r', ..]) => (b'\r', 1),
            (b'\\', [b't', ..]) => (b'\t', 1),
            (b'\\', [b'x', high, low, ..]) => match (char::from(*high).to_digit(16), char::from(*low).to_digit(16)) {
                (Some(high), Some(low)) => (u8::try_from(high * 16 + low).unwrap_or(b'?'), 3),
                _ => (first, 0),
            },
            _ => (first, 0),
        };
        out.push(byte);
        name = &rest[used..];
    }
    out
}

pub struct Pty {
    master: Box<dyn MasterPty + Send>,
    /// `None` once the pane handed the writer to its writer thread with [`Pty::take_writer`].
    writer: Option<Box<dyn Write + Send>>,
    reader: Option<Box<dyn Read + Send>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

impl Pty {
    /// Start `program` with `args` in a new PTY of the given size. See [`SpawnOptions`] for the other settings.
    pub fn spawn(program: &str, args: &[&str], cols: u16, rows: u16) -> Result<Self> {
        Self::spawn_with(&SpawnOptions::new(program, cols, rows).args(args.iter().copied()))
    }

    /// Start a child as described by `options`: its working directory, the pixel size and the environment of
    /// [`SpawnOptions::child_env`] applied to the parent's environment.
    pub fn spawn_with(options: &SpawnOptions) -> Result<Self> {
        let system = native_pty_system();
        let pair = redrive(|| system.openpty(options.pty_size()))?;
        let mut cmd = CommandBuilder::new(&options.program);
        cmd.args(&options.args);
        if let Some(dir) = &options.cwd {
            cmd.cwd(dir);
        }
        let parent = |key: &str| std::env::var_os(key).map(|v| v.to_string_lossy().into_owned());
        apply_env(&mut cmd, options, parent);
        let child = pair.slave.spawn_command(cmd).map_err(pty)?;
        drop(pair.slave);
        let reader = pair.master.try_clone_reader().map_err(pty)?;
        let writer = pair.master.take_writer().map_err(pty)?;
        Ok(Self { master: pair.master, writer: Some(writer), reader: Some(reader), child })
    }

    /// The read end. It can be taken once, to move it to a reader thread.
    pub fn take_reader(&mut self) -> Option<Box<dyn Read + Send>> {
        self.reader.take()
    }

    /// The write end. It can be taken once, to move it to a writer thread that may block on a full PTY; after
    /// that [`Pty::write`] returns an error.
    ///
    /// Drop the writer only after [`Pty::close`] has returned: its `Drop` writes a newline and EOF into the PTY,
    /// which answers a live program's prompt.
    pub fn take_writer(&mut self) -> Option<Box<dyn Write + Send>> {
        self.writer.take()
    }

    /// Write to the child's input. Fails with [`Error::Pty`] after [`Pty::take_writer`].
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| Error::Pty("the writer was handed to a writer thread".into()))?;
        writer.write_all(bytes)?;
        writer.flush()?;
        Ok(())
    }

    /// The operating system's id of the child, while it is known.
    pub fn process_id(&self) -> Option<u32> {
        self.child.process_id()
    }

    /// Resize the PTY to `cols` x `rows` cells without a pixel size.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.resize_px(cols, rows, 0, 0)
    }

    /// Resize the PTY and report its size in pixels (the whole grid, `px_w` x `px_h`) to the child. Values above
    /// 65535 are clamped, which is the most the kernel's `winsize` can hold.
    pub fn resize_px(&self, cols: u16, rows: u16, px_w: u32, px_h: u32) -> Result<()> {
        self.master.resize(pty_size(cols, rows, px_w, px_h)).map_err(pty)
    }

    /// The status if the child has ended, `None` while it runs. Does not block. The status is the exit code, or on Unix
    /// 128 plus the number of the signal that ended the child.
    pub fn try_wait(&mut self) -> Result<Option<u32>> {
        let status = self.child.try_wait()?;
        Ok(status.map(|status| status_code(self.child.as_mut(), &status)))
    }

    /// Wait for the child to end and return its status, as [`Pty::try_wait`] gives it.
    pub fn wait(&mut self) -> Result<u32> {
        let status = self.child.wait()?;
        Ok(status_code(self.child.as_mut(), &status))
    }

    /// End the child, reap it and release the PTY. Returns the child's status, as [`Pty::try_wait`] gives it: a child that
    /// this call had to end reports the signal that ended it.
    ///
    /// On Unix a child that has not exited gets SIGHUP, a short grace period and then SIGKILL (portable-pty's
    /// `Child::kill`); `close` always waits afterwards, so no zombie remains, even for a shell that ignores
    /// SIGHUP. Windows has no signals: `Child::kill` ends the shell only (`TerminateProcess`, no process tree), and
    /// the programs it started get the console close event when the pseudo console is released with the master, not
    /// a kill. Before Windows 11 24H2 releasing it waits for its output to be drained, which is why the pane's
    /// reader thread keeps reading until the child is reaped. There the output pipe also does not end when the shell
    /// exits, so a pane finds the exit with [`Pty::try_wait`] on a timer (`platform::exit_poll`) instead of from the
    /// reader.
    ///
    /// The writer and the master are dropped only after the child is gone, in that order: the writer's `Drop`
    /// writes a newline and EOF into the PTY, which would answer a live program's prompt. A writer that was handed
    /// out with [`Pty::take_writer`] must be dropped by its owner after this call.
    ///
    /// This blocks for up to about 200 ms while the child is given time to leave. Never call it on the Tauri main
    /// thread.
    pub fn close(mut self) -> Result<u32> {
        // A child that was already reaped must not be signalled: its pid may belong to someone else by now.
        let outcome = match self.try_wait() {
            Ok(Some(status)) => Ok(status),
            _ => {
                let _ = self.child.kill();
                self.wait()
            }
        };
        // The child is gone (or could not be waited for): only now release the PTY.
        drop(self.writer);
        drop(self.master);
        drop(self.reader);
        outcome
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::parse_lsof_cwd;
    use std::path::PathBuf;

    #[test]
    fn the_name_line_of_lsof_output_is_the_working_directory() {
        let out = b"p1234\nfcwd\nn/Users/me/with space\n";
        assert_eq!(parse_lsof_cwd(out), Some(PathBuf::from("/Users/me/with space")));
    }

    #[test]
    fn output_without_an_absolute_name_line_is_none() {
        assert_eq!(parse_lsof_cwd(b""), None);
        assert_eq!(parse_lsof_cwd(b"p1234\nfcwd\n"), None);
        assert_eq!(parse_lsof_cwd(b"p1234\nfcwd\nnrelative\n"), None);
    }
}

#[cfg(test)]
mod env_tests {
    use super::{SpawnOptions, apply_env, usable_env_name};
    use portable_pty::CommandBuilder;
    use std::ffi::OsStr;

    fn parent(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn the_list_of_removals_is_carried_and_the_defaults_are_unchanged() {
        let plain = SpawnOptions::new("/bin/sh", 80, 24).env("A", "1");
        let removing = SpawnOptions::new("/bin/sh", 80, 24).env("A", "1").env_remove(["HOME", "LD_PRELOAD"]).env_remove(["X"]);
        assert_eq!(removing.env_remove, ["HOME", "LD_PRELOAD", "X"], "removals add up, in order");
        assert!(plain.env_remove.is_empty());
        assert_eq!(plain.child_env(parent), removing.child_env(parent), "a removal sets nothing");
    }

    #[test]
    fn names_that_cannot_be_variables_are_not_usable() {
        for bad in ["", "=", "A=B", "=A", "A\0B", "\0"] {
            assert!(!usable_env_name(bad), "{bad:?}");
        }
        for good in ["HOME", "LD_PRELOAD", "a", "ProgramFiles(x86)", "A.B"] {
            assert!(usable_env_name(good), "{good:?}");
        }
    }

    #[test]
    fn the_variables_that_lead_wsh_to_an_app_are_only_the_ones_set_for_the_pane() {
        let mut cmd = CommandBuilder::new("/bin/sh");
        for name in ["HOLZWAVE_IPC", "HOLZWAVE_SOCKET", "HOLZWAVE_TOKEN", "HOLZWAVE_PANE", "HOLZWAVE_DATA_DIR"] {
            cmd.env(name, "of-the-app");
        }
        apply_env(&mut cmd, &SpawnOptions::new("/bin/sh", 80, 24).env("HOLZWAVE_IPC", "of-the-pane"), parent);
        assert_eq!(cmd.get_env("HOLZWAVE_IPC"), Some(OsStr::new("of-the-pane")));
        for name in ["HOLZWAVE_SOCKET", "HOLZWAVE_TOKEN", "HOLZWAVE_PANE"] {
            assert_eq!(cmd.get_env(name), None, "{name} of the app was inherited");
        }
        assert_eq!(cmd.get_env("HOLZWAVE_DATA_DIR"), Some(OsStr::new("of-the-app")), "another name is inherited as before");
    }

    #[test]
    fn a_removal_applies_before_the_sets_and_skips_unusable_names() {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.env("HW_INHERITED", "1");
        cmd.env("HW_BOTH", "inherited");
        cmd.env("HW_KEPT", "kept");
        let options = SpawnOptions::new("/bin/sh", 80, 24)
            .env("HW_BOTH", "set")
            .env_remove(["HW_INHERITED", "HW_BOTH", "", "HW_KEPT=x", "HW_ABSENT", "HW\0KEPT"]);
        apply_env(&mut cmd, &options, parent);
        assert_eq!(cmd.get_env("HW_INHERITED"), None, "the removed name is gone");
        assert_eq!(cmd.get_env("HW_BOTH"), Some(OsStr::new("set")), "a name that is removed and set is set");
        assert_eq!(cmd.get_env("HW_KEPT"), Some(OsStr::new("kept")), "an unusable name touches nothing");
        assert_eq!(cmd.get_env("TERM"), Some(OsStr::new("xterm-256color")), "the defaults are set");
    }
}

#[cfg(all(test, unix))]
mod lookup_tests {
    use super::output_within;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn the_output_of_a_helper_that_ends_in_time_is_returned() {
        let mut command = Command::new("/bin/echo");
        command.arg("hello");
        assert_eq!(output_within(command, Duration::from_secs(5)), Some(b"hello\n".to_vec()));
    }

    #[test]
    fn a_helper_that_does_not_end_in_time_is_given_up_without_waiting_for_it() {
        // `sleep` stands for an lsof that hangs on a stale mount.
        let mut command = Command::new("/bin/sleep");
        command.arg("30");
        let start = Instant::now();
        assert_eq!(output_within(command, Duration::from_millis(200)), None);
        assert!(start.elapsed() < Duration::from_secs(5), "waited {:?} for a helper that hangs", start.elapsed());
    }

    #[test]
    fn a_helper_that_cannot_be_started_gives_none() {
        use std::os::unix::process::CommandExt;
        let mut command = Command::new("/nonexistent/holzwave-helper");
        // A hook that does nothing makes the standard library start the child with fork and exec, which reports a missing
        // program to the caller on every kernel. Without it glibc uses posix_spawn, whose clone-and-wait step does not
        // report the failed exec under Rosetta (an amd64 container on an Apple Silicon Mac): the child then ends at once
        // with no output, and `spawn` succeeds.
        // SAFETY: the hook runs in the child between fork and exec and does nothing at all.
        unsafe { command.pre_exec(|| Ok(())) };
        assert_eq!(output_within(command, Duration::from_secs(1)), None);
    }
}

#[cfg(test)]
mod redrive_tests {
    use super::{OPEN_ATTEMPTS, redrive};

    /// The library's error, as it words it.
    fn refused(errno: i32) -> String {
        format!("failed to openpty: {:?}", std::io::Error::from_raw_os_error(errno))
    }

    /// Opens that fail with `errno` the first `failures` times. Answers the outcome and how often it was asked.
    fn open(errno: i32, failures: u32) -> (bool, u32) {
        let mut asked = 0;
        let outcome = redrive(|| {
            asked += 1;
            if asked <= failures { Err(refused(errno)) } else { Ok(()) }
        });
        (outcome.is_ok(), asked)
    }

    #[test]
    fn an_open_the_kernel_redrives_is_issued_again() {
        assert_eq!(open(-6, 0), (true, 1));
        assert_eq!(open(-6, 2), (true, 3));
    }

    #[test]
    fn another_open_error_is_reported_at_once() {
        for errno in [6, 24, -60] {
            assert_eq!(open(errno, 1), (false, 1), "errno {errno}");
        }
    }

    #[test]
    fn an_open_that_is_always_redriven_is_given_up() {
        assert_eq!(open(-6, u32::MAX), (false, OPEN_ATTEMPTS));
    }
}

#[cfg(all(test, unix))]
mod status_tests {
    use super::Pty;
    use std::io::Read;
    use std::thread;

    /// Read the output of `pty` to its end on a thread: a child cannot finish exiting on macOS while its output is unread.
    fn drain(pty: &mut Pty) -> thread::JoinHandle<()> {
        let mut reader = pty.take_reader().expect("the reader");
        thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while matches!(reader.read(&mut buf), Ok(n) if n > 0) {}
        })
    }

    fn status_of(script: &str) -> u32 {
        let mut pty = Pty::spawn("/bin/sh", &["-c", script], 80, 24).expect("the shell starts");
        let drained = drain(&mut pty);
        let status = pty.wait().expect("a status");
        assert_eq!(pty.try_wait().expect("asked again"), Some(status), "a second ask gives the same status");
        assert_eq!(pty.close().expect("closed"), status, "and so does the close");
        drained.join().expect("the reader thread");
        status
    }

    #[test]
    fn a_child_that_a_signal_ended_is_not_told_as_status_1() {
        assert_eq!(status_of("exit 0"), 0);
        assert_eq!(status_of("exit 1"), 1);
        assert_eq!(status_of("kill -HUP $$"), 129);
        assert_eq!(status_of("kill -KILL $$"), 137);
    }

    #[test]
    fn a_child_that_close_had_to_end_reports_the_hang_up() {
        let mut pty = Pty::spawn("/bin/sleep", &["30"], 80, 24).expect("sleep starts");
        let drained = drain(&mut pty);
        assert_eq!(pty.close().expect("closed"), 129);
        drained.join().expect("the reader thread");
    }

    #[test]
    fn a_program_whose_start_fails_after_the_fork_is_not_told_as_an_exit_of_its_own() {
        use std::os::unix::fs::PermissionsExt;

        // The library closes the pipe by which a failed `exec` is reported, so the start may look like a success and the
        // child then abort. A version of the library that reports the failure instead is as good.
        let dir = std::env::temp_dir().join(format!("holzwave-pty-exec-{}", std::process::id()));
        std::fs::create_dir(&dir).expect("a fresh directory");
        let path = dir.join("no-interpreter");
        std::fs::write(&path, "#!/nonexistent/holzwave-interpreter\n").expect("the script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("executable");
        if let Ok(mut pty) = Pty::spawn(&path.to_string_lossy(), &[], 80, 24) {
            let drained = drain(&mut pty);
            let status = pty.wait().expect("a status");
            assert!(status > 128, "told as an exit of its own: {status}");
            drained.join().expect("the reader thread");
        }
        std::fs::remove_dir_all(&dir).expect("removed");
    }
}
