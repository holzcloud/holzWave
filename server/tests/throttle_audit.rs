// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The password sign-in in two steps, the throttle and lock-out, the step-up and the audit lines they leave.

#[path = "support/scratch.rs"]
mod scratch;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::{Arc, Mutex};

use holzwave_server::audit::{Action, Actor, Audit, DetailKey, DetailValue, Event, Outcome, STRANGER_LINES, STRANGER_LINES_PER_ADDRESS, STRANGER_WINDOW_SECS};
use holzwave_server::auth::password::{ArgonGate, derive_split, enrol_password, parse_params};
use holzwave_server::auth::session::{Method, SessionManager, generate_token};
use holzwave_server::auth::signin::{MAX_PENDING, SignIn, SignInError};
use holzwave_server::auth::throttle::{account_key, address_key};
use holzwave_server::auth::totp;
use holzwave_server::clock::{Clock, ManualClock};
use holzwave_server::config::Sessions;
use holzwave_server::keyfile::ServerKey;
use holzwave_server::limits::Limits;
use holzwave_server::sealed::Sealer;
use holzwave_server::store::{AccountId, AccountState, NewAccount, Role, Session, Store};
use holzwave_server::unlock::Kdf;
use scratch::Scratch;
use serde_json::Value;
use zeroize::Zeroizing;

/// 2026-03-01T08:30:00Z, a multiple of thirty seconds.
const NOW: i64 = 1_772_353_800;
const RANGE: std::ops::RangeInclusive<u32> = 20000..=29999;
const ADDR: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7));
const PASSWORD: &str = "correct horse battery";
const WRONG: &str = "wrong horse battery";
const DEVICE: &str = "Firefox on Linux";

struct Fixture {
    scratch: Scratch,
    store: Arc<Store>,
    audit: Arc<Audit>,
    clock: Arc<ManualClock>,
    sessions: Arc<SessionManager>,
    gate: ArgonGate,
    signin: Arc<SignIn>,
    secrets: Mutex<HashMap<String, Zeroizing<[u8; totp::SECRET_BYTES]>>>,
    sealer: Arc<Sealer>,
}

fn fixture(tag: &str) -> Fixture {
    fixture_with(tag, Limits::DEFAULT)
}

fn fixture_with(tag: &str, limits: Limits) -> Fixture {
    fixture_full(tag, limits, MAX_PENDING)
}

fn fixture_full(tag: &str, limits: Limits, max_pending: usize) -> Fixture {
    let scratch = Scratch::new(tag);
    let clock = Arc::new(ManualClock::new(NOW));
    let store = Arc::new(Store::open(scratch.path()).expect("open the store"));
    let audit = Arc::new(Audit::open(scratch.path(), clock.clone()).expect("open the audit log"));
    let sessions = Arc::new(SessionManager::new(store.clone(), clock.clone(), Sessions::default()));
    let gate = ArgonGate::new(2, Kdf::lower_bound());
    let sealer = Arc::new(Sealer::new(&ServerKey::from_bytes([7u8; 32]).expect("a key that is not all zero")));
    let signin = Arc::new(
        SignIn::new(store.clone(), clock.clone(), audit.clone(), sessions.clone(), gate.clone(), sealer.clone())
            .with_limits(limits)
            .with_max_pending(max_pending),
    );
    Fixture { scratch, store, audit, clock, sessions, gate, signin, secrets: Mutex::new(HashMap::new()), sealer }
}

impl Fixture {
    fn bare_account(&self, name: &str) -> AccountId {
        self.store
            .write(|tx| tx.account_create(&NewAccount::new(name, Role::Member), RANGE, NOW))
            .expect("account")
            .id
    }

    async fn password(&self, id: AccountId) {
        enrol_password(&self.gate, &self.store, id, PASSWORD, NOW).await.expect("password");
    }

    fn authenticator(&self, name: &str, id: AccountId) {
        let secret = totp::generate_secret().expect("secret");
        let sealed = self.sealer.seal(&totp::seal_context(id), &secret[..]).expect("seal");
        self.store.write(|tx| tx.totp_set(id, &sealed)).expect("store the secret");
        self.secrets.lock().expect("lock").insert(name.to_owned(), secret);
    }

    /// An account with a password and an authenticator.
    async fn person(&self, name: &str) -> AccountId {
        let id = self.bare_account(name);
        self.password(id).await;
        self.authenticator(name, id);
        id
    }

    /// The code the person's app shows now.
    fn code(&self, name: &str) -> String {
        let secrets = self.secrets.lock().expect("lock");
        let secret = secrets.get(name).expect("a secret");
        totp::code_at(&secret[..], self.clock.unix()).expect("code").to_string()
    }

    /// A six-digit code that is none of the three the window accepts.
    fn wrong_code(&self, name: &str) -> String {
        let secrets = self.secrets.lock().expect("lock");
        let secret = secrets.get(name).expect("a secret");
        let now = self.clock.unix();
        let accepted: Vec<String> =
            [-30, 0, 30].iter().map(|d| totp::code_at(&secret[..], now + d).expect("code").to_string()).collect();
        (0..1_000_000).map(|n| format!("{n:06}")).find(|c| !accepted.contains(c)).expect("a code")
    }

    fn lines(&self) -> Vec<Value> {
        audit_lines(self.scratch.path())
    }

    fn count(&self, action: &str) -> usize {
        self.lines().iter().filter(|l| l["action"] == action).count()
    }

    fn admin(&self, name: &str) -> AccountId {
        self.store
            .write(|tx| tx.account_create(&NewAccount::new(name, Role::Admin), RANGE, NOW))
            .expect("administrator")
            .id
    }

    /// The failures counted under a key now.
    fn failures(&self, key: &str) -> i64 {
        self.store.read(|tx| tx.throttle_get(key, self.clock.unix(), 900)).expect("throttle").failures
    }

    fn session_rows(&self, id: AccountId) -> usize {
        self.store.read(|tx| tx.session_list(id)).expect("list").len()
    }
}

/// Every audit line of every day, in order, as JSON.
fn audit_lines(dir: &Path) -> Vec<Value> {
    let audit = dir.join("server/audit");
    let mut files: Vec<_> = match std::fs::read_dir(&audit) {
        Ok(entries) => entries.map(|e| e.expect("entry").path()).collect(),
        Err(_) => return Vec::new(),
    };
    files.sort();
    files
        .iter()
        .flat_map(|f| std::fs::read_to_string(f).expect("read an audit file").lines().map(str::to_owned).collect::<Vec<_>>())
        .map(|l| serde_json::from_str(&l).unwrap_or_else(|e| panic!("not JSON ({e}): {l}")))
        .collect()
}

/// A line as one short text for the log of a test: the time and the address are cut short.
fn show(line: &Value) -> String {
    format!(
        "{} {} actor={} addr={} target={} detail={}",
        line["action"].as_str().unwrap_or(""),
        line["result"].as_str().unwrap_or(""),
        line["actor"].as_str().unwrap_or(""),
        line["addr"].as_str().unwrap_or(""),
        line["target"].as_str().unwrap_or(""),
        line["detail"]
    )
}

// ---- the tracer ----

#[tokio::test]
async fn tracer_a_password_and_a_code_make_a_session() {
    let f = fixture("so-tracer");
    let alice = f.person("alice").await;
    let before = f.gate.derivations();
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    let after_first = f.gate.derivations() - before;
    assert_eq!(token.expose().len(), 43);
    assert_eq!(f.session_rows(alice), 0, "the first step made no session");
    assert_eq!(f.signin.pending_count(), 1);

    let grant = f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE).expect("second step");
    assert_eq!(grant.session.value.expose().len(), 43);
    let found = f.sessions.lookup(grant.session.value.expose(), f.clock.unix()).expect("the session");
    assert_eq!(found.account_id, alice);
    assert_eq!(found.method, Method::PasswordTotp);
    assert_eq!(found.device, DEVICE);
    assert_eq!(f.signin.pending_count(), 0, "the pending state is gone");
    println!("Derivations: after the happy path = {after_first}");
    assert_eq!(after_first, 1);

    // The same token a second time, with a code of the next step, is Invalid: the state is gone.
    f.clock.advance(30);
    let again = f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE);
    assert_eq!(again.expect_err("used up"), SignInError::Invalid);

    let ok: Vec<Value> = f.lines().into_iter().filter(|l| l["action"] == "signin.ok").collect();
    assert_eq!(ok.len(), 1, "one success line");
    println!("Tracer: {}", show(&ok[0]));
    assert_eq!(ok[0]["actor"], alice.get().to_string());
    assert_eq!(ok[0]["addr"], "192.0.2.7");
    assert_eq!(ok[0]["detail"]["method"], "password_totp");
    let text = std::fs::read_to_string(f.scratch.path().join("server/audit/audit-2026-03-01.jsonl")).expect("file");
    assert!(!text.contains(PASSWORD) && !text.contains(token.expose()) && !text.contains(grant.session.value.expose()));
}

#[tokio::test]
async fn tracer_a_wrong_password_is_invalid_and_leaves_one_line() {
    let f = fixture("so-tracer-pw");
    let alice = f.person("alice").await;
    let before = f.gate.derivations();
    let outcome = f.signin.begin_password("alice", WRONG, ADDR).await;
    let derivations = f.gate.derivations() - before;
    println!("Derivations: after a wrong password = {derivations}");
    assert_eq!(outcome.expect_err("wrong"), SignInError::Invalid);
    assert_eq!(derivations, 1);
    assert_eq!(f.signin.pending_count(), 0);
    assert_eq!(f.session_rows(alice), 0);
    let lines = f.lines();
    assert_eq!(lines.len(), 1);
    println!("Tracer: {}", show(&lines[0]));
    assert_eq!(lines[0]["action"], "signin.fail");
    assert_eq!(lines[0]["actor"], "anonymous");
    assert_eq!(lines[0]["target"], alice.get().to_string());
    assert_eq!(lines[0]["detail"]["step"], "password");
    assert_eq!(lines[0]["detail"]["reason"], "invalid");
}

#[tokio::test]
async fn tracer_a_right_password_with_a_wrong_code_makes_no_session() {
    let f = fixture("so-tracer-code");
    let alice = f.person("alice").await;
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    let outcome = f.signin.finish_totp(token.expose(), &f.wrong_code("alice"), ADDR, DEVICE);
    assert_eq!(outcome.expect_err("wrong code"), SignInError::Invalid);
    assert_eq!(f.session_rows(alice), 0, "no session exists afterwards");
    let lines = f.lines();
    assert_eq!(lines.len(), 1);
    println!("Tracer: {}", show(&lines[0]));
    assert_eq!(lines[0]["action"], "signin.fail");
    assert_eq!(lines[0]["target"], alice.get().to_string());
    assert_eq!(lines[0]["detail"]["step"], "totp");
    // The right code still works afterwards: the state allows three tries.
    let grant = f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE).expect("then the right code");
    assert_eq!(f.session_rows(alice), 1);
    drop(grant);
}

#[tokio::test]
async fn tracer_a_token_that_was_never_issued_is_invalid() {
    let f = fixture("so-tracer-token");
    let alice = f.person("alice").await;
    let stranger = generate_token().expect("a well-formed value").0;
    let outcome = f.signin.finish_totp(stranger.expose(), &f.code("alice"), ADDR, DEVICE);
    assert_eq!(outcome.expect_err("never issued"), SignInError::Invalid);
    for malformed in ["", "short", &"A".repeat(44), &"!".repeat(43)] {
        let outcome = f.signin.finish_totp(malformed, &f.code("alice"), ADDR, DEVICE);
        assert_eq!(outcome.expect_err("malformed"), SignInError::Invalid);
    }
    assert_eq!(f.session_rows(alice), 0);
    assert_eq!(f.signin.pending_count(), 0);
}

// ---- the throttle ----

fn limits(account: u32, address: u32) -> Limits {
    Limits { password_attempts_per_account: account, password_attempts_per_address: address, ..Limits::DEFAULT }
}

async fn wrong(f: &Fixture, name: &str) -> SignInError {
    f.signin.begin_password(name, WRONG, ADDR).await.expect_err("a wrong password")
}

#[tokio::test]
async fn throttle_the_configured_number_of_wrong_passwords_locks_the_name() {
    let f = fixture("th-lock");
    f.person("alice").await;
    for n in 1..=4 {
        assert_eq!(wrong(&f, "alice").await, SignInError::Invalid);
        assert_eq!(f.count("signin.fail"), n);
        assert_eq!(f.count("signin.locked"), 0);
    }
    assert_eq!(wrong(&f, "alice").await, SignInError::Invalid, "the fifth is still answered as a wrong password");
    assert_eq!((f.count("signin.fail"), f.count("signin.locked")), (4, 1), "and writes the lock line, not a fail line");

    let derivations = f.gate.derivations();
    let lines = f.lines().len();
    let at_start = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect_err("locked");
    let SignInError::Throttled { retry_seconds: start } = at_start else { panic!("{at_start:?}") };
    assert!((1..=900).contains(&start));
    assert_eq!(f.gate.derivations(), derivations, "a locked name derives nothing");
    assert_eq!(f.lines().len(), lines, "a refusal during a lock writes no line");

    f.clock.advance(450);
    let half = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect_err("still locked");
    let SignInError::Throttled { retry_seconds: middle } = half else { panic!("{half:?}") };
    println!("Lock: retry_seconds at the start = {start}, half-way = {middle}");
    assert_eq!((start, middle), (900, 450));

    f.clock.advance(449);
    let last = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect_err("the last second");
    assert_eq!(last, SignInError::Throttled { retry_seconds: 1 });

    f.clock.advance(1);
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("the lock has ended");
    f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE).expect("signed in");
    assert_eq!(f.failures(&account_key("alice")), 0, "the completed sign-in cleared the name");
}

/// What a client can see of one attempt, and what the audit file shows of its shape (without the target).
type Seen = (String, u64, Vec<String>);

async fn sequence(f: &Fixture, name: &str) -> Vec<Seen> {
    let mut seen = Vec::new();
    for password in [WRONG, WRONG, WRONG, WRONG, WRONG, PASSWORD, WRONG] {
        let lines = f.lines().len();
        let derivations = f.gate.derivations();
        let outcome = f.signin.begin_password(name, password, ADDR).await;
        let shown = match outcome {
            Ok(_) => "pending".to_owned(),
            Err(e) => format!("{e:?} / {e}"),
        };
        let shapes = f.lines()[lines..]
            .iter()
            .map(|l| format!("{} {} {} {}", l["action"], l["result"], l["actor"], l["detail"]))
            .collect();
        seen.push((shown, f.gate.derivations() - derivations, shapes));
        f.clock.advance(1);
    }
    seen
}

#[tokio::test]
async fn throttle_an_unknown_name_is_throttled_exactly_like_a_known_one() {
    let known = fixture("th-parity-a");
    known.person("alice").await;
    let unknown = fixture("th-parity-b");
    unknown.person("carol").await;
    let a = sequence(&known, "alice").await;
    let b = sequence(&unknown, "nobody").await;
    for (x, y) in a.iter().zip(&b) {
        println!("Parity: known {x:?} | unknown {y:?}");
    }
    assert_eq!(a, b);
    assert!(a[5].0.starts_with("Throttled"), "the right password during the lock is refused: {:?}", a[5]);
    assert_eq!(a[5].1, 0);
    assert!(a[5].2.is_empty());
    // The target is the only difference in the file, and only for the operator.
    let target = |f: &Fixture| f.lines().iter().map(|l| l["target"].as_str().unwrap_or("?").to_owned()).collect::<Vec<_>>();
    assert!(target(&known).iter().all(|t| t == "1"));
    assert!(target(&unknown).iter().all(String::is_empty));
}

#[test]
fn throttle_the_account_key_is_a_hash_of_the_folded_name() {
    let key = account_key("Alice");
    assert_eq!(key, account_key("alice"));
    assert_ne!(key, account_key("alice "), "no trimming");
    assert_ne!(key, account_key(" alice"));
    assert!(key.starts_with("a:") && key.len() == 2 + 64, "{key}");
    assert!(!key.contains("alice"));
    let long = "x".repeat(129);
    assert_eq!(account_key(&long), account_key(&"y".repeat(5_000)), "names that cannot exist share one key");
    assert_ne!(account_key(&long), account_key(&"x".repeat(128)));
}

#[tokio::test]
async fn throttle_upper_case_shares_a_counter_and_a_space_does_not() {
    let f = fixture("th-fold");
    f.person("alice").await;
    for name in ["Alice", "ALICE", "alice"] {
        assert_eq!(wrong(&f, name).await, SignInError::Invalid);
    }
    assert_eq!(f.failures(&account_key("alice")), 3);
    assert_eq!(wrong(&f, "alice ").await, SignInError::Invalid);
    assert_eq!(f.failures(&account_key("alice ")), 1);
    assert_eq!(f.failures(&account_key("alice")), 3);
    for name in ["Alice", "alice"] {
        assert_eq!(wrong(&f, name).await, SignInError::Invalid);
    }
    assert_eq!(f.count("signin.locked"), 1);
    let locked = f.signin.begin_password("ALICE", PASSWORD, ADDR).await.expect_err("locked");
    assert!(matches!(locked, SignInError::Throttled { .. }));
}

#[tokio::test]
async fn throttle_twenty_wrong_passwords_lock_the_address_for_every_name() {
    let f = fixture("th-address");
    f.person("alice").await;
    for n in 0..20 {
        assert_eq!(wrong(&f, &format!("user{n}")).await, SignInError::Invalid);
    }
    assert_eq!((f.count("signin.fail"), f.count("signin.locked")), (19, 1));
    let lines = f.lines().len();
    let derivations = f.gate.derivations();
    for n in 20..50 {
        let outcome = f.signin.begin_password(&format!("user{n}"), WRONG, ADDR).await;
        assert!(matches!(outcome, Err(SignInError::Throttled { .. })), "{outcome:?}");
    }
    let alice = f.signin.begin_password("alice", PASSWORD, ADDR).await;
    assert!(matches!(alice, Err(SignInError::Throttled { .. })), "even a name that was never tried: {alice:?}");
    assert_eq!((f.lines().len(), f.gate.derivations()), (lines, derivations), "no line and no derivation");
    let other: IpAddr = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 9));
    f.signin.begin_password("alice", PASSWORD, other).await.expect("another address is unaffected");
}

#[tokio::test]
async fn throttle_two_ipv6_addresses_of_one_64_share_a_counter() {
    let f = fixture_with("th-v6", limits(100, 2));
    f.person("alice").await;
    let a: IpAddr = "2001:db8:0:1::1".parse().expect("address");
    let b: IpAddr = "2001:db8:0:1:ffff:ffff:ffff:ffff".parse().expect("address");
    let c: IpAddr = "2001:db8:0:1::3".parse().expect("address");
    let elsewhere: IpAddr = "2001:db8:0:2::1".parse().expect("address");
    assert_eq!(address_key(a), address_key(b));
    assert_ne!(address_key(a), address_key(elsewhere));
    let mapped: IpAddr = "::ffff:192.0.2.7".parse().expect("address");
    assert_eq!(address_key(mapped), address_key(ADDR), "an IPv4-mapped address counts as the IPv4 address");
    f.signin.begin_password("one", WRONG, a).await.expect_err("wrong");
    f.signin.begin_password("two", WRONG, b).await.expect_err("wrong");
    let third = f.signin.begin_password("alice", PASSWORD, c).await;
    assert!(matches!(third, Err(SignInError::Throttled { .. })), "{third:?}");
    f.signin.begin_password("alice", PASSWORD, elsewhere).await.expect("another /64 is unaffected");
}

#[tokio::test]
async fn throttle_a_wrong_code_counts_on_both_keys_and_three_remove_the_state() {
    let f = fixture("th-codes");
    f.person("alice").await;
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    assert_eq!((f.failures(&account_key("alice")), f.failures(&address_key(ADDR))), (0, 0), "a right password counts nothing");
    for n in 1..=3 {
        let outcome = f.signin.finish_totp(token.expose(), &f.wrong_code("alice"), ADDR, DEVICE);
        assert_eq!(outcome.expect_err("wrong code"), SignInError::Invalid);
        assert_eq!((f.failures(&account_key("alice")), f.failures(&address_key(ADDR))), (n, n));
    }
    assert_eq!(f.signin.pending_count(), 0, "the third wrong code removed the state");
    let late = f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE);
    assert_eq!(late.expect_err("gone"), SignInError::Invalid, "the right code no longer helps");
    assert_eq!(f.session_rows(AccountId::from_raw(1)), 0);
}

#[tokio::test]
async fn throttle_a_completed_sign_in_clears_the_name_and_leaves_the_address() {
    let f = fixture("th-clear");
    f.person("alice").await;
    wrong(&f, "alice").await;
    wrong(&f, "alice").await;
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    assert_eq!(f.failures(&account_key("alice")), 2, "the first step alone clears nothing");
    f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE).expect("signed in");
    assert_eq!(f.failures(&account_key("alice")), 0);
    assert_eq!(f.failures(&address_key(ADDR)), 2, "the address counter is never cleared by a success");
}

#[tokio::test]
async fn throttle_a_right_password_with_a_wrong_code_does_not_clear_the_name() {
    let f = fixture("th-no-clear");
    f.person("alice").await;
    wrong(&f, "alice").await;
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    f.signin.finish_totp(token.expose(), &f.wrong_code("alice"), ADDR, DEVICE).expect_err("wrong code");
    assert_eq!(f.failures(&account_key("alice")), 2);
}

#[tokio::test]
async fn throttle_a_lock_that_arrives_between_the_steps_ends_the_pending_state() {
    let f = fixture("th-between");
    f.person("alice").await;
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    for _ in 0..5 {
        wrong(&f, "alice").await;
    }
    let lines = f.lines().len();
    let outcome = f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE);
    assert!(matches!(outcome, Err(SignInError::Throttled { .. })), "{outcome:?}");
    assert_eq!(f.signin.pending_count(), 0);
    assert_eq!(f.lines().len(), lines, "no line for a refusal during a lock");
}

#[tokio::test]
async fn throttle_an_administrator_lifts_the_lock_of_a_name() {
    let f = fixture("th-unlock");
    let alice = f.person("alice").await;
    let root = f.admin("root");
    for _ in 0..5 {
        wrong(&f, "alice").await;
    }
    let now = f.clock.unix();
    assert!(f.signin.is_locked("alice", now).expect("state"));
    assert_eq!(f.signin.locked_until("alice", now).expect("state"), Some(now + 900));
    assert!(f.signin.begin_password("alice", PASSWORD, ADDR).await.is_err());

    f.signin.unlock_signin(root, Some(ADDR), alice).expect("unlock");
    let unlock: Vec<Value> = f.lines().into_iter().filter(|l| l["action"] == "account.unlock").collect();
    assert_eq!(unlock.len(), 1);
    println!("Unlock: {}", show(&unlock[0]));
    assert_eq!((unlock[0]["actor"].as_str(), unlock[0]["target"].as_str()), (Some("2"), Some("1")));
    assert_eq!(unlock[0]["result"], "ok");
    assert!(!f.signin.is_locked("alice", now).expect("state"));
    assert_eq!(f.signin.locked_until("alice", now).expect("state"), None);
    f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("not throttled any more");

    // An unlock of a name that is not locked writes its line and changes nothing.
    f.signin.unlock_signin(root, Some(ADDR), alice).expect("unlock again");
    assert_eq!(f.count("account.unlock"), 2);
    assert_eq!(f.failures(&address_key(ADDR)), 5);

    // Only an active administrator can; the refusal leaves its own line.
    let bob = f.bare_account("bob");
    assert_eq!(f.signin.unlock_signin(bob, Some(ADDR), alice).expect_err("not an administrator"), SignInError::Invalid);
    let nobody = AccountId::from_raw(9_999);
    assert_eq!(f.signin.unlock_signin(root, Some(ADDR), nobody).expect_err("no such account"), SignInError::Invalid);
    let refused: Vec<Value> = f.lines().into_iter().filter(|l| l["action"] == "account.unlock" && l["result"] == "fail").collect();
    assert_eq!(refused.len(), 2);
}

#[tokio::test]
async fn throttle_the_lock_answer_is_the_same_for_a_name_that_does_not_exist() {
    let f = fixture("th-state");
    f.person("alice").await;
    let now = f.clock.unix();
    assert!(!f.signin.is_locked("nobody", now).expect("state"));
    for _ in 0..5 {
        wrong(&f, "nobody").await;
    }
    assert!(f.signin.is_locked("nobody", now).expect("state"), "an unknown name is locked like a known one");
    assert_eq!(f.signin.locked_until("nobody", now).expect("state"), Some(now + 900));
    f.clock.advance(900);
    assert!(!f.signin.is_locked("nobody", f.clock.unix()).expect("state"));
}

#[tokio::test]
async fn throttle_a_lock_does_not_touch_the_methods_that_cannot_be_guessed() {
    let f = fixture("th-passkey");
    let alice = f.person("alice").await;
    for _ in 0..5 {
        wrong(&f, "alice").await;
    }
    assert!(f.signin.is_locked("alice", f.clock.unix()).expect("state"));
    // A session by passkey or single sign-on never passes through the throttle.
    for method in [Method::Passkey, Method::Oidc] {
        f.sessions.create(alice, method, f.clock.unix(), DEVICE, Some(ADDR)).expect("a session of a method that cannot be guessed");
    }
    assert_eq!(f.session_rows(alice), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn throttle_sixteen_racing_failures_are_counted_exactly() {
    let f = fixture_with("th-race", limits(100, 100));
    f.person("alice").await;
    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let signin = f.signin.clone();
            tokio::spawn(async move { signin.begin_password("alice", WRONG, ADDR).await.expect_err("wrong") })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.expect("task"), SignInError::Invalid);
    }
    let (account, address) = (f.failures(&account_key("alice")), f.failures(&address_key(ADDR)));
    println!("Race: count = {account} (address {address}), signin.locked lines = {}", f.count("signin.locked"));
    assert_eq!((account, address), (16, 16));
    assert_eq!((f.count("signin.fail"), f.count("signin.locked")), (16, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn throttle_of_racing_failures_exactly_one_starts_the_lock() {
    let f = fixture_with("th-race-lock", limits(5, 100));
    f.person("alice").await;
    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let signin = f.signin.clone();
            tokio::spawn(async move { signin.begin_password("alice", WRONG, ADDR).await.expect_err("wrong") })
        })
        .collect();
    let mut counted = 0;
    for task in tasks {
        match task.await.expect("task") {
            SignInError::Invalid => counted += 1,
            // Locked by the time it came, or as many attempts in work as the limit leaves.
            SignInError::Throttled { .. } | SignInError::Busy => {}
            other => panic!("{other:?}"),
        }
    }
    println!("Race: limit 5, counted failures = {counted}, signin.locked lines = {}", f.count("signin.locked"));
    assert!(counted >= 5);
    assert_eq!(f.count("signin.locked"), 1, "exactly one failure reached the limit");
    assert_eq!(f.count("signin.fail") + f.count("signin.locked"), counted, "one line for each failure that was counted");
    assert_eq!(f.failures(&account_key("alice")), i64::try_from(counted).expect("small"));
    assert!(f.signin.is_locked("alice", f.clock.unix()).expect("state"));
}

#[tokio::test]
async fn throttle_purge_removes_ended_windows_and_keeps_a_lock() {
    let f = fixture_with("th-purge", Limits { lock_duration: std::time::Duration::from_secs(3_600), ..Limits::DEFAULT });
    f.person("alice").await;
    for _ in 0..5 {
        wrong(&f, "alice").await;
    }
    for name in ["x1", "x2", "x3", "x4", "x5"] {
        wrong(&f, name).await;
    }
    f.clock.advance(1_000);
    let now = f.clock.unix();
    assert!(f.signin.is_locked("alice", now).expect("state"), "the lock outlives the window");
    let first = f.signin.purge(now, 2).expect("purge");
    assert_eq!(first.throttle, 2, "at most the number asked for");
    let mut total = first.throttle;
    loop {
        let more = f.signin.purge(now, 2).expect("purge").throttle;
        total += more;
        if more == 0 {
            break;
        }
    }
    assert_eq!(total, 12, "six names, five names from the address and the address; the locked one stays");
    assert!(f.signin.is_locked("alice", now).expect("state"), "a purge during a lock keeps the lock");
    let refused = f.signin.begin_password("alice", PASSWORD, ADDR).await;
    assert!(matches!(refused, Err(SignInError::Throttled { .. })), "{refused:?}");
}

#[tokio::test]
async fn throttle_purge_removes_old_pending_states_a_few_at_a_time() {
    let f = fixture("th-purge-pending");
    f.person("alice").await;
    let mut tokens = Vec::new();
    for _ in 0..3 {
        tokens.push(f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step"));
    }
    assert_eq!(f.signin.pending_count(), 3);
    assert_eq!(f.signin.purge(f.clock.unix() + 300, 10).expect("purge").pending, 0, "still valid at the last second");
    let late = f.clock.unix() + 301;
    assert_eq!(f.signin.purge(late, 2).expect("purge").pending, 2);
    assert_eq!(f.signin.purge(late, 2).expect("purge").pending, 1);
    assert_eq!(f.signin.pending_count(), 0);
    assert_eq!(f.signin.wiped_count(), 3, "every state let go of its material");
}

// ---- a stranger cannot keep a person out ----

/// The default of `limits.password_account_spacing`, in seconds.
const SPACING: u64 = 10;
const STRANGER: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 66));

fn elsewhere(n: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(198, 51, 100, n))
}

/// Five wrong passwords for `name`, each from an address of its own: the name reaches its limit and no address does.
async fn guess_from_five_addresses(f: &Fixture, name: &str) {
    for n in 1..=5 {
        let outcome = f.signin.begin_password(name, WRONG, elsewhere(n)).await;
        assert_eq!(outcome.expect_err("wrong"), SignInError::Invalid, "address {n}");
    }
}

#[tokio::test]
async fn throttle_a_strangers_wrong_passwords_do_not_keep_the_person_out() {
    let f = fixture("th-stranger");
    let alice = f.person("alice").await;
    for _ in 0..5 {
        f.signin.begin_password("alice", WRONG, STRANGER).await.expect_err("wrong");
    }
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("the person, from another address");
    f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE).expect("signed in");
    assert_eq!(f.session_rows(alice), 1);
}

#[tokio::test]
async fn throttle_the_stranger_stays_locked_for_that_name() {
    let f = fixture("th-stranger-locked");
    f.person("alice").await;
    for _ in 0..5 {
        f.signin.begin_password("alice", WRONG, STRANGER).await.expect_err("wrong");
    }
    let derivations = f.gate.derivations();
    let sixth = f.signin.begin_password("alice", PASSWORD, STRANGER).await;
    assert_eq!(sixth.expect_err("locked"), SignInError::Throttled { retry_seconds: 900 });
    assert_eq!(f.gate.derivations(), derivations);
    // The person's sign-in does not lift the stranger's lock.
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE).expect("signed in");
    let after = f.signin.begin_password("alice", PASSWORD, STRANGER).await;
    assert!(matches!(after, Err(SignInError::Throttled { .. })), "{after:?}");
}

#[tokio::test]
async fn throttle_guessing_from_many_addresses_is_spaced_and_never_locks_the_name() {
    let f = fixture("th-spacing");
    let alice = f.person("alice").await;
    guess_from_five_addresses(&f, "alice").await;
    assert!(!f.signin.is_locked("alice", f.clock.unix()).expect("state"), "no address reached the limit");
    let first = f.signin.begin_password("alice", WRONG, elsewhere(6)).await;
    assert_eq!(first.expect_err("let through"), SignInError::Invalid, "one attempt per spacing");
    let derivations = f.gate.derivations();
    let lines = f.lines().len();
    for n in 7..=20 {
        let outcome = f.signin.begin_password("alice", WRONG, elsewhere(n)).await;
        assert_eq!(outcome.expect_err("held"), SignInError::Throttled { retry_seconds: SPACING }, "address {n}");
    }
    assert_eq!((f.gate.derivations(), f.lines().len()), (derivations, lines), "a held attempt costs and writes nothing");
    f.clock.advance(4);
    let early = f.signin.begin_password("alice", PASSWORD, elsewhere(21)).await;
    assert_eq!(early.expect_err("held"), SignInError::Throttled { retry_seconds: SPACING - 4 });
    f.clock.advance(6);
    // The right password from a fresh address, in its slot, signs in; the code is not held by the password's slot.
    let token = f.signin.begin_password("alice", PASSWORD, elsewhere(22)).await.expect("its slot");
    f.signin.finish_totp(token.expose(), &f.code("alice"), elsewhere(22), DEVICE).expect("signed in");
    assert_eq!(f.session_rows(alice), 1);
    assert_eq!(f.count("signin.locked"), 0);
}

#[tokio::test]
async fn throttle_the_spacing_is_the_same_for_a_name_that_does_not_exist() {
    async fn seen(f: &Fixture, name: &str) -> Vec<Seen> {
        let mut seen = Vec::new();
        for (wait, n) in [(0, 1), (0, 2), (0, 3), (0, 4), (0, 5), (0, 6), (0, 7), (4, 8), (6, 9)] {
            f.clock.advance(wait);
            let lines = f.lines().len();
            let derivations = f.gate.derivations();
            let error = f.signin.begin_password(name, WRONG, elsewhere(n)).await.expect_err("wrong");
            let shapes = f.lines()[lines..]
                .iter()
                .map(|l| format!("{} {} {} {}", l["action"], l["result"], l["actor"], l["detail"]))
                .collect();
            seen.push((format!("{error:?}"), f.gate.derivations() - derivations, shapes));
        }
        seen
    }
    let known = fixture("th-spacing-known");
    known.person("alice").await;
    let unknown = fixture("th-spacing-unknown");
    unknown.person("carol").await;
    let a = seen(&known, "alice").await;
    assert_eq!(a, seen(&unknown, "nobody").await);
    assert!(a[6].0.starts_with("Throttled") && a[8].0 == "Invalid", "{a:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn throttle_of_racing_attempts_on_a_spaced_name_exactly_one_is_let_through() {
    let f = fixture("th-spacing-race");
    f.person("alice").await;
    guess_from_five_addresses(&f, "alice").await;
    let tasks: Vec<_> = (0..16)
        .map(|n| {
            let signin = f.signin.clone();
            tokio::spawn(async move { signin.begin_password("alice", WRONG, elsewhere(20 + n)).await.expect_err("wrong") })
        })
        .collect();
    let mut through = 0;
    for task in tasks {
        match task.await.expect("task") {
            SignInError::Invalid => through += 1,
            SignInError::Throttled { retry_seconds } => assert!(retry_seconds <= SPACING),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(through, 1);
}

#[tokio::test]
async fn throttle_wrong_codes_from_many_addresses_are_spaced_and_a_held_one_keeps_the_state() {
    let f = fixture("th-spacing-code");
    let alice = f.person("alice").await;
    let mut tokens = Vec::new();
    for n in 1..=6 {
        tokens.push(f.signin.begin_password("alice", PASSWORD, elsewhere(n)).await.expect("first step"));
    }
    for n in 1..=6 {
        let outcome = f.signin.finish_totp(tokens[usize::from(n - 1)].expose(), &f.wrong_code("alice"), elsewhere(n), DEVICE);
        assert_eq!(outcome.expect_err("wrong code"), SignInError::Invalid, "address {n}");
    }
    let held = f.signin.finish_totp(tokens[0].expose(), &f.wrong_code("alice"), elsewhere(11), DEVICE);
    assert_eq!(held.expect_err("held"), SignInError::Throttled { retry_seconds: SPACING });
    assert_eq!(f.signin.pending_count(), 6, "a held code costs no try");
    f.clock.advance(10);
    f.signin.finish_totp(tokens[0].expose(), &f.code("alice"), elsewhere(1), DEVICE).expect("the same state, later");
    assert_eq!(f.session_rows(alice), 1);
}

#[tokio::test]
async fn throttle_a_strangers_guessing_does_not_end_a_half_finished_sign_in() {
    let f = fixture("th-stranger-between");
    f.person("alice").await;
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    for _ in 0..5 {
        f.signin.begin_password("alice", WRONG, STRANGER).await.expect_err("wrong");
    }
    f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE).expect("signed in");
}

#[tokio::test]
async fn throttle_an_unlock_lifts_every_address_of_the_name_and_the_spacing() {
    let f = fixture("th-unlock-all");
    let alice = f.person("alice").await;
    let root = f.admin("root");
    for address in [STRANGER, ADDR] {
        for _ in 0..5 {
            let _ = f.signin.begin_password("alice", WRONG, address).await;
            f.clock.advance(10);
        }
    }
    let _ = f.signin.begin_password("alice", WRONG, elsewhere(1)).await;
    assert!(f.signin.is_locked("alice", f.clock.unix()).expect("state"));
    let held = f.signin.begin_password("alice", PASSWORD, elsewhere(2)).await;
    assert!(matches!(held, Err(SignInError::Throttled { .. })), "{held:?}");

    f.signin.unlock_signin(root, Some(ADDR), alice).expect("unlock");
    assert!(!f.signin.is_locked("alice", f.clock.unix()).expect("state"));
    for address in [STRANGER, ADDR, elsewhere(2), elsewhere(3)] {
        f.signin.begin_password("alice", PASSWORD, address).await.expect("nothing holds the name");
    }
}

#[tokio::test]
async fn throttle_a_name_locked_by_an_older_server_is_held_for_one_spacing_at_most() {
    let f = fixture("th-older-lock");
    f.person("alice").await;
    // An older server locked the name itself, for everyone.
    let rule = holzwave_server::store::ThrottleRule { window_secs: 900, limit: 5, lock_secs: 900 };
    for _ in 0..5 {
        f.store.write(|tx| tx.throttle_fail(&account_key("alice"), NOW, &rule)).expect("count");
    }
    f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("not locked any more");
}

// ---- the lines of names that do not exist ----

/// The address of a caller number, each in a network of its own.
fn caller(n: u32) -> IpAddr {
    IpAddr::V4(Ipv4Addr::from(0x0a00_0000 + n))
}

/// A failed sign-in of a name nobody has, without a password, so that none is derived.
async fn noise(f: &Fixture, n: u32, addr: IpAddr) {
    let refused = f.signin.begin_password(&format!("ghost{n}"), "", addr).await;
    assert_eq!(refused.expect_err("no password"), SignInError::Invalid);
}

/// Fills the room of the failed password sign-ins of one window: the last line is the one that says it stopped.
async fn fill(f: &Fixture) {
    for n in 0..=STRANGER_LINES {
        noise(f, n, caller(n)).await;
    }
    assert_eq!(f.lines().len(), STRANGER_LINES as usize + 1);
}

/// The failure a passkey or single sign-on request of nobody leaves.
fn other_failure(f: &Fixture, addr: IpAddr) {
    let event = Event::new(Action::SigninFail, Outcome::Fail, Actor::Anonymous, Some(addr))
        .detail(DetailKey::Method, DetailValue::Text("passkey"));
    f.audit.record_stranger(addr, event).expect("record");
}

#[tokio::test]
async fn throttle_noise_from_six_hundred_addresses_stops_after_five_hundred_lines_and_one() {
    let f = fixture("th-noise-all");
    for n in 0..600 {
        noise(&f, n, caller(n)).await;
    }
    println!("Noise: 600 failures of unknown names from 600 addresses: {} lines", f.lines().len());
    assert_eq!((f.count("signin.fail"), f.count("signin.locked")), (500, 1));
    assert_eq!(f.lines().len(), 501);
    assert_eq!(f.lines().last().expect("a line")["action"], "signin.locked", "the last line says that it stopped");
    // A password that is well formed is no way around it.
    f.signin.begin_password("nobody", WRONG, caller(700)).await.expect_err("unknown");
    assert_eq!(f.lines().len(), 501);
    // Every failure is counted, whether its line was written or not.
    assert_eq!(f.failures(&address_key(caller(599))), 1);
    assert_eq!(f.failures(&account_key("ghost599")), 1);
    f.clock.advance(STRANGER_WINDOW_SECS - 1);
    noise(&f, 701, caller(701)).await;
    assert_eq!(f.lines().len(), 501, "the window is not over");
    f.clock.advance(1);
    noise(&f, 702, caller(702)).await;
    assert_eq!(f.lines().len(), 502, "the next window writes again");
}

#[tokio::test]
async fn throttle_noise_from_one_address_stops_after_fifty_lines_and_one() {
    let f = fixture_with("th-noise-one", limits(5, 1_000));
    for n in 0..60 {
        noise(&f, n, STRANGER).await;
    }
    assert_eq!((f.count("signin.fail"), f.count("signin.locked")), (STRANGER_LINES_PER_ADDRESS as usize, 1));
    assert_eq!(f.failures(&address_key(STRANGER)), 60, "every failure is counted");
    noise(&f, 60, ADDR).await;
    assert_eq!(f.count("signin.fail"), STRANGER_LINES_PER_ADDRESS as usize + 1, "another address still writes");
}

#[tokio::test]
async fn throttle_noise_of_passwords_and_of_the_other_methods_do_not_use_up_each_others_room() {
    let f = fixture("th-noise-apart");
    fill(&f).await;
    let full = f.lines().len();
    other_failure(&f, ADDR);
    assert_eq!(f.lines().len(), full + 1, "a failed passkey still has its line");

    let f = fixture("th-noise-apart-2");
    for n in 0..=STRANGER_LINES + 20 {
        other_failure(&f, caller(n));
    }
    let full = f.lines().len();
    assert_eq!(full, STRANGER_LINES as usize + 1);
    noise(&f, 0, ADDR).await;
    assert_eq!(f.lines().len(), full + 1, "a failed password still has its line");
}

#[tokio::test]
async fn throttle_noise_does_not_hide_a_failure_of_an_account_that_exists() {
    let f = fixture("th-noise-known");
    let alice = f.person("alice").await;
    fill(&f).await;
    let full = f.lines().len();
    f.signin.begin_password("alice", WRONG, ADDR).await.expect_err("wrong");
    let lines = f.lines();
    assert_eq!(lines.len(), full + 1);
    let last = lines.last().expect("a line");
    assert_eq!((last["action"].as_str(), last["detail"]["step"].as_str()), (Some("signin.fail"), Some("password")));
    assert_eq!(last["target"], alice.get().to_string());
}

// ---- step-up ----

/// A signed-in session of `name`, and the person's password session value.
async fn signed_in(f: &Fixture, name: &str) -> Session {
    let token = f.signin.begin_password(name, PASSWORD, ADDR).await.expect("first step");
    let grant = f.signin.finish_totp(token.expose(), &f.code(name), ADDR, DEVICE).expect("second step");
    grant.session.session.clone()
}

#[tokio::test]
async fn throttle_a_step_up_with_the_password_makes_an_old_session_fresh() {
    let f = fixture("th-stepup");
    let alice = f.person("alice").await;
    let mut session = signed_in(&f, "alice").await;
    let signed_at = session.last_auth;
    f.clock.advance(6 * 60);
    assert!(!f.sessions.step_up_fresh(&session, f.clock.unix()), "older than the window");
    let lines = f.lines().len();
    f.signin.step_up_password(&mut session, PASSWORD, &f.code("alice"), ADDR).await.expect("step-up");
    assert!(f.sessions.step_up_fresh(&session, f.clock.unix()));
    assert_eq!(session.last_auth, f.clock.unix());
    assert!(session.last_auth > signed_at);
    let stored = f.store.read(|tx| tx.session_get(&session.id_hash)).expect("read").expect("the row");
    assert_eq!(stored.last_auth, f.clock.unix(), "the stored row moved too");
    let new: Vec<Value> = f.lines()[lines..].to_vec();
    assert_eq!(new.len(), 1);
    println!("Step-up: {}", show(&new[0]));
    assert_eq!(new[0]["action"], "session.step_up");
    assert_eq!(new[0]["actor"], alice.get().to_string());
    assert_eq!(new[0]["detail"]["method"], "password_totp");
}

#[tokio::test]
async fn throttle_a_wrong_step_up_changes_nothing_and_counts_on_both_keys() {
    let f = fixture("th-stepup-wrong");
    let alice = f.person("alice").await;
    let mut session = signed_in(&f, "alice").await;
    f.clock.advance(6 * 60);
    let before = session.clone();
    let lines = f.lines().len();
    let outcome = f.signin.step_up_password(&mut session, WRONG, &f.code("alice"), ADDR).await;
    assert_eq!(outcome.expect_err("wrong"), SignInError::Invalid);
    assert_eq!(session, before, "the session is as it was");
    assert!(!f.sessions.step_up_fresh(&session, f.clock.unix()));
    assert_eq!((f.failures(&account_key("alice")), f.failures(&address_key(ADDR))), (1, 1));
    let new: Vec<Value> = f.lines()[lines..].to_vec();
    assert_eq!(new.len(), 1);
    println!("Step-up: {}", show(&new[0]));
    assert_eq!((new[0]["action"].as_str(), new[0]["detail"]["step"].as_str()), (Some("signin.fail"), Some("step_up")));
    assert_eq!(new[0]["target"], alice.get().to_string());
}

#[tokio::test]
async fn throttle_a_step_up_with_a_code_that_is_not_good_is_one_failure_like_a_wrong_password() {
    let f = fixture("th-stepup-code");
    let alice = f.person("alice").await;
    let used = f.code("alice");
    let mut session = signed_in(&f, "alice").await;
    let before = session.clone();
    for (n, (what, code)) in
        [("the code of the sign-in again", used), ("a wrong code", f.wrong_code("alice")), ("a malformed code", "12345".to_owned())].into_iter().enumerate()
    {
        let lines = f.lines().len();
        let outcome = f.signin.step_up_password(&mut session, PASSWORD, &code, ADDR).await;
        assert_eq!(outcome.expect_err(what), SignInError::Invalid, "{what}");
        assert_eq!(session, before, "{what}: the session is as it was");
        let counted = i64::try_from(n).expect("small") + 1;
        assert_eq!((f.failures(&account_key("alice")), f.failures(&address_key(ADDR))), (counted, counted), "{what}");
        let new: Vec<Value> = f.lines()[lines..].to_vec();
        assert_eq!(new.len(), 1, "{what}");
        assert_eq!((new[0]["action"].as_str(), new[0]["detail"]["step"].as_str()), (Some("signin.fail"), Some("step_up")), "{what}");
        assert_eq!(new[0]["detail"]["reason"], "invalid", "{what}: the line does not say which part was wrong");
        assert_eq!(new[0]["target"], alice.get().to_string());
    }
    // A wrong password is refused before the code is looked at, so the code still works, and then works once.
    f.clock.advance(30);
    let code = f.code("alice");
    f.signin.step_up_password(&mut session, WRONG, &code, ADDR).await.expect_err("wrong password");
    f.signin.step_up_password(&mut session, PASSWORD, &code, ADDR).await.expect("the code was not used up");
    f.signin.step_up_password(&mut session, PASSWORD, &code, ADDR).await.expect_err("and it works once");
}

#[tokio::test]
async fn throttle_a_session_that_was_not_made_with_a_password_cannot_step_up_with_one() {
    let f = fixture("th-stepup-method");
    let alice = f.person("alice").await;
    let lines = f.lines().len();
    let derivations = f.gate.derivations();
    for method in [Method::Passkey, Method::Oidc] {
        let mut session = f.sessions.create(alice, method, f.clock.unix(), DEVICE, Some(ADDR)).expect("session").session;
        let outcome = f.signin.step_up_password(&mut session, PASSWORD, &f.code("alice"), ADDR).await;
        assert_eq!(outcome.expect_err("not a password session"), SignInError::Invalid);
    }
    assert_eq!(f.gate.derivations(), derivations, "nothing was derived");
    assert_eq!(f.lines().len(), lines);
    assert_eq!(f.failures(&account_key("alice")), 0, "and nothing was counted");
}

#[tokio::test]
async fn throttle_the_step_up_is_throttled_like_the_first_step() {
    let f = fixture("th-stepup-lock");
    f.person("alice").await;
    let mut session = signed_in(&f, "alice").await;
    for _ in 0..5 {
        f.signin.step_up_password(&mut session, WRONG, &f.code("alice"), ADDR).await.expect_err("wrong");
    }
    assert_eq!((f.count("signin.fail"), f.count("signin.locked")), (4, 1));
    let derivations = f.gate.derivations();
    let outcome = f.signin.step_up_password(&mut session, PASSWORD, &f.code("alice"), ADDR).await;
    assert!(matches!(outcome, Err(SignInError::Throttled { .. })), "{outcome:?}");
    assert_eq!(f.gate.derivations(), derivations);
    // The lock is the one of the name, so the first step is refused too.
    assert!(matches!(f.signin.begin_password("alice", PASSWORD, ADDR).await, Err(SignInError::Throttled { .. })));
}

// ---- the pending state ----

#[test]
fn throttle_the_pending_bound_is_four_thousand_ninety_six_and_cannot_be_raised() {
    // Every pending state costs a real derivation (about a tenth of a second in a test build), so the fill test below runs at
    // a smaller bound. This one pins the number itself, and that no setting goes above it.
    assert_eq!(MAX_PENDING, 4_096);
    assert_eq!(fixture("th-cap-default").signin.max_pending(), 4_096);
    assert_eq!(fixture_full("th-cap-const", Limits::DEFAULT, usize::MAX).signin.max_pending(), 4_096);
}

#[tokio::test]
async fn throttle_the_pending_states_are_bounded_and_the_check_precedes_the_derivation() {
    let f = fixture_full("th-cap", Limits::DEFAULT, 6);
    f.person("alice").await;
    let mut tokens = Vec::new();
    for _ in 0..6 {
        tokens.push(f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("room for it"));
    }
    assert_eq!(f.signin.pending_count(), 6);
    let derivations = f.gate.derivations();
    let lines = f.lines().len();
    let outcome = f.signin.begin_password("alice", PASSWORD, ADDR).await;
    println!("Bounds: the first step beyond the cap = {outcome:?}, derivations after it +{}", f.gate.derivations() - derivations);
    assert_eq!(outcome.expect_err("full"), SignInError::Busy);
    assert_eq!(f.gate.derivations(), derivations, "the check precedes the derivation");
    let new = &f.lines()[lines..];
    assert_eq!(new.len(), 1);
    assert_eq!((new[0]["detail"]["reason"].as_str(), new[0]["detail"]["step"].as_str()), (Some("busy"), Some("password")));
    assert_eq!(f.failures(&account_key("alice")), 0, "a busy server is not the name's fault");
    assert_eq!(f.failures(&address_key(ADDR)), 1, "but the address that keeps asking is counted");
    // A state that ends makes room.
    f.signin.finish_totp(tokens[0].expose(), &f.code("alice"), ADDR, DEVICE).expect("signed in");
    f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("room again");
    // Expired states make room as well.
    f.clock.advance(301);
    f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("expired states are swept");
    assert_eq!(f.signin.pending_count(), 1);
}

#[tokio::test]
async fn throttle_a_pending_state_is_valid_to_the_last_second_and_refused_one_second_later() {
    let f = fixture("th-expiry");
    f.person("alice").await;
    f.person("bob").await;
    let alice = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    let bob = f.signin.begin_password("bob", PASSWORD, ADDR).await.expect("first step");
    f.clock.advance(300);
    let grant = f.signin.finish_totp(alice.expose(), &f.code("alice"), ADDR, DEVICE);
    println!("Bounds: at 300 s = {}, at 301 s = Invalid", if grant.is_ok() { "accepted" } else { "refused" });
    assert!(grant.is_ok(), "accepted at the last second");
    f.clock.advance(1);
    let late = f.signin.finish_totp(bob.expose(), &f.code("bob"), ADDR, DEVICE);
    assert_eq!(late.expect_err("expired"), SignInError::Invalid, "refused with the right code one second later");
    assert_eq!(f.signin.pending_count(), 0, "and the state is gone");
}

#[tokio::test]
async fn throttle_the_key_reaches_the_caller_and_is_wiped_when_every_state_ends() {
    let f = fixture("th-material");
    let alice = f.person("alice").await;
    let expected = {
        let row = f.store.read(|tx| tx.password_get(alice)).expect("read").expect("a row");
        let salt: [u8; 16] = row.salt.as_slice().try_into().expect("salt");
        derive_split(PASSWORD.as_bytes(), &salt, &parse_params(&row.params).expect("params")).expect("derive")
    };
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    let code = f.code("alice");
    let grant = f.signin.finish_totp(token.expose(), &code, ADDR, DEVICE).expect("second step");
    assert!(grant.unlock.kek().same_as(expected.kek()), "the key the password derived reached the caller");
    assert_eq!(f.signin.wiped_count(), 0, "the caller holds it");

    // Nothing printable holds a secret.
    let key = *grant.unlock.kek().expose();
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let list = format!("{key:?}");
    let session_value = grant.session.value.expose().to_owned();
    let printed = [
        format!("{grant:?}"),
        format!("{token:?}"),
        format!("{:?}", grant.unlock),
        format!("{:?}", f.signin),
        format!("{:?}", SignInError::Throttled { retry_seconds: 9 }),
        SignInError::Invalid.to_string(),
        SignInError::Internal.to_string(),
    ];
    for text in &printed {
        for secret in [PASSWORD, code.as_str(), token.expose(), session_value.as_str(), hex.as_str(), list.as_str()] {
            assert!(!text.contains(secret), "a secret is in {text}");
        }
    }
    drop(grant);
    assert_eq!(f.signin.wiped_count(), 1, "the caller's drop wiped it");

    // The other ends of a pending state: three wrong codes, a lock between the steps, expiry by purge, a missing authenticator.
    let wrong_three = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    f.clock.advance(30);
    for _ in 0..3 {
        f.signin.finish_totp(wrong_three.expose(), &f.wrong_code("alice"), ADDR, DEVICE).expect_err("wrong");
    }
    assert_eq!((f.signin.pending_count(), f.signin.wiped_count()), (0, 2));
    let old = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    f.clock.advance(301);
    assert_eq!(f.signin.purge(f.clock.unix(), 10).expect("purge").pending, 1);
    assert_eq!(f.signin.wiped_count(), 3);
    drop(old);
    let swept = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    f.clock.advance(301);
    f.signin.finish_totp(swept.expose(), &f.code("alice"), ADDR, DEVICE).expect_err("expired");
    assert_eq!((f.signin.pending_count(), f.signin.wiped_count()), (0, 4), "an expired state met by its own token goes at once");
    assert_eq!(f.signin.purge(f.clock.unix(), 10).expect("purge").pending, 0);
}

// ---- uniformity ----

#[tokio::test]
async fn throttle_every_refusal_of_the_first_step_looks_the_same() {
    let f = fixture("th-uniform");
    f.person("alice").await;
    // An account without a password (it has an authenticator), one without an authenticator, and a disabled one.
    let carol = f.bare_account("carol");
    f.authenticator("carol", carol);
    let erin = f.bare_account("erin");
    f.password(erin).await;
    let dave = f.person("dave").await;
    f.store.write(|tx| tx.account_set_state(dave, AccountState::Disabled)).expect("disable");
    let _ = f.person("frank").await;

    let mut rows: Vec<(String, String, u64, String)> = Vec::new();
    for (case, name, password) in [
        ("unknown name", "nobody", PASSWORD),
        ("disabled account", "dave", PASSWORD),
        ("no password", "carol", PASSWORD),
        ("no authenticator", "erin", PASSWORD),
        ("wrong password", "alice", WRONG),
    ] {
        let lines = f.lines().len();
        let derivations = f.gate.derivations();
        let outcome = f.signin.begin_password(name, password, ADDR).await;
        let error = outcome.expect_err("no sign-in");
        let shape = f.lines()[lines..]
            .iter()
            .map(|l| format!("{} {} {} {}", l["action"], l["result"], l["actor"], l["detail"]))
            .collect::<Vec<_>>()
            .join(" | ");
        rows.push((case.to_owned(), format!("{error:?} / {error}"), f.gate.derivations() - derivations, shape));
    }
    // The held name: one that exists and one that does not, each after the same wrong passwords from several addresses (the
    // sixth takes the one attempt of the spacing).
    for name in ["frank", "ghost"] {
        for n in 0..6 {
            f.signin.begin_password(name, WRONG, IpAddr::V4(Ipv4Addr::new(198, 51, 100, 10 + n))).await.expect_err("wrong");
        }
    }
    for (case, name) in [("held, known", "frank"), ("held, unknown", "ghost")] {
        let lines = f.lines().len();
        let derivations = f.gate.derivations();
        let error = f.signin.begin_password(name, PASSWORD, ADDR).await.expect_err("held");
        let shape = f.lines()[lines..].iter().map(|l| l.to_string()).collect::<Vec<_>>().join(" | ");
        rows.push((case.to_owned(), format!("{error:?} / {error}"), f.gate.derivations() - derivations, shape));
    }
    for row in &rows {
        println!("Uniformity: {:<17} -> {} | derivations {} | audit {}", row.0, row.1, row.2, if row.3.is_empty() { "-" } else { &row.3 });
    }
    for row in &rows[1..5] {
        assert_eq!((&row.1, row.2, &row.3), (&rows[0].1, rows[0].2, &rows[0].3), "{} differs from the unknown name", row.0);
    }
    assert_eq!(rows[0].2, 1);
    assert!(rows[0].1.starts_with("Invalid"));
    assert_eq!((&rows[5].1, rows[5].2, &rows[5].3), (&rows[6].1, rows[6].2, &rows[6].3));
    assert!(rows[5].1.starts_with("Throttled") && rows[5].2 == 0 && rows[5].3.is_empty());
}

#[tokio::test]
async fn throttle_input_of_a_wrong_size_is_invalid_without_a_derivation_and_counts() {
    let f = fixture("th-bounds");
    f.person("alice").await;
    let big = "p".repeat(1024 * 1024);
    let long = "n".repeat(129);
    let derivations = f.gate.derivations();
    let mut counted = 0;
    for (name, password) in [("", PASSWORD), (long.as_str(), PASSWORD), ("alice", ""), ("alice", big.as_str()), ("alice", &"q".repeat(257))] {
        let outcome = f.signin.begin_password(name, password, ADDR).await;
        assert_eq!(outcome.expect_err("bad size"), SignInError::Invalid);
        counted += 1;
        assert_eq!(f.failures(&address_key(ADDR)), counted, "counted on the address");
    }
    assert_eq!(f.gate.derivations(), derivations, "no derivation for any of them");
    assert_eq!(f.failures(&account_key("alice")), 3, "the empty, the huge and the 257-byte password count on the name");
    assert_eq!(f.failures(&account_key("")) + f.failures(&account_key(&long)), 2, "and the empty and the long name on theirs");
    // A 128-byte name and a 256-byte password are the largest that are looked at.
    let outcome = f.signin.begin_password(&"n".repeat(128), &"q".repeat(256), ADDR).await;
    assert_eq!(outcome.expect_err("no such name"), SignInError::Invalid);
    assert_eq!(f.gate.derivations(), derivations + 1, "at the limit a derivation is made");
    println!("Bounds: name of 0 and 129 bytes, password of 0, 257 and 1048576 bytes are Invalid with no derivation and count");
}

#[tokio::test]
async fn throttle_a_code_of_the_wrong_shape_is_invalid_and_counts() {
    let f = fixture("th-code-shape");
    f.person("bob").await;
    let token = f.signin.begin_password("bob", PASSWORD, ADDR).await.expect("first step");
    for (n, bad) in ["12345", "12345a", "1234567"].into_iter().enumerate() {
        let outcome = f.signin.finish_totp(token.expose(), bad, ADDR, DEVICE);
        assert_eq!(outcome.expect_err("bad code"), SignInError::Invalid);
        let counted = i64::try_from(n + 1).expect("small");
        assert_eq!((f.failures(&account_key("bob")), f.failures(&address_key(ADDR))), (counted, counted));
    }
    assert_eq!(f.signin.pending_count(), 0, "three tries, wrong shape or not");
    println!("Bounds: codes of 5 digits, 7 digits and with a letter are Invalid and each counts as a failed try");
}

// ---- one line per action ----

#[tokio::test]
async fn throttle_every_audited_path_leaves_exactly_one_line_and_never_a_secret() {
    const CANARY: &str = "canary-9f3a-hunter2";
    let f = fixture("th-table");
    let alice = f.person("alice").await;
    let root = f.admin("root");
    let mut table: Vec<(&str, usize, Value)> = Vec::new();
    let mut take = |f: &Fixture, what: &'static str, expect: usize, from: usize| {
        let new = f.lines()[from..].to_vec();
        assert_eq!(new.len(), expect, "{what}: {new:?}");
        if let Some(line) = new.first() {
            table.push((what, new.len(), line.clone()));
        }
        f.lines().len()
    };
    let mut at = 0;

    // signin.ok: both steps together leave one line.
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    at = take(&f, "first step, right", 0, at);
    let mut grant = f.signin.finish_totp(token.expose(), &f.code("alice"), ADDR, DEVICE).expect("second step");
    at = take(&f, "signin.ok", 1, at);

    // signin.fail: password, totp, step_up.
    f.signin.begin_password("alice", WRONG, ADDR).await.expect_err("wrong");
    at = take(&f, "signin.fail password", 1, at);
    let token = f.signin.begin_password("alice", PASSWORD, ADDR).await.expect("first step");
    f.signin.finish_totp(token.expose(), &f.wrong_code("alice"), ADDR, DEVICE).expect_err("wrong code");
    at = take(&f, "signin.fail totp", 1, at);
    f.clock.advance(6 * 60);
    f.signin.step_up_password(&mut grant.session.session, WRONG, &f.code("alice"), ADDR).await.expect_err("wrong");
    at = take(&f, "signin.fail step_up", 1, at);

    // session.step_up
    f.signin.step_up_password(&mut grant.session.session, PASSWORD, &f.code("alice"), ADDR).await.expect("step-up");
    at = take(&f, "session.step_up", 1, at);

    // The canary typed as a user name, and as a password.
    f.signin.begin_password(CANARY, CANARY, ADDR).await.expect_err("unknown");
    at = take(&f, "signin.fail (canary as the name)", 1, at);
    f.signin.begin_password("alice", CANARY, ADDR).await.expect_err("wrong");
    at = take(&f, "signin.fail (canary as the password)", 1, at);

    // signin.locked: four failures are counted under the name by now (password, code, step-up, the canary as password), one
    // more reaches five.
    f.signin.begin_password("alice", WRONG, ADDR).await.expect_err("wrong");
    at = take(&f, "signin.locked", 1, at);
    // A refusal during the lock leaves nothing.
    let refused = f.signin.begin_password("alice", PASSWORD, ADDR).await;
    assert!(matches!(refused, Err(SignInError::Throttled { .. })));
    at = take(&f, "refused during a lock", 0, at);

    // account.unlock
    f.signin.unlock_signin(root, Some(ADDR), alice).expect("unlock");
    take(&f, "account.unlock", 1, at);

    for (what, n, line) in &table {
        println!("Audit table: {what:<40} lines {n} | {}", show(line));
    }
    let text = std::fs::read_to_string(f.scratch.path().join("server/audit/audit-2026-03-01.jsonl")).expect("file");
    for secret in [CANARY, PASSWORD, WRONG, grant.session.value.expose()] {
        assert!(!text.contains(secret), "a secret is in the audit file");
    }
    assert!(!format!("{:?}", f.signin).contains(CANARY));
    let error = f.signin.begin_password(CANARY, CANARY, ADDR).await.expect_err("locked or unknown");
    assert!(!format!("{error:?} {error}").contains(CANARY));
    // Actor, address and target as specified.
    let by = |what: &str| table.iter().find(|t| t.0 == what).map(|t| t.2.clone()).expect("a row");
    assert_eq!((by("signin.ok")["actor"].as_str(), by("signin.ok")["target"].as_str()), (Some("1"), Some("")));
    assert_eq!(by("signin.fail password")["actor"], "anonymous");
    assert_eq!(by("signin.fail totp")["target"], "1");
    assert_eq!(by("signin.fail step_up")["actor"], "1");
    assert_eq!(by("signin.locked")["result"], "fail");
    assert_eq!((by("account.unlock")["actor"].as_str(), by("account.unlock")["target"].as_str()), (Some("2"), Some("1")));
    assert!(table.iter().all(|t| t.2["addr"] == "192.0.2.7"));
}
