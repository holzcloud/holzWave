// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What keeps the pipe of `wsh` on Windows between the app and its own user, and what gives its reads a limit of time.
//!
//! The pipes of Windows share one namespace for the whole machine. So the app creates its pipe with a security
//! descriptor that names its own user and nobody else, and `wsh` asks which process serves the pipe and goes on only
//! when that process runs as the same user.
//!
//! A read of a pipe has no timeout, so the server looks into the pipe until something is there and only then reads
//! ([`wait`]).
//!
//! What does not need Windows (the text of the descriptor, the decision and the rule of the wait) is tested everywhere; the
//! calls into Windows are in [`os`], which has been compiled, not run.

use std::io;
use std::time::{Duration, Instant};

use crate::FOREIGN_SERVER;

/// The most sub authorities a SID has.
const MAX_SUB_AUTHORITIES: usize = 15;

/// Whether `text` is a SID of a user in its string form: `S-1-`, the identifier authority and one to fifteen sub
/// authorities, all decimal. Nothing else goes into the descriptor, so a value cannot add an entry of its own.
fn is_sid(text: &str) -> bool {
    let number = |part: &str, max: u64| part.bytes().all(|b| b.is_ascii_digit()) && part.parse::<u64>().is_ok_and(|n| n <= max);
    let Some(rest) = text.strip_prefix("S-1-") else { return false };
    let mut parts = rest.split('-');
    let authority = parts.next().is_some_and(|part| number(part, (1 << 48) - 1));
    let subs: Vec<&str> = parts.collect();
    authority && (1..=MAX_SUB_AUTHORITIES).contains(&subs.len()) && subs.iter().all(|part| number(part, u64::from(u32::MAX)))
}

/// The security descriptor of the pipe in the string form of Windows (SDDL): a protected list of access rules that first
/// denies everyone who signed in over the network (`NU`) and then allows the one user `sid`. Whoever is not named gets
/// nothing. It names no owner and no group, so Windows takes those of the process.
fn owner_only_sddl(sid: &str) -> io::Result<String> {
    if !is_sid(sid) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Windows gave no usable user id"));
    }
    Ok(format!("D:P(D;;GA;;;NU)(A;;GA;;;{sid})"))
}

/// Whether two SIDs in their string form are one user. Windows writes a SID in one way only.
fn same_user(own: &str, server: &str) -> bool {
    is_sid(own) && own == server
}

/// The decision of the client: only a server that was shown to run as its own user is talked to. A user that cannot be
/// read counts as another one; Windows does not let a user look into the processes of another.
fn verdict(own: io::Result<String>, server: io::Result<String>) -> io::Result<()> {
    match (own, server) {
        (Ok(own), Ok(server)) if same_user(&own, &server) => Ok(()),
        _ => Err(io::Error::new(io::ErrorKind::PermissionDenied, FOREIGN_SERVER)),
    }
}

/// The pause between two looks into the pipe.
const STEP: Duration = Duration::from_millis(15);

/// What one look into a pipe shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    Nothing,
    Data,
    /// The client is gone and everything it sent was read.
    End,
}

/// How a wait for a pipe ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Waited {
    Data,
    End,
    TimedOut,
    Stopped,
}

/// What the answer of Windows, the number of bytes that can be read, says. A broken pipe is the end, as it is for a read.
fn look_of(waiting: io::Result<u32>) -> io::Result<Look> {
    match waiting {
        Ok(0) => Ok(Look::Nothing),
        Ok(_) => Ok(Look::Data),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(Look::End),
        Err(e) => Err(e),
    }
}

/// Look until there is data or the end, `stop` says so or `until` has come (never, when it is `None`). The first look comes
/// at once and the next ones a [`STEP`] apart; the last one is at `until`, not before and not after.
fn wait(
    mut look: impl FnMut() -> io::Result<Look>,
    until: Option<Instant>,
    stop: impl Fn() -> bool,
    now: impl Fn() -> Instant,
    pause: impl Fn(Duration),
) -> io::Result<Waited> {
    loop {
        match look()? {
            Look::Data => return Ok(Waited::Data),
            Look::End => return Ok(Waited::End),
            Look::Nothing => {}
        }
        if stop() {
            return Ok(Waited::Stopped);
        }
        let left = until.map_or(STEP, |until| until.saturating_duration_since(now()));
        if left.is_zero() {
            return Ok(Waited::TimedOut);
        }
        pause(left.min(STEP));
    }
}

#[cfg(windows)]
pub(crate) use os::{check_server_owner, owner_only, wait_for_data};

#[cfg(windows)]
mod os {
    use std::io;
    use std::mem::size_of_val;
    use std::os::windows::io::{AsHandle as _, AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use std::ptr;
    use std::thread;
    use std::time::Instant;

    use interprocess::local_socket::{RecvHalf, Stream};
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    use widestring::{U16CStr, U16CString};
    use windows_sys::Win32::Foundation::{HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// The descriptor of [`super::owner_only_sddl`] for the user of this process.
    pub(crate) fn owner_only() -> io::Result<SecurityDescriptor> {
        let sddl = U16CString::from_str(super::owner_only_sddl(&own_user()?)?).map_err(io::Error::other)?;
        SecurityDescriptor::deserialize(&sddl)
    }

    /// Refuse a connected pipe whose server does not run as the user of this process. To be called before anything is
    /// written to it.
    pub(crate) fn check_server_owner(stream: &Stream) -> io::Result<()> {
        let Stream::NamedPipe(pipe) = stream;
        let server = pipe.inner().server_process_id().and_then(user_of_process);
        super::verdict(own_user(), server)
    }

    /// Wait until something can be read from `recv` or the client is gone, by the rule of [`super::wait`].
    pub(crate) fn wait_for_data(recv: &RecvHalf, until: Option<Instant>, stop: &dyn Fn() -> bool) -> io::Result<super::Waited> {
        super::wait(|| super::look_of(waiting_bytes(recv)), until, stop, Instant::now, thread::sleep)
    }

    /// How many bytes can be read from `recv` without waiting.
    fn waiting_bytes(recv: &RecvHalf) -> io::Result<u32> {
        let RecvHalf::NamedPipe(pipe) = recv;
        let mut waiting = 0;
        // SAFETY: the handle is borrowed from `pipe` and stays open during the call. No buffer is given (null with the length
        // zero), the two other counts may be null, and `waiting` is a local that receives the number.
        let asked = unsafe {
            PeekNamedPipe(
                pipe.as_handle().as_raw_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut waiting,
                ptr::null_mut(),
            )
        };
        if asked == 0 { Err(io::Error::last_os_error()) } else { Ok(waiting) }
    }

    /// The SID of the user this process runs as.
    fn own_user() -> io::Result<String> {
        // SAFETY: the call has no arguments. It returns a pseudo handle that is always valid and is never closed.
        user_of(unsafe { GetCurrentProcess() })
    }

    /// The SID of the user the process `id` runs as.
    fn user_of_process(id: u32) -> io::Result<String> {
        // SAFETY: the call takes no pointers. It returns null or a new handle to the process.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the process handle is new and has no other owner; `OwnedHandle` closes it on every path out of here.
        let process = unsafe { OwnedHandle::from_raw_handle(process) };
        user_of(process.as_raw_handle())
    }

    /// The SID of the user in the token of `process`, a handle that stays open during the call.
    fn user_of(process: HANDLE) -> io::Result<String> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: `process` is open (see above) and `token` is a local that receives a new handle.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call succeeded, so the token handle is new and has no other owner; `OwnedHandle` closes it on every
        // path out of here.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };

        // A `TOKEN_USER` and, behind it, the SID it points to (68 bytes at most): 128 bytes hold both, aligned.
        let mut buffer = [0u64; 16];
        let mut used = 0;
        // SAFETY: the token handle is open, and the length given is the length of the buffer that is written to.
        let read = unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size_of_val(&buffer) as u32,
                &mut used,
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call succeeded, so the buffer starts with a `TOKEN_USER`, for which it is aligned. Its SID pointer
        // points into the same buffer, which is not moved before the last use below.
        let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };

        let mut text = ptr::null_mut();
        // SAFETY: `sid` is valid (see above) and `text` is a local that receives a new string.
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call succeeded, so `text` points to a string that ends in a NUL; it is copied before it is freed.
        let user = unsafe { U16CStr::from_ptr_str(text) }.to_string();
        // SAFETY: Windows allocated `text` with `LocalAlloc` for the caller to free, and it is not used again.
        unsafe { LocalFree(text.cast()) };
        user.map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    /// A clock that only the pauses of the wait move on. `look` and `stop` get the time that has passed. Answers how the wait
    /// ended, when, and every pause it made.
    fn waited(
        look: impl Fn(Duration) -> io::Result<Look>,
        until: Option<Duration>,
        stop: impl Fn(Duration) -> bool,
    ) -> (io::Result<Waited>, Duration, Vec<Duration>) {
        let start = Instant::now();
        let (passed, pauses) = (Cell::new(Duration::ZERO), RefCell::new(Vec::new()));
        let ended = wait(
            || look(passed.get()),
            until.map(|until| start + until),
            || stop(passed.get()),
            || start + passed.get(),
            |time| {
                assert!(passed.get() < Duration::from_secs(60), "the wait does not end");
                passed.set(passed.get() + time);
                pauses.borrow_mut().push(time);
            },
        );
        (ended, passed.get(), pauses.into_inner())
    }

    const LIMIT: Duration = Duration::from_millis(100);

    #[test]
    fn data_or_the_end_that_is_there_ends_the_wait_without_a_pause() {
        for (look, expect) in [(Look::Data, Waited::Data), (Look::End, Waited::End)] {
            // Also when the time is over or the stop is set already: what has arrived is read.
            for (until, stop) in [(Some(LIMIT), false), (Some(Duration::ZERO), true), (None, true)] {
                let (ended, passed, pauses) = waited(|_| Ok(look), until, |_| stop);
                assert_eq!((ended.unwrap(), passed, pauses.len()), (expect, Duration::ZERO, 0));
            }
        }
    }

    #[test]
    fn data_or_the_end_that_comes_later_is_seen_within_one_step() {
        for (look, expect) in [(Look::Data, Waited::Data), (Look::End, Waited::End)] {
            let comes = Duration::from_millis(50);
            let (ended, passed, _) = waited(|at| Ok(if at >= comes { look } else { Look::Nothing }), Some(LIMIT), |_| false);
            assert_eq!(ended.unwrap(), expect);
            assert!(passed >= comes && passed < comes + STEP, "{passed:?}");
        }
    }

    #[test]
    fn silence_ends_the_wait_at_the_deadline_and_not_before() {
        for limit in [Duration::ZERO, Duration::from_millis(1), STEP, LIMIT, Duration::from_secs(10)] {
            let (ended, passed, pauses) = waited(|_| Ok(Look::Nothing), Some(limit), |_| false);
            assert_eq!((ended.unwrap(), passed), (Waited::TimedOut, limit));
            assert!(pauses.iter().all(|pause| !pause.is_zero() && *pause <= STEP), "{pauses:?}");
        }
        // What arrives at the last moment is still taken.
        let (ended, _, _) = waited(|at| Ok(if at >= LIMIT { Look::Data } else { Look::Nothing }), Some(LIMIT), |_| false);
        assert_eq!(ended.unwrap(), Waited::Data);
    }

    #[test]
    fn a_stop_ends_the_wait_within_one_step() {
        let set = Duration::from_secs(1);
        for until in [None, Some(Duration::from_secs(10))] {
            let (ended, passed, _) = waited(|_| Ok(Look::Nothing), until, |at| at >= set);
            assert_eq!(ended.unwrap(), Waited::Stopped);
            assert!(passed >= set && passed < set + STEP, "{passed:?}");
        }
    }

    #[test]
    fn an_error_of_a_look_is_passed_on() {
        let broken = |_| Err(io::Error::from(io::ErrorKind::PermissionDenied));
        let (ended, passed, _) = waited(broken, Some(LIMIT), |_| false);
        assert_eq!((ended.unwrap_err().kind(), passed), (io::ErrorKind::PermissionDenied, Duration::ZERO));
    }

    #[test]
    fn a_broken_pipe_is_the_end_and_any_other_error_is_one() {
        assert_eq!(look_of(Ok(0)).unwrap(), Look::Nothing);
        assert_eq!(look_of(Ok(1)).unwrap(), Look::Data);
        assert_eq!(look_of(Err(io::ErrorKind::BrokenPipe.into())).unwrap(), Look::End);
        assert_eq!(look_of(Err(io::ErrorKind::InvalidInput.into())).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    const ME: &str = "S-1-5-21-1-2-3-1001";

    #[test]
    fn the_descriptor_denies_network_logons_and_then_allows_only_the_owner() {
        assert_eq!(owner_only_sddl(ME).unwrap(), "D:P(D;;GA;;;NU)(A;;GA;;;S-1-5-21-1-2-3-1001)");
    }

    #[test]
    fn only_a_sid_goes_into_the_descriptor() {
        for good in ["S-1-5-18", "S-1-12-1-4294967295-2-3-4", "S-1-5-1-2-3-4-5-6-7-8-9-10-11-12-13-14-15"] {
            assert!(owner_only_sddl(good).is_ok(), "{good:?}");
        }
        for bad in [
            "",
            "WD",
            "S-1",
            "S-1-",
            "S-1-5",
            "S-2-5-18",
            "s-1-5-18",
            " S-1-5-18",
            "S-1-5-18 ",
            "S-1-5-18\0",
            "S-1-5-21-",
            "S-1-5--21",
            "S-1-5-+1",
            "S-1-5-4294967296",
            "S-1-281474976710656-1",
            "S-1-5-18)(A;;GA;;;WD",
            "S-1-5-1-2-3-4-5-6-7-8-9-10-11-12-13-14-15-16",
        ] {
            assert!(owner_only_sddl(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_same_user_is_only_the_same_sid() {
        assert!(same_user(ME, ME));
        for other in ["S-1-5-21-1-2-3-1002", "S-1-5-21-1-2-3-100", "S-1-5-21-1-2-3-10010", "S-1-5-18", ""] {
            assert!(!same_user(ME, other), "{other:?}");
            assert!(!same_user(other, ME), "{other:?}");
        }
        assert!(!same_user("", ""), "two things that are no SID are not one user");
    }

    #[test]
    fn a_server_that_is_not_shown_to_be_ours_is_refused() {
        let me = || Ok(ME.to_owned());
        let denied = || Err(io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(verdict(me(), me()).is_ok());
        for refused in [
            verdict(me(), Ok("S-1-5-21-1-2-3-1002".to_owned())),
            verdict(me(), denied()),
            verdict(denied(), me()),
            verdict(denied(), denied()),
        ] {
            let error = refused.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(error.to_string(), FOREIGN_SERVER);
        }
    }
}
