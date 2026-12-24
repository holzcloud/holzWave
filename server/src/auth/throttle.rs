// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Rate limits and lock-outs for sign-in attempts.
//!
//! A failed password or code is counted under three keys: the account key, the SHA-256 of the lower-cased name that was typed;
//! the address key, the client address as the connection admission counts it (an IPv6 address by its /64); and the pair key of
//! that name from that address.
//!
//! - **The pair** is locked when it reaches the limit of a name. A locked pair refuses every attempt, with the right password
//!   too, before anything that costs is done. Other addresses are not affected, so someone who knows a name cannot lock its
//!   owner out.
//! - **The address** is locked the same way when it reaches the limit of an address, for every name.
//! - **The account** is never locked. Once its failures in the window reach the limit of a name, one attempt per spacing is let
//!   through for it, whatever address it comes from, and the others are told how long to wait. This bounds guessing that is
//!   spread over many addresses. The password and the code each have their own slot, so that someone who only guesses
//!   passwords cannot use up the slot the code of the right person needs. The slots are first come, first served: while many
//!   addresses guess one name, its owner competes with them for the next slot.
//!
//! The keys are made from what was typed, not from what exists, so an unknown name is counted, locked and spaced exactly like a
//! known one and the answers tell nothing about which accounts exist.
//!
//! The counts live in the store's `throttle` table and are changed by its atomic upsert, so racing failures are counted
//! exactly and racing requests cannot share a slot. Only a method that can be guessed is throttled; a passkey or a single
//! sign-on cannot be, and does not come here. The sign-in flow turns a lock or a wait into its `Throttled` answer (see the
//! sign-in module).
//!
//! A failure is written after the work, so a check alone would let every attempt made at the same moment pass. A check that
//! lets an attempt through therefore also holds a place for it under each key, a [`Claim`], until the caller has counted the
//! outcome. Stored failures and held places together never pass a limit.
//!
//! Other callers count under keys of their own with [`Throttle::check`] and [`Throttle::record_failure`], where reaching a
//! limit locks the key itself.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest, Sha256};

use crate::limits::Limits;
use crate::proxy::key_of;
use crate::store::{Store, StoreError, ThrottleRule};

/// The longest user name that is hashed as it is. A longer text cannot be a name, and all of them share one key.
const MAX_NAME_BYTES: usize = 128;

/// What the key of an over-long name is made from.
const OVERSIZE: &[u8] = b"\0oversize";

/// The numbers of the throttle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// Failures per account key within the window before it is locked. In a sign-in: before the name from one address is
    /// locked, and before the name itself is spaced.
    pub account_limit: i64,
    /// Failures per address key within the window before it is locked.
    pub address_limit: i64,
    /// How long failures are counted, in seconds.
    pub window_secs: i64,
    /// How long a lock lasts, in seconds.
    pub lock_secs: i64,
    /// Sign-in only: the time between two attempts for a name that reached its limit, in seconds.
    pub account_spacing_secs: i64,
}

fn secs(d: std::time::Duration) -> i64 {
    i64::try_from(d.as_secs()).unwrap_or(i64::MAX)
}

impl Policy {
    /// The policy of the limits in force.
    pub fn from_limits(limits: &Limits) -> Policy {
        Policy {
            account_limit: i64::from(limits.password_attempts_per_account),
            address_limit: i64::from(limits.password_attempts_per_address),
            window_secs: secs(limits.attempt_window),
            lock_secs: secs(limits.lock_duration),
            account_spacing_secs: secs(limits.password_account_spacing),
        }
    }

    fn account_rule(&self) -> ThrottleRule {
        ThrottleRule { window_secs: self.window_secs, limit: self.account_limit, lock_secs: self.lock_secs }
    }

    fn address_rule(&self) -> ThrottleRule {
        ThrottleRule { window_secs: self.window_secs, limit: self.address_limit, lock_secs: self.lock_secs }
    }

    /// The account key of a sign-in is counted and never locked: its `locked_until` holds the next slot instead.
    fn spaced_rule(&self) -> ThrottleRule {
        ThrottleRule { window_secs: self.window_secs, limit: i64::MAX, lock_secs: self.lock_secs }
    }
}

/// The key a user name is counted under: the SHA-256 of the name in lower case, as lower-case hex behind a letter. No trimming:
/// a name with a space around it is another name. A text longer than a name can be shares one key.
pub fn account_key(username: &str) -> String {
    let mut hash = Sha256::new();
    if username.len() > MAX_NAME_BYTES {
        hash.update(OVERSIZE);
    } else {
        hash.update(username.to_lowercase().as_bytes());
    }
    let mut key = String::with_capacity(2 + 64);
    key.push_str("a:");
    for byte in hash.finalize() {
        key.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        key.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
    }
    key
}

/// A key in a space of its own: `scope`, a colon and the SHA-256 of `bytes` as lower-case hex. A caller outside the sign-in
/// uses a scope that is neither `a`, `i`, `code` nor one that begins with `pair`, so that its counts never meet the counts of
/// a sign-in.
pub fn scoped_key(scope: &str, bytes: &[u8]) -> String {
    let mut key = String::with_capacity(scope.len() + 1 + 64);
    key.push_str(scope);
    key.push(':');
    for byte in Sha256::digest(bytes) {
        key.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        key.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
    }
    key
}

/// The key a client address is counted under: the one the connection admission uses (IPv6 grouped by its /64).
pub fn address_key(addr: IpAddr) -> String {
    format!("i:{}", key_of(addr))
}

/// What the pair keys of one account key begin with, one pair for each address.
fn pair_prefix(account: &str) -> String {
    let mut prefix = scoped_key("pair", account.as_bytes());
    prefix.push(':');
    prefix
}

/// The key a name is counted and locked under for one address.
fn pair_key(account: &str, address: &str) -> String {
    scoped_key(pair_prefix(account).trim_end_matches(':'), address.as_bytes())
}

/// The key that holds the slot of the code step of one account key.
fn code_slot_key(account: &str) -> String {
    scoped_key("code", account.as_bytes())
}

/// The seconds from `now` to `until`, at least one.
fn seconds_left(until: i64, now: i64) -> u64 {
    u64::try_from(until.saturating_sub(now)).unwrap_or(1).max(1)
}

/// The two steps of a sign-in that can be guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// A password: the first step, a step-up or the check of the current password.
    Password,
    /// A one-time code, the second step.
    Code,
}

/// The attempts that were let through and are not counted yet, by key.
#[derive(Debug, Clone, Default)]
pub struct InWork(Arc<Mutex<HashMap<String, i64>>>);

/// The places one attempt holds. Dropping it gives them back, so keep it until the outcome of the attempt is counted.
pub struct Claim {
    in_work: InWork,
    keys: Vec<String>,
}

impl std::fmt::Debug for Claim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Claim(..)")
    }
}

impl InWork {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, i64>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hold(&self, map: &mut HashMap<String, i64>, keys: Vec<String>) -> Claim {
        for key in &keys {
            *map.entry(key.clone()).or_insert(0) += 1;
        }
        Claim { in_work: self.clone(), keys }
    }

    /// Lets one attempt through under `keys`, each with the failures its rule allows: the longest lock if one is locked,
    /// [`Admitted::Full`] when the failures and the places already held reach a limit, a claim otherwise.
    pub fn admit(&self, store: &Store, keys: &[(&str, ThrottleRule)], now: i64) -> Result<Admitted, StoreError> {
        let mut map = self.lock();
        let states = store.read(|tx| {
            keys.iter().map(|(key, rule)| tx.throttle_get(key, now, rule.window_secs)).collect::<Result<Vec<_>, _>>()
        })?;
        if let Some(until) = states.iter().filter(|s| s.is_locked(now)).map(|s| s.locked_until).max() {
            return Ok(Admitted::Locked(seconds_left(until, now)));
        }
        let full = keys
            .iter()
            .zip(&states)
            .any(|((key, rule), state)| state.failures.saturating_add(map.get(*key).copied().unwrap_or(0)) >= rule.limit);
        if full {
            return Ok(Admitted::Full);
        }
        let claim = self.hold(&mut map, keys.iter().map(|(key, _)| (*key).to_owned()).collect());
        Ok(Admitted::Pass(claim))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut map = self.in_work.lock();
        for key in &self.keys {
            if let Some(held) = map.get_mut(key) {
                *held -= 1;
                if *held <= 0 {
                    map.remove(key);
                }
            }
        }
    }
}

/// What a check of an attempt answers.
#[derive(Debug)]
pub enum Admitted {
    /// The attempt may go on; keep the claim until its outcome is counted.
    Pass(Claim),
    /// A key is locked for these seconds (at least one).
    Locked(u64),
    /// As many attempts are in work as the limit leaves. Nothing is locked; the same request can be made again.
    Full,
    /// The name reached its limit and its next slot is not due for these seconds. Nothing is locked.
    Spaced(u64),
}

/// What one counted failure did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    /// Whether this failure was the one that reached a limit and started a lock.
    pub started_lock: bool,
}

/// The throttle over the store.
#[derive(Debug, Clone)]
pub struct Throttle {
    store: Arc<Store>,
    policy: Policy,
    in_work: InWork,
}

impl Throttle {
    /// A throttle with `policy`.
    pub fn new(store: Arc<Store>, policy: Policy) -> Throttle {
        Throttle { store, policy, in_work: InWork::default() }
    }

    /// The policy in force.
    pub fn policy(&self) -> Policy {
        self.policy
    }

    /// The seconds left of the longest lock among the keys at `now` (at least one), or `None` when none is locked. Only
    /// reads; nothing is counted.
    pub fn check(&self, account: Option<&str>, address: &str, now: i64) -> Result<Option<u64>, StoreError> {
        let window = self.policy.window_secs;
        let (a, b) = self.store.read(|tx| {
            let a = match account {
                Some(key) => Some(tx.throttle_get(key, now, window)?),
                None => None,
            };
            Ok((a, tx.throttle_get(address, now, window)?))
        })?;
        let until = [a, Some(b)].into_iter().flatten().filter(|s| s.is_locked(now)).map(|s| s.locked_until).max();
        Ok(until.map(|u| seconds_left(u, now)))
    }

    /// Lets one attempt through for the account key and the address key, when [`Throttle::check`] would, and holds its place
    /// (see [`InWork::admit`]). For a caller outside the sign-in that counts with [`Throttle::record_failure`].
    pub fn admit(&self, account: &str, address: &str, now: i64) -> Result<Admitted, StoreError> {
        let keys = [(account, self.policy.account_rule()), (address, self.policy.address_rule())];
        self.in_work.admit(&self.store, &keys, now)
    }

    /// Whether an attempt of a sign-in for the account key from the address key may go on at `now`. A locked pair or address
    /// answers [`Admitted::Locked`]; attempts in work that reach the limit of the pair or the address, or more than
    /// `address_share` of them from this address, answer [`Admitted::Full`]. Both take nothing. A name that reached its limit lets this call take the slot of
    /// `step` when it is due, so call it once for each attempt; otherwise it answers [`Admitted::Spaced`]. It writes only
    /// when it takes a slot, so a flood of refused attempts changes nothing.
    pub fn admit_signin(
        &self,
        account: &str,
        address: &str,
        step: Step,
        address_share: i64,
        now: i64,
    ) -> Result<Admitted, StoreError> {
        let policy = self.policy;
        let window = policy.window_secs;
        let pair = pair_key(account, address);
        let slot = match step {
            Step::Password => account.to_owned(),
            Step::Code => code_slot_key(account),
        };
        let mut map = self.in_work.lock();
        let (from, everywhere, name, next) = self.store.read(|tx| {
            Ok((
                tx.throttle_get(&pair, now, window)?,
                tx.throttle_get(address, now, window)?,
                tx.throttle_get(account, now, window)?,
                tx.throttle_get(&slot, now, window)?.locked_until,
            ))
        })?;
        if let Some(until) = [from, everywhere].into_iter().filter(|s| s.is_locked(now)).map(|s| s.locked_until).max() {
            return Ok(Admitted::Locked(seconds_left(until, now)));
        }
        let held = |key: &str| map.get(key).copied().unwrap_or(0);
        if from.failures.saturating_add(held(&pair)) >= policy.account_limit
            || everywhere.failures.saturating_add(held(address)) >= policy.address_limit
            || held(address) >= address_share
        {
            return Ok(Admitted::Full);
        }
        if name.failures.saturating_add(held(account)) >= policy.account_limit {
            let spacing = policy.account_spacing_secs;
            if next > now && next <= now.saturating_add(spacing) {
                return Ok(Admitted::Spaced(seconds_left(next, now)));
            }
            // The slot looks free; the upsert decides which of the racing requests gets it.
            if !self.store.write(|tx| tx.throttle_take_slot(&slot, now, spacing))? {
                return Ok(Admitted::Spaced(seconds_left(now.saturating_add(spacing), now)));
            }
        }
        let keys = vec![pair, address.to_owned(), account.to_owned()];
        Ok(Admitted::Pass(self.in_work.hold(&mut map, keys)))
    }

    /// Counts one failure under the address key and, when there is one, the account key, in one transaction.
    pub fn record_failure(&self, account: Option<&str>, address: &str, now: i64) -> Result<Failure, StoreError> {
        let policy = self.policy;
        self.store.write(|tx| {
            let mut started = false;
            if let Some(key) = account {
                started |= tx.throttle_fail(key, now, &policy.account_rule())?.failures == policy.account_limit;
            }
            started |= tx.throttle_fail(address, now, &policy.address_rule())?.failures == policy.address_limit;
            Ok(Failure { started_lock: started })
        })
    }

    /// Counts one failure of a sign-in in one transaction: under the address key and, when there is one, under the account key
    /// and its pair with the address. The pair and the address can start a lock; the account key cannot.
    pub fn record_signin_failure(&self, account: Option<&str>, address: &str, now: i64) -> Result<Failure, StoreError> {
        let policy = self.policy;
        self.store.write(|tx| {
            let mut started = false;
            if let Some(account) = account {
                tx.throttle_fail(account, now, &policy.spaced_rule())?;
                let pair = pair_key(account, address);
                started |= tx.throttle_fail(&pair, now, &policy.account_rule())?.failures == policy.account_limit;
            }
            started |= tx.throttle_fail(address, now, &policy.address_rule())?.failures == policy.address_limit;
            Ok(Failure { started_lock: started })
        })
    }

    /// Forgets what a finished sign-in makes moot: the count and the slots of the account key and its pair with this address.
    /// The locks of the name from other addresses and the count of the address stay.
    pub fn clear_signin(&self, account: &str, address: &str) -> Result<(), StoreError> {
        self.store.write(|tx| {
            for key in [account, &code_slot_key(account), &pair_key(account, address)] {
                tx.throttle_clear(key)?;
            }
            Ok(())
        })
    }

    /// An administrator's unlock of a name: forgets the count and the slots of the account key and its pairs with every
    /// address, in one transaction. The counts of the addresses stay.
    pub fn unlock_name(&self, account: &str) -> Result<(), StoreError> {
        self.store.write(|tx| {
            tx.throttle_clear(account)?;
            tx.throttle_clear(&code_slot_key(account))?;
            tx.throttle_clear_under(&pair_prefix(account))?;
            Ok(())
        })
    }

    /// Forgets the failures of a key; answers whether there were any.
    pub fn clear_account(&self, account: &str) -> Result<bool, StoreError> {
        self.store.write(|tx| tx.throttle_clear(account))
    }

    /// Whether the name is locked from at least one address at `now`.
    pub fn is_locked(&self, username: &str, now: i64) -> Result<bool, StoreError> {
        Ok(self.locked_until(username, now)?.is_some())
    }

    /// Unix seconds until which the name is locked from at least one address (the latest of those locks), or `None`.
    pub fn locked_until(&self, username: &str, now: i64) -> Result<Option<i64>, StoreError> {
        let prefix = pair_prefix(&account_key(username));
        self.store.read(|tx| tx.throttle_locked_under(&prefix, now))
    }

    /// Removes the state whose window ended and that is not locked, at most `max_rows` of it; answers how many. A caller that
    /// gets `max_rows` back calls again.
    pub fn purge(&self, now: i64, max_rows: usize) -> Result<usize, StoreError> {
        // The wrong codes of devices are counted in the same table over a window of their own.
        let window = self.policy.window_secs.max(crate::device::GRANT_FAILURES.window_secs);
        self.store.write(|tx| tx.throttle_purge(now, window, max_rows))
    }
}
