// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! `holzwave-perf-probe tree PID`: the processes that belong to the app with the process id `PID`, as JSON on stdout.
//!
//! The measurement command (`scripts/perf-app.sh`) reads it; it is never part of a shipped build. On macOS an app's
//! WebKit helpers (web content, GPU, networking) are started by launchd and are no children of the app, so a process
//! belongs to the app when the system names the app as its responsible process, or when it is a descendant of the app
//! or of such a process. CPU time is user plus system time, memory is the physical footprint, wake-ups are the package
//! idle wake-ups (what Activity Monitor shows) with the interrupt wake-ups beside them.
//!
//! Exit status: 0 printed, 1 the process is not there, 2 wrong arguments or a system this tool cannot read.

use std::collections::{HashMap, HashSet};

/// One process as the system lists it, before anything is measured.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Listed {
    pid: i32,
    ppid: i32,
    /// The process id the system holds responsible for this one, or the pid itself when it says nothing.
    responsible: i32,
    name: String,
}

/// The role of a process in the figures: the app itself, one of its web engine helpers, or a program it started (a
/// shell, a command in a pane), which is listed and not summed.
fn role(pid: i32, root: i32, name: &str) -> &'static str {
    if pid == root {
        "app"
    } else if name.starts_with("com.apple.WebKit") {
        "webkit"
    } else {
        "child"
    }
}

/// The processes of the app `root`: itself, every process it is responsible for, and every descendant of those. Sorted by
/// pid; empty when `root` is not listed.
fn belonging(all: &[Listed], root: i32) -> Vec<Listed> {
    if !all.iter().any(|p| p.pid == root) {
        return Vec::new();
    }
    let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
    for p in all {
        children.entry(p.ppid).or_default().push(p.pid);
    }
    let mut chosen: HashSet<i32> = HashSet::from([root]);
    chosen.extend(all.iter().filter(|p| p.responsible == root).map(|p| p.pid));
    let mut open: Vec<i32> = chosen.iter().copied().collect();
    while let Some(pid) = open.pop() {
        for &child in children.get(&pid).into_iter().flatten() {
            if child > 1 && chosen.insert(child) {
                open.push(child);
            }
        }
    }
    let mut out: Vec<Listed> = all.iter().filter(|p| chosen.contains(&p.pid)).cloned().collect();
    out.sort_by_key(|p| p.pid);
    out
}

/// Mach time units to milliseconds: the system gives CPU time in units of `numer / denom` nanoseconds.
fn mach_to_ms(units: u64, numer: u32, denom: u32) -> f64 {
    if denom == 0 {
        return 0.0;
    }
    units as f64 * f64::from(numer) / f64::from(denom) / 1_000_000.0
}

/// A string as a JSON string literal.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What was measured of one process.
struct Measured {
    listed: Listed,
    cpu_ms: f64,
    idle_wakeups: u64,
    interrupt_wakeups: u64,
    footprint_bytes: u64,
}

fn to_json(root: i32, processes: &[Measured]) -> String {
    let rows: Vec<String> = processes
        .iter()
        .map(|m| {
            format!(
                "{{\"pid\":{},\"ppid\":{},\"name\":{},\"role\":\"{}\",\"cpuMs\":{:.3},\"idleWakeups\":{},\"interruptWakeups\":{},\"footprintBytes\":{}}}",
                m.listed.pid,
                m.listed.ppid,
                json_string(&m.listed.name),
                role(m.listed.pid, root, &m.listed.name),
                m.cpu_ms,
                m.idle_wakeups,
                m.interrupt_wakeups,
                m.footprint_bytes
            )
        })
        .collect();
    format!("[{}]", rows.join(","))
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::c_void;

    use super::{Listed, Measured, mach_to_ms};

    // Declared by no crate the workspace holds: the system's answer to "which process is responsible for this one", the
    // same grouping Activity Monitor shows. It is exported by libSystem.
    unsafe extern "C" {
        fn responsibility_get_pid_responsible_for_pid(pid: libc::pid_t) -> libc::pid_t;
    }

    fn pids() -> Vec<i32> {
        // SAFETY: a null buffer of size 0 asks for the number of processes and writes nothing.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        let Ok(count) = usize::try_from(count) else { return Vec::new() };
        // Room for processes that start between the two calls.
        let mut buffer = vec![0_i32; count + 512];
        let bytes = i32::try_from(buffer.len() * size_of::<i32>()).unwrap_or(i32::MAX);
        // SAFETY: the buffer is valid for `bytes` bytes and the call writes no more than that.
        let filled = unsafe { libc::proc_listallpids(buffer.as_mut_ptr().cast::<c_void>(), bytes) };
        buffer.truncate(usize::try_from(filled).unwrap_or(0));
        buffer.retain(|&pid| pid > 0);
        buffer
    }

    fn name_of(pid: i32) -> Option<String> {
        let mut buffer = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: the buffer is valid for the size that is passed.
        let n = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast::<c_void>(), buffer.len() as u32) };
        let n = usize::try_from(n).ok().filter(|&n| n > 0)?;
        let path = String::from_utf8_lossy(&buffer[..n]);
        Some(path.rsplit('/').next().unwrap_or_default().to_owned())
    }

    fn parent_of(pid: i32) -> Option<i32> {
        // SAFETY: an all-zero `proc_bsdinfo` is a valid value of this plain C struct.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: the struct is valid for `size` bytes, which is what the flavor writes.
        let n = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, std::ptr::from_mut(&mut info).cast::<c_void>(), size)
        };
        (n == size).then_some(info.pbi_ppid as i32)
    }

    pub fn list() -> Vec<Listed> {
        pids()
            .into_iter()
            .filter_map(|pid| {
                // A process of another user that cannot be read, or one that ended meanwhile, is left out.
                let ppid = parent_of(pid)?;
                let name = name_of(pid)?;
                // SAFETY: the call takes a process id by value and returns one.
                let responsible = unsafe { responsibility_get_pid_responsible_for_pid(pid) };
                let responsible = if responsible > 0 { responsible } else { pid };
                Some(Listed { pid, ppid, responsible, name })
            })
            .collect()
    }

    #[allow(deprecated)] // libc points at another crate for mach calls; one struct of two numbers does not need it.
    fn timebase() -> (u32, u32) {
        let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: the struct is valid and the call only fills it.
        let status = unsafe { libc::mach_timebase_info(&mut info) };
        if status == 0 { (info.numer, info.denom) } else { (0, 0) }
    }

    pub fn measure(listed: Vec<Listed>) -> Result<Vec<Measured>, &'static str> {
        let (numer, denom) = timebase();
        if denom == 0 {
            return Err("the system gives no time base");
        }
        Ok(listed
            .into_iter()
            .filter_map(|p| {
                // SAFETY: an all-zero `rusage_info_v4` is a valid value of this plain C struct.
                let mut usage: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
                // SAFETY: the flavor RUSAGE_INFO_V4 writes exactly a `rusage_info_v4` into the buffer.
                let status = unsafe {
                    libc::proc_pid_rusage(
                        p.pid,
                        libc::RUSAGE_INFO_V4,
                        std::ptr::from_mut(&mut usage).cast::<libc::rusage_info_t>(),
                    )
                };
                (status == 0).then(|| Measured {
                    listed: p,
                    cpu_ms: mach_to_ms(usage.ri_user_time.saturating_add(usage.ri_system_time), numer, denom),
                    idle_wakeups: usage.ri_pkg_idle_wkups,
                    interrupt_wakeups: usage.ri_interrupt_wkups,
                    footprint_bytes: usage.ri_phys_footprint,
                })
            })
            .collect())
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use super::{Listed, Measured};

    pub fn list() -> Vec<Listed> {
        Vec::new()
    }

    pub fn measure(_listed: Vec<Listed>) -> Result<Vec<Measured>, &'static str> {
        Err("unsupported on this system")
    }
}

fn run(args: &[String]) -> Result<String, (u8, String)> {
    let usage = || (2, "usage: holzwave-perf-probe tree PID".to_owned());
    let [command, pid] = args else { return Err(usage()) };
    if command != "tree" {
        return Err(usage());
    }
    let root: i32 = pid.parse().ok().filter(|&p| p > 1).ok_or_else(usage)?;
    if !cfg!(target_os = "macos") {
        return Err((2, "unsupported on this system".to_owned()));
    }
    let chosen = belonging(&system::list(), root);
    let measured = system::measure(chosen).map_err(|why| (2, why.to_owned()))?;
    if !measured.iter().any(|m| m.listed.pid == root) {
        return Err((1, "no such process".to_owned()));
    }
    Ok(to_json(root, &measured))
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(json) => {
            println!("{json}");
            std::process::ExitCode::SUCCESS
        }
        Err((status, why)) => {
            eprintln!("holzwave-perf-probe: {why}");
            std::process::ExitCode::from(status)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(pid: i32, ppid: i32, responsible: i32, name: &str) -> Listed {
        Listed { pid, ppid, responsible, name: name.to_owned() }
    }

    #[test]
    fn helpers_started_by_the_system_and_descendants_belong_to_the_app() {
        let all = [
            listed(10, 1, 10, "holzwave-app"),
            // Started by launchd, the app is responsible.
            listed(11, 1, 10, "com.apple.WebKit.WebContent"),
            listed(12, 1, 10, "com.apple.WebKit.GPU"),
            // A shell of a pane and a command in it.
            listed(20, 10, 10, "sh"),
            listed(21, 20, 21, "yes"),
            // Another app and its helper.
            listed(30, 1, 30, "other"),
            listed(31, 1, 30, "com.apple.WebKit.WebContent"),
        ];
        let chosen: Vec<i32> = belonging(&all, 10).iter().map(|p| p.pid).collect();
        assert_eq!(chosen, [10, 11, 12, 20, 21]);
        assert!(belonging(&all, 99).is_empty(), "a process that is not there has no tree");
    }

    #[test]
    fn roles_separate_the_app_its_web_processes_and_its_programs() {
        assert_eq!(role(10, 10, "holzwave-app"), "app");
        assert_eq!(role(11, 10, "com.apple.WebKit.Networking"), "webkit");
        assert_eq!(role(20, 10, "sh"), "child");
    }

    #[test]
    fn mach_time_is_converted_with_the_time_base() {
        // Apple silicon: 24 MHz, 125/3 nanoseconds a unit.
        assert!((mach_to_ms(24_000_000, 125, 3) - 1000.0).abs() < 1e-9);
        // Intel: one nanosecond a unit.
        assert!((mach_to_ms(1_500_000, 1, 1) - 1.5).abs() < 1e-9);
        assert_eq!(mach_to_ms(5, 1, 0), 0.0);
    }

    #[test]
    fn a_name_is_escaped_in_the_json() {
        assert_eq!(json_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\u000a\"");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn this_process_is_measured_with_a_footprint_and_cpu_time() {
        let me = i32::try_from(std::process::id()).expect("a pid");
        let measured = system::measure(belonging(&system::list(), me)).expect("a time base");
        let own = measured.iter().find(|m| m.listed.pid == me).expect("this process");
        assert!(own.footprint_bytes > 0);
        assert!(own.cpu_ms > 0.0);
    }
}
