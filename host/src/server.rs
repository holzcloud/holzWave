// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The link of this device to a holzWave server, on the host side: the address and device id in `server_link.json`, the device
//! token in the keychain, the sign-in that gets one, and the view the page reads.
//!
//! The rules of the token and of the wait are in the core ([`holzwave_core::server_link`], [`holzwave_core::server_signin`]); this
//! file keeps the facts of one device:
//!
//! * **One server per device.** The link file holds one address. While a token is kept, a sign-in at another address is refused
//!   until `Sign out`.
//! * **The token is only in the keychain** (`server:token`). It is read for one request and dropped; the view and every answer of
//!   this file have no member that could hold it, and every failure is a fixed sentence.
//! * **Sign out forgets the token and keeps the address**, so the next sign-in goes straight to the code. It asks the server to
//!   end this device's sign-in first, best effort: a server that cannot be reached does not keep the person signed in here.
//! * **A token the server refuses is forgotten.** The view then reads as not signed in.
//! * **The same installation keeps one device.** Each start sends a value derived from a seed in `server_install.json` (a file of
//!   this computer that is never synced, see [`holzwave_core::server_install`]). Only once the new token is in the keychain and
//!   the link file is written is the server told so (`kept`), and only after it answered is the earlier device of this
//!   computer ended here. A sign-in that is not kept is never confirmed. A confirmation that did not get through waits in
//!   memory and is sent again with the next [`ServerRuntime::refresh`], until a sign-out, a refused token, a newer kept sign-in
//!   or a cancel drops it.
//! * **A locked secret store** (the Android vault) is `locked`: no request is made, nothing is changed, and the next call after
//!   the unlock works.
//!
//! Every network call here blocks, up to the bound of the core's agent, and a certificate check by the platform's verifier can
//! take long: callers run them off the main thread. No lock of this file is held across a network call.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use holzwave_core::remote::hub::{Endpoint, Hub, HubOptions};
use holzwave_core::secrets::SecretStore;
use holzwave_core::server_install;
use holzwave_core::server_link::{Fault, LinkFileError, Origin, ServerLinkFile, Token, token_clear, token_load, token_save};
use holzwave_core::server_signin::{self as signin, Client, Grant, Poll, SignInError};
use serde::Serialize;

use crate::locked::{SECRETS_LOCKED, is_locked};

/// The most characters of the device name that is sent.
const MAX_NAME: usize = holzwave_core::server_link::MAX_NAME;

/// What a refusal to sign in at a second server says.
pub const OTHER_SERVER: &str = "This device is signed in to another server. Sign out first.";
/// What a token that cannot be put into the keychain says.
pub const NOT_KEPT: &str = "The sign-in could not be saved in the keychain.";
/// What a token that cannot be taken out of the keychain says.
pub const NOT_FORGOTTEN: &str = "The sign-in could not be removed from the keychain.";
/// What a keychain that cannot be read says.
pub const KEYCHAIN: &str = "The keychain could not be read.";
/// What a sync that needs the server says while this device is not signed in.
pub const NOT_SIGNED_IN: &str = "Sign in to the server first.";

/// What the page reads of the link. No member holds a secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ServerView {
    /// `signed_out`, `signing_in`, `signed_in` or `unreachable`.
    pub state: &'static str,
    /// The server's address, `https://host[:port]`; empty when this device never linked one. Kept after `Sign out`.
    pub url: String,
    /// The name of this device on the server (before a sign-in, the name that would be sent).
    pub name: String,
    /// The secret store is locked: the token cannot be read, so nothing is asked of the server until the unlock.
    pub locked: bool,
    /// The sync target is on at the server, as the last answer said.
    pub sync_on: bool,
    /// The remote sessions are on at the server, as the last answer said.
    pub remote_on: bool,
    /// The fixed sentence of the last failure, if there is one.
    pub error: Option<String>,
}

/// What the page needs to show a sign-in that started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SignInView {
    /// The code the person compares with the page the server shows, `XXXX-XXXX`.
    pub code: String,
    /// The address to open in the system browser (through `open_url`).
    pub url: String,
    /// Seconds the code lives.
    pub expires_in: u64,
    /// Seconds to leave between two polls.
    pub interval: u64,
}

/// How the wait stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SignInPoll {
    /// `pending`, `approved`, `denied`, `expired`, `too_many`, `off`, `certificate` or `unreachable`.
    pub state: &'static str,
    /// Seconds to leave before the next poll.
    pub interval: u64,
}

/// Why the credential cannot be had now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// The secret store is locked.
    Locked,
    /// This device holds no sign-in.
    SignedOut,
    /// The keychain cannot be read.
    Keychain,
}

impl Unavailable {
    /// The fixed sentence.
    pub fn sentence(self) -> &'static str {
        match self {
            Unavailable::Locked => SECRETS_LOCKED,
            Unavailable::SignedOut => NOT_SIGNED_IN,
            Unavailable::Keychain => KEYCHAIN,
        }
    }
}

/// What the last request to the server found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    Unknown,
    Reachable,
    Unreachable,
}

/// What the last answers said, kept only for the view.
struct Seen {
    reach: Reach,
    sync_on: bool,
    remote_on: bool,
    error: Option<String>,
}

impl Seen {
    const NONE: Seen = Seen { reach: Reach::Unknown, sync_on: false, remote_on: false, error: None };
}

/// A sign-in that is waiting for the person.
struct Pending {
    grant: Grant,
    origin: String,
    name: String,
}

/// A sign-in that is kept and that the server has not been told about yet. Only in memory: it holds the earlier token of this
/// device (a secret, wiped on drop) and is never written or logged.
struct Confirm {
    /// Tells this confirmation from a later one while a request for it is out.
    seq: u64,
    /// The address and the device id of the kept sign-in, as the link file holds them: the confirmation is sent only while the
    /// link file still names this sign-in.
    origin: String,
    device_id: String,
    /// The token this device held before, with the address it was for: it is ended once the server confirmed (or does not know
    /// the confirmation), never before.
    old: Option<(Token, String)>,
    /// A request for this confirmation is out.
    busy: bool,
}

/// Why an approved sign-in was not kept.
enum NotKept {
    /// It was cancelled or replaced while its poll was out.
    Stale,
    /// The fixed sentence of a keychain or file failure.
    Failed(String),
}

struct State {
    link: Option<ServerLinkFile>,
    link_error: Option<LinkFileError>,
    pending: Option<Pending>,
    /// Counts the sign-ins started and the ones ended, so that a poll that comes back after either puts nothing back.
    epoch: u64,
    seen: Seen,
    /// The kept sign-in the server has not confirmed yet, if there is one.
    confirm: Option<Confirm>,
    /// The number the next [`Confirm`] gets.
    confirm_seq: u64,
}

/// What is in the keychain under the account of the token, without the token.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kept {
    Present,
    Absent,
    Locked,
    Unreadable,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The name this device is called on a server: the computer's name, cleaned and cut to the limit, or the product name and the
/// platform when no name can be read. `os` is spelled as `std::env::consts::OS` spells it.
pub fn device_name_from(computer: &str, os: &str) -> String {
    let cleaned: String = computer.chars().filter(|c| !c.is_control()).collect();
    let cut: String = cleaned.trim().chars().take(MAX_NAME).collect();
    let cut = cut.trim().to_owned();
    if !cut.is_empty() {
        return cut;
    }
    let platform = match os {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        "android" => "Android",
        "ios" => "iOS",
        _ => "another system",
    };
    format!("holzWave on {platform}")
}

/// The name of this device, from what the platform offers without starting a program.
pub fn device_name() -> String {
    let os = std::env::consts::OS;
    let computer = crate::state::computer_name(os);
    device_name_from(&computer, os)
}

/// The request check of an Android build: the platform's certificate verifier is set up. Nothing elsewhere.
fn network_ready() -> Result<(), String> {
    #[cfg(target_os = "android")]
    crate::tls_ready::require().map_err(|_| Fault::Unreachable.sentence().to_owned())?;
    Ok(())
}

/// The sentence of a failure of the sign-in client.
fn sentence(error: &SignInError) -> String {
    error.sentence()
}

pub struct ServerRuntime {
    dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
    name: String,
    /// Accept a loopback `http` address: for a test that runs a real server on this computer. The app never sets it.
    plain_loopback: bool,
    state: Mutex<State>,
    /// The one connection of this device to the sessions of the server, made when something first asks for it.
    hub: OnceLock<Hub>,
    hub_options: HubOptions,
    /// A check of the token after the hub heard a refusal is running ([`LinkEndpoint::refused`]): one at a time.
    checking: AtomicBool,
}

/// What the hub is told about the server: the address of the link file and, for every connection it makes, the token as the
/// keychain holds it then. It keeps neither, so one hub lives through a sign-out and a new sign-in.
struct LinkEndpoint(Weak<ServerRuntime>);

impl Endpoint for LinkEndpoint {
    fn origin(&self) -> Option<Origin> {
        let runtime = self.0.upgrade()?;
        let link = lock(&runtime.state).link.clone()?;
        link.origin().ok()
    }

    fn token(&self) -> Result<Token, Fault> {
        let runtime = self.0.upgrade().ok_or(Fault::SignedOut)?;
        network_ready().map_err(|_| Fault::Unreachable)?;
        // A store that is locked or cannot be read gives no token: the pane waits as a signed-out pane does and tries again
        // on Enter, with whatever the store holds then.
        runtime.token_and_origin().map(|(token, _)| token).map_err(|_| Fault::SignedOut)
    }

    fn credential(&self) -> Result<(Origin, Token), Fault> {
        let runtime = self.0.upgrade().ok_or(Fault::SignedOut)?;
        network_ready().map_err(|_| Fault::Unreachable)?;
        let (token, link) = runtime.token_and_link().map_err(|_| Fault::SignedOut)?;
        let origin = link.origin().map_err(|_| Fault::SignedOut)?;
        Ok((origin, token))
    }

    /// The server refused a token of this device on the session socket. Which one is not known here, and a new sign-in may
    /// have put another in its place since, so the token the keychain holds now is checked with the server once, off the
    /// hub's thread ([`ServerRuntime::refresh`]): a refused one is forgotten and the view says signed out; one that works
    /// stays.
    fn refused(&self) {
        let Some(runtime) = self.0.upgrade() else { return };
        if runtime.checking.swap(true, Ordering::SeqCst) {
            return;
        }
        let checker = runtime.clone();
        let spawned = std::thread::Builder::new().name("hw-server-check".into()).spawn(move || {
            checker.refresh();
            checker.checking.store(false, Ordering::SeqCst);
        });
        if spawned.is_err() {
            runtime.checking.store(false, Ordering::SeqCst);
        }
    }
}

impl ServerRuntime {
    /// The link of the device whose data directory is `dir`, with its token in `secrets`. A link file that cannot be used is left
    /// as it is and the view says so; the next sign-in replaces it.
    pub fn new(dir: PathBuf, secrets: Arc<dyn SecretStore>) -> ServerRuntime {
        ServerRuntime::build(dir, secrets, false)
    }

    /// [`ServerRuntime::new`] for a server on this computer over plain `http`. Meant for the tests that run a real server on the
    /// loopback address: a product server is always `https`, and the app calls [`ServerRuntime::new`].
    pub fn new_for_loopback(dir: PathBuf, secrets: Arc<dyn SecretStore>) -> ServerRuntime {
        ServerRuntime::build(dir, secrets, true)
    }

    fn build(dir: PathBuf, secrets: Arc<dyn SecretStore>, plain_loopback: bool) -> ServerRuntime {
        let (link, link_error) = match ServerLinkFile::load_with(&dir, plain_loopback) {
            Ok(link) => (link, None),
            Err(e) => (None, Some(e)),
        };
        ServerRuntime {
            dir,
            secrets,
            name: device_name(),
            plain_loopback,
            state: Mutex::new(State { link, link_error, pending: None, epoch: 0, seen: Seen::NONE, confirm: None, confirm_seq: 0 }),
            hub: OnceLock::new(),
            hub_options: HubOptions::default(),
            checking: AtomicBool::new(false),
        }
    }

    /// The same runtime with other settings for its hub (the pauses between two tries). Meant for tests; it has to be called
    /// before the hub is first asked for.
    pub fn with_hub_options(mut self, options: HubOptions) -> ServerRuntime {
        self.hub_options = options;
        self
    }

    /// The one hub of this device: the connection that lists, makes and ends the sessions of the server and that every pane
    /// of a session is attached through. Nothing is connected until something is asked of it; it asks this runtime for the
    /// address and a fresh token whenever it connects.
    pub fn hub(self: &Arc<Self>) -> Hub {
        self.hub.get_or_init(|| Hub::new(Arc::new(LinkEndpoint(Arc::downgrade(self))), self.hub_options.clone())).clone()
    }

    /// Ends the connection of the hub, when there is one: its panes show the signed-out state and no session is ended.
    fn drop_connection(&self) {
        if let Some(hub) = self.hub.get() {
            hub.disconnect();
        }
    }

    /// The host of the server this device is linked to, for the name of a row: the host and nothing more. Empty when no
    /// server is known.
    pub fn host_name(&self) -> String {
        let link = lock(&self.state).link.clone();
        link.and_then(|link| link.origin().ok()).map(|origin| origin.host().to_owned()).unwrap_or_default()
    }

    /// A runtime that sends `name` as the name of this device. For tests.
    #[cfg(test)]
    fn named(mut self, name: &str) -> ServerRuntime {
        self.name = name.to_owned();
        self
    }

    fn kept(&self) -> Kept {
        match token_load(&*self.secrets) {
            Ok(Some(_)) => Kept::Present,
            Ok(None) => Kept::Absent,
            Err(e) if is_locked(&e) => Kept::Locked,
            Err(_) => Kept::Unreadable,
        }
    }

    /// What the page reads now, with no request to the server: the link file, the keychain and what the last answer said.
    pub fn view(&self) -> ServerView {
        let kept = self.kept();
        let state = lock(&self.state);
        self.compose(&state, kept)
    }

    fn compose(&self, state: &State, kept: Kept) -> ServerView {
        let locked = kept == Kept::Locked;
        let failure = |state: &State| {
            state
                .seen
                .error
                .clone()
                .or_else(|| state.link_error.map(|e| e.sentence().to_owned()))
                .or_else(|| (kept == Kept::Unreadable).then(|| KEYCHAIN.to_owned()))
        };
        if let Some(pending) = &state.pending {
            return ServerView {
                state: "signing_in",
                url: pending.origin.clone(),
                name: pending.name.clone(),
                locked,
                sync_on: false,
                remote_on: false,
                error: None,
            };
        }
        match &state.link {
            Some(link) if matches!(kept, Kept::Present | Kept::Locked) => ServerView {
                state: if state.seen.reach == Reach::Unreachable { "unreachable" } else { "signed_in" },
                url: link.url().to_owned(),
                name: link.name().to_owned(),
                locked,
                sync_on: state.seen.sync_on,
                remote_on: state.seen.remote_on,
                error: failure(state),
            },
            Some(link) => ServerView {
                state: "signed_out",
                url: link.url().to_owned(),
                name: link.name().to_owned(),
                locked,
                sync_on: false,
                remote_on: false,
                error: failure(state),
            },
            None => ServerView {
                state: "signed_out",
                url: String::new(),
                name: self.name.clone(),
                locked,
                sync_on: false,
                remote_on: false,
                error: failure(state),
            },
        }
    }

    /// Asks the server who this device is (one request): the state of the link and of the server's two switches. A token the
    /// server refuses is forgotten. Blocks on the network. With the store locked, or with no sign-in, no request is made.
    ///
    /// A confirmation of the kept sign-in that did not get through before is sent again first (see `settle_confirmation`).
    pub fn refresh(&self) -> ServerView {
        self.settle_confirmation();
        self.ask()
    }

    /// The one request of [`ServerRuntime::refresh`].
    fn ask(&self) -> ServerView {
        // The token and the address it is for, as one pair: a sign-in kept meanwhile never has its token sent elsewhere.
        let Ok((token, link)) = self.token_and_link() else { return self.view() };
        if let Err(sentence) = network_ready() {
            lock(&self.state).seen = Seen { reach: Reach::Unreachable, error: Some(sentence), ..Seen::NONE };
            return self.view();
        }
        let answer = signin::me(link.url(), &token);
        match answer {
            Ok(me) => {
                lock(&self.state).seen = Seen { reach: Reach::Reachable, sync_on: me.sync, remote_on: me.remote, error: None };
            }
            Err(SignInError::Fault(Fault::SignedOut)) => self.token_refused(&token),
            // The server has both device features off: the sign-in is not harmed, there is just nothing to use.
            Err(SignInError::Fault(Fault::Off)) => {
                lock(&self.state).seen = Seen { reach: Reach::Reachable, sync_on: false, remote_on: false, error: None };
            }
            Err(other) => {
                lock(&self.state).seen = Seen { reach: Reach::Unreachable, error: Some(sentence(&other)), ..Seen::NONE };
            }
        }
        drop(token);
        self.view()
    }

    /// The server refused `refused`: it is forgotten here, unless another sign-in replaced it in the meantime. The address stays.
    pub fn token_refused(&self, refused: &Token) {
        // Compared and forgotten under one hold of the state lock, under which a sign-in keeps its token.
        let same = {
            let mut state = lock(&self.state);
            let same = matches!(token_load(&*self.secrets), Ok(Some(current)) if current.bearer().as_str() == refused.bearer().as_str());
            if same {
                let _ = token_clear(&*self.secrets);
                // Nothing is left to confirm for a sign-in that is gone, and the earlier device stays where it is.
                state.confirm = None;
            }
            state.seen = Seen::NONE;
            same
        };
        if same {
            self.drop_connection();
        }
    }

    /// The credential of this device and the address it is for, for a caller that makes a request (the sync run, the session
    /// link). The token is the caller's to drop.
    pub fn token_and_origin(&self) -> Result<(Token, String), Unavailable> {
        self.token_and_link().map(|(token, link)| (token, link.url().to_owned()))
    }

    /// The token and the link file it belongs to, read under one hold of the state lock. A sign-in keeps its token and its
    /// link under that lock as well, so the pair is never one server's token with another server's address.
    fn token_and_link(&self) -> Result<(Token, ServerLinkFile), Unavailable> {
        let state = lock(&self.state);
        let link = state.link.clone().ok_or(Unavailable::SignedOut)?;
        match token_load(&*self.secrets) {
            Ok(Some(token)) => Ok((token, link)),
            Ok(None) => Err(Unavailable::SignedOut),
            Err(e) if is_locked(&e) => Err(Unavailable::Locked),
            Err(_) => Err(Unavailable::Keychain),
        }
    }

    /// Starts a sign-in at `address`: the server answers a code and the address to open. Nothing is written yet and the keychain is
    /// not touched; the grant lives in memory until the person decides, the wait ends or [`ServerRuntime::sign_in_cancel`] is
    /// called. Blocks on the network.
    pub fn sign_in_start(&self, address: &str) -> Result<SignInView, String> {
        if self.kept() == Kept::Locked {
            return Err(SECRETS_LOCKED.to_owned());
        }
        let address = address.trim();
        let origin = if self.plain_loopback { Origin::parse(address) } else { Origin::parse_https(address) }.map_err(|e| e.sentence().to_owned())?;
        let text = origin.to_text();
        // One server per device: while a token is kept, only the same address may sign in again.
        let linked = lock(&self.state).link.clone();
        if let Some(link) = &linked
            && link.url() != text
            && self.kept() == Kept::Present
        {
            return Err(OTHER_SERVER.to_owned());
        }
        network_ready()?;
        let client = Client::new(&text).map_err(|e| sentence(&e))?;
        // The value that names this installation for this server. A seed file that cannot be read or written (a read-only
        // folder, a full disk) is nothing the person can act on: the start goes out without a value, no earlier device is
        // replaced, and no new sentence is shown.
        let install = server_install::value_for(&self.dir, &origin).ok();
        let grant = client.start_with_install(&self.name, signin::platform(), install.as_ref()).map_err(|e| sentence(&e))?;
        let view = SignInView {
            code: grant.user_code().to_owned(),
            url: grant.open_url().to_owned(),
            expires_in: grant.expires_in(),
            interval: grant.interval(),
        };
        let mut state = lock(&self.state);
        state.epoch += 1;
        state.pending = Some(Pending { grant, origin: text, name: self.name.clone() });
        Ok(view)
    }

    /// One poll of the sign-in in progress. The client holds a poll back that comes before the server's interval, so a page that
    /// polls too often costs nothing. On approval the token goes into the keychain and the link file is written, and the server
    /// is asked once who the device is ([`ServerRuntime::refresh`]), so the view that follows carries the server's two switches
    /// instead of values nobody has asked for. That ask only sets the view: a server that does not answer makes the view
    /// `unreachable` with its sentence, and the sign-in still counts as approved (the token is kept and the answer is
    /// `approved`). Blocks on the network, for the poll and for that one ask. With no sign-in in progress the answer is `expired`.
    pub fn sign_in_poll(&self) -> Result<SignInPoll, String> {
        let (mut pending, epoch) = {
            let mut state = lock(&self.state);
            match state.pending.take() {
                Some(pending) => (pending, state.epoch),
                None => return Ok(SignInPoll { state: "expired", interval: 0 }),
            }
        };
        let answer = network_ready().map_err(SignInError::Blocked).and_then(|()| signin::poll(&mut pending.grant));
        self.settle_poll(pending, epoch, answer)
    }

    /// What the host makes of the answer of one poll: the word the page reads, and what stays in the state. The wait goes on
    /// after a poll that is pending or that lost the server; every other end of it drops the sign-in, a refused certificate
    /// among them (it does not heal by polling, and `Start again` makes a new sign-in).
    fn settle_poll(&self, pending: Pending, epoch: u64, answer: Result<Poll, SignInError>) -> Result<SignInPoll, String> {
        let interval = pending.grant.interval();
        // What goes back into the state, unless the sign-in was cancelled or replaced while the request was out.
        let keep = |pending: Pending| {
            let mut state = lock(&self.state);
            if state.epoch == epoch && state.pending.is_none() {
                state.pending = Some(pending);
            }
        };
        match answer {
            Ok(Poll::Pending | Poll::SlowDown) => {
                keep(pending);
                Ok(SignInPoll { state: "pending", interval })
            }
            Ok(Poll::Denied) => Ok(SignInPoll { state: "denied", interval }),
            Ok(Poll::Expired) => Ok(SignInPoll { state: "expired", interval }),
            Ok(Poll::TooMany) => Ok(SignInPoll { state: "too_many", interval }),
            Ok(Poll::Granted { token, device_id, .. }) => match self.keep_sign_in(&pending, &token, &device_id, epoch) {
                Ok(()) => {
                    // The token is in the keychain and the link file is written: only now is the server told, because that is
                    // what makes it end this installation's earlier devices, and a sign-in that was not kept (the arm below)
                    // must never do that. A sign-in this device held before is ended here after the server confirmed, so the
                    // old device does not stay there for its idle time and count against the person's cap.
                    self.settle_confirmation();
                    // Who the device is and which switches the server has on: its failure is in the view, never in the answer.
                    self.ask();
                    Ok(SignInPoll { state: "approved", interval })
                }
                Err(why) => {
                    // Not kept: the person cancelled, signed out or started another sign-in while the request was out, or the
                    // keychain or the file could not take it. The device the server just made would stay there unused, so it
                    // is ended there, best effort.
                    if network_ready().is_ok() {
                        let _ = signin::revoke_self(&pending.origin, &token);
                    }
                    match why {
                        NotKept::Stale => Ok(SignInPoll { state: "expired", interval }),
                        NotKept::Failed(sentence) => Err(sentence),
                    }
                }
            },
            Err(SignInError::Fault(Fault::Off)) => Ok(SignInPoll { state: "off", interval }),
            Err(SignInError::Fault(Fault::Certificate)) => Ok(SignInPoll { state: "certificate", interval }),
            Err(SignInError::Fault(Fault::Unreachable)) => {
                keep(pending);
                Ok(SignInPoll { state: "unreachable", interval })
            }
            Err(other) => {
                keep(pending);
                Err(sentence(&other))
            }
        }
    }

    /// Writes what an approved sign-in comes to: the token into the keychain, then the link file; if the file cannot be written
    /// the token is taken out again, so a failure leaves no half. The device that is in the file is the one the server made.
    ///
    /// Nothing is written when the sign-in of `epoch` was cancelled or replaced while its poll was out ([`NotKept::Stale`]).
    /// The check and the writes happen under the lock of the state, which a cancel, a sign-out and a new sign-in also take to
    /// end the sign-in in progress, so none of them can come between the two (the writes are local: no network call).
    ///
    /// The token this device held before, with the address it was for, goes into the confirmation that is now waiting
    /// ([`Confirm`]): it is ended on the server only after the server confirmed this sign-in. A failure puts that token back, so
    /// the device stays signed in as it was, and leaves the confirmation that was waiting before as it is.
    fn keep_sign_in(&self, pending: &Pending, token: &Token, device_id: &str, epoch: u64) -> Result<(), NotKept> {
        let link = ServerLinkFile::new_with(&pending.origin, device_id, &pending.name, self.plain_loopback)
            .map_err(|e| NotKept::Failed(e.sentence().to_owned()))?;
        let mut state = lock(&self.state);
        if state.epoch != epoch || state.pending.is_some() {
            return Err(NotKept::Stale);
        }
        // The sign-in this one replaces. A keychain that cannot be read here fails the save below.
        let old = token_load(&*self.secrets).ok().flatten().filter(|old| old.bearer().as_str() != token.bearer().as_str());
        let old_url = state.link.as_ref().map(|link| link.url().to_owned());
        token_save(&*self.secrets, token)
            .map_err(|e| NotKept::Failed(if is_locked(&e) { SECRETS_LOCKED.to_owned() } else { NOT_KEPT.to_owned() }))?;
        if let Err(e) = link.save(&self.dir) {
            let _ = match &old {
                Some(old) => token_save(&*self.secrets, old),
                None => token_clear(&*self.secrets),
            };
            return Err(NotKept::Failed(e.sentence().to_owned()));
        }
        let confirm = Confirm {
            seq: state.confirm_seq,
            origin: pending.origin.clone(),
            device_id: device_id.to_owned(),
            old: old.zip(old_url),
            busy: false,
        };
        state.confirm_seq += 1;
        state.link = Some(link);
        state.link_error = None;
        state.pending = None;
        state.epoch += 1;
        state.seen = Seen::NONE;
        // A confirmation still waiting for the sign-in before this one is dropped with it: its token is the one this has just
        // replaced, and the server ends it with the rest of the installation when this one is confirmed.
        state.confirm = Some(confirm);
        Ok(())
    }

    /// Tells the server that the sign-in this device kept is kept, when it has not been told yet, and ends the earlier device of
    /// this computer once it has answered.
    ///
    /// * `204`, or `404` (a server of an older version, which has no such route and replaces nothing): the confirmation is done
    ///   and the earlier token, if the device held one, is ended on the server, best effort.
    /// * `401`: the server does not know the token. The confirmation is dropped and the earlier device is left where it is; the
    ///   token itself is forgotten by the request that follows ([`ServerRuntime::refresh`]).
    /// * anything else (the network is down, the server fails, a limit): the earlier device is left where it is and the
    ///   confirmation stays for the next call. The server ends an unconfirmed sign-in ten minutes after it was approved, so a
    ///   confirmation that is lost once must not be given up while the app runs.
    ///
    /// Only the sign-in that the link file and the keychain still hold is confirmed. Blocks on the network. No lock is held
    /// across the request.
    fn settle_confirmation(&self) {
        let seq = {
            let mut guard = lock(&self.state);
            let state = &mut *guard;
            let Some(confirm) = state.confirm.as_mut() else { return };
            if confirm.busy {
                return;
            }
            let named = state.link.as_ref().is_some_and(|link| link.url() == confirm.origin && link.device_id() == confirm.device_id);
            if !named {
                // Signed out or signed in again meanwhile: nothing is left to confirm.
                state.confirm = None;
                return;
            }
            confirm.busy = true;
            confirm.seq
        };
        // The confirmation is for the sign-in that was kept; a token that is not readable now (locked) waits.
        let sent = match self.token_and_link() {
            Ok((token, link)) if network_ready().is_ok() => Some((signin::kept(link.url(), &token), link.device_id().to_owned())),
            Ok(_) | Err(Unavailable::Locked | Unavailable::Keychain) => None,
            Err(Unavailable::SignedOut) => {
                let mut state = lock(&self.state);
                if state.confirm.as_ref().is_some_and(|c| c.seq == seq) {
                    state.confirm = None;
                }
                return;
            }
        };
        let old = {
            let mut state = lock(&self.state);
            if !state.confirm.as_ref().is_some_and(|c| c.seq == seq) {
                // Signed out or signed in again while the request was out: the sign-in it was for is gone.
                return;
            }
            let named = |state: &State, device_id: &str| state.link.as_ref().is_some_and(|link| link.device_id() == device_id);
            match sent {
                // Answered for the sign-in the link file still names.
                Some((Ok(_), device_id)) if named(&state, &device_id) => state.confirm.take().and_then(|c| c.old),
                Some((Err(SignInError::Fault(Fault::SignedOut)), device_id)) if named(&state, &device_id) => {
                    state.confirm = None;
                    None
                }
                _ => {
                    if let Some(confirm) = state.confirm.as_mut() {
                        confirm.busy = false;
                    }
                    None
                }
            }
        };
        if let Some((old, url)) = old
            && network_ready().is_ok()
        {
            let _ = signin::revoke_self(&url, &old);
        }
    }

    /// Drops the sign-in in progress. Nothing was written, so nothing is undone, except that a confirmation still waiting for
    /// the sign-in kept before is dropped too: the earlier device of this computer is not touched, and the sign-in kept before
    /// ends on the server ten minutes after its approval if it was never confirmed, when the app shows it signed out.
    pub fn sign_in_cancel(&self) -> ServerView {
        {
            let mut state = lock(&self.state);
            state.pending = None;
            state.epoch += 1;
            state.confirm = None;
        }
        self.view()
    }

    /// Signs this device out: the server is asked to end this device's sign-in (best effort), the token is forgotten and the
    /// address stays. With the store locked nothing is changed, because the token cannot be reached.
    pub fn sign_out(&self) -> Result<ServerView, String> {
        // Read under the lock that ends the sign-in in progress: an approval that is being kept now is either in the keychain
        // already, and is the token signed out here, or finds the sign-in ended and is not kept. The address is read under the
        // same hold, so it is the one this token is for.
        let (token, link) = {
            let mut state = lock(&self.state);
            let token = match token_load(&*self.secrets) {
                Ok(token) => token,
                Err(e) if is_locked(&e) => return Err(SECRETS_LOCKED.to_owned()),
                Err(_) => return Err(KEYCHAIN.to_owned()),
            };
            state.pending = None;
            state.epoch += 1;
            // Nothing is confirmed for a sign-in that is being ended, and its earlier device is not touched here.
            state.confirm = None;
            (token, state.link.clone())
        };
        if let (Some(token), Some(link)) = (&token, &link)
            && network_ready().is_ok()
        {
            // Whatever the server answers, this device forgets the token below.
            let _ = signin::revoke_self(link.url(), token);
        }
        drop(token);
        token_clear(&*self.secrets).map_err(|e| if is_locked(&e) { SECRETS_LOCKED.to_owned() } else { NOT_FORGOTTEN.to_owned() })?;
        lock(&self.state).seen = Seen::NONE;
        // The sessions of the server are not ended: the panes that show them say that the sign-in is gone.
        self.drop_connection();
        Ok(self.view())
    }
}

/// A server that speaks the device routes and the sync routes in memory, for the tests of this crate.
#[cfg(test)]
pub(crate) mod fake {
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;

    use holzwave_core::sync::webdav::sha256_hex;

    pub const TOKEN: &str = "hwd_canaryCANARY-0123456789_abcdefghijklmnopqrs";
    pub const CODE: &str = "hwg_canaryCANARY-0123456789_abcdefghijklmnopqrs";

    /// How the fake answers a poll.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Grant {
        Pending,
        Approved,
        Denied,
        Expired,
        TooMany,
        /// The feature is off: every route is a 404.
        Off,
        /// The start of a grant is answered with this status and a body of words the client must never show: a reverse proxy
        /// whose server is gone (502, 503, 504), or the server's limit on sign-in starts (429).
        Start(u16),
    }

    /// What the fake writes in the body of an answer that is not a success.
    pub const SERVER_WORDS: &str = "server-words-that-must-not-be-echoed";

    #[derive(Clone)]
    pub struct Fake {
        pub origin: String,
        pub grant: Arc<Mutex<Grant>>,
        /// Whether the token is still accepted.
        pub accepts: Arc<AtomicBool>,
        pub requests: Arc<Mutex<Vec<String>>>,
        pub files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
        pub revokes: Arc<AtomicUsize>,
        pub sync_on: Arc<AtomicBool>,
        /// The remote-sessions switch the server answers about the device; off unless a test sets it.
        pub remote_on: Arc<AtomicBool>,
        /// When not 0, the answer to `GET /api/device/me` of a device the server knows is this status with no body.
        pub me_status: Arc<AtomicU16>,
        /// When set, the server stops answering (every connection is closed unanswered).
        pub down: Arc<AtomicBool>,
        /// How long the answer to a poll is held back, in milliseconds: a poll that is still out while the person acts.
        pub poll_delay: Arc<AtomicU64>,
        /// The token an approval issues; [`TOKEN`] unless a test needs a second one. Both are accepted.
        pub issue: Arc<Mutex<String>>,
        /// The tokens a device ended its own sign-in with, in order.
        pub revoked: Arc<Mutex<Vec<String>>>,
        /// How the fake answers `POST /api/device/me/kept` of a token it knows: the status, `204` unless a test says another;
        /// `0` drops the connection unanswered.
        pub kept_status: Arc<AtomicU16>,
        /// The bearer token of every confirmation, in order.
        pub kept_bearers: Arc<Mutex<Vec<String>>>,
        /// When set, a start that names `install` is answered `400`, as a server of an older version does.
        pub refuse_install: Arc<AtomicBool>,
    }

    fn respond(stream: &mut TcpStream, status: &str, extra: &str, body: &[u8]) {
        let head = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n", body.len());
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    }

    impl Fake {
        pub fn start() -> Fake {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let port = listener.local_addr().expect("address").port();
            let fake = Fake {
                origin: format!("http://127.0.0.1:{port}"),
                grant: Arc::new(Mutex::new(Grant::Pending)),
                accepts: Arc::new(AtomicBool::new(true)),
                requests: Arc::new(Mutex::new(Vec::new())),
                files: Arc::new(Mutex::new(BTreeMap::new())),
                revokes: Arc::new(AtomicUsize::new(0)),
                sync_on: Arc::new(AtomicBool::new(true)),
                remote_on: Arc::new(AtomicBool::new(false)),
                me_status: Arc::new(AtomicU16::new(0)),
                down: Arc::new(AtomicBool::new(false)),
                poll_delay: Arc::new(AtomicU64::new(0)),
                issue: Arc::new(Mutex::new(TOKEN.to_owned())),
                revoked: Arc::new(Mutex::new(Vec::new())),
                kept_status: Arc::new(AtomicU16::new(204)),
                kept_bearers: Arc::new(Mutex::new(Vec::new())),
                refuse_install: Arc::new(AtomicBool::new(false)),
            };
            let shared = fake.clone();
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { return };
                    let shared = shared.clone();
                    thread::spawn(move || serve(stream, &shared));
                }
            });
            fake
        }

        pub fn count(&self, prefix: &str) -> usize {
            self.requests.lock().unwrap().iter().filter(|line| line.starts_with(prefix)).count()
        }

        pub fn total(&self) -> usize {
            self.requests.lock().unwrap().len()
        }
    }

    fn serve(mut stream: TcpStream, fake: &Fake) {
        let Fake { grant, accepts, requests, files, revokes, sync_on, remote_on, me_status, down, poll_delay, issue, revoked, kept_status, kept_bearers, refuse_install, .. } = fake;
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let mut parts = line.split_whitespace();
            let (method, target) = (parts.next().unwrap_or("").to_owned(), parts.next().unwrap_or("").to_owned());
            let mut headers: Vec<(String, String)> = Vec::new();
            let mut length = 0usize;
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 {
                    return;
                }
                let h = h.trim_end();
                if h.is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':') {
                    let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_owned());
                    if k == "content-length" {
                        length = v.parse().unwrap_or(0);
                    }
                    headers.push((k, v));
                }
            }
            let mut body = vec![0u8; length];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
            // The body of the start of a grant is kept with its line, so a test can read the name that was sent.
            let line = if target == "/api/device/code" { format!("{method} {target} {}", String::from_utf8_lossy(&body)) } else { format!("{method} {target}") };
            requests.lock().unwrap().push(line);
            if down.load(Ordering::SeqCst) {
                return;
            }
            let header = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
            let bearer = header("authorization").and_then(|v| v.strip_prefix("Bearer ").map(str::to_owned));
            let issued = issue.lock().unwrap().clone();
            let authed = bearer.as_ref().is_some_and(|b| *b == TOKEN || *b == issued)
                && accepts.load(Ordering::SeqCst)
                && !revoked.lock().unwrap().contains(bearer.as_ref().unwrap());
            let mode = *grant.lock().unwrap();
            match (method.as_str(), target.as_str()) {
                _ if mode == Grant::Off && target.starts_with("/api/device/") && !target.ends_with("/me") => respond(&mut stream, "404 Not Found", "", b""),
                ("POST", "/api/device/code") if matches!(mode, Grant::Start(_)) => {
                    let Grant::Start(status) = mode else { unreachable!() };
                    respond(&mut stream, &format!("{status} Status"), "", SERVER_WORDS.as_bytes());
                }
                ("POST", "/api/device/code") if refuse_install.load(Ordering::SeqCst) && String::from_utf8_lossy(&body).contains("\"install\"") => {
                    respond(&mut stream, "400 Bad Request", "", SERVER_WORDS.as_bytes());
                }
                ("POST", "/api/device/code") => {
                    let started = format!(
                        r#"{{"device_code":"{CODE}","user_code":"BCDF-GHJK","verification_uri":"https://hw.example/","verification_uri_complete":"https://hw.example/#device=BCDF-GHJK","expires_in":600,"interval":1}}"#
                    );
                    respond(&mut stream, "200 OK", "", started.as_bytes());
                }
                ("POST", "/api/device/token") => {
                    thread::sleep(std::time::Duration::from_millis(poll_delay.load(Ordering::SeqCst)));
                    let answer = match mode {
                        Grant::Pending | Grant::Off | Grant::Start(_) => r#"{"state":"pending"}"#.to_owned(),
                        Grant::Denied => r#"{"state":"denied"}"#.to_owned(),
                        Grant::Expired => r#"{"state":"expired"}"#.to_owned(),
                        Grant::TooMany => r#"{"state":"too_many"}"#.to_owned(),
                        Grant::Approved => format!(r#"{{"state":"approved","token":"{issued}","device_id":17,"expires_at":"2027-02-10T12:00:00Z"}}"#),
                    };
                    respond(&mut stream, "200 OK", "", answer.as_bytes());
                }
                ("GET", "/api/device/me") if authed && me_status.load(Ordering::SeqCst) != 0 => {
                    respond(&mut stream, &format!("{} Status", me_status.load(Ordering::SeqCst)), "", b"");
                }
                ("GET", "/api/device/me") if authed => {
                    let on = sync_on.load(Ordering::SeqCst);
                    let remote = remote_on.load(Ordering::SeqCst);
                    let me = format!(
                        r#"{{"device":{{"id":17,"name":"Holz's laptop","platform":"macos","expires_at":"2027-02-10T12:00:00Z"}},"switches":{{"sync":{on},"remote":{remote}}}}}"#
                    );
                    respond(&mut stream, "200 OK", "", me.as_bytes());
                }
                ("DELETE", "/api/device/me") if authed => {
                    revokes.fetch_add(1, Ordering::SeqCst);
                    revoked.lock().unwrap().extend(bearer.clone());
                    respond(&mut stream, "204 No Content", "", b"");
                }
                ("POST", "/api/device/me/kept") if authed => {
                    kept_bearers.lock().unwrap().extend(bearer.clone());
                    match kept_status.load(Ordering::SeqCst) {
                        // The connection is dropped with no answer.
                        0 => return,
                        204 => respond(&mut stream, "204 No Content", "", b""),
                        status => respond(&mut stream, &format!("{status} Status"), "", SERVER_WORDS.as_bytes()),
                    }
                }
                (_, path) if path.starts_with("/api/device/me") => respond(&mut stream, "401 Unauthorized", "", b""),
                (_, path) if path.starts_with("/sync/v1/") && !authed => respond(&mut stream, "401 Unauthorized", "", b""),
                (_, path) if path.starts_with("/sync/v1/") && !sync_on.load(Ordering::SeqCst) => respond(&mut stream, "404 Not Found", "", b""),
                ("POST", path) if path.starts_with("/sync/v1/ensure/") => respond(&mut stream, "200 OK", "", b"{}"),
                ("GET", path) if path.starts_with("/sync/v1/list/") => {
                    let dir = path.trim_start_matches("/sync/v1/list/");
                    let prefix = if dir == "-" { String::new() } else { format!("{dir}/") };
                    let files = files.lock().unwrap();
                    let items: Vec<String> = files
                        .iter()
                        .filter(|(name, _)| name.starts_with(&prefix) && !name[prefix.len()..].contains('/') && name.len() > prefix.len())
                        .map(|(name, bytes)| {
                            let sum = sha256_hex(bytes);
                            format!(r#"{{"name":"{}","etag":"{sum}","checksum":"{sum}"}}"#, &name[prefix.len()..])
                        })
                        .collect();
                    respond(&mut stream, "200 OK", "", format!("[{}]", items.join(",")).as_bytes());
                }
                ("GET", path) if path.starts_with("/sync/v1/blob/") => {
                    let name = path.trim_start_matches("/sync/v1/blob/");
                    match files.lock().unwrap().get(name) {
                        Some(bytes) => respond(&mut stream, "200 OK", &format!("ETag: \"{}\"\r\n", sha256_hex(bytes)), bytes),
                        None => respond(&mut stream, "404 Not Found", "", b""),
                    }
                }
                ("PUT", path) if path.starts_with("/sync/v1/blob/") => {
                    let name = path.trim_start_matches("/sync/v1/blob/").to_owned();
                    let mut files = files.lock().unwrap();
                    let current = files.get(&name).map(|bytes| sha256_hex(bytes));
                    let refused = match (header("if-none-match").as_deref(), header("if-match")) {
                        (Some("*"), _) => current.is_some(),
                        (_, Some(etag)) => current.as_deref() != Some(etag.trim_matches('"')),
                        _ => false,
                    };
                    if refused {
                        respond(&mut stream, "412 Precondition Failed", "", b"");
                    } else {
                        let etag = sha256_hex(&body);
                        files.insert(name, body);
                        respond(&mut stream, "200 OK", &format!("ETag: \"{etag}\"\r\n"), b"{}");
                    }
                }
                _ => respond(&mut stream, "404 Not Found", "", b""),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{CODE, Fake, Grant as Mode, SERVER_WORDS, TOKEN};
    use super::*;
    use holzwave_core::secrets::MemoryStore;
    use holzwave_core::server_link::TOKEN_ACCOUNT;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    /// A store that can be locked, as the Android vault is: every call answers the locked error while it is.
    struct Lockable {
        inner: MemoryStore,
        locked: AtomicBool,
        /// Runs once, at the next read of the token: before the value is taken (`false`) or after (`true`).
        during_read: Mutex<Option<(bool, Box<dyn FnOnce() + Send>)>>,
    }

    impl Lockable {
        fn new() -> Arc<Lockable> {
            Arc::new(Lockable { inner: MemoryStore::default(), locked: AtomicBool::new(false), during_read: Mutex::new(None) })
        }

        fn lock(&self, on: bool) {
            self.locked.store(on, Ordering::SeqCst);
        }

        fn check(&self) -> holzwave_core::Result<()> {
            if self.locked.load(Ordering::SeqCst) {
                Err(holzwave_core::Error::Io(std::io::Error::other(SECRETS_LOCKED)))
            } else {
                Ok(())
            }
        }
    }

    impl SecretStore for Lockable {
        fn get(&self, account: &str) -> holzwave_core::Result<Option<String>> {
            self.check()?;
            let hook = if account == TOKEN_ACCOUNT { self.during_read.lock().unwrap().take() } else { None };
            match hook {
                Some((false, hook)) => {
                    hook();
                    self.inner.get(account)
                }
                Some((true, hook)) => {
                    let value = self.inner.get(account);
                    hook();
                    value
                }
                None => self.inner.get(account),
            }
        }

        fn set(&self, account: &str, secret: &str) -> holzwave_core::Result<()> {
            self.check()?;
            self.inner.set(account, secret)
        }

        fn delete(&self, account: &str) -> holzwave_core::Result<()> {
            self.check()?;
            self.inner.delete(account)
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hw-server-rt-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Runs `run` while nothing can be written in `dir` and nothing is found there: the folder is moved aside and a link that
    /// leads nowhere is in its place. Taking the write permission away would not stop root, which the container test run is.
    #[cfg(unix)]
    fn while_unwritable<T>(dir: &std::path::Path, run: impl FnOnce() -> T) -> T {
        let aside = dir.with_extension("aside");
        let _ = std::fs::remove_dir_all(&aside);
        std::fs::rename(dir, &aside).unwrap();
        std::os::unix::fs::symlink(dir.with_extension("nowhere"), dir).unwrap();
        let out = run();
        std::fs::remove_file(dir).unwrap();
        std::fs::rename(&aside, dir).unwrap();
        out
    }

    fn runtime(tag: &str) -> (ServerRuntime, Arc<Lockable>, PathBuf) {
        let dir = scratch(tag);
        let store = Lockable::new();
        (ServerRuntime::new_for_loopback(dir.clone(), store.clone()).named("Holz's laptop"), store, dir)
    }

    /// Signs the runtime in at the fake: start, wait out the server's one-second interval, approve, poll.
    fn sign_in(rt: &ServerRuntime, fake: &Fake) {
        *fake.grant.lock().unwrap() = Mode::Pending;
        rt.sign_in_start(&fake.origin).expect("a sign-in starts");
        *fake.grant.lock().unwrap() = Mode::Approved;
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(rt.sign_in_poll().expect("a poll").state, "approved");
    }

    #[test]
    fn a_fresh_install_is_signed_out_and_a_sign_in_keeps_nothing_until_it_is_approved() {
        let (rt, store, dir) = runtime("fresh");
        let fake = Fake::start();
        let view = rt.view();
        assert_eq!((view.state, view.url.as_str(), view.name.as_str(), view.locked), ("signed_out", "", "Holz's laptop", false));
        assert_eq!(rt.sign_in_poll().unwrap().state, "expired", "nothing is waiting");

        let started = rt.sign_in_start(&fake.origin).expect("started");
        assert_eq!((started.code.as_str(), started.expires_in, started.interval), ("BCDF-GHJK", 600, 1));
        assert_eq!(started.url, format!("{}/#device=BCDF-GHJK", fake.origin));
        assert_eq!(rt.view().state, "signing_in");
        assert_eq!(rt.view().url, fake.origin);
        // Only in memory: no file, no keychain entry.
        assert!(!dir.join("server_link.json").exists());
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None);
        // A poll before the server's interval is over is held back by the client's own clock.
        assert_eq!(rt.sign_in_poll().unwrap().state, "pending");
        assert_eq!(fake.count("POST /api/device/token"), 0);
        // Cancelling drops the grant: nothing was written, so nothing is undone.
        let view = rt.sign_in_cancel();
        assert_eq!(view.state, "signed_out");
        assert_eq!(rt.sign_in_poll().unwrap().state, "expired");
        assert!(!dir.join("server_link.json").exists());

        // The name that is sent is the device's name.
        let names: Vec<String> = fake.requests.lock().unwrap().iter().filter(|l| l.starts_with("POST /api/device/code")).cloned().collect();
        assert!(names[0].contains(r#""name":"Holz's laptop""#), "{names:?}");

        // Approval: the token goes to the keychain under its account, the address and id to the file.
        rt.sign_in_start(&fake.origin).unwrap();
        *fake.grant.lock().unwrap() = Mode::Approved;
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(rt.sign_in_poll().unwrap().state, "approved");
        assert_eq!(store.get("server:token").unwrap().as_deref(), Some(TOKEN));
        let file = std::fs::read_to_string(dir.join("server_link.json")).unwrap();
        assert!(file.contains(&fake.origin) && file.contains("\"device_id\": \"17\"") && file.contains("Holz's laptop"), "{file}");
        assert!(!file.contains(TOKEN) && !file.contains("hwd_"), "no token in the file");
        let view = rt.view();
        assert_eq!((view.state, view.url.as_str(), view.name.as_str()), ("signed_in", fake.origin.as_str(), "Holz's laptop"));

        // A restart reads the same link: a second runtime on the same directory and store. It has not asked the server yet, so
        // the switches are not carried over.
        let again = ServerRuntime::new_for_loopback(dir.clone(), store.clone());
        let after = again.view();
        assert_eq!((after.state, after.url.as_str(), after.name.as_str()), ("signed_in", fake.origin.as_str(), "Holz's laptop"));
        assert_eq!((after.sync_on, after.remote_on), (false, false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_end_of_the_wait_is_a_state_of_its_own() {
        let (rt, _store, dir) = runtime("ends");
        let fake = Fake::start();
        for (mode, word) in [(Mode::Denied, "denied"), (Mode::Expired, "expired"), (Mode::TooMany, "too_many")] {
            *fake.grant.lock().unwrap() = Mode::Pending;
            rt.sign_in_start(&fake.origin).unwrap();
            *fake.grant.lock().unwrap() = mode;
            std::thread::sleep(Duration::from_millis(1100));
            assert_eq!(rt.sign_in_poll().unwrap().state, word);
            // The wait ended: nothing is waiting any more, and nothing was kept.
            assert_eq!(rt.sign_in_poll().unwrap().state, "expired");
            assert_eq!(rt.view().state, "signed_out");
        }
        // The server has the feature off: the start itself says so, in the fixed sentence of the link.
        *fake.grant.lock().unwrap() = Mode::Off;
        assert_eq!(rt.sign_in_start(&fake.origin).unwrap_err(), Fault::Off.sentence());
        // Nobody is there: the start says it cannot be reached.
        drop(fake);
        let gone = Fake::start();
        let origin = gone.origin.clone();
        gone.down.store(true, Ordering::SeqCst);
        assert_eq!(rt.sign_in_start(&origin).unwrap_err(), Fault::Unreachable.sentence());
        assert!(!dir.join("server_link.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_poll_that_loses_the_server_keeps_the_wait_and_a_poll_that_meets_off_ends_it() {
        let (rt, _store, dir) = runtime("poll-faults");
        let fake = Fake::start();
        rt.sign_in_start(&fake.origin).unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        fake.down.store(true, Ordering::SeqCst);
        assert_eq!(rt.sign_in_poll().unwrap().state, "unreachable");
        assert_eq!(rt.view().state, "signing_in", "the wait goes on");
        fake.down.store(false, Ordering::SeqCst);
        *fake.grant.lock().unwrap() = Mode::Off;
        // The 404 of the closed feature ends the wait.
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(rt.sign_in_poll().unwrap().state, "off");
        assert_eq!(rt.view().state, "signed_out", "the wait ended");
        assert_eq!(rt.sign_in_poll().unwrap().state, "expired");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_certificate_ends_the_wait_with_its_own_word_and_keeps_nothing() {
        let (rt, store, dir) = runtime("certificate");
        let fake = Fake::start();
        rt.sign_in_start(&fake.origin).unwrap();
        // The fake speaks plain http, so a refused certificate cannot happen on the wire here (the client's own tests drive a real
        // handshake): the answer of the client is put in by hand, to see what the host makes of it.
        let (pending, epoch) = {
            let mut state = lock(&rt.state);
            (state.pending.take().expect("a sign-in waits"), state.epoch)
        };
        let answer = rt.settle_poll(pending, epoch, Err(SignInError::Fault(Fault::Certificate))).expect("an answer, not an error");
        assert_eq!(answer.state, "certificate");
        // A certificate does not heal by polling: the wait is over and nothing was kept.
        assert_eq!(rt.sign_in_poll().unwrap().state, "expired");
        assert_eq!(rt.view().state, "signed_out");
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None, "the keychain is not touched");
        assert!(!dir.join("server_link.json").exists(), "no link file");
        // The start rejects with the fault's sentence, which the page reads as the state.
        let said = sentence(&SignInError::Fault(Fault::Certificate));
        assert_eq!(said, Fault::Certificate.sentence());
        assert_eq!(said, "The certificate of the server was not accepted.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Starts a sign-in at `fake` that the server approves, and polls it on another thread with the answer held back; `meanwhile`
    /// runs while that poll is out. Returns the poll's answer.
    fn poll_out_while(rt: &ServerRuntime, fake: &Fake, meanwhile: impl FnOnce()) -> SignInPoll {
        rt.sign_in_start(&fake.origin).expect("a sign-in starts");
        *fake.grant.lock().unwrap() = Mode::Approved;
        std::thread::sleep(Duration::from_millis(1100));
        fake.poll_delay.store(400, Ordering::SeqCst);
        let polls = fake.count("POST /api/device/token");
        std::thread::scope(|scope| {
            let poll = scope.spawn(|| rt.sign_in_poll());
            while fake.count("POST /api/device/token") == polls {
                std::thread::sleep(Duration::from_millis(5));
            }
            meanwhile();
            poll.join().unwrap().expect("a poll")
        })
    }

    #[test]
    fn an_approval_that_comes_back_after_cancel_is_not_kept_and_the_device_it_made_is_ended() {
        let (rt, store, dir) = runtime("late-cancel");
        let fake = Fake::start();
        let answer = poll_out_while(&rt, &fake, || {
            rt.sign_in_cancel();
        });
        assert_eq!(answer.state, "expired");
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None, "nothing in the keychain");
        assert!(!dir.join("server_link.json").exists(), "no link file");
        assert_eq!(rt.view().state, "signed_out");
        assert_eq!(fake.revokes.load(Ordering::SeqCst), 1, "the device the server made is ended there");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_approval_that_comes_back_after_sign_out_does_not_sign_the_device_in_again() {
        let (rt, store, dir) = runtime("late-out");
        let fake = Fake::start();
        sign_in(&rt, &fake);
        // A second sign-in at the same server, and the person signs out while its poll is out.
        let answer = poll_out_while(&rt, &fake, || {
            rt.sign_out().expect("signed out");
        });
        assert_eq!(answer.state, "expired");
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None, "the token is not written again");
        assert_eq!(rt.view().state, "signed_out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_approval_from_one_server_that_comes_back_after_a_sign_in_at_another_began_keeps_neither_link_nor_token() {
        let (rt, store, dir) = runtime("late-other");
        let (first, second) = (Fake::start(), Fake::start());
        let answer = poll_out_while(&rt, &first, || {
            rt.sign_in_cancel();
            rt.sign_in_start(&second.origin).expect("the sign-in at the other server starts");
        });
        assert_eq!(answer.state, "expired");
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None);
        assert!(!dir.join("server_link.json").exists());
        // The sign-in the person chose is still waiting, at the server they chose.
        let view = rt.view();
        assert_eq!((view.state, view.url.as_str()), ("signing_in", second.origin.as_str()));
        *second.grant.lock().unwrap() = Mode::Approved;
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(rt.sign_in_poll().unwrap().state, "approved");
        assert_eq!(rt.view().url, second.origin);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A second token of the shape the client requires, for a second sign-in.
    const SECOND: &str = "hwd_secondSECOND-0123456789_abcdefghijklmnopqrs";

    #[test]
    fn a_new_sign_in_at_the_same_server_ends_the_sign_in_it_replaces_there() {
        let (rt, store, dir) = runtime("again");
        let fake = Fake::start();
        sign_in(&rt, &fake);
        *fake.issue.lock().unwrap() = SECOND.to_owned();
        sign_in(&rt, &fake);
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap().as_deref(), Some(SECOND), "the new token is kept");
        assert_eq!(*fake.revoked.lock().unwrap(), vec![TOKEN.to_owned()], "the old device is ended, and only that one");
        assert_eq!(rt.refresh().state, "signed_in");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- the installation, and the confirmation of a sign-in that was kept ----

    /// The `install` member of every start the fake saw, in order.
    fn installs(fake: &Fake) -> Vec<Option<String>> {
        let lines = fake.requests.lock().unwrap().clone();
        lines
            .iter()
            .filter_map(|line| line.strip_prefix("POST /api/device/code "))
            .map(|body| {
                let json: serde_json::Value = serde_json::from_str(body).expect("a json body");
                json.get("install").map(|v| v.as_str().expect("a text").to_owned())
            })
            .collect()
    }

    /// The position of the `nth` request that starts with `prefix`.
    fn at(fake: &Fake, prefix: &str, nth: usize) -> usize {
        let lines = fake.requests.lock().unwrap().clone();
        lines.iter().enumerate().filter(|(_, line)| line.starts_with(prefix)).nth(nth).map(|(i, _)| i).unwrap_or_else(|| panic!("no {prefix} number {nth} in {lines:?}"))
    }

    const KEPT: &str = "POST /api/device/me/kept";

    /// A third token of the shape the client requires.
    const THIRD: &str = "hwd_thirdTHIRD-0123456789_abcdefghijklmnopqrstu";

    /// A runtime signed in with `TOKEN`, then a second sign-in with `SECOND` whose confirmation the fake answers with `status`.
    fn second_sign_in_answered(tag: &str, status: u16) -> (ServerRuntime, Arc<Lockable>, PathBuf, Fake) {
        let (rt, store, dir) = runtime(tag);
        let fake = Fake::start();
        sign_in(&rt, &fake);
        *fake.issue.lock().unwrap() = SECOND.to_owned();
        fake.kept_status.store(status, Ordering::SeqCst);
        sign_in(&rt, &fake);
        (rt, store, dir, fake)
    }

    #[test]
    fn the_same_data_directory_and_server_send_the_same_value_and_another_directory_or_server_another() {
        let (rt, _store, dir) = runtime("install-same");
        let fake = Fake::start();
        sign_in(&rt, &fake);
        // A second sign-in without a sign-out, then a sign-out and a third.
        *fake.issue.lock().unwrap() = SECOND.to_owned();
        sign_in(&rt, &fake);
        rt.sign_out().expect("signed out");
        *fake.issue.lock().unwrap() = TOKEN.to_owned();
        sign_in(&rt, &fake);
        let sent = installs(&fake);
        assert_eq!(sent.len(), 3);
        let first = sent[0].clone().expect("a value");
        assert!(holzwave_core::server_install::InstallValue::parse(&first).is_some(), "the shape the server takes");
        assert!(sent.iter().all(|value| value.as_deref() == Some(first.as_str())), "{sent:?}");

        // Another data directory is another installation.
        let (other, _other_store, other_dir) = runtime("install-other-dir");
        sign_in(&other, &fake);
        let sent = installs(&fake);
        assert_ne!(sent[3].as_deref(), Some(first.as_str()));
        assert!(sent[3].is_some());

        // Another server gets another value from the same installation.
        rt.sign_out().expect("signed out");
        let elsewhere = Fake::start();
        sign_in(&rt, &elsewhere);
        let there = installs(&elsewhere);
        assert!(there[0].is_some());
        assert_ne!(there[0].as_deref(), Some(first.as_str()), "two servers cannot tell it is one computer");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other_dir);
    }

    #[test]
    fn the_install_file_sits_beside_the_link_file_is_private_and_holds_no_token_or_code() {
        let (rt, store, dir) = runtime("install-file");
        let fake = Fake::start();
        assert!(!dir.join("server_install.json").exists());
        sign_in(&rt, &fake);
        let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["server_install.json", "server_link.json"], "nothing else, no temporary file");
        let text = std::fs::read_to_string(dir.join("server_install.json")).unwrap();
        assert!(!text.contains(TOKEN) && !text.contains(CODE) && !text.contains("hwd_") && !text.contains("hwg_"), "no token and no device code in it");
        let value = installs(&fake)[0].clone().expect("a value");
        assert!(!text.contains(&value), "the value the server got is not the seed");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join("server_install.json")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // The keychain holds only the token.
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap().as_deref(), Some(TOKEN));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_seed_file_that_cannot_be_written_does_not_stop_the_sign_in_it_goes_out_without_a_value() {
        let (rt, _store, dir) = runtime("install-unwritable");
        let fake = Fake::start();
        let started = while_unwritable(&dir, || rt.sign_in_start(&fake.origin));
        started.expect("the sign-in starts without a value");
        assert_eq!(installs(&fake), vec![None]);
        assert!(!dir.join("server_install.json").exists());
        // The sign-in still works, and a later start with a writable folder sends a value.
        *fake.grant.lock().unwrap() = Mode::Approved;
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(rt.sign_in_poll().expect("a poll").state, "approved");
        rt.sign_out().expect("signed out");
        rt.sign_in_start(&fake.origin).expect("a second start");
        assert!(installs(&fake)[1].is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kept_sign_in_is_confirmed_once_with_its_own_token_after_the_poll_and_before_the_ask() {
        let (rt, _store, dir) = runtime("kept-once");
        let fake = Fake::start();
        sign_in(&rt, &fake);
        assert_eq!(fake.count(KEPT), 1);
        assert_eq!(*fake.kept_bearers.lock().unwrap(), vec![TOKEN.to_owned()]);
        let (poll, kept, ask) = (at(&fake, "POST /api/device/token", 0), at(&fake, KEPT, 0), at(&fake, "GET /api/device/me", 0));
        assert!(poll < kept && kept < ask, "poll {poll}, kept {kept}, ask {ask}");
        assert!(lock(&rt.state).confirm.is_none(), "answered, so nothing waits");
        // No earlier device was held, so none is ended.
        assert_eq!(fake.revokes.load(Ordering::SeqCst), 0);
        // Later asks do not confirm again.
        rt.refresh();
        assert_eq!(fake.count(KEPT), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sign_in_cancelled_while_its_answer_was_on_the_way_is_never_confirmed_and_the_one_before_it_stays() {
        let (rt, store, dir) = runtime("kept-cancel");
        let fake = Fake::start();
        sign_in(&rt, &fake);
        assert_eq!(fake.count(KEPT), 1);
        *fake.issue.lock().unwrap() = SECOND.to_owned();
        let answer = poll_out_while(&rt, &fake, || {
            rt.sign_in_cancel();
        });
        assert_eq!(answer.state, "expired");
        assert_eq!(fake.count(KEPT), 1, "no confirmation for the sign-in that was not kept");
        assert_eq!(*fake.kept_bearers.lock().unwrap(), vec![TOKEN.to_owned()]);
        assert_eq!(*fake.revoked.lock().unwrap(), vec![SECOND.to_owned()], "the device the server made is ended, the one before is not");
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap().as_deref(), Some(TOKEN), "the token before it is still the one kept");
        let view = rt.refresh();
        assert_eq!((view.state, view.error), ("signed_in", None), "and the view still uses it");
        // The same when the person signed out meanwhile, and when another sign-in began.
        let answer = poll_out_while(&rt, &fake, || {
            rt.sign_out().expect("signed out");
        });
        assert_eq!(answer.state, "expired");
        assert_eq!(fake.count(KEPT), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_earlier_device_is_ended_only_after_the_server_answered_204_or_an_older_one_404() {
        for status in [204u16, 404] {
            let (rt, store, dir, fake) = second_sign_in_answered(&format!("old-{status}"), status);
            assert_eq!(*fake.revoked.lock().unwrap(), vec![TOKEN.to_owned()], "{status}: the earlier device is ended, and only that one");
            assert_eq!(*fake.kept_bearers.lock().unwrap(), vec![TOKEN.to_owned(), SECOND.to_owned()], "{status}");
            let (kept, delete) = (at(&fake, KEPT, 1), at(&fake, "DELETE /api/device/me", 0));
            assert!(kept < delete, "{status}: the confirmation comes first");
            assert_eq!(store.get(TOKEN_ACCOUNT).unwrap().as_deref(), Some(SECOND));
            let view = rt.view();
            assert_eq!((view.state, view.error), ("signed_in", None), "{status}: approved, and not an error");
            assert!(lock(&rt.state).confirm.is_none(), "{status}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_server_that_refuses_the_value_is_started_again_without_it_and_its_404_to_the_confirmation_is_ignored() {
        let (rt, store, dir) = runtime("older-server");
        let fake = Fake::start();
        fake.refuse_install.store(true, Ordering::SeqCst);
        fake.kept_status.store(404, Ordering::SeqCst);
        sign_in(&rt, &fake);
        *fake.issue.lock().unwrap() = SECOND.to_owned();
        sign_in(&rt, &fake);
        // Two starts each: the first with the value, refused, then the plain one.
        assert_eq!(fake.count("POST /api/device/code"), 4);
        let sent = installs(&fake);
        assert_eq!(sent.iter().map(Option::is_some).collect::<Vec<_>>(), [true, false, true, false]);
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap().as_deref(), Some(SECOND));
        assert_eq!(*fake.revoked.lock().unwrap(), vec![TOKEN.to_owned()], "an older server does not replace, so the app ends the earlier device itself");
        assert_eq!(rt.view().state, "signed_in");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_confirmation_that_did_not_get_through_leaves_the_earlier_device_and_waits() {
        // 0 drops the connection; the rest are answers that are neither 204 nor 404.
        for status in [0u16, 500, 400, 403, 429, 502] {
            let (rt, store, dir, fake) = second_sign_in_answered(&format!("lost-{status}"), status);
            assert_eq!(fake.count(KEPT), 2, "{status}: asked once for each sign-in");
            assert_eq!(fake.count("DELETE /api/device/me"), 0, "{status}: nothing is ended with the earlier token");
            assert!(fake.revoked.lock().unwrap().is_empty(), "{status}");
            assert_eq!(store.get(TOKEN_ACCOUNT).unwrap().as_deref(), Some(SECOND), "{status}: the new sign-in is kept");
            let view = rt.view();
            assert_eq!((view.state, view.error), ("signed_in", None), "{status}: it counts as approved");
            assert!(lock(&rt.state).confirm.as_ref().is_some_and(|c| c.old.is_some() && !c.busy), "{status}: waiting, with the earlier token");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn the_next_refresh_sends_a_lost_confirmation_again_before_its_ask_and_then_ends_the_earlier_device_once() {
        let (rt, _store, dir, fake) = second_sign_in_answered("retry", 0);
        assert_eq!(fake.count(KEPT), 2);
        // Still not answered: it stays, and the earlier device too.
        fake.kept_status.store(500, Ordering::SeqCst);
        rt.refresh();
        assert_eq!(fake.count(KEPT), 3);
        assert_eq!(fake.count("DELETE /api/device/me"), 0);
        // Answered: sent before the ask of that refresh, then the earlier device goes, with its own token.
        fake.kept_status.store(204, Ordering::SeqCst);
        let asks = fake.count("GET /api/device/me");
        rt.refresh();
        assert_eq!(fake.count(KEPT), 4);
        assert_eq!(*fake.kept_bearers.lock().unwrap(), vec![TOKEN.to_owned(), SECOND.to_owned(), SECOND.to_owned(), SECOND.to_owned()]);
        let (kept, delete, ask) = (at(&fake, KEPT, 3), at(&fake, "DELETE /api/device/me", 0), at(&fake, "GET /api/device/me", asks));
        assert!(kept < delete && kept < ask, "kept {kept}, delete {delete}, ask {ask}");
        assert_eq!(*fake.revoked.lock().unwrap(), vec![TOKEN.to_owned()]);
        // And never again.
        rt.refresh();
        assert_eq!((fake.count(KEPT), fake.count("DELETE /api/device/me")), (4, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_lost_confirmation_that_an_older_server_answers_404_ends_the_earlier_device_too() {
        let (rt, _store, dir, fake) = second_sign_in_answered("retry-404", 0);
        fake.kept_status.store(404, Ordering::SeqCst);
        rt.refresh();
        assert_eq!(*fake.revoked.lock().unwrap(), vec![TOKEN.to_owned()]);
        assert!(lock(&rt.state).confirm.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_confirmation_the_server_refuses_with_401_is_dropped_and_deletes_nothing_with_the_earlier_token() {
        // The server does not know the new token: the confirmation is dropped, the earlier device stays, and the next ask
        // finds the token refused and forgets it.
        let (rt, store, dir, fake) = second_sign_in_answered("retry-401-gone", 0);
        fake.accepts.store(false, Ordering::SeqCst);
        let view = rt.refresh();
        assert_eq!(fake.count("DELETE /api/device/me"), 0);
        assert!(lock(&rt.state).confirm.is_none(), "dropped");
        assert_eq!(view.state, "signed_out", "the refused token is forgotten as the ask always does");
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);

        // Only the confirmation is refused: the same, and the sign-in itself goes on.
        let (rt, store, dir, fake) = second_sign_in_answered("retry-401", 0);
        fake.kept_status.store(401, Ordering::SeqCst);
        let view = rt.refresh();
        assert_eq!((fake.count(KEPT), fake.count("DELETE /api/device/me")), (3, 0));
        assert!(lock(&rt.state).confirm.is_none(), "dropped");
        assert_eq!(view.state, "signed_in");
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap().as_deref(), Some(SECOND));
        rt.refresh();
        assert_eq!(fake.count(KEPT), 3, "not sent again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancel_or_a_sign_out_drops_a_waiting_confirmation_and_deletes_nothing_with_the_earlier_token() {
        let (rt, _store, dir, fake) = second_sign_in_answered("waits", 0);
        // A third sign-in is started and cancelled: the waiting confirmation is dropped with it.
        rt.sign_in_start(&fake.origin).expect("a start");
        assert!(lock(&rt.state).confirm.is_some(), "a start alone does not drop it");
        rt.sign_in_cancel();
        assert!(lock(&rt.state).confirm.is_none(), "a cancel drops it");
        fake.kept_status.store(204, Ordering::SeqCst);
        let view = rt.refresh();
        assert_eq!(fake.count(KEPT), 2, "nothing more is sent for the sign-in that was kept");
        assert_eq!(fake.count("DELETE /api/device/me"), 0, "and the earlier token is not used to end anything");
        assert!(fake.revoked.lock().unwrap().is_empty());
        assert_eq!(view.state, "signed_in", "the kept sign-in goes on until the server ends it");
        let _ = std::fs::remove_dir_all(&dir);

        // A cancel while another approval's answer is on its way drops it as well.
        let (rt, _store, dir, fake) = second_sign_in_answered("waits-late", 0);
        *fake.issue.lock().unwrap() = THIRD.to_owned();
        poll_out_while(&rt, &fake, || {
            rt.sign_in_cancel();
        });
        assert!(lock(&rt.state).confirm.is_none());
        assert_eq!(fake.count(KEPT), 2);
        assert_eq!(fake.count("DELETE /api/device/me"), 1, "only the unused new device is ended");
        assert_eq!(*fake.revoked.lock().unwrap(), vec![THIRD.to_owned()]);
        let _ = std::fs::remove_dir_all(&dir);

        // A sign-out drops it, and nothing is sent for a sign-in that is gone.
        let (rt, _store, dir, fake) = second_sign_in_answered("waits-out", 0);
        rt.sign_out().expect("signed out");
        assert!(lock(&rt.state).confirm.is_none());
        fake.kept_status.store(204, Ordering::SeqCst);
        rt.refresh();
        assert_eq!(fake.count(KEPT), 2, "nothing more was sent");
        assert_eq!(*fake.revoked.lock().unwrap(), vec![SECOND.to_owned()], "only the sign-out ended the new token");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_sign_in_replaces_a_waiting_confirmation_and_a_locked_store_keeps_it_waiting() {
        let (rt, store, dir, fake) = second_sign_in_answered("newer", 0);
        // The store is locked: no request, and it still waits.
        store.lock(true);
        let before = fake.total();
        rt.refresh();
        assert_eq!(fake.total(), before, "no request while the store is locked");
        store.lock(false);
        assert!(lock(&rt.state).confirm.is_some());
        // A newer sign-in is kept and answered: its confirmation is the one that counts, and it ends the token it replaced.
        *fake.issue.lock().unwrap() = THIRD.to_owned();
        fake.kept_status.store(204, Ordering::SeqCst);
        // The fake accepts the first token and the one it issues now; the second is ended while it is still the issued one.
        sign_in(&rt, &fake);
        assert_eq!(fake.kept_bearers.lock().unwrap().last().map(String::as_str), Some(THIRD));
        assert!(lock(&rt.state).confirm.is_none(), "the newer confirmation was answered");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_approval_the_keychain_cannot_take_ends_the_device_the_server_made_for_it() {
        let (rt, store, dir) = runtime("not-kept");
        let fake = Fake::start();
        // The store is locked between the start and the approval: the token cannot be kept.
        *fake.grant.lock().unwrap() = Mode::Pending;
        rt.sign_in_start(&fake.origin).unwrap();
        *fake.grant.lock().unwrap() = Mode::Approved;
        store.lock(true);
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(rt.sign_in_poll().unwrap_err(), SECRETS_LOCKED);
        store.lock(false);
        assert_eq!(*fake.revoked.lock().unwrap(), vec![TOKEN.to_owned()], "the device the server made is ended");
        assert_eq!(fake.count("POST /api/device/me/kept"), 0, "a sign-in the keychain refused is never confirmed");
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None);
        assert!(!dir.join("server_link.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_file_that_cannot_be_written_ends_the_new_device_and_keeps_the_sign_in_before_it() {
        let (rt, store, dir) = runtime("file-fails");
        let fake = Fake::start();
        sign_in(&rt, &fake);
        *fake.issue.lock().unwrap() = SECOND.to_owned();
        *fake.grant.lock().unwrap() = Mode::Pending;
        rt.sign_in_start(&fake.origin).unwrap();
        *fake.grant.lock().unwrap() = Mode::Approved;
        std::thread::sleep(Duration::from_millis(1100));
        let polled = while_unwritable(&dir, || rt.sign_in_poll());
        assert!(polled.is_err(), "a file that cannot be written fails the sign-in");
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap().as_deref(), Some(TOKEN), "the token before it is back");
        assert!(dir.join("server_link.json").exists());
        assert_eq!(*fake.revoked.lock().unwrap(), vec![SECOND.to_owned()], "the new device is ended, the old one is not");
        assert_eq!(*fake.kept_bearers.lock().unwrap(), vec![TOKEN.to_owned()], "only the first sign-in was confirmed, not the one the file refused");
        assert_eq!(rt.refresh().state, "signed_in", "the old sign-in still works");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refusal_the_hub_hears_forgets_the_token_only_when_the_server_refuses_the_one_kept_now() {
        let wait_for = |what: &str, check: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !check() {
                assert!(std::time::Instant::now() < deadline, "{what} did not happen in time");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        // The token kept now works: one check, and it stays.
        let (rt, store, dir) = runtime("refused-works");
        let rt = Arc::new(rt);
        let fake = Fake::start();
        sign_in(&rt, &fake);
        // The approval asked once; the check is the next one.
        assert_eq!(fake.count("GET /api/device/me"), 1);
        LinkEndpoint(Arc::downgrade(&rt)).refused();
        wait_for("the check", &|| fake.count("GET /api/device/me") == 2 && !rt.checking.load(Ordering::SeqCst));
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap().as_deref(), Some(TOKEN));
        assert_eq!(rt.view().state, "signed_in");
        let _ = std::fs::remove_dir_all(&dir);

        // The server refuses it: it is forgotten, and the view reads as signed out without anything else asking.
        let (rt, store, dir) = runtime("refused-gone");
        let rt = Arc::new(rt);
        let fake = Fake::start();
        sign_in(&rt, &fake);
        fake.accepts.store(false, Ordering::SeqCst);
        LinkEndpoint(Arc::downgrade(&rt)).refused();
        wait_for("the token to be forgotten", &|| store.get(TOKEN_ACCOUNT).unwrap().is_none());
        assert_eq!(rt.view().state, "signed_out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_hub_gets_the_address_and_the_token_of_one_sign_in_in_a_single_read() {
        let (rt, store, dir) = runtime("credential");
        let rt = Arc::new(rt);
        let endpoint = LinkEndpoint(Arc::downgrade(&rt));
        assert_eq!(endpoint.credential().unwrap_err(), Fault::SignedOut, "nothing before a sign-in");
        let fake = Fake::start();
        sign_in(&rt, &fake);
        let (origin, token) = endpoint.credential().unwrap();
        assert_eq!(origin.to_text(), Origin::parse(&fake.origin).unwrap().to_text());
        assert_eq!(token.bearer().as_str(), format!("Bearer {TOKEN}"));
        // The pair is read while the state is held: a sign-in that holds it keeps the read waiting until both are kept.
        let held = lock(&rt.state);
        let reader = {
            let endpoint = LinkEndpoint(Arc::downgrade(&rt));
            std::thread::spawn(move || endpoint.credential().map(|(origin, _)| origin.to_text()))
        };
        std::thread::sleep(Duration::from_millis(100));
        assert!(!reader.is_finished(), "the read waits for the state");
        drop(held);
        assert!(reader.join().unwrap().is_ok());
        // A locked store gives no pair, as it gives no token.
        store.lock(true);
        assert_eq!(endpoint.credential().unwrap_err(), Fault::SignedOut);
        store.lock(false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    const NEW_TOKEN: &str = "hwd_replacedREPLACED-0123456789_abcdefghijklmno";

    /// Arranges that another sign-in (another server, another token) is kept while the next read of the token is under way, the
    /// way a sign-in is kept: under the state lock. A reader that holds that lock makes it wait, and it is kept right after.
    fn replace_during_the_next_read(rt: &Arc<ServerRuntime>, store: &Arc<Lockable>, after: bool, url: &str) -> std::sync::mpsc::Receiver<()> {
        let (rt, kept, url) = (rt.clone(), store.clone(), url.to_owned());
        let (done, finished) = std::sync::mpsc::channel();
        let (waited, wait) = std::sync::mpsc::channel::<()>();
        *store.during_read.lock().unwrap() = Some((
            after,
            Box::new(move || {
                std::thread::spawn(move || {
                    let link = ServerLinkFile::new_with(&url, "99", "Holz's laptop", true).expect("a link");
                    let mut state = lock(&rt.state);
                    kept.inner.set(TOKEN_ACCOUNT, NEW_TOKEN).expect("kept");
                    state.link = Some(link);
                    drop(state);
                    let _ = waited.send(());
                    let _ = done.send(());
                });
                let _ = wait.recv_timeout(Duration::from_millis(300));
            }),
        ));
        finished
    }

    #[test]
    fn a_sign_in_kept_while_the_server_is_asked_is_not_sent_to_the_earlier_address_or_forgotten() {
        for refusal in [false, true] {
            let fake = Fake::start();
            let second = Fake::start();
            let (rt, store, _dir) = runtime(if refusal { "replaced-refused" } else { "replaced-asked" });
            let rt = Arc::new(rt);
            sign_in(&rt, &fake);
            let old = token_load(&*store).expect("readable").expect("a token");

            let replaced = replace_during_the_next_read(&rt, &store, refusal, &second.origin);
            if refusal {
                rt.token_refused(&old);
            } else {
                rt.ask();
            }
            replaced.recv_timeout(Duration::from_secs(10)).expect("the other sign-in was kept");

            // The earlier server never saw the new token (it would have refused it, and the refusal forgets it), and the refusal
            // of the earlier token did not forget the new one.
            assert_eq!(store.inner.get(TOKEN_ACCOUNT).expect("readable").as_deref(), Some(NEW_TOKEN), "refusal: {refusal}");
        }
    }

    #[test]
    fn sign_out_asks_the_server_forgets_only_the_token_and_keeps_the_address() {
        let (rt, store, dir) = runtime("out");
        let fake = Fake::start();
        sign_in(&rt, &fake);
        let view = rt.sign_out().expect("signed out");
        assert_eq!(fake.revokes.load(Ordering::SeqCst), 1, "the server was asked to end this device's sign-in");
        assert_eq!((view.state, view.url.as_str()), ("signed_out", fake.origin.as_str()));
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None);
        assert!(dir.join("server_link.json").exists(), "the file stays");

        // Best effort: a server that cannot be reached does not keep this device signed in.
        let fake = Fake::start();
        let (rt, store, dir2) = runtime("out-down");
        sign_in(&rt, &fake);
        fake.down.store(true, Ordering::SeqCst);
        let view = rt.sign_out().expect("signed out");
        assert_eq!(view.state, "signed_out");
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None);
        assert_eq!(fake.revokes.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn a_start_a_proxy_answers_502_to_504_cannot_reach_the_server_a_429_is_too_many_and_nothing_is_kept() {
        let (rt, store, dir) = runtime("start-status");
        let fake = Fake::start();
        let unreachable = Fault::Unreachable.sentence();
        let too_many = "Too many devices or requests. Try again later.";
        for (status, said) in [(502u16, unreachable), (503, unreachable), (504, unreachable), (429, too_many)] {
            *fake.grant.lock().unwrap() = Mode::Start(status);
            let error = rt.sign_in_start(&fake.origin).expect_err("the start was not answered");
            assert_eq!(error, said, "{status}");
            assert_ne!(error, Fault::Refused.sentence(), "{status}");
            assert!(!error.contains(SERVER_WORDS), "{status}: {error}");
            // Nothing is written and the keychain is not touched.
            assert!(!dir.join("server_link.json").exists(), "{status}");
            assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None, "{status}");
            assert_eq!(rt.view().state, "signed_out", "{status}");
        }
        // The server answers again: the next start works.
        *fake.grant.lock().unwrap() = Mode::Pending;
        let started = rt.sign_in_start(&fake.origin).expect("a sign-in starts");
        assert_eq!(started.code, "BCDF-GHJK");
        assert_eq!(rt.view().state, "signing_in");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_token_the_server_refuses_is_forgotten_and_an_unreachable_server_changes_nothing() {
        let (rt, store, dir) = runtime("refresh");
        let fake = Fake::start();
        sign_in(&rt, &fake);
        // The server says who this device is: the sync switch is on, the remote one is off.
        let view = rt.refresh();
        assert_eq!((view.state, view.sync_on, view.remote_on, view.error), ("signed_in", true, false, None));
        // Unreachable: the token stays and the state says so.
        fake.down.store(true, Ordering::SeqCst);
        let view = rt.refresh();
        assert_eq!(view.state, "unreachable");
        assert_eq!(view.error.as_deref(), Some(Fault::Unreachable.sentence()));
        assert!(store.get(TOKEN_ACCOUNT).unwrap().is_some());
        fake.down.store(false, Ordering::SeqCst);
        assert_eq!(rt.refresh().state, "signed_in", "it recovers with the next answer");
        // Refused: the token is forgotten, the address stays, and the link reads as not signed in.
        fake.accepts.store(false, Ordering::SeqCst);
        let view = rt.refresh();
        assert_eq!((view.state, view.url.as_str()), ("signed_out", fake.origin.as_str()));
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None);
        assert!(dir.join("server_link.json").exists());
        // No sign-in, no request.
        let before = fake.total();
        rt.refresh();
        assert_eq!(fake.total(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn right_after_an_approved_sign_in_the_view_carries_the_switches_the_server_answered() {
        let (rt, store, dir) = runtime("after-approval");
        let fake = Fake::start();
        fake.sync_on.store(true, Ordering::SeqCst);
        fake.remote_on.store(true, Ordering::SeqCst);
        sign_in(&rt, &fake);
        // No refresh was called: the sign-in itself asked the server once who the device is.
        let view = rt.view();
        assert_eq!((view.state, view.sync_on, view.remote_on, view.error), ("signed_in", true, true, None));
        assert_eq!(fake.count("GET /api/device/me"), 1, "one request to the server, made by the approval");
        assert!(store.get(TOKEN_ACCOUNT).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_answer_after_an_approved_sign_in_leaves_it_approved_and_the_view_unreachable() {
        let (rt, store, dir) = runtime("after-approval-503");
        let fake = Fake::start();
        fake.remote_on.store(true, Ordering::SeqCst);
        fake.me_status.store(503, Ordering::SeqCst);
        // The poll is still `approved`, the token and the link file are kept.
        sign_in(&rt, &fake);
        assert!(store.get(TOKEN_ACCOUNT).unwrap().is_some());
        assert!(dir.join("server_link.json").exists());
        let view = rt.view();
        assert_eq!((view.state, view.sync_on, view.remote_on), ("unreachable", false, false));
        assert_eq!(view.error.as_deref(), Some(Fault::Unreachable.sentence()));
        // The server answers again: the next read is the server's.
        fake.me_status.store(0, Ordering::SeqCst);
        let view = rt.refresh();
        assert_eq!((view.state, view.remote_on, view.error), ("signed_in", true, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_locked_store_is_said_without_a_request_and_the_next_call_after_the_unlock_works() {
        let (rt, store, dir) = runtime("locked");
        let fake = Fake::start();
        sign_in(&rt, &fake);
        store.lock(true);
        let before = fake.total();
        let view = rt.refresh();
        assert!(view.locked);
        assert_eq!(view.state, "signed_in");
        assert_eq!(fake.total(), before, "no request while the store is locked");
        assert_eq!(rt.sign_in_start(&fake.origin).unwrap_err(), SECRETS_LOCKED);
        assert_eq!(rt.sign_out().unwrap_err(), SECRETS_LOCKED);
        assert_eq!(rt.token_and_origin().unwrap_err(), Unavailable::Locked);
        assert_eq!(fake.total(), before);
        store.lock(false);
        let view = rt.refresh();
        assert!(!view.locked && view.sync_on, "{view:?}");
        assert!(fake.total() > before);
        // The view and its serial form never hold the token or any part of it.
        let shown = format!("{view:?} {}", serde_json::to_string(&view).unwrap());
        assert!(!shown.contains(TOKEN) && !shown.contains("hwd_") && !shown.contains(&TOKEN[4..]), "{shown}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_server_per_device_until_sign_out_and_only_an_https_origin_in_the_product() {
        let (rt, _store, dir) = runtime("one");
        let first = Fake::start();
        let second = Fake::start();
        sign_in(&rt, &first);
        assert_eq!(rt.sign_in_start(&second.origin).unwrap_err(), OTHER_SERVER);
        assert_eq!(second.total(), 0, "the other server was not asked");
        // The same server again is allowed (a new device token replaces the old one).
        rt.sign_in_start(&first.origin).expect("the same server");
        rt.sign_in_cancel();
        rt.sign_out().unwrap();
        rt.sign_in_start(&second.origin).expect("after Sign out another server is allowed");
        rt.sign_in_cancel();

        // The product takes https origins alone: loopback http is for tests, and the rules of an address hold.
        let product = ServerRuntime::new(scratch("product"), Lockable::new());
        for bad in ["http://127.0.0.1:1", "http://sync.example", "https://sync.example/path", "https://u:p@sync.example", "sync.example", ""] {
            let sentence = product.sign_in_start(bad).unwrap_err();
            assert!(sentence.starts_with("The ") || sentence.contains("address"), "{bad}: {sentence}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_device_name_is_the_computers_name_cleaned_to_the_limit_with_a_fallback() {
        assert_eq!(device_name_from("Holz's laptop", "linux"), "Holz's laptop");
        assert_eq!(device_name_from("  my\u{7}-pc\n ", "windows"), "my-pc");
        assert_eq!(device_name_from(&"n".repeat(100), "linux"), "n".repeat(64));
        assert_eq!(device_name_from(&format!("{}  tail", "é".repeat(63)), "linux").chars().count(), 63, "cut at 64 characters and trimmed");
        assert_eq!(device_name_from("", "macos"), "holzWave on macOS");
        assert_eq!(device_name_from("\u{7}\n", "windows"), "holzWave on Windows");
        assert_eq!(device_name_from("   ", "linux"), "holzWave on Linux");
        assert_eq!(device_name_from("", "android"), "holzWave on Android");
        assert_eq!(device_name_from("", "freebsd"), "holzWave on another system");
        // The name the link file takes: never refused for its length or a control character.
        for computer in ["", "x", &"y".repeat(500), "a\tb"] {
            let name = device_name_from(computer, "linux");
            assert!(ServerLinkFile::new("https://s.example", "1", &name).is_ok(), "{computer:?}");
        }
        assert!(ServerLinkFile::new("https://s.example", "1", &device_name()).is_ok());
    }

    #[test]
    fn nothing_of_the_token_or_the_code_is_in_the_files_or_in_any_error() {
        let (rt, store, dir) = runtime("canary");
        let fake = Fake::start();
        let mut texts: Vec<String> = Vec::new();
        sign_in(&rt, &fake);
        texts.push(format!("{:?}", rt.view()));
        fake.accepts.store(false, Ordering::SeqCst);
        texts.push(format!("{:?}", rt.refresh()));
        fake.down.store(true, Ordering::SeqCst);
        texts.extend(rt.sign_in_start(&fake.origin).err());
        texts.push(format!("{:?}", rt.sign_out()));
        for name in std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()) {
            texts.push(std::fs::read_to_string(&name).unwrap_or_default());
        }
        for text in texts {
            assert!(!text.contains(TOKEN) && !text.contains(CODE) && !text.contains(&TOKEN[4..]) && !text.contains("hwd_") && !text.contains("hwg_"), "{text}");
        }
        assert_eq!(store.get(TOKEN_ACCOUNT).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
