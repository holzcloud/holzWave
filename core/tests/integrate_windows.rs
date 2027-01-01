// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The Windows rules of the native integrations, run against the real Windows: real files in a scratch directory, the
//! real detector with the facts of this machine's environment, the real runner with batch-file fakes, the real overlay
//! writer and a real ConPTY pane. This is the checklist of the owner's Windows run; the same rules are also proven on
//! any host with injected facts (`integrate_detect`, `integrate_argv`, `integrate_kube`), but only a Windows machine can
//! show that the real batch interpreter, the real `PATHEXT`, the real path rules and the real pseudo console agree.
//!
//! The owner runs it on Windows with
//!
//! ```text
//! cargo test -p holzwave-core --test integrate_windows -- --nocapture
//! ```
//!
//! and notes how many of the tests passed, the Windows build and, for a failure, the line the test printed. On macOS and Linux the file is empty (`running 0 tests`);
//! `sh scripts/cross-check.sh core` compiles it for `x86_64-pc-windows-gnu`, which is the only proof that can be had
//! without Windows. That compile shows that the file builds, not that any test passes.
//!
//! | Test | What a pass means |
//! |---|---|
//! | `a_cmd_in_a_path_directory_is_found_through_pathext_and_marked_batch` | a `.cmd` file in a `PATH` directory is the tool, marked batch; `az.cmd` stands for its Python |
//! | `gam_exe_in_a_fixed_directory_is_found` | the `%LOCALAPPDATA%\GAM7` entry of the fixed list is searched |
//! | `the_python_behind_an_az_cmd_is_started_without_the_command_interpreter` | the program beside the batch file runs, and every argument arrives as it was |
//! | `the_fake_python_records_its_arguments` | nothing by itself: the test above starts this one as its fake Python |
//! | `an_az_cmd_without_its_python_is_unusable` | an incomplete install is refused and never run through `cmd.exe` |
//! | `a_file_that_users_may_modify_is_refused_until_the_entry_is_gone` | the real access list of the file is read, at every look |
//! | `a_folder_that_users_may_modify_is_refused_until_the_entry_is_gone` | the same for the folder of the file |
//! | `the_programs_of_windows_itself_are_fine` | the default owners and access lists of Windows are no false alarm |
//! | `the_installed_azure_cli_is_found_and_says_its_version` | a real install works through its Python; without one the test prints that it was skipped |
//! | `a_batch_file_runs_with_safe_arguments_and_refuses_unsafe_ones_before_a_process` | the batch charset holds with the real command interpreter |
//! | `an_exec_launch_runs_in_a_conpty_pane_and_is_held_after_a_failure` | a failing tool stays on screen until Enter, under ConPTY |
//! | `the_overlay_kubeconfig_value_uses_semicolons_and_refuses_unc_and_device_paths` | `;` joins the list, UNC and device paths are never used |
//!
//! That is twelve tests. Every test but the one that names the installed Azure CLI uses its own scratch directory and
//! ignores every tool that is installed on the machine: the detector is asked about files inside the scratch directory
//! only, so a real `az` or `gam` on the owner's computer changes nothing. The scratch directories are in the temporary
//! directory, which has to be the one in the person's own profile (the default): the access rights of the folders above
//! are judged as well.
//! Every wait is bounded and every pane is closed at the end of its test.
#![cfg(windows)]

use std::cell::Cell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use holzwave_core::integrate::detect::{
    child_path, detect, read_version, version_probe, Detection, Facts, Found, Place, UnusableReason,
};
use holzwave_core::integrate::kube::{kubeconfig_value, write_overlay, ContextEntry, OverlayError};
use holzwave_core::integrate::run::{
    Env, EnvExtra, EnvPolicy, RunCancel, RunEnd, RunError, RunLimits, Runner,
};
use holzwave_core::integrate::{azure, gam, BatchWrapper, IntegrationSpec, ToolId, VersionProbe};
use holzwave_core::platform::{Os, ProgramCheck};
use holzwave_core::winacl::{self, Role, Verdict};

/// A scratch directory that is removed when the test ends, even when it fails.
struct Scratch(PathBuf);

impl Scratch {
    /// A fresh, empty directory `holzwave-{tag}-{pid}-{n}` in the temporary directory. It is made with `create_dir`, so
    /// a path that exists already fails the test instead of being used.
    fn new(tag: &str) -> Scratch {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("holzwave-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir(&path).unwrap_or_else(|e| panic!("scratch dir {} must not exist yet: {e}", path.display()));
        Scratch(path)
    }

    /// A directory below the scratch directory.
    fn dir(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir(&path).unwrap_or_else(|e| panic!("{} was not created: {e}", path.display()));
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The path as text, which every path of a scratch directory is on Windows (the temporary directory of an account is
/// Unicode, and a name outside Unicode cannot be handed to the detector at all).
fn text(path: &Path) -> String {
    path.to_str().expect("the scratch path is Unicode").to_owned()
}

/// Whether `path` is inside `root`, without regard to case or to the direction of the separators.
fn inside(root: &Path, path: &str) -> bool {
    let plain = |value: &str| value.replace('/', "\\").to_ascii_lowercase();
    let root = plain(&text(root));
    plain(path).starts_with(&format!("{}\\", root.trim_end_matches('\\')))
}

/// A tool that does nothing to find a version.
fn no_version(_: &str) -> Option<String> {
    None
}

/// A tool whose Windows name has no dot, so that the extensions of `PATHEXT` decide what is searched (every shipped tool
/// names its Windows file with an extension, so none of them reaches `PATHEXT`).
fn dotless() -> IntegrationSpec {
    IntegrationSpec {
        id: ToolId::Kube,
        label: "Toy",
        binaries: &["kubectl"],
        windows_binaries: &["kubectl"],
        batch_wrapper: None,
        fixed_dirs: &[],
        version_probe: VersionProbe { argv: &["version"], parse: no_version },
        env_set: &[],
        selects: &[],
        verbs: &[],
    }
}

/// Asks the real detector about this machine's environment, with the answers for `overrides` replaced and every file
/// outside `root` reported as missing. Answers the detection and how many files the detector looked at.
fn detect_in(
    spec: &IntegrationSpec,
    root: &Path,
    overrides: &[(&str, &str)],
    override_path: Option<&str>,
) -> (Detection, usize) {
    let looked = Cell::new(0usize);
    let env = |name: &str| -> Option<String> {
        match overrides.iter().find(|(own, _)| own.eq_ignore_ascii_case(name)) {
            Some((_, value)) => Some((*value).to_owned()),
            None => std::env::var(name).ok(),
        }
    };
    let check = |path: &str| -> ProgramCheck {
        looked.set(looked.get() + 1);
        if !inside(root, path) {
            return ProgramCheck::Missing;
        }
        let Ok(meta) = std::fs::metadata(path) else { return ProgramCheck::Missing };
        if !meta.is_file() {
            return ProgramCheck::NotAFile;
        }
        let lower = path.to_ascii_lowercase();
        if [".exe", ".cmd", ".bat", ".com"].iter().any(|ext| lower.ends_with(ext)) {
            ProgramCheck::Usable
        } else {
            ProgramCheck::NotExecutable
        }
    };
    let home = text(root);
    let login = || -> Vec<String> { Vec::new() };
    let mode = |_: &str| -> Option<u32> { None };
    let facts = Facts {
        os: Os::Windows,
        env: &env,
        check: &check,
        home: Some(home.as_str()),
        login_path: &login,
        mode_of: &mode,
        rights: &winacl::look,
    };
    let found = detect(spec, &facts, override_path);
    (found, looked.get())
}

// ---- the detector ------------------------------------------------------------------------------------------

/// A pass: a file `kubectl.cmd` in a directory of `PATH` is found as the tool through the real `PATHEXT` of
/// this machine and is marked as a batch file (the runner then applies the strict argument charset); the shipped Azure
/// description finds `az.cmd` the same way, with the `python.exe` one folder above as what runs, and a network entry in `PATH` is never looked into.
#[test]
fn a_cmd_in_a_path_directory_is_found_through_pathext_and_marked_batch() {
    let root = Scratch::new("integrate_windows_pathext");
    let bin = root.dir("bin");
    std::fs::write(bin.join("kubectl.cmd"), "@echo off\r\necho fake\r\n").unwrap();
    let pathext = std::env::var("PATHEXT").unwrap_or_default().to_ascii_lowercase();
    assert!(pathext.split(';').any(|ext| ext == ".cmd"), "this machine's PATHEXT has no .CMD: {pathext:?}");

    // A network entry first: it is dropped before any file is looked at.
    let path = format!(r"\\no-such-host.invalid\share;{}", text(&bin));
    let (detection, _) = detect_in(&dotless(), &root.0, &[("PATH", &path)], None);
    let Detection::Found(found) = detection else { panic!("kubectl.cmd was not found: {detection:?}") };
    assert!(found.path.to_ascii_lowercase().ends_with(r"\kubectl.cmd"), "found {}", found.path);
    assert!(inside(&root.0, &found.path));
    assert!(found.batch, "a .cmd file is a batch file");
    assert_eq!(found.place, Place::Path);
    assert!(found.dir.eq_ignore_ascii_case(&text(&bin)), "the directory is {:?}", found.dir);

    // The shipped description of Azure names `az.cmd` with its extension.
    let az_dir = root.dir("azbin");
    std::fs::write(az_dir.join("az.cmd"), "@echo off\r\n").unwrap();
    std::fs::write(root.0.join("python.exe"), b"").unwrap();
    let az_path = text(&az_dir);
    let (detection, _) = detect_in(&azure::SPEC, &root.0, &[("PATH", &az_path)], None);
    let Detection::Found(found) = detection else { panic!("az.cmd was not found: {detection:?}") };
    assert!(found.path.to_ascii_lowercase().ends_with(r"\az.cmd"), "found {}", found.path);
    assert!(found.program.eq_ignore_ascii_case(&text(&root.0.join("python.exe"))), "the program is {}", found.program);
    assert!(!found.batch, "what runs is no batch file");
    assert_eq!(found.lead, ["-I", "-B", "-m", "azure.cli"]);

    // A directory of only network entries finds nothing and searches nothing.
    let nowhere = r"\\no-such-host.invalid\share;\\?\C:\Windows;\\.\pipe\x";
    let (detection, _) = detect_in(&dotless(), &root.0, &[("PATH", nowhere)], None);
    match detection {
        Detection::NotFound { searched } => {
            assert!(searched.iter().all(|dir| !dir.starts_with(r"\\")), "a network or device path was searched: {searched:?}")
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
}

/// A pass: `gam.exe` in `%LOCALAPPDATA%\GAM7`, an entry of the fixed list of the GAM description, is found
/// when the `PATH` has no `gam`. The file is empty: only the extension rule of the detector is shown, not a running GAM.
#[test]
fn gam_exe_in_a_fixed_directory_is_found() {
    let root = Scratch::new("integrate_windows_gam");
    let empty_path = root.dir("empty");
    let gam_dir = root.dir("GAM7");
    std::fs::write(gam_dir.join("gam.exe"), b"").unwrap();

    let local = text(&root.0);
    let (detection, _) =
        detect_in(&gam::SPEC, &root.0, &[("PATH", &text(&empty_path)), ("LOCALAPPDATA", &local)], None);
    let Detection::Found(found) = detection else { panic!("gam.exe was not found: {detection:?}") };
    let want = format!(r"{}\GAM7\gam.exe", local.trim_end_matches('\\'));
    assert!(found.path.eq_ignore_ascii_case(&want), "found {} and wanted {want}", found.path);
    assert_eq!(found.place, Place::FixedDir);
    assert!(!found.batch, "gam.exe is a program");

    // Without the file the answer is "not found" with the directories that were looked in.
    std::fs::remove_file(gam_dir.join("gam.exe")).unwrap();
    let (detection, _) =
        detect_in(&gam::SPEC, &root.0, &[("PATH", &text(&empty_path)), ("LOCALAPPDATA", &local)], None);
    assert!(matches!(detection, Detection::NotFound { .. }), "expected NotFound, got {detection:?}");
}

// ---- the Azure CLI through its own Python ------------------------------------------------------------------

/// The Azure description with this test program as the Python: what its batch file puts first makes the test harness run
/// [`the_fake_python_records_its_arguments`] alone, and the harness takes every argument after `--` as it is.
fn azure_with_a_fake_python() -> IntegrationSpec {
    let args = &["--exact", "--nocapture", "--", "the_fake_python_records_its_arguments"];
    IntegrationSpec { batch_wrapper: Some(BatchWrapper { program: "python.exe", args }), ..azure::SPEC }
}

/// The environment of a run of `found` on this machine.
fn run_env(found: &Found) -> Env {
    let path = child_path(Os::Windows, &found.dir, &std::env::var("PATH").unwrap_or_default(), &[]);
    EnvPolicy::build(std::env::vars_os(), Os::Windows, path, EnvExtra::default()).expect("the environment builds")
}

/// A fake install in `root`: `wbin\az.cmd`, which writes a log when it runs, and a `python.exe` above it, which is this
/// test program. Answers the folder of the batch file.
fn fake_install(root: &Scratch) -> PathBuf {
    let bin = root.dir("wbin");
    std::fs::write(bin.join("az.cmd"), FAKE_BATCH).unwrap();
    std::fs::copy(std::env::current_exe().expect("this program"), root.0.join("python.exe")).expect("the fake Python");
    bin
}

/// Not a check of its own: when this program runs under the name `python.exe`, it writes the arguments it got to
/// `python.args` beside itself. Otherwise it does nothing.
#[test]
fn the_fake_python_records_its_arguments() {
    let program = std::env::current_exe().expect("this program");
    if program.file_name().is_some_and(|name| name.eq_ignore_ascii_case("python.exe")) {
        let args: Vec<String> = std::env::args().skip(1).collect();
        std::fs::write(program.with_file_name("python.args"), format!("{args:?}")).expect("the record is written");
    }
}

/// A pass: the detector finds the `az.cmd` of an install with the `python.exe` above its folder as the program, and the
/// real runner starts that program with the arguments of the batch file first and then exactly the ones that were asked
/// for, also those that the command interpreter would read as its own syntax. The batch file never runs.
#[test]
fn the_python_behind_an_az_cmd_is_started_without_the_command_interpreter() {
    let root = Scratch::new("integrate_windows_python");
    let bin = fake_install(&root);
    let (detection, _) = detect_in(&azure_with_a_fake_python(), &root.0, &[("PATH", &text(&bin))], None);
    let Detection::Found(found) = detection else { panic!("the install was not found: {detection:?}") };

    let asked = ["version", "-o", "json", "%PATH%", "a&calc", "x^", "\"q\"", "a|b", "a<b>c", "two words", r"back\", ""];
    let (program, list) = found.command(asked.iter().map(OsString::from));
    assert!(program.eq_ignore_ascii_case(&text(&root.0.join("python.exe"))), "the program is {program}");
    let limits = RunLimits { timeout: std::time::Duration::from_secs(60), ..RunLimits::default() };
    let result = Runner::new(true)
        .run_argv(Path::new(&program), &list, run_env(&found), &limits, &RunCancel::default())
        .unwrap_or_else(|e| panic!("the fake Python was not started: {e}"));
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    assert_eq!((result.end, result.status), (RunEnd::Finished, Some(0)), "stderr {stderr:?}");

    let want: Vec<&str> = found.lead.iter().copied().chain(asked).collect();
    let got = std::fs::read_to_string(root.0.join("python.args")).expect("the fake Python wrote its arguments");
    assert_eq!(got, format!("{want:?}"));
    assert!(!bin.join("runs.log").exists(), "the batch file ran");
}

/// A pass: an `az.cmd` with no `python.exe` above its folder is unusable and the reason names it, on the `PATH` and as the
/// path the person set.
#[test]
fn an_az_cmd_without_its_python_is_unusable() {
    let root = Scratch::new("integrate_windows_no_python");
    let bin = root.dir("wbin");
    let az = bin.join("az.cmd");
    std::fs::write(&az, FAKE_BATCH).unwrap();
    for set in [None, Some(text(&az))] {
        let (detection, _) = detect_in(&azure::SPEC, &root.0, &[("PATH", &text(&bin))], set.as_deref());
        let Detection::Unusable { reason, .. } = detection else { panic!("expected unusable, got {detection:?}") };
        assert_eq!(reason, UnusableReason::NoBundledProgram);
    }
}

/// A pass: the Azure CLI in the default folder of its installer is found, the program is its own `python.exe`, its access
/// rights are fine, and it says its version when it is started the way the app starts it. Without an install there the
/// test prints that it was skipped.
#[test]
fn the_installed_azure_cli_is_found_and_says_its_version() {
    let Ok(programs) = std::env::var("ProgramFiles") else { panic!("this machine has no %ProgramFiles%") };
    let install = Path::new(&programs).join(r"Microsoft SDKs\Azure\CLI2");
    if !install.join(r"wbin\az.cmd").is_file() {
        println!("SKIPPED: no Azure CLI in {}", install.display());
        return;
    }
    let (detection, _) = detect_in(&azure::SPEC, &install, &[("PATH", "")], None);
    let Detection::Found(found) = detection else { panic!("the installed Azure CLI: {detection:?}") };
    assert!(found.program.eq_ignore_ascii_case(&text(&install.join("python.exe"))), "the program is {}", found.program);
    let probe = version_probe(&azure::SPEC, &found);
    let args: Vec<OsString> = probe.args.iter().map(OsString::from).collect();
    let limits = RunLimits { timeout: std::time::Duration::from_secs(60), ..RunLimits::default() };
    let result = Runner::new(true)
        .run_argv(Path::new(&probe.program), &args, run_env(&found), &limits, &RunCancel::default())
        .unwrap_or_else(|e| panic!("the installed Azure CLI was not started: {e}"));
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    assert_eq!((result.end, result.status), (RunEnd::Finished, Some(0)), "stderr {stderr:?}");
    let version = read_version(&azure::SPEC, &String::from_utf8_lossy(&result.stdout)).expect("a version");
    println!("Azure CLI {version} through {}", probe.program);
}

// ---- who can change a tool ---------------------------------------------------------------------------------

/// Changes the access list of `path` with the tool of Windows. Groups are named by their SID (`*S-1-5-32-545` is Users),
/// because their names are translated.
fn icacls(path: &Path, change: &[&str]) -> Result<(), String> {
    let root = std::env::var("SystemRoot").expect("%SystemRoot%");
    let output = std::process::Command::new(Path::new(&root).join(r"System32\icacls.exe"))
        .arg(path)
        .args(change)
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&output.stdout).into_owned()) }
}

/// An entry that lets Users modify one place. It is removed again when this is dropped, also when the test fails.
struct OpenedToUsers(PathBuf);

impl OpenedToUsers {
    fn new(path: &Path) -> Self {
        let opened = OpenedToUsers(path.to_owned());
        icacls(path, &["/grant", "*S-1-5-32-545:(M)"]).expect("the entry is added");
        opened
    }
}

impl Drop for OpenedToUsers {
    fn drop(&mut self) {
        // No panic here, since the test may have failed already; one that did not looks at the rights again.
        if let Err(e) = icacls(&self.0, &["/remove:g", "*S-1-5-32-545"]) {
            println!("the entry for Users was not removed from {}: {e}", self.0.display());
        }
    }
}

/// The detector and the real reader agree: fine at first, refused while Users may modify the place, fine after that.
fn refused_while_users_may_modify(tag: &str, role: Role) {
    let root = Scratch::new(tag);
    let bin = root.dir("bin");
    let tool = bin.join("gam.exe");
    std::fs::write(&tool, b"").unwrap();
    let place = if role == Role::File { tool.clone() } else { bin.clone() };
    let look = || detect_in(&gam::SPEC, &root.0, &[("PATH", ""), ("LOCALAPPDATA", "")], Some(&text(&tool))).0;

    assert_eq!(winacl::look(&text(&place), role), Verdict::Fine, "{} at first", place.display());
    assert!(matches!(look(), Detection::Found(_)), "at first: {:?}", look());
    {
        let _opened = OpenedToUsers::new(&place);
        assert_eq!(winacl::look(&text(&place), role), Verdict::WritableByOthers);
        match look() {
            Detection::Unusable { reason: UnusableReason::WritableByOthers, .. } => {}
            other => panic!("Users may modify {} and the answer is {other:?}", place.display()),
        }
    }
    assert_eq!(winacl::look(&text(&place), role), Verdict::Fine, "{} after that", place.display());
    assert!(matches!(look(), Detection::Found(_)), "after that: {:?}", look());
}

/// A pass: a tool in the person's own profile is fine; it is refused as soon as the group Users may modify the file, and
/// fine again without that entry.
#[test]
fn a_file_that_users_may_modify_is_refused_until_the_entry_is_gone() {
    refused_while_users_may_modify("integrate_windows_acl_file", Role::File);
}

/// A pass: the same when Users may modify the folder that holds the file.
#[test]
fn a_folder_that_users_may_modify_is_refused_until_the_entry_is_gone() {
    refused_while_users_may_modify("integrate_windows_acl_folder", Role::Folder);
}

/// A pass: `cmd.exe`, its folder and the folders above have the owner and the access list that Windows gave them, and the
/// reader calls each of them fine. A path that is not there cannot be read and is not fine.
#[test]
fn the_programs_of_windows_itself_are_fine() {
    let root = std::env::var("SystemRoot").expect("%SystemRoot%");
    let system = Path::new(&root).join("System32");
    let look = |path: &Path, role: Role| winacl::look(&text(path), role);
    assert_eq!(look(&system.join("cmd.exe"), Role::File), Verdict::Fine);
    assert_eq!(look(&system, Role::Folder), Verdict::Fine);
    for above in system.ancestors().skip(1) {
        assert_eq!(look(above, Role::Above), Verdict::Fine, "{}", above.display());
    }
    assert_eq!(look(&system.join("holzwave-no-such-file.exe"), Role::File), Verdict::Unreadable);
}

// ---- the batch charset -------------------------------------------------------------------------------------

/// A fake batch file: it prints a marker with its arguments and appends a line to `runs.log` next to it, so that a run
/// that happened is visible twice.
const FAKE_BATCH: &str = "@echo off\r\necho hw-batch-ran %*\r\n>>\"%~dp0runs.log\" echo ran\r\nexit /b 0\r\n";

fn lines_in(path: &Path) -> usize {
    std::fs::read_to_string(path).map(|text| text.lines().count()).unwrap_or(0)
}

/// A pass: a batch file of a tool that has no description of what it starts stays a batch file. With the real command
/// interpreter it runs with arguments inside the charset, and an
/// argument with `&`, `%`, `^`, `|`, `<`, `>`, a double quote, a line feed, a space or a semicolon (or an empty one) is
/// refused with the fixed sentence before a process exists: the log of the fake does not grow and nothing is printed.
#[test]
fn a_batch_file_runs_with_safe_arguments_and_refuses_unsafe_ones_before_a_process() {
    let root = Scratch::new("integrate_windows_batch");
    let bin = root.dir("bin");
    std::fs::write(bin.join("kubectl.cmd"), FAKE_BATCH).unwrap();
    let log = bin.join("runs.log");
    let (detection, _) = detect_in(&dotless(), &root.0, &[("PATH", &text(&bin))], None);
    let Detection::Found(found) = detection else { panic!("kubectl.cmd was not found: {detection:?}") };
    assert!(found.batch && found.lead.is_empty() && found.program == found.path);
    let batch = PathBuf::from(&found.program);

    let runner = Runner::new(true);
    let env = || run_env(&found);
    let limits = RunLimits { timeout: std::time::Duration::from_secs(30), ..RunLimits::default() };
    let args = |list: &[&str]| -> Vec<OsString> { list.iter().map(OsString::from).collect() };

    // Inside the charset: [A-Za-z0-9._:/@=+,-].
    let safe = ["version", "-o", "json", "--subscription=00000000-1111-2222-3333-444444444444", "a.b_c:d/e@f=g+h,i-j"];
    let result = runner
        .run_argv(&batch, &args(&safe), env(), &limits, &RunCancel::default())
        .unwrap_or_else(|e| panic!("a safe argument list was refused: {e}"));
    let out = String::from_utf8_lossy(&result.stdout).replace('"', "");
    assert_eq!(result.end, RunEnd::Finished, "stdout {out:?} stderr {:?}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(result.status, Some(0));
    assert!(out.contains("hw-batch-ran"), "the marker is missing: {out:?}");
    for arg in safe {
        assert!(out.contains(arg), "{arg:?} did not reach the batch file: {out:?}");
    }
    assert_eq!(lines_in(&log), 1, "the fake ran once");

    // Outside it: every one is refused and no process starts, so the log stays as it is.
    let unsafe_args = [
        "a&b", "&calc", "a%b", "%PATH%", "a^b", "a|b", "a<b", "a>b", "a\"b", "a\nb", "a\r\nb", "a b", "a;b", "a(b)",
        "a!b", "a`b", "a'b", "a$b", "a*b", "a?b", "a~b", "a\\b", "",
    ];
    for bad in unsafe_args {
        let outcome = runner.run_argv(&batch, &args(&["version", bad]), env(), &limits, &RunCancel::default());
        assert!(matches!(outcome, Err(RunError::BatchArgument)), "{bad:?} was not refused before a process: {:?}", outcome.map(|r| r.end));
    }
    assert_eq!(lines_in(&log), 1, "an unsafe argument started a process");

    // The same program name with the other batch extension and in capitals is held to the same rule.
    let bat = bin.join("KUBECTL.BAT");
    std::fs::write(&bat, FAKE_BATCH).unwrap();
    let outcome = runner.run_argv(&bat, &args(&["a&b"]), env(), &limits, &RunCancel::default());
    assert!(matches!(outcome, Err(RunError::BatchArgument)), "KUBECTL.BAT was not held to the charset");
    assert_eq!(lines_in(&log), 1);
}

// ---- an Exec launch under ConPTY ---------------------------------------------------------------------------

#[cfg(feature = "ghostty")]
mod conpty_exec {
    use std::ffi::OsString;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use holzwave_core::engine::{DomKey, Mods};
    use holzwave_core::integrate::detect::child_path;
    use holzwave_core::integrate::run::{EnvExtra, EnvPolicy, Launch};
    use holzwave_core::pane::{PaneEvent, PaneHandle, PaneSpec};
    use holzwave_core::platform::Os;
    use holzwave_core::wire::RowMsg;

    use super::{text, Scratch};

    /// Starting a console host and a batch file takes a moment on a cold machine.
    const WAIT: Duration = Duration::from_secs(20);

    type Log = Arc<Mutex<Vec<PaneEvent>>>;

    fn events(log: &Log) -> Vec<PaneEvent> {
        log.lock().unwrap().clone()
    }

    fn row_text(row: &RowMsg) -> String {
        row.runs.iter().flat_map(|run| run.0.chars()).filter(|c| *c != '\0').collect()
    }

    fn has_text(log: &Log, needle: &str) -> bool {
        events(log).iter().any(|event| match event {
            PaneEvent::Frame(frame) => frame.changed.iter().any(|row| row_text(row).contains(needle)),
            _ => false,
        })
    }

    fn helds(log: &Log) -> Vec<Option<u32>> {
        events(log)
            .into_iter()
            .filter_map(|event| match event {
                PaneEvent::Held { code } => Some(code),
                _ => None,
            })
            .collect()
    }

    fn exits(log: &Log) -> Vec<Option<u32>> {
        events(log)
            .into_iter()
            .filter_map(|event| match event {
                PaneEvent::Exited { code } => Some(code),
                _ => None,
            })
            .collect()
    }

    fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if f() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn enter() -> DomKey {
        DomKey { code: "Enter".into(), key: "Enter".into(), mods: Mods::NONE, ..DomKey::default() }
    }

    /// A pass: a terminal launch of a fake `kubectl.cmd` that prints an error line and exits with status 1
    /// runs in a real ConPTY pane, the error line and the notice `[holzWave] exited with status 1. Press Enter to close.`
    /// are on the screen, the pane is held (one `Held` with status 1, no `Exited`) through a wait and a letter, and Enter
    /// ends it with one `Exited` carrying status 1.
    #[test]
    fn an_exec_launch_runs_in_a_conpty_pane_and_is_held_after_a_failure() {
        let root = Scratch::new("integrate_windows_exec");
        let bin = root.dir("bin");
        let tool = bin.join("kubectl.cmd");
        std::fs::write(&tool, "@echo off\r\necho Error from server (NotFound): pods \"x\" not found\r\nexit /b 1\r\n")
            .unwrap();

        // The launch is built the way the shell builds it: an environment from nothing, the names the pane inherits.
        let process_path = std::env::var("PATH").unwrap_or_default();
        let path = child_path(Os::Windows, &text(&bin), &process_path, &[]);
        let env = EnvPolicy::build(std::iter::empty::<(OsString, OsString)>(), Os::Windows, path, EnvExtra::default())
            .expect("the environment builds");
        let inherited: Vec<OsString> = std::env::vars_os().map(|(name, _)| name).collect();
        let launch = Launch::new(tool.clone(), Vec::new(), env, inherited, Os::Windows, None, "kubectl".into());
        let mut spec = PaneSpec::new(text(&tool), 100, 24);
        launch.apply_to(&mut spec);
        assert!(spec.linger.is_some(), "a launch lingers");

        let log = Log::default();
        let sink = {
            let log = log.clone();
            move |event| log.lock().unwrap().push(event)
        };
        let pane = PaneHandle::spawn_ghostty(1, spec, sink).expect("the pane starts");

        assert!(wait_until(WAIT, || !helds(&log).is_empty()), "no Held within {WAIT:?}: {:?}", events(&log).len());
        assert!(has_text(&log, "Error from server (NotFound): pods \"x\" not found"), "the tool's line is not on screen");
        assert!(
            wait_until(WAIT, || has_text(&log, "[holzWave] exited with status 1. Press Enter to close.")),
            "the notice line is not on screen"
        );
        assert_eq!(helds(&log), [Some(1)], "one Held with the tool's status");
        assert!(exits(&log).is_empty(), "no Exited yet");

        // Neither waiting nor a letter ends it.
        std::thread::sleep(Duration::from_secs(1));
        let letter = DomKey { code: "KeyA".into(), key: "a".into(), mods: Mods::NONE, ..DomKey::default() };
        let _ = pane.key(letter);
        std::thread::sleep(Duration::from_millis(500));
        assert!(exits(&log).is_empty(), "the pane ended without Enter");

        pane.key(enter()).expect("the held pane takes a key");
        assert!(wait_until(WAIT, || !exits(&log).is_empty()), "Enter did not end the pane");
        assert!(pane.join(Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(exits(&log), [Some(1)], "exactly one Exited, with the tool's status");
    }
}

// ---- the KUBECONFIG list and the path rules ----------------------------------------------------------------

/// A pass: the overlay the app wrote is first in `KUBECONFIG`, the person's own files follow it, and the
/// separator is `;` (a drive letter's `:` is no separator); a network path, a device path, a path without a drive, an
/// empty entry and an entry with a control character are dropped from the list; an overlay that is such a path, or has
/// a `;` in it, is refused; and the detector refuses a network or device path set as the tool's path without looking
/// at the file at all (a look at a network path would contact the host).
#[test]
fn the_overlay_kubeconfig_value_uses_semicolons_and_refuses_unc_and_device_paths() {
    let root = Scratch::new("integrate_windows_kubeconfig");
    let entry = ContextEntry::new("prod-eu", "prod-eu", "admin", Some("default"));
    let overlay_path = write_overlay(&root.0, 41, &entry).expect("the overlay is written");
    assert!(overlay_path.is_file(), "the overlay file is not there: {}", overlay_path.display());
    let overlay = text(&overlay_path);
    let home = r"C:\Users\someone";

    // The person's own list follows the overlay, joined with ';'.
    let own = r"C:\kube\a.yaml;D:\kube\b.yaml";
    assert_eq!(kubeconfig_value(&overlay, Os::Windows, Some(own), home).unwrap(), format!("{overlay};{own}"));

    // No list of their own: the default file of the home directory.
    let default = format!(r"{overlay};{home}\.kube\config");
    assert_eq!(kubeconfig_value(&overlay, Os::Windows, None, home).unwrap(), default);
    assert_eq!(kubeconfig_value(&overlay, Os::Windows, Some(""), home).unwrap(), default);

    // Entries that must never be listed are dropped one by one; the good one stays.
    let hostile = [
        r"\\evil-host\share\config",
        r"\\?\C:\x\config",
        r"\\.\pipe\x",
        "//evil-host/share/config",
        r"relative\config",
        r"C:drive-relative",
        r"\rooted\config",
        "",
        "C:\\with\u{7}control",
    ];
    let list = format!("{};C:\\ok\\config", hostile.join(";"));
    assert_eq!(kubeconfig_value(&overlay, Os::Windows, Some(&list), home).unwrap(), format!("{overlay};C:\\ok\\config"));
    // Only hostile entries: the list falls back to the default, it is never empty and never hostile.
    let only = hostile.join(";");
    assert_eq!(kubeconfig_value(&overlay, Os::Windows, Some(&only), home).unwrap(), default);

    // An overlay that is not an absolute drive path, or holds the separator, is refused.
    for bad in [r"\\evil-host\share\run\kube\1.json", r"\\?\C:\x\1.json", r"\\.\pipe\x", r"relative\1.json", r"C:\a;C:\b\1.json", ""] {
        assert_eq!(kubeconfig_value(bad, Os::Windows, Some(own), home), Err(OverlayError::Path), "{bad:?} was accepted");
    }

    // The detector: a tool path that is a network or device path is unusable and the file is not even looked at.
    for path in [r"\\evil-host\share\kubectl.exe", "//evil-host/share/kubectl.exe", r"\\?\C:\x\kubectl.exe", r"\\.\pipe\kubectl.exe"] {
        let (detection, looked) = detect_in(&dotless(), &root.0, &[("PATH", "")], Some(path));
        match detection {
            Detection::Unusable { reason: UnusableReason::NetworkPath, .. } => {}
            other => panic!("{path:?} gave {other:?}"),
        }
        assert_eq!(looked, 0, "{path:?} was looked at");
    }
}
