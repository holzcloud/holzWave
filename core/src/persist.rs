// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Persistence primitives: atomic file writes, bounded reads, and the debounced saver that every on-disk document
//! (settings, session, layout, themes) goes through.
//!
//! std only. The three functions work on paths; [`Debounced`] decouples "something changed" (cheap, called from
//! a pointer move) from "write it to disk" (a serialise and an fsync).

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::platform::{Os, rename_retries};

/// `path` with `suffix` appended to its file name: `layout.json` and `.bad` give `layout.json.bad`.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(OsString::from).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

/// The path of the copy kept next to `path` when its content could not be used: `layout.json` becomes
/// `layout.json.bad`.
pub fn bad_path(path: &Path) -> PathBuf {
    sibling(path, ".bad")
}

/// How old a temporary file must be before a later write of the same target removes it. No write takes this long,
/// so such a file is what a crash or a power loss left behind.
const TEMP_MAX_AGE: Duration = Duration::from_secs(10 * 60);

/// How many names a write tries for its temporary file before it gives up.
const TEMP_TRIES: u32 = 8;

/// The longest part of a target's name that goes into the name of its temporary file, in bytes. The process id, the
/// number and [`TEMP_SUFFIX`] are added to it, and file systems stop at 255.
const TEMP_STEM_MAX: usize = 200;

/// The end of the name of every temporary file a write makes. Its own word and not `.tmp`, which other programs and people
/// use too: a write also saves files in a person's folders (the editor), and the sweep of its leftovers must never take a
/// file holzWave did not make.
const TEMP_SUFFIX: &str = ".hw-tmp";

/// Numbers the temporary files of this process.
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// The start of the temporary names of the target called `name`: the name itself, cut when it is very long.
fn temp_stem(name: &OsStr) -> OsString {
    match name.to_str() {
        Some(text) if text.len() > TEMP_STEM_MAX => {
            let end = (0..=TEMP_STEM_MAX).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
            OsString::from(&text[..end])
        }
        _ => name.to_owned(),
    }
}

/// The temporary file number `number` of this process for `path`: `<file name>.<process id>.<number>.hw-tmp`.
fn temp_path(path: &Path, number: u64) -> PathBuf {
    let mut name = temp_stem(path.file_name().unwrap_or_default());
    name.push(format!(".{}.{number}{TEMP_SUFFIX}", std::process::id()));
    path.with_file_name(name)
}

/// Whether `entry` is the name of a temporary file a write of the target called `name` makes:
/// `<name>.<digits>.<digits>.hw-tmp`.
fn is_temp_of(entry: &OsStr, name: &OsStr) -> bool {
    let stem = temp_stem(name);
    let Some(numbers) = entry
        .as_encoded_bytes()
        .strip_prefix(stem.as_encoded_bytes())
        .and_then(|rest| rest.strip_prefix(b"."))
        .and_then(|rest| rest.strip_suffix(TEMP_SUFFIX.as_bytes()))
    else {
        return false;
    };
    let digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    let mut parts = numbers.split(|&byte| byte == b'.');
    matches!((parts.next(), parts.next(), parts.next()), (Some(pid), Some(number), None) if digits(pid) && digits(number))
}

/// Whether `entry` is `<name>.tmp`, the single temporary name that versions up to `0.0.1-beta3` wrote. Another program
/// or a person may use that name as well, so only [`remove_temps`] takes it, for a file of the app's own folders.
fn is_old_temp_of(entry: &OsStr, name: &OsStr) -> bool {
    entry.as_encoded_bytes().strip_prefix(name.as_encoded_bytes()) == Some(b".tmp".as_slice())
}

/// Remove temporary files of `path` and say whether one was removed. With an `age`, only regular files of a write's own
/// name that were last written longer ago than that; without one, everything of such a name or of the old single name
/// that is not a directory. A link is never followed. One entry that cannot be removed does not keep the others; its
/// error is returned at the end.
fn remove_temps_older_than(path: &Path, age: Option<Duration>) -> io::Result<bool> {
    let Some(name) = path.file_name() else { return Ok(false) };
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let mut removed = false;
    let mut failed = None;
    for entry in entries {
        let outcome = entry.and_then(|entry| {
            let entry_name = entry.file_name();
            if !(is_temp_of(&entry_name, name) || (age.is_none() && is_old_temp_of(&entry_name, name))) {
                return Ok(false);
            }
            // The entry's own metadata: for a link it describes the link, not what it points to.
            let meta = entry.metadata()?;
            let goes = match age {
                Some(age) => meta.is_file() && meta.modified()?.elapsed().is_ok_and(|since| since > age),
                None => !meta.is_dir(),
            };
            if goes {
                fs::remove_file(entry.path())?;
            }
            Ok(goes)
        });
        match outcome {
            Ok(gone) => removed |= gone,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => failed = Some(e),
        }
    }
    failed.map_or(Ok(removed), Err)
}

/// Remove every temporary file that writes of `path` left behind, whatever its age, and say whether one was there. That
/// includes the single `<name>.tmp` of versions up to `0.0.1-beta3`.
///
/// For deleting a file of the app's own folders for good: no later write of it will come to sweep them away. Never for a
/// file in a person's folder, where `<name>.tmp` may be theirs. The caller makes sure that nothing is writing `path` at
/// this moment.
pub fn remove_temps(path: &Path) -> io::Result<bool> {
    remove_temps_older_than(path, None)
}

/// Create the temporary file of one write, owner-only when `private`. `create_new` refuses whatever is already at a
/// name (a planted link would otherwise redirect the write); the next number is tried then, and nothing there is
/// removed or opened.
fn create_temp(path: &Path, private: bool, mut number: impl FnMut() -> u64) -> io::Result<(PathBuf, File)> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut tries = 1;
    loop {
        let tmp = temp_path(path, number());
        match options.open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < TEMP_TRIES => tries += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Write `bytes` to `path` so that a crash or power loss leaves either the old or the new content, never a
/// truncated file: the bytes go to a temporary file next to it, are flushed to disk (`sync_all`), and only then
/// renamed over the target.
///
/// Every write has a temporary file of its own (`<path>.<process id>.<number>.hw-tmp`), so two writers of one file, two
/// threads or two processes, do not collide: the file ends up as the whole content of one of them. A crash can leave
/// such a file behind; a later write of the same target removes it once it is 10 minutes old. No file of another name is
/// ever removed, so a write into a person's folder leaves their own files alone, whatever they are called.
///
/// Missing parent directories are created. On failure nothing is left behind and the error is returned; the
/// caller decides whether to log it, nobody may ignore it silently.
///
/// On Windows a rename over a file that an antivirus scanner or an indexer has open fails for a moment with a
/// sharing violation: the rename is retried a few times for that error and no other ([`rename_retries`]).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, false)
}

/// [`write_atomic`] for a file only its owner may use.
///
/// It has the same guarantees: the old or the new content, never a truncated file, parents created, nothing left
/// behind on failure, the rename retried on a Windows sharing violation.
///
/// On Unix the temporary file is created owner-only (mode 0600, and the umask can only make it narrower), so the
/// bytes are never in a file with a wider mode, not even for a moment. The rename keeps the mode of the new file, so
/// an older, wider file is replaced by a private one. On Windows a new file inherits the access list of its folder,
/// which for the per-user data folder is limited to the user; no mode is claimed there.
pub fn write_atomic_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, true)
}

/// The body of [`write_atomic`] and [`write_atomic_private`]; `private` only changes the mode of the new file.
fn write_atomic_with(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    write_new(path, private, |file| file.write_all(bytes))
}

/// Fill a temporary file next to `path` with `fill`, flush it and rename it over `path`.
fn write_new(path: &Path, private: bool, fill: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    // Best effort: a leftover that cannot be removed does not stop this write.
    let _ = remove_temps_older_than(path, Some(TEMP_MAX_AGE));
    let (tmp, mut file) = create_temp(path, private, || TEMP_SEQ.fetch_add(1, Ordering::Relaxed))?;
    let written = fill(&mut file).and_then(|()| file.sync_all());
    // Closed before the rename.
    drop(file);
    let result = written.and_then(|()| {
        retry_on_sharing_violation(rename_retries(Os::current()), std::thread::sleep, || fs::rename(&tmp, path))
    });
    match &result {
        Ok(()) => {
            // Best effort: make the rename itself durable. Not every platform can open a directory.
            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty())
                && let Ok(dir) = File::open(dir)
            {
                let _ = dir.sync_all();
            }
        }
        Err(_) => {
            let _ = fs::remove_file(&tmp);
        }
    }
    result
}

/// Whether `error` is what a rename gets while another process has one of the files open: `PermissionDenied`, or
/// on Windows the raw `ERROR_SHARING_VIOLATION` (32), whichever way std reports it.
fn is_sharing_violation(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied || (cfg!(windows) && error.raw_os_error() == Some(32))
}

/// Run `attempt`, and run it again after a short pause (10 ms, growing by 10 ms to at most 50 ms) while it fails
/// with a sharing violation, at most `retries` more times. Any other error, and the last sharing violation, is
/// returned as it is. `pause` is the sleep, passed in so that the count and the pauses are tested without a file
/// system or a clock.
pub fn retry_on_sharing_violation<T>(
    retries: u32,
    mut pause: impl FnMut(Duration),
    mut attempt: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let mut retried = 0;
    loop {
        match attempt() {
            Err(error) if retried < retries && is_sharing_violation(&error) => {
                retried += 1;
                pause(Duration::from_millis(u64::from(retried.min(5)) * 10));
            }
            other => return other,
        }
    }
}

/// Make the app's own data folder, and close it to everyone but its owner: on Unix it is created with mode 0700, and
/// group and other rights of one that is there already are taken away. Its files then need no mode of their own to be
/// out of reach of the other users of the computer. On Windows a folder of the per-user profile is the user's already.
///
/// Never for a folder of the person's: only for one the app makes for itself.
pub fn make_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        let mode = fs::metadata(dir)?.permissions().mode() & 0o7777;
        if mode & 0o077 != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(mode & !0o077))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    fs::create_dir_all(dir)
}

/// Read a file of at most `max_bytes`.
///
/// `Ok(None)` when it does not exist. A file that is larger than the limit is an `InvalidData` error and is
/// not read at all: the length is checked first, and the read itself is bounded again in case the file grows.
/// Anything that is not a regular file (a directory, a pipe that would block) is an `InvalidInput` error.
pub fn read_limited(path: &Path, max_bytes: u64) -> io::Result<Option<Vec<u8>>> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is not a regular file", path.display())));
    }
    let too_large = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is larger than the limit of {max_bytes} bytes", path.display()),
        )
    };
    if meta.len() > max_bytes {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    File::open(path)?.take(max_bytes.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(too_large());
    }
    Ok(Some(bytes))
}

/// A read error of [`read_limited`] in words that name the file by `name` and not by its path: the errors of
/// `read_limited` carry the full path, and the folder of a settings file holds the person's home directory, which a log
/// line must not. `max_bytes` is the limit the read was given. Errors of the system carry no path and are kept as they are.
pub fn read_error_words(name: &str, max_bytes: u64, e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::InvalidData => format!("{name} is larger than the limit of {max_bytes} bytes"),
        io::ErrorKind::InvalidInput => format!("{name} is not a regular file"),
        _ => format!("cannot read {name}: {e}"),
    }
}

/// Copy `path` to its `.bad` sibling ([`bad_path`]), replacing an older copy. Returns the path of the copy.
///
/// Called before a damaged file can be overwritten by the next save, so the user keeps what they had. The copy is
/// written like [`write_atomic_private`] writes: owner only, and whatever is at its name (a link, a pipe, an older copy)
/// is replaced and never written through. Only a regular file is copied.
pub fn backup_bad(path: &Path) -> io::Result<PathBuf> {
    // Checked before it is opened: opening a pipe would wait.
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    let bad = bad_path(path);
    write_new(&bad, true, |file| io::copy(&mut File::open(path)?, file).map(drop))?;
    Ok(bad)
}

/// Before a document is written anew: a file that is there and cannot be read (another account's after an elevated run,
/// a mode or a lock that keeps it closed) is moved to its `.bad` name, so that the write does not destroy what nobody
/// saw. An error means it could not be kept, and then nothing must be written.
pub fn keep_unreadable(path: &Path) -> io::Result<()> {
    // Only a regular file holds something, and opening anything else could wait.
    if !fs::metadata(path).is_ok_and(|m| m.is_file()) || File::open(path).is_ok() {
        return Ok(());
    }
    fs::rename(path, bad_path(path))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

type Job = Box<dyn FnMut() + Send>;

/// A job that panics is logged and does not take the saver down with it.
fn run(job: &mut Job) {
    if catch_unwind(AssertUnwindSafe(job)).is_err() {
        eprintln!("holzwave: a save job panicked");
    }
}

struct State {
    /// When the pending run is due; `None` when nothing is pending.
    due: Option<Instant>,
    shutdown: bool,
}

struct Shared {
    delay: Duration,
    state: Mutex<State>,
    wake: Condvar,
    /// Held for the whole run of the job, by the worker and by `flush` alike, so they never overlap.
    /// Lock order is always `job` before `state`.
    job: Mutex<Job>,
}

/// Runs a save job on its own thread, at most once per `delay`, however often it is asked for.
///
/// `touch` is cheap and may be called from anywhere, any number of times. The first `touch` while nothing is
/// pending schedules one run `delay` later; touches before it fires add nothing. The deadline is not pushed
/// back by later touches, so a drag that never pauses still writes every `delay`.
///
/// `flush` (and dropping the value) runs a pending job right away on the calling thread, after waiting for a
/// run that is already in progress, so that a flush on exit returns only when everything is on disk.
pub struct Debounced {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Debounced {
    pub fn new(delay: Duration, job: impl FnMut() + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            delay,
            state: Mutex::new(State { due: None, shutdown: false }),
            wake: Condvar::new(),
            job: Mutex::new(Box::new(job)),
        });
        let for_worker = Arc::clone(&shared);
        let worker = std::thread::Builder::new()
            .name("holzwave-saver".into())
            .spawn(move || worker(&for_worker))
            .map_err(|e| eprintln!("holzwave: cannot start the saver thread: {e}"))
            .ok();
        Debounced { shared, worker }
    }

    /// Ask for the job to run. Cheap; coalesces with every touch that is already pending.
    pub fn touch(&self) {
        let mut state = lock(&self.shared.state);
        if state.due.is_none() {
            state.due = Some(Instant::now() + self.shared.delay);
            self.shared.wake.notify_one();
        }
    }

    /// Run a pending job now, on this thread. Returns after any run in progress has finished; does nothing
    /// when nothing is pending.
    pub fn flush(&self) {
        let mut job = lock(&self.shared.job);
        let pending = lock(&self.shared.state).due.take().is_some();
        if pending {
            run(&mut job);
        }
    }
}

impl Drop for Debounced {
    fn drop(&mut self) {
        self.flush();
        lock(&self.shared.state).shutdown = true;
        self.shared.wake.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn worker(shared: &Shared) {
    loop {
        {
            let mut state = lock(&shared.state);
            loop {
                if state.shutdown {
                    return;
                }
                match state.due {
                    None => state = shared.wake.wait(state).unwrap_or_else(PoisonError::into_inner),
                    Some(at) => {
                        let now = Instant::now();
                        if now >= at {
                            break;
                        }
                        state = shared.wake.wait_timeout(state, at - now).unwrap_or_else(PoisonError::into_inner).0;
                    }
                }
            }
        }
        // Take the job lock before the pending flag: a `flush` that arrives now waits for this run instead of
        // finding the flag already cleared and returning before the write has happened.
        let mut job = lock(&shared.job);
        let due = {
            let mut state = lock(&shared.state);
            if state.shutdown {
                return;
            }
            match state.due {
                Some(at) if Instant::now() >= at => {
                    state.due = None;
                    true
                }
                _ => false,
            }
        };
        if due {
            run(&mut job);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A link planted at the very name a write is about to use is not followed and not removed.
    #[test]
    fn a_link_planted_at_the_next_temporary_name_is_not_followed() {
        let dir = std::env::temp_dir().join(format!("holzwave-persist-planted-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layout.json");
        let target = dir.join("elsewhere");
        fs::write(&target, b"untouched").unwrap();
        std::os::unix::fs::symlink(&target, temp_path(&path, 7)).unwrap();

        // The write takes the next name.
        let mut next = 7..;
        let (tmp, file) = create_temp(&path, true, || next.next().unwrap()).unwrap();
        drop(file);
        assert_eq!(tmp, temp_path(&path, 8));
        assert_eq!(fs::read(&target).unwrap(), b"untouched");

        // With every name it may try taken, it fails and leaves all of them as they are.
        for number in 9..7 + u64::from(TEMP_TRIES) {
            std::os::unix::fs::symlink(&target, temp_path(&path, number)).unwrap();
        }
        let mut next = 7..;
        let error = create_temp(&path, true, || next.next().unwrap()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(next.next(), Some(7 + u64::from(TEMP_TRIES)), "one try per name, no more");
        assert!(fs::symlink_metadata(temp_path(&path, 7)).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        fs::remove_dir_all(&dir).unwrap();
    }
}
