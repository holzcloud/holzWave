// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Finding a tool on this computer: the override the person set, the process `PATH`, the `PATH` of their login shell,
//! a short list of fixed directories per operating system, and a version probe of what was found.
//!
//! The order of [`detect`], and the place that won is named in [`Found::place`]: the path the person set; the absolute
//! directories of the process `PATH`; the directories of the login shell's `PATH` (asked for lazily, at most once, only
//! when the first two found nothing, never on Windows); the fixed directories of the spec. A relative directory, the
//! current directory, an empty entry and on Windows a network or device path are never searched.
//! The answer is [`Found`], [`Detection::NotFound`] (with the directories that were looked in) or
//! [`Detection::Unusable`] (a path that is there or was set and cannot be used); [`recheck`] looks again right before a run.
//! [`child_path`] builds the `PATH` of the child: the tool's directory, then the process directories, then the login
//! shell's. Nothing here starts a process: the probes are described as a program and arguments plus a parser.

use std::fmt;
use std::time::Duration;

use super::IntegrationSpec;
use crate::platform::{self, Os, ProgramCheck};
use crate::safetext;
use crate::winacl::{Role, Verdict};

/// The most characters of a version that are kept.
const VERSION_MAX_CHARS: usize = 64;

/// The longest list of directories kept from the login shell and the longest `PATH` built for a child.
const MAX_DIRS: usize = 64;

/// The extensions of `PATHEXT` that are tried, in the order of the default `PATHEXT`: the ones a program can be started
/// with (`.exe`, `.com`) or a batch file the runner starts with the strict argument charset (`.cmd`, `.bat`). The others
/// (a script host's `.vbs`, `.js`) are never a tool.
const PATHEXT_PROGRAMS: [&str; 4] = [".exe", ".cmd", ".bat", ".com"];

/// The login shell is given this long; a longer one is ended and the answer is an empty list, not an error.
pub const LOGIN_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// The line the probe prints before the value of `PATH`.
pub const LOGIN_PROBE_BEGIN: &str = "@@hw-path-begin";

/// The line the probe prints after the value of `PATH`.
pub const LOGIN_PROBE_END: &str = "@@hw-path-end";

/// The one script of the login-shell probe, a constant with nothing interpolated: the begin marker line, the value of
/// `PATH`, the end marker line. `command` so that an alias or function named `printenv` cannot win, and `printenv`
/// because fish prints `$PATH` as a list.
pub const LOGIN_PROBE_SCRIPT: &str = "printf '%s\\n' @@hw-path-begin; command printenv PATH; printf '%s\\n' @@hw-path-end";

/// The `PATH` the probe's environment holds: the caller starts the probe with an environment of `HOME`, `USER`, `SHELL`
/// and this, nothing else, standard input closed, in its own process group, and ends it after [`LOGIN_PROBE_TIMEOUT`].
pub const LOGIN_PROBE_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// The file names of the shells that are probed.
const LOGIN_SHELLS: [&str; 6] = ["zsh", "bash", "fish", "sh", "dash", "ksh"];

/// The facts the detector reads, injected so that the whole file runs on any host for any [`Os`].
pub struct Facts<'a> {
    /// The operating system whose rules apply.
    pub os: Os,
    /// A variable of the process environment.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// What a look at a candidate file on disk finds.
    pub check: &'a dyn Fn(&str) -> ProgramCheck,
    /// The person's home directory, which `$HOME/` in a fixed directory stands for.
    pub home: Option<&'a str>,
    /// The directories of the login shell's `PATH`, asked for lazily and at most once per call.
    pub login_path: &'a dyn Fn() -> Vec<String>,
    /// The Unix mode bits of a path (as `stat` gives them, file type bits allowed), or `None` where they are not known;
    /// always `None` for Windows. Used for the file and for its directory, see [`UnusableReason::WritableByEveryone`].
    pub mode_of: &'a dyn Fn(&str) -> Option<u32>,
    /// Whether the owner and the access list of a path leave it to the trusted accounts, for what it is to the program
    /// (see [`crate::winacl`]). Asked on Windows only, where it takes the place of the mode bits.
    pub rights: &'a dyn Fn(&str, Role) -> Verdict,
}

impl fmt::Debug for Facts<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Facts").field("os", &self.os).field("home", &self.home).finish_non_exhaustive()
    }
}

/// The place that supplied the file that was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    /// The path the person set.
    Override,
    /// A directory of the process `PATH`.
    Path,
    /// A directory of the login shell's `PATH`.
    LoginPath,
    /// One of the fixed directories of the operating system.
    FixedDir,
}

/// A tool that was found. What a start takes is [`Found::command`], never [`Found::path`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The absolute path of the file that was found, which the settings show.
    pub path: String,
    /// The absolute path of the program that runs: `path`, or the program behind a batch file that the tool's
    /// description knows (see [`super::BatchWrapper`]).
    pub program: String,
    /// The arguments that `program` gets before every other one; none when it is `path`.
    pub lead: &'static [&'static str],
    /// The directory that holds it.
    pub dir: String,
    /// The place that won.
    pub place: Place,
    /// Whether `program` is a Windows batch file (`.cmd`, `.bat`), which the runner starts with the strict argument
    /// charset.
    pub batch: bool,
    /// The version, once a version probe has run.
    pub version: Option<String>,
}

impl Found {
    /// This tool with the version a probe read (see [`read_version`]); `None` leaves it unknown. A missing version never
    /// makes a tool unusable.
    pub fn with_version(mut self, version: Option<String>) -> Self {
        self.version = version;
        self
    }

    /// The program to start for `args` and its complete argument list. Every start of a tool and every card takes both
    /// from here, so that what a person approved is what runs.
    pub fn command<A: From<&'static str>>(&self, args: impl IntoIterator<Item = A>) -> (String, Vec<A>) {
        (self.program.clone(), self.lead.iter().copied().map(A::from).chain(args).collect())
    }
}

/// Why a path cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnusableReason {
    /// Not an absolute path (or one with a control character): it is never resolved against the current directory.
    NotAbsolute,
    /// On Windows, a network (`\\host\share`) or device (`\\?\`, `\\.\`) path.
    NetworkPath,
    /// Nothing is there.
    Missing,
    /// Something is there, but it is not a file.
    NotAFile,
    /// A file that cannot be executed.
    NotExecutable,
    /// The file, or its directory (unless the directory has the sticky bit), can be written by anyone: whoever can may
    /// replace the program that will run with the person's credentials. Group-writable stays allowed, because the
    /// directories of Homebrew and of a shared workstation's tool account are.
    WritableByEveryone,
    /// On Windows, another account can change the file, its directory or exchange a directory above it.
    WritableByOthers,
    /// On Windows, the owner or the access list of one of these could not be read or understood.
    RightsUnreadable,
    /// A batch file whose program (see [`super::BatchWrapper`]) is not where the installers put it. It is never run
    /// through the command interpreter instead.
    NoBundledProgram,
}

impl UnusableReason {
    /// One plain sentence fragment for the person: what is wrong with the path.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotAbsolute => "not an absolute path",
            Self::NetworkPath => "a network or device path",
            Self::Missing => "not found",
            Self::NotAFile => "not a file",
            Self::NotExecutable => "not executable",
            Self::WritableByEveryone => "writable by everyone",
            Self::WritableByOthers => "writable by other accounts of this computer",
            Self::RightsUnreadable => "its access rights cannot be read",
            Self::NoBundledProgram => "its own Python was not found beside it",
        }
    }
}

impl fmt::Display for UnusableReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the detector found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detection {
    /// The tool, usable.
    Found(Found),
    /// Nothing was found; the directories that were searched, each once, in order.
    NotFound { searched: Vec<String> },
    /// A path that is there or was set, and cannot be used.
    Unusable { path: String, reason: UnusableReason },
}

/// A program and its arguments, described and not run: the caller starts it through the runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// The absolute path of the program.
    pub program: String,
    /// The arguments after it.
    pub args: Vec<String>,
}

/// The login-shell probe for `shell` (the value of `$SHELL`), or `None` when there is none to run: never on Windows, and
/// only for an absolute path that `exists` and whose file name is `zsh`, `bash`, `fish`, `sh`, `dash` or `ksh`. Any other
/// program (nushell among them) is not probed: `$SHELL` is another party's text, and the probe starts it.
pub fn login_probe(os: Os, shell: Option<&str>, exists: &dyn Fn(&str) -> bool) -> Option<Probe> {
    if os == Os::Windows {
        return None;
    }
    let shell = shell?;
    let name = shell.rsplit('/').next().unwrap_or("");
    let plain = shell.starts_with('/') && !shell.chars().any(char::is_control) && LOGIN_SHELLS.contains(&name);
    if !plain || !exists(shell) {
        return None;
    }
    Some(Probe { program: shell.to_string(), args: vec!["-l".into(), "-c".into(), LOGIN_PROBE_SCRIPT.into()] })
}

/// The directories in the output of the login-shell probe. Only the text between marker lines counts: the last begin
/// marker wins (a banner may print the same line), the value is exactly one line, and a begin marker without an end
/// marker after it, or any other number of lines, gives an empty list. The value is split with the separator of `os`; an
/// entry is kept when it is an absolute path without a control character that `exists` accepts, exactly as written;
/// a repeated entry is dropped (the first wins) and the list ends after 64.
pub fn parse_login_path(os: Os, output: &[u8], exists: &dyn Fn(&str) -> bool) -> Vec<String> {
    let text = String::from_utf8_lossy(output);
    let lines: Vec<&str> = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    let Some(begin) = lines.iter().rposition(|line| *line == LOGIN_PROBE_BEGIN) else {
        return Vec::new();
    };
    let Some(end) = lines[begin + 1..].iter().position(|line| *line == LOGIN_PROBE_END).map(|at| begin + 1 + at) else {
        return Vec::new();
    };
    if end - begin != 2 {
        return Vec::new();
    }
    let mut kept = Dirs::new(os);
    for entry in lines[begin + 1].split(separator(os)) {
        if kept.len() == MAX_DIRS {
            break;
        }
        if platform::is_absolute_path(os, entry) && exists(entry) {
            kept.push(entry);
        }
    }
    kept.into_vec()
}

/// The separator of the entries of a `PATH`.
fn separator(os: Os) -> char {
    if os == Os::Windows { ';' } else { ':' }
}

/// A list of directories that keeps only absolute ones without a control character, each once (by text, ignoring case on
/// Windows), in the order they were offered.
struct Dirs {
    os: Os,
    seen: std::collections::HashSet<String>,
    list: Vec<String>,
}

impl Dirs {
    fn new(os: Os) -> Self {
        Self { os, seen: std::collections::HashSet::new(), list: Vec::new() }
    }

    fn len(&self) -> usize {
        self.list.len()
    }

    fn key(&self, dir: &str) -> String {
        if self.os == Os::Windows { dir.trim_end_matches(['\\', '/']).to_ascii_lowercase() } else { dir.to_string() }
    }

    /// Adds `dir` unless it is relative, holds a control character or is already there. True when it was added.
    fn push(&mut self, dir: &str) -> bool {
        if !platform::is_absolute_path(self.os, dir) || dir.chars().any(char::is_control) {
            return false;
        }
        if !self.seen.insert(self.key(dir)) {
            return false;
        }
        self.list.push(dir.to_string());
        true
    }

    fn into_vec(self) -> Vec<String> {
        self.list
    }
}

/// Finds the program of `spec`: the order is in the module comment. `override_path` is the path the person set (an empty
/// one counts as none): when it is set it is the only place looked at, and a set path that cannot be used is
/// [`Detection::Unusable`], never silently replaced by another one.
pub fn detect(spec: &IntegrationSpec, facts: &Facts<'_>, override_path: Option<&str>) -> Detection {
    if let Some(set) = override_path.filter(|set| !set.is_empty()) {
        return match usable(spec, facts, set, Place::Override) {
            Ok(found) => Detection::Found(found),
            Err(reason) => Detection::Unusable { path: set.to_string(), reason },
        };
    }
    let os = facts.os;
    let names: Vec<&str> = if os == Os::Windows { spec.windows_binaries } else { spec.binaries }
        .iter()
        .copied()
        .filter(|name| is_plain_name(name))
        .collect();
    let mut search = Search { spec, facts, names, seen: Dirs::new(os), searched: Vec::new(), blocked: None };

    let path_dirs = platform::search_dirs(os, facts.env);
    if let Some(found) = search.scan(&path_dirs, Place::Path) {
        return Detection::Found(found);
    }
    if os != Os::Windows {
        let login = (facts.login_path)();
        if let Some(found) = search.scan(&login, Place::LoginPath) {
            return Detection::Found(found);
        }
    }
    let fixed: Vec<String> = spec.fixed_dirs.iter().filter_map(|entry| expand_fixed(facts, entry)).collect();
    if let Some(found) = search.scan(&fixed, Place::FixedDir) {
        return Detection::Found(found);
    }
    match search.blocked {
        Some((path, reason)) => Detection::Unusable { path, reason },
        None => Detection::NotFound { searched: search.searched },
    }
}

/// The directories searched so far and the first file that was there but could not be used.
struct Search<'a, 'b> {
    spec: &'a IntegrationSpec,
    facts: &'a Facts<'b>,
    names: Vec<&'a str>,
    seen: Dirs,
    searched: Vec<String>,
    blocked: Option<(String, UnusableReason)>,
}

impl Search<'_, '_> {
    /// Looks in each new absolute directory of `dirs`, in order, for each name; the first usable file wins. A file that
    /// is there but unusable is remembered (the first one) and the search goes on: a later usable file wins over it.
    fn scan(&mut self, dirs: &[String], place: Place) -> Option<Found> {
        let os = self.facts.os;
        let pathext = (os == Os::Windows).then(|| pathext(self.facts.env));
        for dir in dirs {
            if !self.seen.push(dir) {
                continue;
            }
            self.searched.push(dir.clone());
            for name in &self.names {
                for candidate in platform::candidate_names(os, name, pathext.as_deref()) {
                    let path = platform::join_path(os, dir, &candidate);
                    match usable(self.spec, self.facts, &path, place) {
                        Ok(found) => return Some(found),
                        Err(UnusableReason::Missing) => {}
                        Err(reason) => {
                            if self.blocked.is_none() {
                                self.blocked = Some((path, reason));
                            }
                        }
                    }
                }
            }
        }
        None
    }
}

/// A program name that is a plain file name: not empty, no separator, no control character.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\']) && !name.chars().any(char::is_control)
}

/// The extensions to try on Windows: those of `PATHEXT` in its order that are programs ([`PATHEXT_PROGRAMS`]), in lower
/// case, joined by `;`; the default order when `PATHEXT` is unset, empty or holds none of them.
fn pathext(env: &dyn Fn(&str) -> Option<String>) -> String {
    let kept: Vec<String> = env("PATHEXT")
        .unwrap_or_default()
        .split(';')
        .map(|ext| ext.trim().to_ascii_lowercase())
        .filter(|ext| PATHEXT_PROGRAMS.contains(&ext.as_str()))
        .collect();
    if kept.is_empty() { PATHEXT_PROGRAMS.join(";") } else { kept.join(";") }
}

/// Whether the file at `path` can be the tool: absolute (and on Windows not a network or device path), `check` finds it
/// usable, and no one else can put another file in its place.
fn vet(facts: &Facts<'_>, path: &str) -> Result<(), UnusableReason> {
    if facts.os == Os::Windows && (path.starts_with(r"\\") || path.starts_with("//")) {
        return Err(UnusableReason::NetworkPath);
    }
    if !platform::is_absolute_path(facts.os, path) || path.chars().any(char::is_control) {
        return Err(UnusableReason::NotAbsolute);
    }
    match (facts.check)(path) {
        ProgramCheck::Usable if facts.os == Os::Windows => only_trusted(facts, path),
        ProgramCheck::Usable if writable_by_everyone(facts, path) => Err(UnusableReason::WritableByEveryone),
        ProgramCheck::Usable => Ok(()),
        ProgramCheck::Missing => Err(UnusableReason::Missing),
        ProgramCheck::NotAFile => Err(UnusableReason::NotAFile),
        ProgramCheck::NotExecutable => Err(UnusableReason::NotExecutable),
    }
}

const OTHERS_WRITE: u32 = 0o002;
const STICKY: u32 = 0o1000;

/// Whether anyone can put another file where `path` is: the file itself can be written by anyone (mode bit `o+w`), or
/// its directory or one above it (`o+w` without the sticky bit, which keeps others from replacing what they do not own,
/// as on a shared `/tmp`). The bits are injected: a host that cannot tell gives `None` and the rule does not apply.
fn writable_by_everyone(facts: &Facts<'_>, path: &str) -> bool {
    let file = (facts.mode_of)(path).is_some_and(|mode| mode & OTHERS_WRITE != 0);
    let dir = parent_dir(facts.os, path);
    file || replaceable(facts, &dir) || replaceable_above(facts, &dir)
}

/// The rule of Windows: the access rights of the file, of its directory and of every one above leave it to the trusted
/// accounts to exchange the program. Rights that cannot be read are a refusal.
fn only_trusted(facts: &Facts<'_>, path: &str) -> Result<(), UnusableReason> {
    acceptable((facts.rights)(path, Role::File))?;
    only_trusted_dir(facts, &parent_dir(facts.os, path))
}

/// [`only_trusted`] for a directory that holds programs and the ones above it.
fn only_trusted_dir(facts: &Facts<'_>, dir: &str) -> Result<(), UnusableReason> {
    acceptable((facts.rights)(dir, Role::Folder))?;
    dirs_above(facts.os, dir).try_for_each(|above| acceptable((facts.rights)(&above, Role::Above)))
}

fn acceptable(verdict: Verdict) -> Result<(), UnusableReason> {
    match verdict {
        Verdict::Fine => Ok(()),
        Verdict::WritableByOthers => Err(UnusableReason::WritableByOthers),
        Verdict::Unreadable => Err(UnusableReason::RightsUnreadable),
    }
}

/// Whether anyone can add a file to `dir`, sticky or not, or move `dir` away from a directory above it; on Windows,
/// whether its access rights leave that to another account or cannot be read. Such a directory is not one to look
/// programs up in.
pub fn others_can_add(facts: &Facts<'_>, dir: &str) -> bool {
    if facts.os == Os::Windows {
        return only_trusted_dir(facts, dir).is_err();
    }
    (facts.mode_of)(dir).is_some_and(|mode| mode & OTHERS_WRITE != 0) || replaceable_above(facts, dir)
}

fn replaceable(facts: &Facts<'_>, dir: &str) -> bool {
    (facts.mode_of)(dir).is_some_and(|mode| mode & OTHERS_WRITE != 0 && mode & STICKY == 0)
}

fn replaceable_above(facts: &Facts<'_>, dir: &str) -> bool {
    dirs_above(facts.os, dir).any(|above| replaceable(facts, &above))
}

/// The directories above `dir`, the nearest first and the root last.
fn dirs_above(os: Os, dir: &str) -> impl Iterator<Item = String> {
    let up = move |at: &String| Some(parent_dir(os, at)).filter(|up| !up.is_empty() && up != at);
    std::iter::successors(up(&dir.to_string()), up)
}

/// The directory of an absolute `path` (the whole text up to its last separator; the root itself for a file at the root).
fn parent_dir(os: Os, path: &str) -> String {
    let at = if os == Os::Windows { path.rfind(['\\', '/']) } else { path.rfind('/') };
    match at {
        // The root keeps its separator: `/` and `C:\`.
        Some(0) => path[..1].to_string(),
        Some(2) if os == Os::Windows => path[..3].to_string(),
        Some(at) => path[..at].to_string(),
        None => String::new(),
    }
}

/// Whether the file is a batch file that only a Windows command interpreter runs. Windows drops trailing dots and spaces
/// of a name.
fn is_batch(os: Os, path: &str) -> bool {
    let lower = path.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    os == Os::Windows && (lower.ends_with(".cmd") || lower.ends_with(".bat"))
}

/// The tool at `path`, when it and what it starts can be used. A batch file that the spec describes stands for the
/// program behind it; without that program it is unusable.
fn usable(spec: &IntegrationSpec, facts: &Facts<'_>, path: &str, place: Place) -> Result<Found, UnusableReason> {
    vet(facts, path)?;
    let os = facts.os;
    let wrapper = spec.batch_wrapper.filter(|_| is_batch(os, path));
    let (program, lead) = match wrapper {
        Some(wrapper) => (program_behind(path, wrapper.program).ok_or(UnusableReason::NoBundledProgram)?, wrapper.args),
        None => (path.to_string(), &[][..]),
    };
    if wrapper.is_some() {
        vet_program(facts, &program)?;
    }
    let batch = is_batch(os, &program);
    Ok(Found { path: path.to_string(), program, lead, dir: parent_dir(os, path), place, batch, version: None })
}

/// [`vet`] for the program behind a batch file: when it is not there as a program, the batch file is incomplete.
fn vet_program(facts: &Facts<'_>, program: &str) -> Result<(), UnusableReason> {
    vet(facts, program).map_err(|reason| match reason {
        UnusableReason::Missing | UnusableReason::NotAFile | UnusableReason::NotExecutable => {
            UnusableReason::NoBundledProgram
        }
        other => other,
    })
}

/// The file `name` in the folder above the folder of the Windows path `batch`, built from the folders of the path: a
/// `.` and a doubled separator are dropped and a `..` takes the folder before it away, as Windows reads them. `None`
/// when there is no such folder.
fn program_behind(batch: &str, name: &str) -> Option<String> {
    let (drive, rest) = batch.split_at_checked(2)?;
    let mut folders: Vec<&str> = Vec::new();
    for part in rest.split(['\\', '/']) {
        match part {
            "" | "." => {}
            ".." => drop(folders.pop()),
            part => folders.push(part),
        }
    }
    // The file itself and its folder.
    folders.pop()?;
    folders.pop()?;
    let above = folders.iter().fold(drive.to_string(), |path, folder| path + "\\" + folder);
    Some(above + "\\" + name)
}

/// A fixed directory of a spec with its variables expanded: `$HOME/` or `~/` at the start from the injected home, and
/// `%NAME%` from the environment. An entry with a variable that is not set (or is empty), another `$` or `~` form, an
/// unclosed `%`, or a result that is not an absolute path of this system, is left out.
fn expand_fixed(facts: &Facts<'_>, entry: &str) -> Option<String> {
    let os = facts.os;
    let mut out = String::new();
    let mut rest = entry;
    if let Some(tail) = entry.strip_prefix("$HOME/").or_else(|| entry.strip_prefix("~/")) {
        let home = facts.home.filter(|home| !home.is_empty())?;
        out.push_str(home.trim_end_matches(['/', '\\']));
        out.push('/');
        rest = tail;
    } else if entry.starts_with('$') || entry.starts_with('~') {
        return None;
    }
    while let Some(open) = rest.find('%') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after.find('%')?;
        let name = &after[..close];
        let valid = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return None;
        }
        out.push_str(&(facts.env)(name).filter(|value| !value.is_empty())?);
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    if os == Os::Windows {
        out = out.replace('/', "\\");
    }
    (platform::is_absolute_path(os, &out) && !out.chars().any(char::is_control)).then_some(out)
}

/// Looks at a found tool again, right before a run: true while the file, and the program behind it when that is another
/// one, is still a usable executable at the same absolute path that no one but the person's group can write to, false
/// once it is gone, has become a directory, is no longer executable or its place was opened to others. It narrows the gap
/// between the detection and the start; it does not close it (a file can still change between this look and the start),
/// which is why a tool's directory must not be writable by others in the first place.
pub fn recheck(found: &Found, facts: &Facts<'_>) -> bool {
    vet(facts, &found.path).is_ok() && (found.program == found.path || vet(facts, &found.program).is_ok())
}

/// The `PATH` of a child: the tool's directory first (so that a plugin or helper of the same family is found next to it),
/// then the directories of the process `PATH`, then those of the login shell's `PATH`. Absolute directories only, without
/// a control character, each once (the first wins, ignoring case on Windows), at most 64 in all, joined with the separator
/// of `os`. A relative or empty entry is dropped: it would make the child look in the current directory.
pub fn child_path(os: Os, tool_dir: &str, process_path: &str, login_path: &[String]) -> String {
    let mut dirs = Dirs::new(os);
    dirs.push(tool_dir);
    let process = process_path.split(separator(os)).map(|entry| entry.trim_matches('"'));
    for entry in process.chain(login_path.iter().map(String::as_str)) {
        if dirs.len() == MAX_DIRS {
            break;
        }
        dirs.push(entry);
    }
    dirs.into_vec().join(&separator(os).to_string())
}

/// The version probe of a found tool: its program and the arguments of the spec. The caller runs it through the
/// runner (with the time limit and the bounded output of any run) and hands standard output to [`read_version`].
pub fn version_probe(spec: &IntegrationSpec, found: &Found) -> Probe {
    let (program, args) = found.command(spec.version_probe.argv.iter().map(|arg| (*arg).to_string()));
    Probe { program, args }
}

/// The version in `stdout`, read by the spec's parser, without control or hidden characters and cut at 64 characters;
/// `None` when the parser finds none or nothing is left.
pub fn read_version(spec: &IntegrationSpec, stdout: &str) -> Option<String> {
    let version = (spec.version_probe.parse)(stdout)?;
    let clean = safetext::clean_chars(&version, VERSION_MAX_CHARS);
    let clean = clean.trim().to_string();
    (!clean.is_empty()).then_some(clean)
}
