// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Who can change a program on Windows: the owner and the access list of a file, of its folder and of the folders above.
//!
//! The question is whether another account of the computer can exchange a tool that holzWave starts as the person. It
//! can when it may write the file, put another file into its folder (or a library beside it), or move a folder above away
//! and put another one there. So the rights that count depend on the [`Role`] of the place:
//!
//! - the file and its own folder: no one but the trusted accounts may write, add, delete, change the rights or take the
//!   ownership. An entry for a single other account counts like one for a broad group, because that account could
//!   exchange the tool just as well;
//! - a folder above: a broad group may not delete or rename what is in it, delete it, change its rights or take its
//!   ownership. Adding something is fine there: `C:\` allows every signed-in account to make folders. An entry for a
//!   single other account is left to whoever administers the computer.
//!
//! Trusted are the person's own account, SYSTEM, the Administrators and the installer service of Windows; each of them
//! can do anything to the person's programs anyway, or is the person. The owner of every place has to be one of them,
//! since an owner can always change the rights. An entry that denies something never makes a place safe: it is skipped, so
//! the answer does not depend on the order of the entries. An entry that only counts for what is made in the folder later
//! is skipped as well. What cannot be read is never taken as safe.
//!
//! The decision ([`judge`]) is plain data and is tested on every system. The calls into Windows are in the private module
//! `os`, which reads the place behind a link and not the link.

/// What a place is for the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// The program itself.
    File,
    /// The folder that holds the program, or one that programs are looked up in.
    Folder,
    /// A folder above that one.
    Above,
}

/// What an entry of an access list does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// It allows the rights of its mask.
    Allow,
    /// It denies them.
    Deny,
    /// It is of a type that is not read here, so what it allows is not known.
    Unknown,
}

/// One entry of an access list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// What it does.
    pub kind: EntryKind,
    /// Whether it counts only for what is made in the folder later, and not for the folder.
    pub inherit_only: bool,
    /// The rights, as Windows numbers them.
    pub mask: u32,
    /// The account or group, as the text form of its SID; empty for an [`EntryKind::Unknown`] entry.
    pub sid: String,
}

/// Who owns a place and who may do what there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rights {
    /// The owner, as the text form of its SID.
    pub owner: String,
    /// The entries of the access list, or `None` when there is no list at all, which allows everyone everything.
    pub entries: Option<Vec<Entry>>,
}

/// The answer about one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Only trusted accounts can exchange the program here.
    Fine,
    /// Another account can.
    WritableByOthers,
    /// The rights could not be read, or hold something that is not understood.
    Unreadable,
}

/// Writing the data of a file; making a file in a folder.
const WRITE_DATA: u32 = 0x0000_0002;
/// Writing at the end of a file; making a folder in a folder.
const APPEND_DATA: u32 = 0x0000_0004;
/// Deleting or renaming anything in a folder.
const DELETE_CHILD: u32 = 0x0000_0040;
/// Deleting or renaming the place itself.
const DELETE: u32 = 0x0001_0000;
/// Changing the access list.
const WRITE_DAC: u32 = 0x0004_0000;
/// Taking the ownership.
const WRITE_OWNER: u32 = 0x0008_0000;
/// Everything, before Windows spells it out for the kind of object.
const GENERIC_ALL: u32 = 0x1000_0000;
/// Writing, before Windows spells it out for the kind of object.
const GENERIC_WRITE: u32 = 0x4000_0000;

/// SYSTEM, the Administrators and the installer service of Windows (TrustedInstaller), which owns the files of Windows.
const TRUSTED: [&str; 3] =
    ["S-1-5-18", "S-1-5-32-544", "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"];

/// The groups that hold accounts nobody chose for this program: Everyone, Authenticated Users, Users, Guests, Interactive,
/// Network, Anonymous, Local account, Local, and the two groups of all packaged apps.
const BROAD: [&str; 11] = [
    "S-1-1-0",
    "S-1-5-11",
    "S-1-5-32-545",
    "S-1-5-32-546",
    "S-1-5-4",
    "S-1-5-2",
    "S-1-5-7",
    "S-1-5-113",
    "S-1-2-0",
    "S-1-15-2-1",
    "S-1-15-2-2",
];

/// Whether `sid` is one of the [`BROAD`] groups, or the users or the guests of a domain (or of this computer).
fn is_broad(sid: &str) -> bool {
    BROAD.contains(&sid) || (sid.starts_with("S-1-5-21-") && (sid.ends_with("-513") || sid.ends_with("-514")))
}

/// The rights that let an account exchange the program, for a place of this role.
fn dangerous(role: Role) -> u32 {
    let exchange = DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_ALL;
    match role {
        Role::File => exchange | WRITE_DATA | APPEND_DATA | GENERIC_WRITE,
        Role::Folder => exchange | WRITE_DATA | APPEND_DATA | GENERIC_WRITE | DELETE_CHILD,
        Role::Above => exchange | DELETE_CHILD,
    }
}

/// Whether the place with these rights is safe for a program that the account `own` (the text form of its SID) starts. The
/// rules are in the module comment.
pub fn judge(role: Role, rights: &Rights, own: &str) -> Verdict {
    if own.is_empty() || rights.owner.is_empty() {
        return Verdict::Unreadable;
    }
    let trusted = |sid: &str| sid == own || TRUSTED.contains(&sid);
    if !trusted(&rights.owner) {
        return Verdict::WritableByOthers;
    }
    let Some(entries) = &rights.entries else { return Verdict::WritableByOthers };
    let mut verdict = Verdict::Fine;
    for entry in entries.iter().filter(|entry| !entry.inherit_only) {
        match entry.kind {
            EntryKind::Deny => {}
            EntryKind::Unknown => verdict = Verdict::Unreadable,
            EntryKind::Allow => {
                let other = !trusted(&entry.sid) && (role != Role::Above || is_broad(&entry.sid));
                if other && entry.mask & dangerous(role) != 0 {
                    return Verdict::WritableByOthers;
                }
            }
        }
    }
    verdict
}

/// Reads the rights of `path` (behind a link, of what it leads to) and judges them for the account of this process.
/// Anything that fails is [`Verdict::Unreadable`]. It reads the disk, so call it off the UI thread.
#[cfg(windows)]
pub fn look(path: &str, role: Role) -> Verdict {
    match (os::rights_of(path), os::own_user()) {
        (Ok(rights), Some(own)) => judge(role, &rights, own),
        _ => Verdict::Unreadable,
    }
}

/// The access lists are those of Windows; elsewhere the mode bits are asked and this never is.
#[cfg(not(windows))]
pub fn look(_path: &str, _role: Role) -> Verdict {
    Verdict::Unreadable
}

#[cfg(windows)]
mod os {
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::io;
    use std::mem::{offset_of, size_of, size_of_val};
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use std::ptr;
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        AclSizeInformation, GetAce, GetAclInformation, GetTokenInformation, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::{Entry, EntryKind, Rights};

    /// The types of the entries that are read (`ACCESS_ALLOWED_ACE_TYPE` and `ACCESS_DENIED_ACE_TYPE`); both have the
    /// layout of `ACCESS_ALLOWED_ACE`.
    const ALLOWED: u8 = 0;
    const DENIED: u8 = 1;
    /// The bytes of a SID before its sub authorities, the bytes of each of those, and the most there are.
    const SID_HEAD: usize = 8;
    const SUB_AUTHORITY: usize = 4;
    const MAX_SUB_AUTHORITIES: usize = 15;
    /// More characters than the text form of a SID can have.
    const MAX_SID_TEXT: usize = 256;

    fn odd(what: &'static str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, what)
    }

    /// Memory that Windows allocated for the caller to free; it is freed on every way out.
    struct Local(*mut c_void);

    impl Drop for Local {
        fn drop(&mut self) {
            // SAFETY: the pointer came from a call that hands over memory of `LocalAlloc` (or is null, which is allowed),
            // this is its only owner, and nothing uses it after the drop.
            unsafe { LocalFree(self.0) };
        }
    }

    /// The owner and the access list of a file or folder, of the target when `path` is a link.
    pub(super) fn rights_of(path: &str) -> io::Result<Rights> {
        // Only the right to read the access list is asked for. The flag is what lets a folder be opened.
        let place = OpenOptions::new()
            .access_mode(READ_CONTROL)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let mut owner: PSID = ptr::null_mut();
        let mut list: *mut ACL = ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: the handle is open until the end of this function, the four pointers that are given point to locals, and
        // the two that are null are for parts that are not asked for.
        let status = unsafe {
            GetSecurityInfo(
                place.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                &mut list,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        // The owner and the list point into the descriptor, so it is kept until both are read.
        let _descriptor = Local(descriptor);
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        if owner.is_null() {
            return Err(odd("the place has no owner"));
        }
        // SAFETY: the call succeeded, so `owner` is a valid SID inside the descriptor, which is still held.
        let owner = unsafe { sid_text(owner) }?;
        if list.is_null() {
            return Ok(Rights { owner, entries: None });
        }
        // SAFETY: the call succeeded, so `list` is a valid access list inside the descriptor, which is still held.
        let entries = unsafe { entries_of(list) }?;
        Ok(Rights { owner, entries: Some(entries) })
    }

    /// The entries of an access list.
    ///
    /// # Safety
    ///
    /// `list` points to a valid access list that stays in place during the call.
    unsafe fn entries_of(list: *const ACL) -> io::Result<Vec<Entry>> {
        let mut size = ACL_SIZE_INFORMATION::default();
        // SAFETY: the list is valid (the caller's promise), and the length given is the length of the local written to.
        let read = unsafe {
            GetAclInformation(
                list,
                (&raw mut size).cast(),
                size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        let (start, used) = (list as usize, size.AclBytesInUse as usize);
        let mut entries = Vec::new();
        for index in 0..size.AceCount {
            let mut at: *mut c_void = ptr::null_mut();
            // SAFETY: the list is valid, the index is below its count, and `at` is a local that receives a pointer.
            if unsafe { GetAce(list, index, &mut at) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // How many bytes of the list are left from the entry on.
            let room = (at as usize).checked_sub(start).and_then(|offset| used.checked_sub(offset)).unwrap_or(0);
            if room < size_of::<ACE_HEADER>() {
                return Err(odd("an entry is outside its list"));
            }
            // SAFETY: the header is inside the list (checked above); the read asks for no alignment.
            let header = unsafe { at.cast::<ACE_HEADER>().read_unaligned() };
            let length = usize::from(header.AceSize);
            if length > room {
                return Err(odd("an entry is longer than its list"));
            }
            let inherit_only = u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0;
            let kind = match header.AceType {
                ALLOWED => EntryKind::Allow,
                DENIED => EntryKind::Deny,
                _ => {
                    entries.push(Entry { kind: EntryKind::Unknown, inherit_only, mask: 0, sid: String::new() });
                    continue;
                }
            };
            let sid_at = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
            if length < sid_at + SID_HEAD {
                return Err(odd("an entry is too short"));
            }
            // SAFETY: the entry is longer than the offset of its SID (checked above), so the mask before it is inside.
            let mask = unsafe {
                at.cast::<u8>().add(offset_of!(ACCESS_ALLOWED_ACE, Mask)).cast::<u32>().read_unaligned()
            };
            // SAFETY: as above, and the first eight bytes of the SID are inside the entry. The second one is its count of
            // sub authorities.
            let (sid, subs) = unsafe {
                let sid = at.cast::<u8>().add(sid_at);
                (sid, usize::from(sid.add(1).read()))
            };
            if subs > MAX_SUB_AUTHORITIES || length < sid_at + SID_HEAD + subs * SUB_AUTHORITY {
                return Err(odd("the account of an entry is longer than the entry"));
            }
            // SAFETY: the whole SID is inside the entry (checked above), which stays in place during the call.
            let sid = unsafe { sid_text(sid.cast()) }?;
            entries.push(Entry { kind, inherit_only, mask, sid });
        }
        Ok(entries)
    }

    /// The text form of a SID.
    ///
    /// # Safety
    ///
    /// `sid` points to a whole SID that stays in place during the call.
    unsafe fn sid_text(sid: PSID) -> io::Result<String> {
        let mut text: *mut u16 = ptr::null_mut();
        // SAFETY: the SID is whole (the caller's promise; Windows checks its revision), and `text` is a local that receives
        // a new string.
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let _text = Local(text.cast());
        // SAFETY: the call succeeded, so `text` points to a string that ends in a NUL. The units are read one by one and
        // none after the NUL.
        let units: Vec<u16> =
            (0..MAX_SID_TEXT).map(|at| unsafe { text.add(at).read() }).take_while(|unit| *unit != 0).collect();
        String::from_utf16(&units).map_err(|_| odd("the account has no text form"))
    }

    /// The SID of the user this process runs as, read once; `None` when Windows does not say.
    pub(super) fn own_user() -> Option<&'static str> {
        static OWN: OnceLock<Option<String>> = OnceLock::new();
        OWN.get_or_init(|| read_own_user().ok()).as_deref()
    }

    fn read_own_user() -> io::Result<String> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: the handle of the own process is a constant that is always valid and never closed, and `token` is a local
        // that receives a new handle.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call succeeded, so the handle is new and has no other owner; `OwnedHandle` closes it on every way out.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        // A `TOKEN_USER` and, behind it, the SID it points to (68 bytes at most): 128 bytes hold both, aligned.
        let mut buffer = [0u64; 16];
        let mut used = 0;
        // SAFETY: the token is open, and the length given is the length of the buffer that is written to.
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
        // SAFETY: the call succeeded, so the buffer starts with a `TOKEN_USER`, for which it is large enough and aligned. Its
        // SID is in the same buffer, which is not moved before the last use here.
        unsafe { sid_text((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "S-1-5-21-1-2-3-1001";
    const OTHER: &str = "S-1-5-21-1-2-3-1002";
    const SYSTEM: &str = "S-1-5-18";
    const ADMINS: &str = "S-1-5-32-544";
    const INSTALLER: &str = TRUSTED[2];
    const USERS: &str = "S-1-5-32-545";
    const SIGNED_IN: &str = "S-1-5-11";
    const CREATOR: &str = "S-1-3-0";

    /// What `icacls` calls F, M and RX.
    const FULL: u32 = 0x001f_01ff;
    const MODIFY: u32 = 0x0013_01bf;
    const READ: u32 = 0x0012_00a9;
    const ROLES: [Role; 3] = [Role::File, Role::Folder, Role::Above];

    fn allow(sid: &str, mask: u32) -> Entry {
        Entry { kind: EntryKind::Allow, inherit_only: false, mask, sid: sid.to_owned() }
    }

    fn later(sid: &str, mask: u32) -> Entry {
        Entry { inherit_only: true, ..allow(sid, mask) }
    }

    fn rights(owner: &str, entries: &[Entry]) -> Rights {
        Rights { owner: owner.to_owned(), entries: Some(entries.to_vec()) }
    }

    /// The verdict about a place of the person with one more entry.
    fn with(role: Role, entry: Entry) -> Verdict {
        judge(role, &rights(ME, &[allow(SYSTEM, FULL), allow(ADMINS, FULL), allow(ME, FULL), entry]), ME)
    }

    #[test]
    fn a_broad_group_that_can_exchange_the_program_is_refused_by_the_role_of_the_place() {
        let everywhere = [DELETE, WRITE_DAC, WRITE_OWNER, GENERIC_ALL];
        let writing = [WRITE_DATA, APPEND_DATA, GENERIC_WRITE];
        for group in BROAD.into_iter().chain(["S-1-5-21-7-8-9-513", "S-1-5-21-7-8-9-514"]) {
            for right in everywhere {
                for role in ROLES {
                    assert_eq!(with(role, allow(group, READ | right)), Verdict::WritableByOthers, "{group} {right:#x} {role:?}");
                }
            }
            for right in writing {
                assert_eq!(with(Role::File, allow(group, right)), Verdict::WritableByOthers, "{group} {right:#x}");
                assert_eq!(with(Role::Folder, allow(group, right)), Verdict::WritableByOthers, "{group} {right:#x}");
                assert_eq!(with(Role::Above, allow(group, right)), Verdict::Fine, "{group} {right:#x}: a new folder beside");
            }
            assert_eq!(with(Role::Folder, allow(group, DELETE_CHILD)), Verdict::WritableByOthers);
            assert_eq!(with(Role::Above, allow(group, DELETE_CHILD)), Verdict::WritableByOthers);
            for role in ROLES {
                assert_eq!(with(role, allow(group, READ)), Verdict::Fine, "{group}: reading and starting");
                assert_eq!(with(role, later(group, FULL)), Verdict::Fine, "{group}: only what is made later");
            }
        }
    }

    #[test]
    fn the_trusted_accounts_may_do_anything_and_only_they_may_own_the_place() {
        for role in ROLES {
            for sid in [ME, SYSTEM, ADMINS, INSTALLER] {
                assert_eq!(judge(role, &rights(sid, &[allow(sid, FULL)]), ME), Verdict::Fine, "{sid} {role:?}");
            }
            for sid in [OTHER, USERS, "S-1-1-0", "S-1-5-80-0", "S-1-5-21-1-2-3-100", "S-1-5-21-1-2-3-10010"] {
                assert_eq!(judge(role, &rights(sid, &[allow(ME, FULL)]), ME), Verdict::WritableByOthers, "{sid} {role:?}");
            }
        }
    }

    #[test]
    fn a_single_other_account_counts_for_the_file_and_its_folder() {
        assert_eq!(with(Role::File, allow(OTHER, MODIFY)), Verdict::WritableByOthers);
        assert_eq!(with(Role::Folder, allow(OTHER, MODIFY)), Verdict::WritableByOthers);
        assert_eq!(with(Role::Above, allow(OTHER, MODIFY)), Verdict::Fine, "left to the administrator of the computer");
        assert_eq!(with(Role::File, allow(OTHER, READ)), Verdict::Fine);
    }

    #[test]
    fn a_deny_entry_never_makes_a_place_safe() {
        for sid in [USERS, "S-1-1-0", SIGNED_IN] {
            let deny = Entry { kind: EntryKind::Deny, ..allow(sid, FULL) };
            let place = rights(ME, &[deny.clone(), allow(USERS, MODIFY)]);
            assert_eq!(judge(Role::File, &place, ME), Verdict::WritableByOthers, "{sid}");
            assert_eq!(with(Role::File, deny), Verdict::Fine, "nor does it make one unsafe");
        }
    }

    #[test]
    fn what_is_missing_or_not_understood_is_refused() {
        for role in ROLES {
            let open = Rights { owner: ME.to_owned(), entries: None };
            assert_eq!(judge(role, &open, ME), Verdict::WritableByOthers, "no list allows everything");
            assert_eq!(judge(role, &rights(ME, &[]), ME), Verdict::Fine, "an empty list allows nothing");

            let unknown = Entry { kind: EntryKind::Unknown, ..allow("", 0) };
            assert_eq!(with(role, unknown.clone()), Verdict::Unreadable);
            let both = rights(ME, &[unknown, allow(USERS, FULL)]);
            assert_eq!(judge(role, &both, ME), Verdict::WritableByOthers, "what is known to be open is said");

            assert_eq!(judge(role, &rights("", &[]), ME), Verdict::Unreadable, "no owner");
            assert_eq!(judge(role, &rights(ME, &[]), ""), Verdict::Unreadable, "the own account is not known");
            assert_eq!(judge(role, &rights("", &[]), ""), Verdict::Unreadable);
        }
    }

    #[test]
    fn the_default_folders_of_windows_are_fine_and_a_self_made_one_on_the_drive_is_not() {
        // `C:\`: signed-in accounts may make folders, and what they make they may modify.
        let drive = rights(
            INSTALLER,
            &[
                allow(SIGNED_IN, APPEND_DATA),
                later(SIGNED_IN, MODIFY),
                allow(SYSTEM, FULL),
                allow(ADMINS, FULL),
                allow(USERS, READ),
            ],
        );
        assert_eq!(judge(Role::Above, &drive, ME), Verdict::Fine);
        assert_eq!(judge(Role::Folder, &drive, ME), Verdict::WritableByOthers, "a program does not belong right into it");

        // `C:\Program Files`, and a folder and a file an installer made in it.
        let programs = rights(
            INSTALLER,
            &[
                allow(INSTALLER, FULL),
                later(INSTALLER, GENERIC_ALL),
                allow(SYSTEM, MODIFY),
                later(SYSTEM, GENERIC_ALL),
                allow(ADMINS, MODIFY),
                later(ADMINS, GENERIC_ALL),
                allow(USERS, READ),
                later(USERS, 0xa000_0000),
                later(CREATOR, GENERIC_ALL),
                allow("S-1-15-2-1", READ),
                allow("S-1-15-2-2", READ),
            ],
        );
        for role in ROLES {
            assert_eq!(judge(role, &programs, ME), Verdict::Fine, "{role:?}");
        }
        let installed = rights(SYSTEM, &[allow(SYSTEM, FULL), allow(ADMINS, FULL), allow(USERS, READ)]);
        assert_eq!(judge(Role::File, &installed, ME), Verdict::Fine);

        // `%LOCALAPPDATA%` and what is in it.
        let profile = rights(ME, &[allow(SYSTEM, FULL), allow(ADMINS, FULL), allow(ME, FULL)]);
        for role in ROLES {
            assert_eq!(judge(role, &profile, ME), Verdict::Fine, "{role:?}");
            let foreign = judge(role, &profile, OTHER);
            assert_eq!(foreign, Verdict::WritableByOthers, "{role:?}: the folder of one person is not safe for another");
        }

        // `C:\Tools`, made by hand: it inherits that signed-in accounts may modify it.
        let tools = rights(
            ADMINS,
            &[allow(ADMINS, FULL), allow(SYSTEM, FULL), allow(USERS, READ), allow(SIGNED_IN, MODIFY)],
        );
        for role in ROLES {
            assert_eq!(judge(role, &tools, ME), Verdict::WritableByOthers, "{role:?}");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn elsewhere_nothing_is_taken_as_safe() {
        assert_eq!(look("/", Role::Above), Verdict::Unreadable);
    }
}
