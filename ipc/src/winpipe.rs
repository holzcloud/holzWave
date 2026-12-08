// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What keeps the pipe of `wsh` on Windows between the app and its own user.
//!
//! The pipes of Windows share one namespace for the whole machine. So the app creates its pipe with a security
//! descriptor that names its own user and nobody else, and `wsh` asks which process serves the pipe and goes on only
//! when that process runs as the same user. What does not need Windows (the text of the descriptor and the decision) is
//! tested everywhere; the calls into Windows are in [`os`], which has been compiled, not run.

use std::io;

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

#[cfg(windows)]
pub(crate) use os::{check_server_owner, owner_only};

#[cfg(windows)]
mod os {
    use std::io;
    use std::mem::size_of_val;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use std::ptr;

    use interprocess::local_socket::Stream;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    use widestring::{U16CStr, U16CString};
    use windows_sys::Win32::Foundation::{HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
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
    use super::*;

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
