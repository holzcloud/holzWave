// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The password sign-in in two steps, and the session it ends in.
//!
//! [`SignIn::begin_password`] checks a user name and a password and, when they are right, answers a [`PendingToken`]: a random
//! value for the half-signed-in state and nothing more. No session exists after it. [`SignIn::finish_totp`] takes the token
//! and a six-digit code, checks the code once (the replay guard of the store) and only then makes the session. The pending
//! state lasts a few minutes, allows a few code attempts, is removed by success, by the last failed attempt and by expiry, and
//! at most [`MAX_PENDING`] of them exist at once.
//!
//! Every refusal of the first step is the one [`SignInError::Invalid`]: an unknown name, a disabled account, an account
//! without a password or without an authenticator and a wrong password all run the same derivation and end the same way.
//! Nothing here holds a password, a code, a token or a key in an error, a `Debug` text, a log line or an audit line. The audit
//! line of an event is built from the closed vocabulary of the audit module, so a password typed into the name field cannot
//! reach the file.

use std::collections::HashMap;
use std::fmt;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use zeroize::Zeroizing;

use crate::audit::{Action, Actor, Audit, AuditError, DetailKey, DetailValue, Event, Outcome};
use crate::auth::password::{ArgonGate, MAX_PASSWORD_BYTES, PasswordError, lookup_password, verify_password};
use crate::auth::session::{Created, Method, SessionManager, parse_token};
use crate::auth::totp::{self, TotpError};
use crate::clock::Clock;
use crate::limits::Limits;
use crate::log::{self, Level};
use crate::auth::throttle::{Admitted, Claim, Policy, Step, Throttle, account_key, address_key};
use crate::sealed::Sealer;
use crate::store::{AccountId, AccountState, Role, Session, Store, StoreError, TokenHash};
use crate::unlock::{Kek, random};

/// The most half-signed-in states that exist at once. The one after them is [`SignInError::Busy`].
pub const MAX_PENDING: usize = 4_096;

/// How many wrong codes one pending state allows. The last one removes it.
pub const CODE_ATTEMPTS: u8 = 3;

/// The longest user name that is looked at, in bytes.
pub const MAX_USERNAME_BYTES: usize = 128;

/// The method of every session this module makes.
const PASSWORD_METHOD: Method = Method::PasswordTotp;

/// What the `Debug` text of a pending token prints.
const PENDING_DEBUG: &str = "PendingToken(..)";

/// What the `Debug` text of the unlock material prints.
const MATERIAL_DEBUG: &str = "UnlockMaterial(..)";

/// Why a sign-in step was refused. No text holds a name, a password, a code, a token or a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInError {
    /// The name, the password, the code or the token is not right. One error for every reason, so that the outcome tells
    /// nothing about which part was wrong.
    Invalid,
    /// Too many tries; the lock ends in `retry_seconds` (at least one).
    Throttled {
        /// Whole seconds until the lock ends.
        retry_seconds: u64,
    },
    /// Too many sign-ins are being processed. Nothing was queued.
    Busy,
    /// Something failed that the person cannot fix. The text says no more than that.
    Internal,
}

impl fmt::Display for SignInError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignInError::Invalid => f.write_str("the name, the password or the code is not right"),
            SignInError::Throttled { retry_seconds } => {
                write!(f, "too many tries, try again in {retry_seconds} seconds")
            }
            SignInError::Busy => f.write_str("too many sign-ins are being checked, try again in a moment"),
            SignInError::Internal => f.write_str("the sign-in could not be completed"),
        }
    }
}

impl std::error::Error for SignInError {}

impl From<StoreError> for SignInError {
    fn from(_: StoreError) -> SignInError {
        SignInError::Internal
    }
}

/// The value of the half-signed-in state: 32 random bytes as 43 base64url characters. Not `Clone`, a marker for `Debug`,
/// wiped when dropped. It opens nothing but the second step.
pub struct PendingToken(Zeroizing<String>);

impl PendingToken {
    /// The 43 characters, for the cookie of the second step.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for PendingToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(PENDING_DEBUG)
    }
}

/// The key-encryption key of the password, carried from the first step to the second and handed to the caller with the
/// session, so that the person's secret store can be opened at sign-in. Not `Clone`, no serialization, a marker for `Debug`,
/// wiped when dropped.
pub struct UnlockMaterial {
    kek: Kek,
    wiped: Arc<AtomicU64>,
}

impl UnlockMaterial {
    /// The key.
    pub fn kek(&self) -> &Kek {
        &self.kek
    }
}

impl fmt::Debug for UnlockMaterial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(MATERIAL_DEBUG)
    }
}

impl Drop for UnlockMaterial {
    fn drop(&mut self) {
        // The key itself is wiped by its own type when the field drops right after this; the count is how a test sees that
        // every end of a pending state let go of its material.
        self.wiped.fetch_add(1, Ordering::SeqCst);
    }
}

/// What a finished sign-in hands to the caller.
#[derive(Debug)]
pub struct Grant {
    /// The new session and the value for its cookie.
    pub session: Created,
    /// The key for the person's secret store.
    pub unlock: UnlockMaterial,
}

/// Which step of a flow an audit line is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Password,
    Totp,
    StepUp,
    Change,
}

impl Stage {
    fn as_str(self) -> &'static str {
        match self {
            Stage::Password => "password",
            Stage::Totp => "totp",
            Stage::StepUp => "step_up",
            Stage::Change => "change",
        }
    }
}

/// Who a step is counted against.
#[derive(Clone, Copy)]
struct Who<'a> {
    /// The key of the typed name, when there is one.
    account: Option<&'a str>,
    /// The key of the client address.
    address: &'a str,
    /// The client address, for the line.
    addr: IpAddr,
}

/// One half-signed-in state.
struct Entry {
    account: AccountId,
    created: i64,
    attempts_left: u8,
    in_flight: bool,
    /// The key the typed name is counted under; the second step counts and clears it.
    account_key: String,
    /// The salt of the password that was proven: a later change of the password ends this state.
    salt: Vec<u8>,
    material: UnlockMaterial,
}

/// The sign-in service.
pub struct SignIn {
    store: Arc<Store>,
    clock: Arc<dyn Clock>,
    audit: Arc<Audit>,
    sessions: Arc<SessionManager>,
    gate: ArgonGate,
    sealer: Arc<Sealer>,
    limits: Limits,
    throttle: Throttle,
    max_pending: usize,
    pending: Mutex<HashMap<TokenHash, Entry>>,
    wiped: Arc<AtomicU64>,
    code_hook: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SignIn(..)")
    }
}

impl SignIn {
    /// The service over the pieces the earlier parts built, with the default limits.
    pub fn new(
        store: Arc<Store>,
        clock: Arc<dyn Clock>,
        audit: Arc<Audit>,
        sessions: Arc<SessionManager>,
        gate: ArgonGate,
        sealer: Arc<Sealer>,
    ) -> SignIn {
        let limits = Limits::DEFAULT;
        SignIn {
            throttle: Throttle::new(store.clone(), Policy::from_limits(&limits)),
            store,
            clock,
            audit,
            sessions,
            gate,
            sealer,
            limits,
            max_pending: MAX_PENDING,
            pending: Mutex::new(HashMap::new()),
            wiped: Arc::new(AtomicU64::new(0)),
            code_hook: None,
        }
    }

    /// The same service, calling `hook` just before every check of a one-time code. For tests that need attempts to overlap.
    pub fn with_code_hook(mut self, hook: Arc<dyn Fn() + Send + Sync>) -> SignIn {
        self.code_hook = Some(hook);
        self
    }

    /// The same service with the limits of the configuration.
    pub fn with_limits(mut self, limits: Limits) -> SignIn {
        self.throttle = Throttle::new(self.store.clone(), Policy::from_limits(&limits));
        self.limits = limits;
        self
    }

    /// The same service with room for fewer half-signed-in states than [`MAX_PENDING`] (never more). For tests that fill the
    /// room, because every state costs a real derivation.
    pub fn with_max_pending(mut self, most: usize) -> SignIn {
        self.max_pending = most.clamp(1, MAX_PENDING);
        self
    }

    /// The most half-signed-in states this service keeps at once.
    pub fn max_pending(&self) -> usize {
        self.max_pending
    }

    /// How many half-signed-in states exist now.
    pub fn pending_count(&self) -> usize {
        self.lock().len()
    }

    /// How many pieces of unlock material have been let go of so far (each wipes its key as it goes). For tests and metrics.
    pub fn wiped_count(&self) -> u64 {
        self.wiped.load(Ordering::SeqCst)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<TokenHash, Entry>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pending_secs(&self) -> i64 {
        i64::try_from(self.limits.pending_signin.as_secs()).unwrap_or(i64::MAX)
    }

    // ---- the audit ----

    fn record(&self, event: &Event) {
        Self::logged(self.audit.record(event));
    }

    /// Logs that a line could not be written; the sign-in goes on.
    fn logged(written: Result<(), AuditError>) {
        if written.is_err() {
            log::event(Level::Error, "signin.audit_failed", &[]);
        }
    }

    /// Counts a failed step and writes its one line, then answers `error`. The line of a failure of a known account is always
    /// written; of those that are about no account (`target` is `None`) only a bounded number is, because anybody can cause
    /// them from any number of addresses. Every failure is counted, whether its line is written or not. `account` is the key of the typed name, or `None`
    /// for a failure that is not about a name (a token that was never issued, a server too busy): that one counts under the
    /// address alone, so that nobody can lock an account by keeping the server busy. The step that reaches a limit writes
    /// `signin.locked` instead of `signin.fail`.
    fn fail(&self, step: Stage, target: Option<AccountId>, who: Who<'_>, now: i64, error: SignInError) -> SignInError {
        let account = if error == SignInError::Busy { None } else { who.account };
        let locked = match self.throttle.record_signin_failure(account, who.address, now) {
            Ok(counted) => counted.started_lock,
            Err(_) => {
                log::event(Level::Error, "signin.throttle_failed", &[]);
                false
            }
        };
        let reason = if error == SignInError::Busy { "busy" } else { "invalid" };
        let action = if locked { Action::SigninLocked } else { Action::SigninFail };
        // A step-up and a check of the current password are made by someone who is signed in; the other steps are made by
        // nobody yet.
        let actor = match (step, target) {
            (Stage::StepUp | Stage::Change, Some(account)) => Actor::Account(account),
            _ => Actor::Anonymous,
        };
        let mut event = Event::new(action, Outcome::Fail, actor, Some(who.addr))
            .detail(DetailKey::Step, DetailValue::Text(step.as_str()));
        if !locked {
            event = event.detail(DetailKey::Reason, DetailValue::Text(reason));
        }
        match target {
            Some(target) => self.record(&event.target(target)),
            None => Self::logged(self.audit.record_password_stranger(who.addr, event)),
        }
        error
    }

    /// The claim of a password attempt, or the error of one that is locked out, not due yet or over what may be in work.
    /// Nothing is counted and no line is written, so a flood of refused attempts grows nothing. One address holds at most the
    /// running places of the password queue and half of the waiting ones, so that it cannot keep all others out.
    fn admit_password(&self, account: &str, address: &str, now: i64) -> Result<Claim, SignInError> {
        let share = self.gate.permits().saturating_add(self.gate.max_waiting() / 2);
        let share = i64::try_from(share).unwrap_or(i64::MAX);
        match self.throttle.admit_signin(account, address, Step::Password, share, now) {
            Ok(Admitted::Pass(claim)) => Ok(claim),
            Ok(Admitted::Locked(retry_seconds) | Admitted::Spaced(retry_seconds)) => {
                Err(SignInError::Throttled { retry_seconds })
            }
            Ok(Admitted::Full) => Err(SignInError::Busy),
            Err(_) => Err(SignInError::Internal),
        }
    }

    // ---- the pending states ----

    /// Removes the states past their time, except those a second step is working on.
    fn sweep(map: &mut HashMap<TokenHash, Entry>, now: i64, secs: i64) {
        map.retain(|_, e| e.in_flight || now <= e.created.saturating_add(secs));
    }

    /// Whether a new state fits now.
    fn has_room(&self, now: i64) -> bool {
        let mut map = self.lock();
        if map.len() >= self.max_pending {
            Self::sweep(&mut map, now, self.pending_secs());
        }
        map.len() < self.max_pending
    }

    /// Takes the state of a token for a code check: it must exist, be within its time and not be checked right now.
    fn reserve(&self, hash: &TokenHash, now: i64) -> Option<(AccountId, String)> {
        let mut map = self.lock();
        let expired = map.get(hash).is_some_and(|e| !e.in_flight && now > e.created.saturating_add(self.pending_secs()));
        if expired {
            map.remove(hash);
            return None;
        }
        let entry = map.get_mut(hash)?;
        if entry.in_flight {
            return None;
        }
        entry.in_flight = true;
        Some((entry.account, entry.account_key.clone()))
    }

    /// Ends a state for good, wiping its material.
    fn discard(&self, hash: &TokenHash) {
        self.lock().remove(hash);
    }

    /// Gives a state back after a check that did not count (a failure of the store).
    fn release(&self, hash: &TokenHash) {
        if let Some(entry) = self.lock().get_mut(hash) {
            entry.in_flight = false;
        }
    }

    /// Counts a wrong code against a state and removes it when none is left.
    fn spend_attempt(&self, hash: &TokenHash) {
        let mut map = self.lock();
        let Some(entry) = map.get_mut(hash) else { return };
        entry.in_flight = false;
        entry.attempts_left = entry.attempts_left.saturating_sub(1);
        if entry.attempts_left == 0 {
            map.remove(hash);
        }
    }

    // ---- the first step ----

    /// The first step: checks the user name and the password and, when they are right, answers the token of the
    /// half-signed-in state. Nothing is signed in.
    ///
    /// In order, each step before anything that costs more: the locks and the spacing ([`SignInError::Throttled`],
    /// no line, no derivation), the size of the input, room for one more pending state ([`SignInError::Busy`]), and then one
    /// derivation. Whatever is wrong after that, the answer is [`SignInError::Invalid`] and a failure is counted under the name
    /// and the address.
    pub async fn begin_password(
        &self,
        username: &str,
        password: &str,
        addr: IpAddr,
    ) -> Result<PendingToken, SignInError> {
        let now = self.clock.unix();
        let account = account_key(username);
        let address = address_key(addr);
        let who = Who { account: Some(&account), address: &address, addr };
        let _claim = self.admit_password(&account, &address, now)?;
        if username.is_empty()
            || username.len() > MAX_USERNAME_BYTES
            || password.is_empty()
            || password.len() > MAX_PASSWORD_BYTES
        {
            return Err(self.fail(Stage::Password, None, who, now, SignInError::Invalid));
        }
        if !self.has_room(now) {
            return Err(self.fail(Stage::Password, None, who, now, SignInError::Busy));
        }
        let folded = username.to_lowercase();
        let (known, stored) = self.store.read(|tx| {
            let account = tx.account_by_username(&folded)?.filter(|a| a.state != AccountState::Deleted);
            let Some(account) = account else { return Ok((None, None)) };
            // An account that is disabled, has no password or has no authenticator is checked like one that does not exist.
            let usable = account.state == AccountState::Active && tx.totp_get(account.id)?.is_some();
            let stored = if usable { lookup_password(tx, &folded)? } else { None };
            Ok((Some(account.id), stored))
        })?;
        let salt = stored.as_ref().map(|found| found.salt().to_vec()).unwrap_or_default();
        match verify_password(&self.gate, stored, password).await {
            Ok(verified) => {
                let (token, hash) = new_token().map_err(|_| SignInError::Internal)?;
                let entry = Entry {
                    account: verified.account,
                    created: now,
                    attempts_left: CODE_ATTEMPTS,
                    in_flight: false,
                    account_key: account.clone(),
                    salt,
                    material: UnlockMaterial { kek: verified.kek, wiped: self.wiped.clone() },
                };
                let mut map = self.lock();
                if map.len() >= self.max_pending {
                    Self::sweep(&mut map, now, self.pending_secs());
                }
                if map.len() >= self.max_pending {
                    drop(map);
                    return Err(self.fail(Stage::Password, None, who, now, SignInError::Busy));
                }
                map.insert(hash, entry);
                Ok(token)
            }
            Err(PasswordError::InvalidCredentials) => Err(self.fail(Stage::Password, known, who, now, SignInError::Invalid)),
            Err(PasswordError::Busy) => Err(self.fail(Stage::Password, None, who, now, SignInError::Busy)),
            Err(_) => Err(SignInError::Internal),
        }
    }

    // ---- the second step ----

    /// The second step: checks the six-digit code of the account behind `token` and, only if it is right and unused, makes the
    /// session (method password and code), clears the failures of the name and ends the half-signed-in state. The state is
    /// gone after every outcome that counts: success, the last wrong code, a lock and expiry. A code that is only not due yet
    /// (the name is spaced) keeps the state and costs no try. A wrong code counts as a failure of the name and of the address.
    /// `device` is a short summary of the browser.
    pub fn finish_totp(&self, token: &str, code: &str, addr: IpAddr, device: &str) -> Result<Grant, SignInError> {
        let now = self.clock.unix();
        let address = address_key(addr);
        match self.throttle.check(None, &address, now) {
            Ok(None) => {}
            Ok(Some(retry_seconds)) => return Err(SignInError::Throttled { retry_seconds }),
            Err(_) => return Err(SignInError::Internal),
        }
        let anonymous = Who { account: None, address: &address, addr };
        let Ok(hash) = parse_token(token) else {
            return Err(self.fail(Stage::Totp, None, anonymous, now, SignInError::Invalid));
        };
        let Some((account, key)) = self.reserve(&hash, now) else {
            return Err(self.fail(Stage::Totp, None, anonymous, now, SignInError::Invalid));
        };
        let who = Who { account: Some(&key), address: &address, addr };
        let _claim = match self.throttle.admit_signin(&key, &address, Step::Code, i64::MAX, now) {
            Ok(Admitted::Pass(claim)) => claim,
            Ok(Admitted::Locked(retry_seconds)) => {
                // Locked after its first step; the state is not kept for a person who cannot go on.
                self.discard(&hash);
                return Err(SignInError::Throttled { retry_seconds });
            }
            Ok(Admitted::Spaced(retry_seconds)) => {
                self.release(&hash);
                return Err(SignInError::Throttled { retry_seconds });
            }
            Ok(Admitted::Full) => {
                self.release(&hash);
                return Err(SignInError::Busy);
            }
            Err(_) => {
                self.release(&hash);
                return Err(SignInError::Internal);
            }
        };
        // A password that was changed since the first step leaves nothing to finish.
        let salt = self.store.read(|tx| Ok(tx.password_get(account)?.map(|credential| credential.salt)));
        let proven = self.lock().get(&hash).map(|entry| entry.salt.clone());
        match salt {
            Ok(salt) if salt == proven => {}
            Ok(_) => {
                self.discard(&hash);
                return Err(self.fail(Stage::Totp, Some(account), who, now, SignInError::Invalid));
            }
            Err(_) => {
                self.release(&hash);
                return Err(SignInError::Internal);
            }
        }
        if let Some(hook) = &self.code_hook {
            hook();
        }
        let checked = self.store.write(|tx| Ok(totp::verify_and_consume(tx, &self.sealer, account, code, now)));
        match checked {
            Ok(Ok(())) => {}
            Ok(Err(TotpError::InvalidCode)) => {
                self.spend_attempt(&hash);
                return Err(self.fail(Stage::Totp, Some(account), who, now, SignInError::Invalid));
            }
            _ => {
                self.release(&hash);
                return Err(SignInError::Internal);
            }
        }
        let Some(entry) = self.lock().remove(&hash) else {
            return Err(SignInError::Internal);
        };
        match self.sessions.create(account, PASSWORD_METHOD, now, device, Some(addr)) {
            Ok(session) => {
                // Only a finished sign-in clears the name; the address is never cleared by a success.
                if self.throttle.clear_signin(&key, &address).is_err() {
                    log::event(Level::Error, "signin.throttle_failed", &[]);
                }
                self.record(
                    &Event::new(Action::SigninOk, Outcome::Ok, Actor::Account(account), Some(addr))
                        .detail(DetailKey::Method, DetailValue::Text(PASSWORD_METHOD.as_str())),
                );
                Ok(Grant { session, unlock: entry.material })
            }
            Err(_) => Err(self.fail(Stage::Totp, Some(account), who, now, SignInError::Invalid)),
        }
    }

    // ---- step-up ----

    /// Proves again, for a sensitive action, that the person at the keyboard knows the password of the session's own account
    /// and holds its authenticator: the same gate, the same throttle and the same single answer as a sign-in. The password is
    /// checked first, and only a right one uses up the code, which works once like the code of a sign-in. Both right move the
    /// session's `last_auth` to now and write one `session.step_up` line; either one wrong is the same failure: it writes one
    /// `signin.fail` with step `step_up`, counts once under the name and the address and leaves the session as it was. A session that was not made with the password (a
    /// passkey or single sign-on) is [`SignInError::Invalid`] before anything is derived or counted: it has nothing to prove
    /// with here.
    pub async fn step_up_password(
        &self,
        session: &mut Session,
        password: &str,
        code: &str,
        addr: IpAddr,
    ) -> Result<(), SignInError> {
        if session.method != PASSWORD_METHOD {
            return Err(SignInError::Invalid);
        }
        let now = self.clock.unix();
        let account = session.account_id;
        let found = self.store.read(|tx| {
            let Some(found) = tx.account_get(account)?.filter(|a| a.state == AccountState::Active) else {
                return Ok(None);
            };
            Ok(Some((found.username.clone(), lookup_password(tx, &found.username)?)))
        })?;
        let Some((username, stored)) = found else {
            return Err(SignInError::Invalid);
        };
        let key = account_key(&username);
        let address = address_key(addr);
        let who = Who { account: Some(&key), address: &address, addr };
        let _claim = self.admit_password(&key, &address, now)?;
        if password.is_empty() || password.len() > MAX_PASSWORD_BYTES {
            return Err(self.fail(Stage::StepUp, Some(account), who, now, SignInError::Invalid));
        }
        match verify_password(&self.gate, stored, password).await {
            Ok(verified) if verified.account == account => {}
            Ok(_) | Err(PasswordError::InvalidCredentials) => {
                return Err(self.fail(Stage::StepUp, Some(account), who, now, SignInError::Invalid));
            }
            Err(PasswordError::Busy) => return Err(self.fail(Stage::StepUp, None, who, now, SignInError::Busy)),
            Err(_) => return Err(SignInError::Internal),
        }
        // The claim above covers the code as well: one confirmation is one attempt.
        match self.store.write(|tx| Ok(totp::verify_and_consume(tx, &self.sealer, account, code, now)))? {
            Ok(()) => {}
            Err(TotpError::InvalidCode) => {
                return Err(self.fail(Stage::StepUp, Some(account), who, now, SignInError::Invalid));
            }
            Err(_) => return Err(SignInError::Internal),
        }
        self.sessions.reauth(session, now).map_err(|_| SignInError::Internal)?;
        self.record(
            &Event::new(Action::SessionStepUp, Outcome::Ok, Actor::Account(account), Some(addr))
                .detail(DetailKey::Method, DetailValue::Text(PASSWORD_METHOD.as_str())),
        );
        Ok(())
    }

    // ---- the current password ----

    /// Checks the password a signed-in person types as the current one before a change of the password: the same gate, the
    /// same throttle (under the name and the address) and the same single answer as the first step of a sign-in. A right
    /// password answers the key of the old password, so that the caller can re-wrap the secret store with it. A wrong one
    /// writes `signin.fail` with the step `change` and counts; it never writes `session.step_up`, and no session is touched
    /// either way. The caller has checked that the account has a password; an account that has none is answered like a wrong
    /// password (after the same derivation).
    pub async fn verify_current(
        &self,
        account: AccountId,
        username: &str,
        password: &str,
        addr: IpAddr,
    ) -> Result<UnlockMaterial, SignInError> {
        let now = self.clock.unix();
        let stored = self.store.read(|tx| Ok(lookup_password(tx, username)?.filter(|found| found.account() == account)))?;
        let key = account_key(username);
        let address = address_key(addr);
        let who = Who { account: Some(&key), address: &address, addr };
        let _claim = self.admit_password(&key, &address, now)?;
        if password.is_empty() || password.len() > MAX_PASSWORD_BYTES {
            return Err(self.fail(Stage::Change, Some(account), who, now, SignInError::Invalid));
        }
        match verify_password(&self.gate, stored, password).await {
            Ok(verified) if verified.account == account => {
                Ok(UnlockMaterial { kek: verified.kek, wiped: self.wiped.clone() })
            }
            Ok(_) | Err(PasswordError::InvalidCredentials) => {
                Err(self.fail(Stage::Change, Some(account), who, now, SignInError::Invalid))
            }
            Err(PasswordError::Busy) => Err(self.fail(Stage::Change, None, who, now, SignInError::Busy)),
            Err(_) => Err(SignInError::Internal),
        }
    }

    // ---- locks ----

    /// Lifts the locks of `target`'s name: an active administrator `actor` clears the failures counted under the name, its
    /// locks from every address and its spacing, so the next attempt is not throttled on its account. The address counters are
    /// not touched. One `account.unlock` line is
    /// written for every call, also when the name was not locked. Anyone who is not an active administrator, and a target that
    /// does not exist, gets [`SignInError::Invalid`] (and a line saying so).
    pub fn unlock_signin(&self, actor: AccountId, addr: Option<IpAddr>, target: AccountId) -> Result<(), SignInError> {
        let found = self.store.read(|tx| {
            let admin = tx.account_get(actor)?.is_some_and(|a| a.state == AccountState::Active && a.role == Role::Admin);
            let name = tx.account_get(target)?.filter(|a| a.state != AccountState::Deleted).map(|a| a.username);
            Ok((admin, name))
        })?;
        let (Some(name), true) = (found.1, found.0) else {
            self.record(
                &Event::new(Action::AccountUnlock, Outcome::Fail, Actor::Account(actor), addr)
                    .target(target)
                    .detail(DetailKey::Reason, DetailValue::Text("invalid")),
            );
            return Err(SignInError::Invalid);
        };
        self.throttle.unlock_name(&account_key(&name))?;
        self.record(&Event::new(Action::AccountUnlock, Outcome::Ok, Actor::Account(actor), addr).target(target));
        Ok(())
    }

    /// Whether the password path of the name is locked from at least one address at `now`. A name that does not exist is
    /// answered like one that does.
    pub fn is_locked(&self, username: &str, now: i64) -> Result<bool, SignInError> {
        Ok(self.throttle.is_locked(username, now)?)
    }

    /// Unix seconds until which the password path of the name is locked from at least one address, or `None` when it is not.
    pub fn locked_until(&self, username: &str, now: i64) -> Result<Option<i64>, SignInError> {
        Ok(self.throttle.locked_until(username, now)?)
    }

    /// Removes what has ended: throttle state whose window is over and which is not locked, and pending states past their
    /// time (their material is wiped). At most `max_rows` of each kind per call; a caller that gets `max_rows` back calls
    /// again. A lock is never removed here.
    pub fn purge(&self, now: i64, max_rows: usize) -> Result<Purged, SignInError> {
        let throttle = self.throttle.purge(now, max_rows)?;
        let secs = self.pending_secs();
        let mut map = self.lock();
        let old: Vec<TokenHash> = map
            .iter()
            .filter(|(_, e)| !e.in_flight && now > e.created.saturating_add(secs))
            .map(|(hash, _)| *hash)
            .take(max_rows)
            .collect();
        for hash in &old {
            map.remove(hash);
        }
        Ok(Purged { throttle, pending: old.len() })
    }
}

/// What a purge removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Purged {
    /// Throttle rows.
    pub throttle: usize,
    /// Pending states.
    pub pending: usize,
}

/// A new pending token and the hash it is kept under.
fn new_token() -> Result<(PendingToken, TokenHash), SignInError> {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    let bytes = Zeroizing::new(random::<32>().map_err(|_| SignInError::Internal)?);
    let value = PendingToken(Zeroizing::new(URL_SAFE_NO_PAD.encode(&bytes[..])));
    Ok((value, crate::store::hash_token(&bytes[..])))
}
