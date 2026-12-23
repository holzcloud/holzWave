// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Tests for the persistence primitives: atomic writes, bounded reads, backups and the debounced saver.

mod common;

use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread::{self, ThreadId};
use std::time::{Duration, SystemTime};

use common::{scratch_dir, wait_until};
use holzwave_core::persist::{
    Debounced, backup_bad, bad_path, make_private_dir, read_error_words, read_limited, remove_temps, retry_on_sharing_violation, write_atomic, write_atomic_private,
};

/// Names of everything in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

/// Set the modification time of the file at `path` back by `by`.
fn age(path: &Path, by: Duration) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - by).unwrap();
}

// ---- the app's own folder -------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn the_apps_own_folder_is_made_for_its_owner_and_an_older_wider_one_is_tightened() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let dir = scratch_dir("private-dir");
    let new = dir.join("a").join("data");
    make_private_dir(&new).unwrap();
    assert_eq!(mode(&new), 0o700);
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
    make_private_dir(&new).unwrap();
    assert_eq!(mode(&new), 0o700);
    // A folder its owner made narrower stays as it is.
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o500)).unwrap();
    make_private_dir(&new).unwrap();
    assert_eq!(mode(&new), 0o500);
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- write_atomic ----------------------------------------------------------------------------------

#[test]
fn write_atomic_creates_parents_writes_and_leaves_no_temporary_file() {
    let dir = scratch_dir("atomic-create");
    let path = dir.join("a").join("b").join("layout.json");
    write_atomic(&path, b"{\"v\":1}").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"v\":1}");
    assert_eq!(names(path.parent().unwrap()), vec!["layout.json"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn write_atomic_replaces_an_existing_file_completely() {
    let dir = scratch_dir("atomic-replace");
    let path = dir.join("settings.json");
    write_atomic(&path, &vec![b'x'; 10_000]).unwrap();
    write_atomic(&path, b"short").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"short", "no tail of the longer old content");
    assert_eq!(names(&dir), vec!["settings.json"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn write_atomic_reports_failure_and_cleans_up_its_temporary_file() {
    let dir = scratch_dir("atomic-fail");
    // The target is a directory: the final rename cannot succeed.
    let target = dir.join("layout.json");
    std::fs::create_dir(&target).unwrap();
    assert!(write_atomic(&target, b"data").is_err());
    assert_eq!(names(&dir), vec!["layout.json"], "no .tmp left behind");

    // A parent that is a file: the directory cannot be created.
    let file = dir.join("plain");
    std::fs::write(&file, b"x").unwrap();
    assert!(write_atomic(&file.join("inner.json"), b"data").is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn write_atomic_replaces_a_stale_temporary_file() {
    let dir = scratch_dir("atomic-stale");
    let path = dir.join("layout.json");
    std::fs::write(dir.join("layout.json.41.3.hw-tmp"), b"half a write from a crash").unwrap();
    age(&dir.join("layout.json.41.3.hw-tmp"), Duration::from_secs(11 * 60));
    write_atomic(&path, b"fresh").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"fresh");
    assert_eq!(names(&dir), vec!["layout.json"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_write_never_removes_a_file_it_did_not_make_even_when_its_name_looks_temporary() {
    let dir = scratch_dir("atomic-foreign");
    let path = dir.join("dump");
    // A person's files beside one they save, old enough for any sweep: the plain and the numbered `.tmp` of other tools.
    let theirs = ["dump.tmp", "dump.2026.11.tmp", "dump.123.7.tmp"];
    for name in theirs {
        std::fs::write(dir.join(name), name).unwrap();
        age(&dir.join(name), Duration::from_secs(60 * 60));
    }
    write_atomic(&path, b"saved").unwrap();
    write_atomic_private(&path, b"saved again").unwrap();
    let mut expected = vec!["dump"];
    expected.extend(theirs);
    expected.sort_unstable();
    assert_eq!(names(&dir), expected);
    for name in theirs {
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), name);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn write_atomic_private_writes_the_content_and_leaves_no_temporary_file() {
    let dir = scratch_dir("atomic-private-content");
    let path = dir.join("a").join("chat.json");
    write_atomic_private(&path, b"{\"v\":1}").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"v\":1}");
    write_atomic_private(&path, b"short").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"short", "the new content replaces the old completely");
    assert_eq!(names(path.parent().unwrap()), vec!["chat.json"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn write_atomic_private_creates_a_file_only_the_owner_can_use() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch_dir("atomic-private-mode");
    let path = dir.join("chat.json");
    // The test sets no umask: the file must be private whatever the process allows.
    write_atomic_private(&path, b"secret").unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "mode was {mode:o}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn write_atomic_private_makes_a_world_readable_file_private_when_it_replaces_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch_dir("atomic-private-replace");
    let path = dir.join("chat.json");
    std::fs::write(&path, b"old").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    write_atomic_private(&path, b"new").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "mode was {mode:o}");
    assert_eq!(names(&dir), vec!["chat.json"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn write_atomic_private_reports_failure_and_cleans_up_its_temporary_file() {
    let dir = scratch_dir("atomic-private-fail");
    // The target is a directory: the final rename cannot succeed.
    let target = dir.join("chat.json");
    std::fs::create_dir(&target).unwrap();
    assert!(write_atomic_private(&target, b"data").is_err());
    assert_eq!(names(&dir), vec!["chat.json"], "no .tmp left behind");
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- two writers of one file, and what a crash leaves behind ---------------------------------------

#[test]
fn many_writers_of_one_file_each_write_a_whole_version() {
    const WRITERS: usize = 16;
    const ROUNDS: usize = 200;
    let dir = scratch_dir("atomic-writers");
    let path = dir.join("pane_blocks.json");
    // A few KiB each, and every document differs from every other one in length and content.
    let document = |writer: usize, round: usize| {
        let fill = format!("{writer}-{round};").repeat(400 + writer * 10);
        format!("{{\"writer\":{writer},\"round\":{round},\"fill\":\"{fill}\"}}")
    };
    let start = Barrier::new(WRITERS);
    let failures: Vec<String> = thread::scope(|scope| {
        let writers: Vec<_> = (0..WRITERS)
            .map(|writer| {
                let (path, start, document) = (&path, &start, &document);
                scope.spawn(move || {
                    start.wait();
                    (0..ROUNDS)
                        .filter_map(|round| {
                            let result = write_atomic(path, document(writer, round).as_bytes());
                            result.err().map(|e| format!("writer {writer} round {round}: {e}"))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        writers.into_iter().flat_map(|w| w.join().unwrap()).collect()
    });
    assert!(failures.is_empty(), "{} writes failed, the first: {}", failures.len(), failures[0]);

    let last = std::fs::read_to_string(&path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&last).expect("the file is one whole document");
    let number = |key: &str| usize::try_from(parsed[key].as_u64().unwrap()).unwrap();
    assert_eq!(last, document(number("writer"), number("round")), "the file is exactly one of the documents");
    assert_eq!(names(&dir), vec!["pane_blocks.json"], "no temporary file is left");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_old_temporary_file_of_the_target_is_removed_and_a_fresh_one_is_left_alone() {
    let dir = scratch_dir("atomic-sweep");
    let path = dir.join("layout.json");
    let old = ["layout.json.123.7.hw-tmp"];
    // Old as well, but not temporary files of this target: a name of holzWave's shape for another target, malformed
    // numbers, and `.tmp` names, which other programs (and a person) use too.
    let other = [
        "layout.json.123.hw-tmp",
        "layout.json.a.7.hw-tmp",
        "layout.json.123..hw-tmp",
        "layout.json.1.2.3.hw-tmp",
        "layout.json.123.7.tmp",
        "layout.json.tmp",
        "layout.json.bad",
        "session.json.123.7.hw-tmp",
        "session.json.tmp",
    ];
    for name in old.iter().chain(&other) {
        std::fs::write(dir.join(name), b"left behind").unwrap();
        age(&dir.join(name), Duration::from_secs(11 * 60));
    }
    // Another writer's file that is being written right now, and one that is not quite old enough.
    std::fs::write(dir.join("layout.json.123.8.hw-tmp"), b"in flight").unwrap();
    std::fs::write(dir.join("layout.json.123.9.hw-tmp"), b"nine minutes").unwrap();
    age(&dir.join("layout.json.123.9.hw-tmp"), Duration::from_secs(9 * 60));

    write_atomic(&path, b"fresh").unwrap();

    let mut expected: Vec<&str> = other.to_vec();
    expected.extend(["layout.json", "layout.json.123.8.hw-tmp", "layout.json.123.9.hw-tmp"]);
    expected.sort_unstable();
    assert_eq!(names(&dir), expected);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn deleting_a_file_of_the_app_for_good_removes_its_temporaries_of_any_age_and_the_single_name_of_older_versions() {
    let dir = scratch_dir("atomic-remove-temps");
    let path = dir.join("chat.json");
    // A write in flight would not be there (the caller makes sure); a fresh name is removed like an old one.
    let ours = ["chat.json.7.1.hw-tmp", "chat.json.tmp"];
    let kept = ["chat.json.7.1.tmp", "other.json.7.1.hw-tmp", "other.json.tmp"];
    for name in ours.iter().chain(&kept) {
        std::fs::write(dir.join(name), b"left behind").unwrap();
    }
    assert!(remove_temps(&path).unwrap());
    assert_eq!(names(&dir), kept);
    assert!(!remove_temps(&path).unwrap(), "nothing left to remove");
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_link_named_like_a_temporary_file_is_neither_followed_nor_removed() {
    let dir = scratch_dir("atomic-link");
    let path = dir.join("layout.json");
    let target = dir.join("elsewhere");
    std::fs::write(&target, b"untouched").unwrap();
    // The target is old; the link itself is what the sweep has to look at.
    age(&target, Duration::from_secs(11 * 60));
    std::os::unix::fs::symlink(&target, dir.join("layout.json.1.1.hw-tmp")).unwrap();

    write_atomic(&path, b"fresh").unwrap();

    assert_eq!(std::fs::read(&path).unwrap(), b"fresh");
    assert_eq!(std::fs::read(&target).unwrap(), b"untouched");
    assert_eq!(names(&dir), vec!["elsewhere", "layout.json", "layout.json.1.1.hw-tmp"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn write_atomic_still_writes_a_file_with_a_very_long_name() {
    let dir = scratch_dir("atomic-long");
    // 245 bytes: a name a person may give a file, close to the 255 that file systems allow.
    let name = format!("{}.md", "n".repeat(242));
    write_atomic(&dir.join(&name), b"text").unwrap();
    assert_eq!(std::fs::read(dir.join(&name)).unwrap(), b"text");
    assert_eq!(names(&dir), vec![name]);
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- the rename retry (a sharing violation on Windows) ---------------------------------------------

/// Run the helper with `failures` failing attempts first (then success) and report the result with the number of
/// attempts made and the pauses taken between them.
fn run_retry(retries: u32, failures: u32, kind: ErrorKind) -> (io::Result<&'static str>, u32, Vec<Duration>) {
    let mut attempts = 0;
    let mut pauses = Vec::new();
    let result = retry_on_sharing_violation(
        retries,
        |pause| pauses.push(pause),
        || {
            attempts += 1;
            if attempts <= failures { Err(io::Error::from(kind)) } else { Ok("renamed") }
        },
    );
    (result, attempts, pauses)
}

#[test]
fn a_sharing_violation_is_retried_a_bounded_number_of_times() {
    // Two failures, then success: Ok after three attempts, with a pause before each retry.
    let (result, attempts, pauses) = run_retry(3, 2, ErrorKind::PermissionDenied);
    assert_eq!(result.unwrap(), "renamed");
    assert_eq!((attempts, pauses.len()), (3, 2));

    // More failures than retries: the error, after exactly retries plus one attempts.
    let (result, attempts, pauses) = run_retry(3, 10, ErrorKind::PermissionDenied);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
    assert_eq!((attempts, pauses.len()), (4, 3));

    // As many failures as retries still succeeds on the last attempt.
    let (result, attempts, _) = run_retry(3, 3, ErrorKind::PermissionDenied);
    assert!(result.is_ok());
    assert_eq!(attempts, 4);
}

#[test]
fn another_error_is_not_retried() {
    for kind in [ErrorKind::NotFound, ErrorKind::AlreadyExists, ErrorKind::InvalidInput, ErrorKind::Other] {
        let (result, attempts, pauses) = run_retry(3, 10, kind);
        assert_eq!(result.unwrap_err().kind(), kind);
        assert_eq!((attempts, pauses.len()), (1, 0), "{kind:?}");
    }
}

#[test]
fn zero_retries_is_one_attempt() {
    let (result, attempts, pauses) = run_retry(0, 5, ErrorKind::PermissionDenied);
    assert!(result.is_err());
    assert_eq!((attempts, pauses.len()), (1, 0));
    let (result, attempts, _) = run_retry(0, 0, ErrorKind::PermissionDenied);
    assert!(result.is_ok());
    assert_eq!(attempts, 1);
}

#[test]
fn the_pause_between_attempts_is_short_and_never_longer_than_50_ms() {
    let (_, _, pauses) = run_retry(8, 100, ErrorKind::PermissionDenied);
    assert_eq!(pauses.len(), 8);
    for pause in &pauses {
        assert!(*pause >= Duration::from_millis(10) && *pause <= Duration::from_millis(50), "{pause:?}");
    }
}

// ---- read_limited ----------------------------------------------------------------------------------

#[test]
fn read_limited_distinguishes_missing_within_limit_and_too_large() {
    let dir = scratch_dir("read-limited");
    let path = dir.join("layout.json");
    assert_eq!(read_limited(&path, 16).unwrap(), None, "missing file");

    std::fs::write(&path, b"0123456789abcdef").unwrap();
    assert_eq!(read_limited(&path, 16).unwrap().as_deref(), Some(&b"0123456789abcdef"[..]), "exactly at the limit");

    std::fs::write(&path, b"0123456789abcdefX").unwrap();
    let err = read_limited(&path, 16).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn read_limited_does_not_read_a_file_that_is_over_the_limit() {
    let dir = scratch_dir("read-huge");
    let path = dir.join("huge.json");
    // A sparse file of 1 TiB: reading it into memory would fail or take forever; the length check must not.
    let f = std::fs::File::create(&path).unwrap();
    f.set_len(1 << 40).unwrap();
    drop(f);
    let err = read_limited(&path, 1 << 20).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn read_limited_refuses_what_is_not_a_regular_file() {
    let dir = scratch_dir("read-dir");
    assert!(read_limited(&dir, 1024).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn read_error_words_name_the_file_and_not_the_folder() {
    let dir = scratch_dir("read-words");
    let folder = dir.display().to_string();
    let path = dir.join("layout.json");
    std::fs::write(&path, b"0123456789abcdefX").unwrap();
    let large = read_limited(&path, 16).unwrap_err();
    assert!(large.to_string().contains(&folder), "read_limited itself names the path");
    assert_eq!(read_error_words("layout.json", 16, &large), "layout.json is larger than the limit of 16 bytes");
    let not_file = read_limited(&dir, 16).unwrap_err();
    assert_eq!(read_error_words("layout.json", 16, &not_file), "layout.json is not a regular file");
    let other = io::Error::from(ErrorKind::PermissionDenied);
    let words = read_error_words("layout.json", 16, &other);
    assert!(words.starts_with("cannot read layout.json: "), "{words}");
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- backup_bad ------------------------------------------------------------------------------------

#[test]
fn backup_bad_copies_next_to_the_file_and_overwrites_an_older_backup() {
    let dir = scratch_dir("backup");
    let path = dir.join("layout.json");
    std::fs::write(&path, b"first damage").unwrap();
    let bad = backup_bad(&path).unwrap();
    assert_eq!(bad, dir.join("layout.json.bad"));
    assert_eq!(bad, bad_path(&path));
    assert_eq!(std::fs::read(&bad).unwrap(), b"first damage");

    std::fs::write(&path, b"second").unwrap();
    backup_bad(&path).unwrap();
    assert_eq!(std::fs::read(&bad).unwrap(), b"second", "the older backup is replaced");
    assert_eq!(std::fs::read(&path).unwrap(), b"second", "the original stays");
    assert!(backup_bad(&dir.join("missing.json")).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- Debounced -------------------------------------------------------------------------------------

fn counter() -> (Arc<AtomicUsize>, impl FnMut() + Send + 'static) {
    let n = Arc::new(AtomicUsize::new(0));
    let n2 = Arc::clone(&n);
    (n, move || {
        n2.fetch_add(1, Ordering::SeqCst);
    })
}

#[test]
fn a_thousand_touches_run_the_job_at_most_twice() {
    let (n, job) = counter();
    let d = Debounced::new(Duration::from_millis(40), job);
    for _ in 0..1000 {
        d.touch();
    }
    assert!(wait_until(Duration::from_secs(3), || n.load(Ordering::SeqCst) >= 1), "the job ran");
    thread::sleep(Duration::from_millis(200));
    let runs = n.load(Ordering::SeqCst);
    assert!((1..=2).contains(&runs), "ran {runs} times");
}

#[test]
fn nothing_runs_without_a_touch() {
    let (n, job) = counter();
    let d = Debounced::new(Duration::from_millis(10), job);
    thread::sleep(Duration::from_millis(100));
    d.flush();
    assert_eq!(n.load(Ordering::SeqCst), 0);
}

#[test]
fn flush_runs_a_pending_job_once_on_the_calling_thread() {
    let ran: Arc<Mutex<Vec<ThreadId>>> = Arc::default();
    let ran2 = Arc::clone(&ran);
    let d = Debounced::new(Duration::from_secs(30), move || ran2.lock().unwrap().push(thread::current().id()));
    d.touch();
    d.touch();
    d.flush();
    assert_eq!(*ran.lock().unwrap(), vec![thread::current().id()], "once, here");
    d.flush();
    assert_eq!(ran.lock().unwrap().len(), 1, "a second flush finds nothing pending");
}

#[test]
fn a_flushed_job_is_not_run_again_by_the_timer() {
    let (n, job) = counter();
    let d = Debounced::new(Duration::from_millis(50), job);
    d.touch();
    d.flush();
    thread::sleep(Duration::from_millis(250));
    assert_eq!(n.load(Ordering::SeqCst), 1);
}

#[test]
fn dropping_the_saver_flushes_a_pending_job() {
    let (n, job) = counter();
    let d = Debounced::new(Duration::from_secs(30), job);
    d.touch();
    drop(d);
    assert_eq!(n.load(Ordering::SeqCst), 1);

    let (n, job) = counter();
    let d = Debounced::new(Duration::from_secs(30), job);
    drop(d);
    assert_eq!(n.load(Ordering::SeqCst), 0, "nothing pending, nothing run");
}

#[test]
fn continuous_touching_still_persists_every_delay() {
    let (n, job) = counter();
    let d = Debounced::new(Duration::from_millis(40), job);
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_millis(400) {
        d.touch();
        thread::sleep(Duration::from_millis(1));
    }
    let runs = n.load(Ordering::SeqCst);
    assert!(runs >= 3, "a drag that never pauses must not starve the saver, got {runs} runs in 400 ms");
}

#[test]
fn the_job_never_runs_concurrently_with_a_flush() {
    let running = Arc::new(AtomicUsize::new(0));
    let overlap = Arc::new(AtomicUsize::new(0));
    let runs = Arc::new(AtomicUsize::new(0));
    let (r, o, n) = (Arc::clone(&running), Arc::clone(&overlap), Arc::clone(&runs));
    let d = Arc::new(Debounced::new(Duration::from_millis(5), move || {
        if r.fetch_add(1, Ordering::SeqCst) != 0 {
            o.fetch_add(1, Ordering::SeqCst);
        }
        thread::sleep(Duration::from_millis(15));
        r.fetch_sub(1, Ordering::SeqCst);
        n.fetch_add(1, Ordering::SeqCst);
    }));
    let flusher = {
        let d = Arc::clone(&d);
        thread::spawn(move || {
            for _ in 0..40 {
                d.touch();
                d.flush();
                thread::sleep(Duration::from_millis(2));
            }
        })
    };
    for _ in 0..40 {
        d.touch();
        thread::sleep(Duration::from_millis(3));
    }
    flusher.join().unwrap();
    d.flush();
    assert_eq!(overlap.load(Ordering::SeqCst), 0, "two runs overlapped");
    assert!(runs.load(Ordering::SeqCst) >= 2);
}

#[cfg(unix)]
#[test]
fn backup_bad_replaces_what_is_at_the_name_of_the_copy_and_never_writes_through_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch_dir("bad-planted");
    let path = dir.join("settings.json");
    std::fs::write(&path, b"damaged").unwrap();
    let other = dir.join("elsewhere");
    std::fs::write(&other, b"untouched").unwrap();
    std::os::unix::fs::symlink(&other, bad_path(&path)).unwrap();
    let bad = backup_bad(&path).unwrap();
    assert_eq!(std::fs::read(&other).unwrap(), b"untouched");
    assert!(std::fs::symlink_metadata(&bad).unwrap().is_file(), "the link is replaced by the copy");
    assert_eq!(std::fs::read(&bad).unwrap(), b"damaged");
    assert_eq!(std::fs::metadata(&bad).unwrap().permissions().mode() & 0o777, 0o600);

    // A pipe at the name of the copy: opening it for writing would wait for a reader for ever.
    std::fs::remove_file(&bad).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(&bad).status().unwrap().success());
    let (tx, rx) = std::sync::mpsc::channel();
    let (from, at) = (path.clone(), bad.clone());
    thread::spawn(move || tx.send(backup_bad(&from).map(|_| std::fs::read(at).unwrap())));
    let copied = rx.recv_timeout(Duration::from_secs(10)).expect("the copy does not wait on the pipe");
    assert_eq!(copied.unwrap(), b"damaged");

    // What is no regular file is not opened, and nothing is written for it.
    assert!(backup_bad(&dir).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- a pipe where a data file is expected ----------------------------------------------------------

/// Opening a pipe waits for the other end. Every loader of the data files looks at the type first, so a pipe in the
/// place of a file holds up no start and no reload.
#[cfg(unix)]
#[test]
fn a_pipe_where_a_data_file_is_expected_holds_up_no_load() {
    use holzwave_core::history::History;
    use holzwave_core::session::{SESSION_FILE, Session};
    use holzwave_core::settings::{SETTINGS_FILE, Settings};
    use holzwave_core::theme::ThemeRegistry;
    use holzwave_core::widgets;

    let dir = scratch_dir("pipes");
    std::fs::create_dir(dir.join("themes")).unwrap();
    std::fs::create_dir(dir.join(widgets::DIR)).unwrap();
    let pipes = [SETTINGS_FILE, SESSION_FILE, "layout.json", widgets::NOTES_FILE, "themes/x.json", "widgets/x.json", "history.db"];
    for name in pipes {
        assert!(std::process::Command::new("mkfifo").arg(dir.join(name)).status().unwrap().success());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let at = dir.clone();
    thread::spawn(move || {
        assert!(read_limited(&at.join("layout.json"), 1024).is_err());
        let _ = Settings::load(&at);
        let _ = Session::load(&at);
        assert_eq!(ThemeRegistry::load(&at).1.len(), 1);
        assert_eq!(widgets::load(&at).1.len(), 1);
        assert!(widgets::load_notes(&at).is_empty());
        assert!(History::open(&at.join("history.db")).is_err());
        tx.send(()).unwrap();
    });
    rx.recv_timeout(Duration::from_secs(20)).expect("no load waits on a pipe");
    // None of them was taken away.
    for name in pipes {
        assert!(std::fs::symlink_metadata(dir.join(name)).is_ok(), "{name}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
