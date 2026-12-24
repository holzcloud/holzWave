// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The device grant through the real router and the real store: an app that has no credential starts a grant, shows a code,
//! and gets a device token exactly once after a person approves it under their own login with a recent sign-in. Then its abuse
//! cases: denial, expiry, slowing down, the throttles on wrong codes, the caps on open grants, the one-time delivery, the cap on
//! devices, and what the audit lines hold.
//!
//! The router is called as a `tower` service (no socket) over the real services of `support/api_env.rs`; the manual clock of the
//! environment moves time, so no test sleeps.

#![cfg(feature = "in-process-workers")]

#[path = "support/api_env.rs"]
mod api_env;
#[path = "support/auth_env.rs"]
mod auth_env;
#[path = "support/device_env.rs"]
mod device_env;
#[path = "support/edge.rs"]
mod edge;

use std::net::IpAddr;

use api_env::ApiEnv;
use device_env::{
    APPROVE, DENY, LOOKUP, ME, MY_DEVICES, absent, account_of, approve, bearer_get, code, deny,
    device_rows, devices_of, grant_flow, grant_flow_with, grant_poll_with, grant_rows, install_value,
    kept, lookup, native_post_from, open, poll, poll_from, shape, start, start_from, turn_on,
};
use edge::{ORIGIN, Resp};
use holzwave_server::clock::{Clock as _, from_unix, rfc3339};
use holzwave_server::device::{
    DEVICE_IDLE_DEFAULT, GRANT_TTL, MAX_DEVICES_PER_ACCOUNT, MAX_PENDING, MAX_PENDING_PER_ADDR, MAX_PENDING_PER_NET,
    POLL_INTERVAL, UNCONFIRMED_DEVICE_TTL, USER_CODE_ALPHABET,
};
use holzwave_server::http::features::Feature;
use holzwave_server::store::AccountState;
use serde_json::json;

fn env() -> ApiEnv {
    ApiEnv::new()
}

fn state(resp: &Resp) -> String {
    resp.json()["state"].as_str().unwrap_or_default().to_owned()
}

fn is_user_code(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 9
        && bytes[4] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || USER_CODE_ALPHABET.contains(b))
}

// ---------------------------------------------------------------------------------------------------------------------
// The whole flow
// ---------------------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn tracer_an_app_with_nothing_in_hand_gets_a_working_device_token_only_through_a_persons_approval()
 {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let account = account_of(&env, "alice");

    // 1. The start: no cookie, no credential, a name and a platform.
    let resp = env
        .send(device_env::native_post(
            device_env::CODE,
            &device_env::start_body("Alice's laptop", "macos"),
        ))
        .await;
    assert_eq!(resp.status, 200, "{}", resp.text());
    assert_eq!(resp.header("cache-control").as_deref(), Some("no-store"));
    assert!(resp.all("set-cookie").is_empty());
    let started = resp.json();
    let members: Vec<&str> = {
        let mut names: Vec<&str> = started
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        names.sort_unstable();
        names
    };
    assert_eq!(
        members,
        [
            "device_code",
            "expires_in",
            "interval",
            "user_code",
            "verification_uri",
            "verification_uri_complete"
        ]
    );
    let device_code = started["device_code"]
        .as_str()
        .expect("a device code")
        .to_owned();
    let user_code = started["user_code"]
        .as_str()
        .expect("a user code")
        .to_owned();
    assert!(
        device_code.starts_with("hwg_") && device_code.len() == 4 + 43,
        "the device code has its shape"
    );
    assert!(
        is_user_code(&user_code),
        "the user code has the form XXXX-XXXX: {user_code}"
    );
    assert_eq!(
        started["verification_uri"],
        format!("{ORIGIN}/"),
        "the address is the server's own origin"
    );
    assert_eq!(
        started["verification_uri_complete"],
        format!("{ORIGIN}/#device={user_code}")
    );
    assert_eq!(
        (started["expires_in"].as_i64(), started["interval"].as_i64()),
        (Some(GRANT_TTL), Some(POLL_INTERVAL))
    );
    assert_eq!((GRANT_TTL, POLL_INTERVAL), (600, 5));
    assert_eq!(grant_rows(&env), 1);
    assert_eq!(device_rows(&env), 0, "no device exists before the approval");

    // 2. Until the person decides, the app is told to wait.
    let waiting = poll(&env, &device_code).await;
    assert_eq!(
        (waiting.status.as_u16(), state(&waiting).as_str()),
        (200, "pending"),
        "{}",
        waiting.text()
    );
    assert_eq!(waiting.json()["interval"], POLL_INTERVAL);
    assert_eq!(device_rows(&env), 0);

    // 3. The lookup shows what the person is asked to approve: the name, the platform, the address and the time.
    let seen = lookup(&env, &alice, &user_code).await;
    assert_eq!(seen.status, 200, "{}", seen.text());
    assert_eq!(
        seen.json(),
        json!({ "name": "Alice's laptop", "platform": "macos", "addr": "0.0.0.0", "created_at": rfc3339(from_unix(env.clock.unix())) })
    );
    assert!(
        !seen.text().contains(&user_code) && !seen.text().contains(&device_code),
        "the answer repeats no code"
    );
    assert_eq!(device_rows(&env), 0, "a lookup decides nothing");

    // 4. The approval.
    let approved = approve(&env, &alice, &user_code).await;
    assert_eq!(approved.status, 204, "{}", approved.text());
    assert_eq!(
        device_rows(&env),
        0,
        "an approval makes no device; the app's poll does"
    );

    // 5. The next poll (after the interval) gets the token, once.
    env.clock.advance(POLL_INTERVAL);
    let delivered = poll(&env, &device_code).await;
    assert_eq!(delivered.status, 200, "{}", delivered.text());
    assert_eq!(
        delivered.header("cache-control").as_deref(),
        Some("no-store")
    );
    assert_eq!(
        delivered.header("content-type").as_deref(),
        Some("application/json")
    );
    let body = delivered.json();
    assert_eq!(body["state"], "approved");
    assert_eq!(
        body.as_object().map(|o| o.len()),
        Some(4),
        "state, token, device id and expiry, nothing else: {body}"
    );
    let token = body["token"].as_str().expect("a token").to_owned();
    assert!(
        token.starts_with("hwd_") && token.len() == 4 + 43,
        "the token has its shape"
    );
    let device_id = body["device_id"].as_i64().expect("a device id");
    assert_eq!(
        body["expires_at"],
        rfc3339(from_unix(
            env.clock.unix() + holzwave_server::device::DEVICE_IDLE_DEFAULT
        ))
    );
    assert_eq!(grant_rows(&env), 0, "the grant is gone");

    // 6. The token works on a device route and names the device.
    let me = env.send(bearer_get(ME, &token)).await;
    assert_eq!(me.status, 200, "{}", me.text());
    assert_eq!(me.json()["device"]["id"], device_id);
    assert_eq!(me.json()["device"]["name"], "Alice's laptop");
    assert_eq!(me.json()["device"]["platform"], "macos");

    // 7. The device is the approver's: it is in the store's list for her account and in nobody else's.
    let devices = devices_of(&env, account);
    assert_eq!(devices.len(), 1);
    assert_eq!(
        (devices[0].id, devices[0].name.as_str()),
        (device_id, "Alice's laptop")
    );
    env.member("bob");
    assert!(devices_of(&env, account_of(&env, "bob")).is_empty());
    let listed = env.send(env.get_as(MY_DEVICES, &alice)).await;
    assert_eq!(
        listed.json()["devices"].as_array().map(Vec::len),
        Some(1),
        "{}",
        listed.text()
    );
}

#[tokio::test]
async fn a_user_code_is_read_as_a_person_types_it_and_a_wrong_letter_is_the_same_answer_as_an_unknown_code()
 {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let started = start(&env, "Phone", "android").await;
    let compact: String = started.user_code.chars().filter(|c| *c != '-').collect();
    let spelled = [
        started.user_code.to_lowercase(),
        compact.clone(),
        compact.to_lowercase(),
        format!("  {} {}  ", compact[..4].to_lowercase(), &compact[4..]),
        format!("{}-{}", &compact[..4], &compact[4..]),
    ];
    for text in &spelled {
        let resp = lookup(&env, &alice, text).await;
        assert_eq!(resp.status, 200, "{text:?}: {}", resp.text());
        assert_eq!(resp.json()["name"], "Phone");
    }
    // A letter outside the alphabet (a vowel) leaves seven letters: it names no code. So does a code nobody made.
    let with_a_vowel = format!("{}A", &compact[..7]);
    let unknown = if compact.starts_with("BCDF") {
        "GHJK-LMNP"
    } else {
        "BCDF-GHJK"
    };
    let wrong = lookup(&env, &alice, &with_a_vowel).await;
    let never_made = lookup(&env, &alice, unknown).await;
    assert_eq!(
        (wrong.status.as_u16(), code(&wrong).as_str()),
        (410, "gone"),
        "{}",
        wrong.text()
    );
    assert_eq!(
        shape(&wrong),
        shape(&never_made),
        "a malformed code answers as an unknown one"
    );
    // Nothing but letters of the alphabet is read: an empty text and a text that is far too long name no code either (four wrong
    // codes in all, so the throttle of five has not started).
    for text in ["", &"B".repeat(500)] {
        let resp = lookup(&env, &alice, text).await;
        assert_eq!(shape(&resp), shape(&never_made), "{}", text.len());
    }
}

#[tokio::test]
async fn the_grant_routes_are_the_unknown_path_answer_while_both_switches_are_off() {
    let env = env();
    let alice = env.member("alice");
    let (anonymous_start, anonymous_poll) = (
        env.send(device_env::native_post(
            device_env::CODE,
            &device_env::start_body("Laptop", "linux"),
        ))
        .await,
        env.send(device_env::native_post(
            device_env::TOKEN,
            &json!({ "device_code": "hwg_nothing" }),
        ))
        .await,
    );
    let absent_answer = env.send(absent()).await;
    assert_eq!(
        (absent_answer.status.as_u16(), code(&absent_answer).as_str()),
        (404, "not_found")
    );
    assert_eq!(shape(&anonymous_start), shape(&absent_answer));
    assert_eq!(shape(&anonymous_poll), shape(&absent_answer));
    for path in [LOOKUP, APPROVE, DENY] {
        let resp = env
            .send(env.post_json(path, &json!({ "code": "BCDF-GHJK" }), &alice))
            .await;
        let unknown = env
            .send(env.post_json(
                "/api/device/no-such-route",
                &json!({ "code": "BCDF-GHJK" }),
                &alice,
            ))
            .await;
        assert_eq!(shape(&resp), shape(&unknown), "{path}");
        assert_eq!(resp.status, 404, "{path}");
    }
    assert_eq!(
        grant_rows(&env),
        0,
        "nothing was stored by a request that was answered as absent"
    );
    assert_eq!(
        env.count_rows("SELECT COUNT(*) FROM throttle"),
        0,
        "and nothing was counted"
    );

    // One switch is enough to open the group; both off closes it again.
    turn_on(&env, Feature::Sync);
    assert_eq!(
        env.send(device_env::native_post(
            device_env::CODE,
            &device_env::start_body("Laptop", "linux")
        ))
        .await
        .status,
        200
    );
    assert!(env.app.features.set(Feature::Sync, false).expect("off"));
    let closed = env
        .send(device_env::native_post(
            device_env::CODE,
            &device_env::start_body("Laptop", "linux"),
        ))
        .await;
    assert_eq!(shape(&closed), shape(&absent_answer));
}

// ---------------------------------------------------------------------------------------------------------------------
// Deny, expiry, slowing down, the one-time delivery
// ---------------------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_denied_grant_never_yields_a_token_and_a_decided_code_is_gone() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let started = start(&env, "Tablet", "android").await;
    let denied = deny(&env, &alice, &started.user_code).await;
    assert_eq!(denied.status, 204, "{}", denied.text());
    let polled = poll(&env, &started.device_code).await;
    assert_eq!(
        (polled.status.as_u16(), state(&polled).as_str()),
        (200, "denied"),
        "{}",
        polled.text()
    );
    assert!(polled.json().get("token").is_none());
    assert_eq!(device_rows(&env), 0, "no device exists");
    // Approving, denying or looking up a decided grant is the answer for an unknown code.
    for resp in [
        approve(&env, &alice, &started.user_code).await,
        deny(&env, &alice, &started.user_code).await,
        lookup(&env, &alice, &started.user_code).await,
    ] {
        assert_eq!(
            (resp.status.as_u16(), code(&resp).as_str()),
            (410, "gone"),
            "{}",
            resp.text()
        );
    }
    env.clock.advance(POLL_INTERVAL);
    assert_eq!(
        state(&poll(&env, &started.device_code).await),
        "denied",
        "a denial stays a denial"
    );
    assert_eq!(device_rows(&env), 0);
    // The other way round: an approved grant cannot be denied afterwards.
    let second = start(&env, "Tablet", "android").await;
    assert_eq!(approve(&env, &alice, &second.user_code).await.status, 204);
    assert_eq!(deny(&env, &alice, &second.user_code).await.status, 410);
    env.clock.advance(POLL_INTERVAL);
    assert_eq!(state(&poll(&env, &second.device_code).await), "approved");
}

#[tokio::test]
async fn an_expired_grant_is_gone_for_everybody_and_a_code_that_never_existed_cannot_be_told_from_it()
 {
    let env = env();
    open(&env);
    env.member("alice");
    let started = start(&env, "Old phone", "android").await;
    env.clock.advance(GRANT_TTL - 1);
    let alice = env.signed_aged("alice", 0);
    assert_eq!(
        lookup(&env, &alice, &started.user_code).await.status,
        200,
        "still alive one second before the end"
    );
    env.clock.advance(1);
    let expired = poll(&env, &started.device_code).await;
    assert_eq!(
        (expired.status.as_u16(), state(&expired).as_str()),
        (200, "expired"),
        "{}",
        expired.text()
    );
    for resp in [
        lookup(&env, &alice, &started.user_code).await,
        approve(&env, &alice, &started.user_code).await,
    ] {
        assert_eq!(
            (resp.status.as_u16(), code(&resp).as_str()),
            (410, "gone"),
            "{}",
            resp.text()
        );
    }
    assert_eq!(grant_rows(&env), 1, "the row stays until the purge");
    // A well-formed device code nobody made, and a text that is no device code at all, are answered as the expired one is.
    let never = holzwave_server::device::GrantCode::generate().expect("a code");
    let unknown = poll(&env, never.expose()).await;
    let malformed = poll(&env, "hwg_not-a-code").await;
    assert_eq!(
        shape(&unknown),
        shape(&expired),
        "a code that never existed answers as an expired one"
    );
    assert_eq!(shape(&malformed), shape(&expired));
    // The purge removes the row.
    let now = env.clock.unix();
    assert_eq!(
        env.store
            .write(|tx| tx.tokens_purge(now, 100))
            .expect("purge"),
        1
    );
    assert_eq!(grant_rows(&env), 0);
    assert_eq!(device_rows(&env), 0);
}

#[tokio::test]
async fn a_poll_that_comes_too_soon_is_told_to_slow_down_and_the_interval_it_states_grows_by_five_seconds()
 {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let started = start(&env, "Laptop", "linux").await;
    let first = poll(&env, &started.device_code).await;
    assert_eq!(
        (state(&first).as_str(), first.json()["interval"].as_i64()),
        ("pending", Some(5))
    );
    env.clock.advance(2);
    let hurried = poll(&env, &started.device_code).await;
    assert_eq!(
        (
            hurried.status.as_u16(),
            state(&hurried).as_str(),
            hurried.json()["interval"].as_i64()
        ),
        (200, "slow_down", Some(10)),
        "{}",
        hurried.text()
    );
    // Ten seconds from the hurried poll is the stated interval: it is answered as a poll in time.
    env.clock.advance(9);
    let still_early = poll(&env, &started.device_code).await;
    assert_eq!(
        (
            state(&still_early).as_str(),
            still_early.json()["interval"].as_i64()
        ),
        ("slow_down", Some(15)),
        "{}",
        still_early.text()
    );
    env.clock.advance(15);
    let on_time = poll(&env, &started.device_code).await;
    assert_eq!(
        (
            state(&on_time).as_str(),
            on_time.json()["interval"].as_i64()
        ),
        ("pending", Some(15))
    );
    // A poll that is too soon is not told the decision, whichever it is: the approval comes with the first poll in time.
    assert_eq!(approve(&env, &alice, &started.user_code).await.status, 204);
    env.clock.advance(14);
    assert_eq!(
        state(&poll(&env, &started.device_code).await),
        "slow_down",
        "an approved grant waits for a poll in time"
    );
    assert_eq!(device_rows(&env), 0);
    env.clock.advance(20);
    assert_eq!(state(&poll(&env, &started.device_code).await), "approved");
}

#[tokio::test]
async fn the_token_is_delivered_once_and_the_grant_is_gone() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let granted = grant_flow(&env, &alice, "Desktop").await;
    assert_eq!(grant_rows(&env), 0, "the row of the grant is gone");
    assert_eq!(device_rows(&env), 1);
    env.clock.advance(POLL_INTERVAL);
    let again = poll(&env, &granted.device_code).await;
    assert_eq!(
        (again.status.as_u16(), state(&again).as_str()),
        (200, "expired"),
        "{}",
        again.text()
    );
    assert!(
        !again.text().contains(&granted.token),
        "the token is not in the answer a second time"
    );
    assert_eq!(device_rows(&env), 1, "and no second device was made");
    assert_eq!(
        approve(&env, &alice, &granted.user_code).await.status,
        410,
        "the user code is spent too"
    );
    assert_eq!(
        env.send(bearer_get(ME, &granted.token)).await.status,
        200,
        "the one token keeps working"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// The throttles and the caps
// ---------------------------------------------------------------------------------------------------------------------

const NOBODY_MADE: &str = "BCDF-GHJK";

fn peer(last: u8) -> IpAddr {
    IpAddr::from([198, 51, 100, last])
}

async fn lookup_from(env: &ApiEnv, who: &edge::Signed, code: &str, from: IpAddr) -> Resp {
    env.send(device_env::browser_post_from(
        env,
        LOOKUP,
        &json!({ "code": code }),
        who,
        from,
    ))
    .await
}

#[tokio::test]
async fn wrong_codes_lock_the_account_and_the_address_and_a_success_clears_nothing() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let bob = env.member("bob");
    let started = start_from(&env, "Laptop", "linux", Some(peer(200))).await;
    let rule = holzwave_server::device::GRANT_FAILURES;
    assert_eq!(
        (rule.limit, rule.window_secs),
        (5, 600),
        "five wrong codes in ten minutes"
    );

    // Alice: four wrong codes from one address; bob's success in between clears nothing of hers.
    for _ in 0..4 {
        let resp = lookup_from(&env, &alice, NOBODY_MADE, peer(1)).await;
        assert_eq!((resp.status.as_u16(), code(&resp).as_str()), (410, "gone"));
    }
    assert_eq!(
        lookup_from(&env, &bob, &started.user_code, peer(2))
            .await
            .status,
        200,
        "a person with no wrong code is served"
    );
    let fifth = lookup_from(&env, &alice, NOBODY_MADE, peer(1)).await;
    assert_eq!(
        fifth.status, 410,
        "the fifth wrong code is answered as the others"
    );
    // The sixth try is refused, with the time to wait, and so is a correct code.
    let sixth = lookup_from(&env, &alice, NOBODY_MADE, peer(1)).await;
    assert_eq!(
        (sixth.status.as_u16(), code(&sixth).as_str()),
        (429, "throttled"),
        "{}",
        sixth.text()
    );
    let wait = sixth.json()["retry_seconds"]
        .as_u64()
        .expect("a retry time");
    assert!((1..=600).contains(&wait), "{wait}");
    assert_eq!(sixth.header("retry-after"), Some(wait.to_string()));
    let correct = lookup_from(&env, &alice, &started.user_code, peer(1)).await;
    assert_eq!(correct.status, 429, "the lock holds for a correct code");
    // The account key: alice from another address is locked too.
    assert_eq!(
        lookup_from(&env, &alice, &started.user_code, peer(3))
            .await
            .status,
        429
    );
    // The address key: bob, who has no wrong code, from alice's address is locked too.
    assert_eq!(
        lookup_from(&env, &bob, &started.user_code, peer(1))
            .await
            .status,
        429
    );
    // Approving and denying are under the same lock.
    for path in [APPROVE, DENY] {
        let resp = env
            .send(device_env::browser_post_from(
                &env,
                path,
                &json!({ "code": started.user_code }),
                &alice,
                peer(3),
            ))
            .await;
        assert_eq!(resp.status, 429, "{path}");
    }
    assert_eq!(
        state(&poll(&env, &started.device_code).await),
        "pending",
        "the grant was not touched"
    );
    // Bob from his own address is not affected, and the window passes.
    assert_eq!(
        lookup_from(&env, &bob, &started.user_code, peer(2))
            .await
            .status,
        200
    );
    env.clock.advance(wait as i64 + 1);
    let alice = env.signed_aged("alice", 0);
    let later = start_from(&env, "Laptop", "linux", Some(peer(201))).await;
    assert_eq!(
        lookup_from(&env, &alice, &later.user_code, peer(1))
            .await
            .status,
        200,
        "after the window codes are read again"
    );
}

#[tokio::test]
async fn unknown_device_codes_lock_the_address_of_an_anonymous_poll() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let started = start_from(&env, "Laptop", "linux", Some(peer(9))).await;
    let unknown = holzwave_server::device::GrantCode::generate().expect("a code");
    for n in 0..5 {
        let resp = poll_from(&env, unknown.expose(), peer(50)).await;
        assert_eq!(
            (resp.status.as_u16(), state(&resp).as_str()),
            (200, "expired"),
            "poll {n}"
        );
    }
    let sixth = poll_from(&env, unknown.expose(), peer(50)).await;
    assert_eq!(
        (sixth.status.as_u16(), code(&sixth).as_str()),
        (429, "throttled"),
        "{}",
        sixth.text()
    );
    assert!(
        sixth.json()["retry_seconds"]
            .as_u64()
            .is_some_and(|s| s >= 1)
    );
    // A real code from that address waits too; another address, and the person's own lookups from that address, do not.
    assert_eq!(
        poll_from(&env, &started.device_code, peer(50)).await.status,
        429
    );
    assert_eq!(
        state(&poll_from(&env, &started.device_code, peer(51)).await),
        "pending"
    );
    assert_eq!(
        lookup_from(&env, &alice, &started.user_code, peer(50))
            .await
            .status,
        200,
        "the counts of the two doors never meet"
    );
    env.clock.advance(601);
    let after = poll_from(&env, unknown.expose(), peer(50)).await;
    assert_eq!(
        (after.status.as_u16(), state(&after).as_str()),
        (200, "expired"),
        "the window passes: the address is answered again"
    );
}

#[tokio::test]
async fn open_grants_are_capped_per_ipv6_48_whatever_the_64_they_come_from() {
    let env = env();
    open(&env);
    assert_eq!(MAX_PENDING_PER_NET, 20);
    let body = device_env::start_body("Laptop", "linux");
    let in_net = |sub: u16| IpAddr::from([0x2001, 0x0db8, 0x00aa, sub, 0, 0, 0, 1]);
    // Five /64s of one /48: the first four fill the network with five each, the fifth /64 is refused although it has none.
    for sub in 0..4u16 {
        for _ in 0..MAX_PENDING_PER_ADDR {
            let resp = env.send(native_post_from(device_env::CODE, &body, in_net(sub))).await;
            assert_eq!(resp.status, 200, "{}", resp.text());
        }
    }
    assert_eq!(grant_rows(&env), MAX_PENDING_PER_NET as i64);
    let refused = env.send(native_post_from(device_env::CODE, &body, in_net(0x00ff))).await;
    assert_eq!((refused.status.as_u16(), code(&refused).as_str()), (429, "throttled"), "{}", refused.text());
    assert_eq!(grant_rows(&env), MAX_PENDING_PER_NET as i64, "the refused start stored nothing");
    // The next /48 and an IPv4 address are not held back.
    let other = IpAddr::from([0x2001, 0x0db8, 0x00ab, 0, 0, 0, 0, 1]);
    assert_eq!(env.send(native_post_from(device_env::CODE, &body, other)).await.status, 200);
    assert_eq!(env.send(native_post_from(device_env::CODE, &body, peer(9))).await.status, 200);
    // When the grants run out, the network may start again.
    env.clock.advance(GRANT_TTL + 1);
    assert_eq!(env.send(native_post_from(device_env::CODE, &body, in_net(0x00ff))).await.status, 200);
}

#[tokio::test]
async fn open_grants_are_capped_per_address_and_for_the_whole_server_and_the_counts_drop_with_the_expiry()
 {
    let env = env();
    open(&env);
    assert_eq!((MAX_PENDING_PER_ADDR, MAX_PENDING), (5, 1_000));
    let body = device_env::start_body("Laptop", "linux");
    for _ in 0..MAX_PENDING_PER_ADDR {
        assert_eq!(
            env.send(native_post_from(device_env::CODE, &body, peer(1)))
                .await
                .status,
            200
        );
    }
    let sixth = env
        .send(native_post_from(device_env::CODE, &body, peer(1)))
        .await;
    assert_eq!(
        (sixth.status.as_u16(), code(&sixth).as_str()),
        (429, "throttled"),
        "{}",
        sixth.text()
    );
    assert!(
        sixth.json()["retry_seconds"]
            .as_u64()
            .is_some_and(|s| s >= 1)
    );
    assert_eq!(
        sixth.header("retry-after"),
        sixth.json()["retry_seconds"]
            .as_u64()
            .map(|s| s.to_string())
    );
    assert_eq!(grant_rows(&env), 5, "the refused start stored nothing");
    // The whole server: 995 more from 199 other addresses fill it; the 1001st is refused from a new address.
    for address in 0..199u8 {
        for _ in 0..MAX_PENDING_PER_ADDR {
            let resp = env
                .send(native_post_from(
                    device_env::CODE,
                    &body,
                    IpAddr::from([203, 0, 113, address + 1]),
                ))
                .await;
            assert_eq!(resp.status, 200, "{}", resp.text());
        }
    }
    assert_eq!(grant_rows(&env), 1_000);
    let full = env
        .send(native_post_from(
            device_env::CODE,
            &body,
            IpAddr::from([192, 0, 2, 250]),
        ))
        .await;
    assert_eq!(
        (full.status.as_u16(), code(&full).as_str()),
        (429, "throttled"),
        "{}",
        full.text()
    );
    assert_eq!(grant_rows(&env), 1_000);
    // After the expiry the counts drop (the rows are still there until the purge) and a start works again.
    env.clock.advance(GRANT_TTL + 1);
    assert_eq!(
        env.send(native_post_from(device_env::CODE, &body, peer(1)))
            .await
            .status,
        200
    );
    assert_eq!(
        env.send(native_post_from(
            device_env::CODE,
            &body,
            IpAddr::from([192, 0, 2, 250])
        ))
        .await
        .status,
        200
    );
}

#[tokio::test]
async fn a_bad_start_is_refused_and_stores_nothing() {
    let env = env();
    open(&env);
    let cases = [
        json!({}),
        json!({ "name": "Laptop" }),
        json!({ "platform": "linux" }),
        json!({ "name": "Laptop", "platform": "plan9" }),
        json!({ "name": "Laptop", "platform": "Linux" }),
        json!({ "name": 7, "platform": "linux" }),
        json!({ "name": "Laptop", "platform": "linux", "extra": true }),
        json!({ "name": "\u{7}\u{0}", "platform": "linux" }),
        json!({ "name": "", "platform": "linux" }),
        json!({ "name": "   ", "platform": "linux" }),
        json!({ "name": "\u{a0}\u{3000}", "platform": "linux" }),
        json!(["Laptop", "linux"]),
    ];
    for body in cases {
        let resp = env
            .send(device_env::native_post(device_env::CODE, &body))
            .await;
        assert_eq!(
            (resp.status.as_u16(), code(&resp).as_str()),
            (400, "bad_request"),
            "{body}: {}",
            resp.text()
        );
    }
    assert_eq!(grant_rows(&env), 0);
    // A long name with control characters is cleaned and cut to 64 characters.
    let long = format!("{}\u{7}{}", "n".repeat(70), "x");
    let started = env
        .send(device_env::native_post(
            device_env::CODE,
            &device_env::start_body(&long, "other"),
        ))
        .await;
    assert_eq!(started.status, 200, "{}", started.text());
    let alice = env.member("alice");
    let seen = lookup(
        &env,
        &alice,
        started.json()["user_code"].as_str().expect("a code"),
    )
    .await;
    assert_eq!(seen.json()["name"], "n".repeat(64));
    // The poll wants a string and nothing else.
    for body in [
        json!({}),
        json!({ "device_code": 7 }),
        json!({ "device_code": "x", "more": 1 }),
    ] {
        let resp = env
            .send(device_env::native_post(device_env::TOKEN, &body))
            .await;
        assert_eq!(
            (resp.status.as_u16(), code(&resp).as_str()),
            (400, "bad_request"),
            "{body}"
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Who may approve
// ---------------------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn an_approval_by_a_disabled_or_deleted_account_a_stale_sign_in_or_nobody_changes_nothing() {
    let env = env();
    open(&env);
    let started = start(&env, "Laptop", "linux").await;
    let body = json!({ "code": started.user_code });
    let untouched = |env: &ApiEnv, devices: i64| {
        assert_eq!(
            grant_rows(env),
            1,
            "the grant of the test is the only one and is still there"
        );
        assert_eq!(device_rows(env), devices, "no device was made");
    };

    // A stale sign-in: 403 with the hint that signing in again helps.
    let stale = device_env::stale_member(&env, "dora");
    let resp = env.send(env.post_json(APPROVE, &body, &stale)).await;
    assert_eq!(
        (
            resp.status.as_u16(),
            code(&resp).as_str(),
            resp.json()["step_up"].clone()
        ),
        (403, "forbidden", json!(true)),
        "{}",
        resp.text()
    );
    let resp = env.send(env.post_json(DENY, &body, &stale)).await;
    assert_eq!(resp.status, 403);
    untouched(&env, 0);

    // Nobody: no session at all is 401, with the Origin a page would send.
    let resp = env.send(env.post(APPROVE, &body)).await;
    assert_eq!(
        (resp.status.as_u16(), code(&resp).as_str()),
        (401, "invalid"),
        "{}",
        resp.text()
    );
    // A bearer token is not a session.
    let alice = env.member("alice");
    let granted = grant_flow(&env, &alice, "Other laptop").await;
    let resp = env
        .send(
            device_env::bearer(axum::http::Method::POST, APPROVE, &granted.token)
                .header("origin", ORIGIN)
                .header("content-type", "application/json")
                .json(&body),
        )
        .await;
    assert_eq!(resp.status, 401, "{}", resp.text());
    let devices = device_rows(&env);
    assert_eq!(devices, 1, "the device of the other grant is the only one");
    untouched(&env, devices);

    // A disabled account and a deleted one: their sessions end, and the grant is not decided.
    for (name, state) in [
        ("carol", AccountState::Disabled),
        ("dave", AccountState::Deleted),
    ] {
        let who = env.member(name);
        let id = account_of(&env, name);
        match state {
            AccountState::Deleted => env
                .store
                .write(|tx| tx.account_delete(id))
                .expect("delete the account"),
            _ => env
                .store
                .write(|tx| tx.account_set_state(id, state))
                .expect("set the state"),
        }
        let resp = env.send(env.post_json(APPROVE, &body, &who)).await;
        assert_eq!(
            (resp.status.as_u16(), code(&resp).as_str()),
            (401, "invalid"),
            "{name}: {}",
            resp.text()
        );
    }
    untouched(&env, devices);
    assert_eq!(state(&poll(&env, &started.device_code).await), "pending");
    // Even at the store, an inactive account cannot approve.
    let carol = account_of(&env, "carol");
    let grant = env
        .store
        .read(|tx| {
            tx.grant_by_device_code(
                &holzwave_server::device::GrantCode::parse(&started.device_code)
                    .expect("code")
                    .hash(),
            )
        })
        .expect("read")
        .expect("the grant");
    assert!(
        !env.store
            .write(|tx| tx.grant_approve(grant.id, carol, env.clock.unix()))
            .expect("write")
    );
    untouched(&env, devices);
}

#[tokio::test]
async fn the_21st_device_of_an_account_is_refused_at_delivery_and_the_grant_waits() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let account = account_of(&env, "alice");
    let mut first = None;
    for n in 0..MAX_DEVICES_PER_ACCOUNT {
        let granted = grant_flow(&env, &alice, &format!("Device {n}")).await;
        first.get_or_insert(granted.device_id);
        env.clock.advance(1);
    }
    assert_eq!(devices_of(&env, account).len(), 20);
    let started = start(&env, "One too many", "linux").await;
    assert_eq!(approve(&env, &alice, &started.user_code).await.status, 204);
    env.clock.advance(POLL_INTERVAL);
    let refused = poll(&env, &started.device_code).await;
    assert_eq!(
        (refused.status.as_u16(), state(&refused).as_str()),
        (200, "too_many"),
        "{}",
        refused.text()
    );
    assert!(refused.json().get("token").is_none(), "{}", refused.text());
    assert_eq!(devices_of(&env, account).len(), 20);
    assert_eq!(
        grant_rows(&env),
        1,
        "the grant stays, approved, until it expires or a device is revoked"
    );
    // Once a device is gone, the next poll in time delivers.
    assert!(
        env.store
            .write(|tx| tx.device_revoke(account, first.expect("a device")))
            .expect("revoke")
    );
    env.clock.advance(POLL_INTERVAL);
    let delivered = poll(&env, &started.device_code).await;
    assert_eq!(state(&delivered), "approved", "{}", delivered.text());
    assert_eq!(devices_of(&env, account).len(), 20);
    assert_eq!(grant_rows(&env), 0);
}

// ---------------------------------------------------------------------------------------------------------------------
// Who may approve: a sign-in by passkey or by single sign-on approves like one by password
// ---------------------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_person_signed_in_with_a_passkey_or_through_single_sign_on_approves_a_device_that_then_works() {
    use holzwave_server::store::{Role, SignInMethod};
    let env = env();
    open(&env);
    let (by_passkey, _key) = env.member_with_passkey("pia");
    assert_eq!(by_passkey.session.method, SignInMethod::Passkey);
    env.bare("olaf", Role::Member);
    let by_oidc = env.signed_with("olaf", 0, SignInMethod::Oidc);
    assert_eq!(by_oidc.session.method, SignInMethod::Oidc);

    for (who, name) in [(&by_passkey, "pia"), (&by_oidc, "olaf")] {
        let granted = grant_flow(&env, who, "Phone").await;
        let me = env.send(bearer_get(ME, &granted.token)).await;
        assert_eq!(me.status, 200, "the token approved by {name} works: {}", me.text());
        let mine = devices_of(&env, account_of(&env, name));
        assert!(mine.iter().any(|d| d.id == granted.device_id), "the device belongs to {name}");
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The same installation: a re-sign-in replaces the earlier device only after the app kept the new token
// ---------------------------------------------------------------------------------------------------------------------

async fn works(env: &ApiEnv, token: &str) -> bool {
    let resp = env.send(bearer_get(ME, token)).await;
    match resp.status.as_u16() {
        200 => true,
        401 => false,
        other => panic!("a device route answered {other}: {}", resp.text()),
    }
}

#[tokio::test]
async fn tracer_a_second_sign_in_of_the_same_installation_replaces_the_first_device_only_when_its_token_says_it_was_kept() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let account = account_of(&env, "alice");
    let install = install_value(0xa1);

    let first = grant_flow_with(&env, &alice, "Laptop", Some(&install)).await;
    env.clock.advance(1);
    let second = grant_flow_with(&env, &alice, "Laptop", Some(&install)).await;

    // The approval and the poll replaced nothing: both tokens work and the person has two devices.
    assert!(works(&env, &first.token).await, "the first sign-in still works before the second is kept");
    assert!(works(&env, &second.token).await);
    assert_eq!(devices_of(&env, account).len(), 2);

    // The app kept the second token and says so with it.
    let said = kept(&env, &second.token).await;
    assert_eq!(said.status, 204, "{}", said.text());
    assert!(said.body.is_empty());
    assert!(!works(&env, &first.token).await, "the earlier sign-in of the installation stops working");
    assert!(works(&env, &second.token).await);
    let left = devices_of(&env, account);
    assert_eq!(left.iter().map(|d| d.id).collect::<Vec<_>>(), [second.device_id]);
}

fn replaced_lines(env: &ApiEnv) -> Vec<serde_json::Value> {
    env.audit_lines()
        .into_iter()
        .filter(|l| l["action"] == "device.revoke" && l["detail"]["reason"] == "replaced")
        .collect()
}

#[tokio::test]
async fn a_sign_in_that_the_app_never_keeps_replaces_nothing_and_the_earlier_one_keeps_working() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let account = account_of(&env, "alice");
    let install = install_value(1);
    let first = grant_flow_with(&env, &alice, "Laptop", Some(&install)).await;
    env.clock.advance(1);
    // The approval and the poll went through; the app was cancelled before it kept the token and never said so.
    let second = grant_flow_with(&env, &alice, "Laptop", Some(&install)).await;
    env.clock.advance(30);
    assert!(works(&env, &first.token).await, "the earlier sign-in is not signed out by one that was not kept");
    assert!(works(&env, &second.token).await, "using the new token is not a confirmation either");
    assert_eq!(devices_of(&env, account).len(), 2);
    assert!(replaced_lines(&env).is_empty());
    assert_eq!(env.audit_lines().iter().filter(|l| l["action"] == "device.revoke").count(), 0);
}

#[tokio::test]
async fn only_the_same_installation_of_the_same_person_and_only_older_devices_are_replaced() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let bob = env.member("bob");
    let (a, b) = (account_of(&env, "alice"), account_of(&env, "bob"));
    let (i, j) = (install_value(0x11), install_value(0x22));

    // Bob has a device of the very same installation value; Alice has an older one with another value and an older one with none.
    let of_bob = grant_flow_with(&env, &bob, "Bob's", Some(&i)).await;
    env.clock.advance(1);
    let other_install = grant_flow_with(&env, &alice, "Other", Some(&j)).await;
    env.clock.advance(1);
    let without = grant_flow_with(&env, &alice, "Older, no value", None).await;
    env.clock.advance(1);
    let d1 = grant_flow_with(&env, &alice, "D1", Some(&i)).await;
    env.clock.advance(1);
    let d2 = grant_flow_with(&env, &alice, "D2", Some(&i)).await;
    env.clock.advance(1);
    let after_d2_without = grant_flow_with(&env, &alice, "Newer, no value", None).await;

    // The oldest of the installation confirms: the newer one of the installation stays, so does everything else.
    assert_eq!(kept(&env, &d1.token).await.status, 204);
    for (name, token) in [
        ("D2 is newer", &d2.token),
        ("another installation", &other_install.token),
        ("a device with no value", &without.token),
        ("a newer device with no value", &after_d2_without.token),
        ("another person with the same value", &of_bob.token),
        ("the confirming device itself", &d1.token),
    ] {
        assert!(works(&env, token).await, "{name} stays");
    }
    assert!(replaced_lines(&env).is_empty(), "nothing was replaced");

    // A device without a value confirms: nothing matches it.
    assert_eq!(kept(&env, &without.token).await.status, 204);
    assert_eq!(kept(&env, &after_d2_without.token).await.status, 204);
    assert!(works(&env, &d1.token).await && works(&env, &d2.token).await);

    // The newest of the installation confirms: D1 goes, and only D1. Bob's device with the same value stays.
    assert_eq!(kept(&env, &d2.token).await.status, 204);
    assert!(!works(&env, &d1.token).await, "the older device of the installation is replaced");
    for token in [&d2.token, &other_install.token, &without.token, &after_d2_without.token, &of_bob.token] {
        assert!(works(&env, token).await);
    }
    assert_eq!(devices_of(&env, a).len(), 4);
    assert_eq!(devices_of(&env, b).len(), 1);

    // Said again, it changes nothing more; a token that is unknown or ended is refused.
    assert_eq!(kept(&env, &d2.token).await.status, 204);
    assert_eq!(devices_of(&env, a).len(), 4);
    assert_eq!(replaced_lines(&env).len(), 1);
    let gone = kept(&env, &d1.token).await;
    assert_eq!((gone.status.as_u16(), code(&gone).as_str()), (401, "invalid"), "{}", gone.text());
    let unknown = kept(&env, "hwd_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").await;
    assert_eq!(unknown.status, 401, "{}", unknown.text());
    let nobody = env.send(device_env::native(axum::http::Method::POST, device_env::KEPT)).await;
    assert_eq!(nobody.status, 401, "{}", nobody.text());
    assert_eq!(replaced_lines(&env).len(), 1);
}

#[tokio::test]
async fn a_replacement_is_audited_once_per_device_with_the_reason_and_names_neither_a_token_nor_the_value() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let account = account_of(&env, "alice");
    let install = install_value(0x33);
    let mut earlier = Vec::new();
    for n in 0..3 {
        earlier.push(grant_flow_with(&env, &alice, &format!("Laptop {n}"), Some(&install)).await);
        env.clock.advance(1);
    }
    let newest = grant_flow_with(&env, &alice, "Laptop 3", Some(&install)).await;
    assert_eq!(kept(&env, &newest.token).await.status, 204);

    let lines = replaced_lines(&env);
    assert_eq!(lines.len(), 3, "{lines:?}");
    let mut ids: Vec<i64> = lines.iter().map(|l| l["detail"]["device"].as_i64().expect("a device id")).collect();
    ids.sort_unstable();
    assert_eq!(ids, earlier.iter().map(|g| g.device_id).collect::<Vec<_>>());
    for line in &lines {
        assert_eq!(line["actor"], account.to_string());
        assert_eq!(line["target"], account.to_string());
        assert_eq!(line["result"], "ok");
        assert_eq!(line["detail"].as_object().map(|d| d.len()), Some(2), "{line}");
    }
    let everything: String = env.audit_lines().iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n");
    for secret in earlier.iter().map(|g| &g.token).chain([&newest.token, &install, &newest.device_code]) {
        assert!(!everything.contains(secret.as_str()), "a secret is in the audit");
    }
    let hash: String = holzwave_server::store::hash_token(install.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    assert!(!everything.contains(&hash), "the hash of the value is not in the audit either");
    assert_eq!(devices_of(&env, account).len(), 1);
}

#[tokio::test]
async fn at_the_cap_a_sign_in_of_the_same_installation_goes_through_with_one_row_of_slack() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let account = account_of(&env, "alice");
    let install = install_value(0x44);
    let mine = grant_flow_with(&env, &alice, "The laptop", Some(&install)).await;
    for n in 1..MAX_DEVICES_PER_ACCOUNT {
        grant_flow_with(&env, &alice, &format!("Device {n}"), None).await;
        env.clock.advance(1);
    }
    assert_eq!(device_rows(&env), 20);

    // A sign-in that names no installation is refused at 20, as before.
    let (_, plain) = grant_poll_with(&env, &alice, "Plain", None).await;
    assert_eq!(state(&plain), "too_many", "{}", plain.text());
    // Another installation is refused too: the 19 others and its own make 20 of other installations for it.
    let (_, stranger) = grant_poll_with(&env, &alice, "Stranger", Some(&install_value(0x55))).await;
    assert_eq!(state(&stranger), "too_many", "{}", stranger.text());

    // The installation that has a device already is let in: 21 rows until the app keeps the token.
    env.clock.advance(POLL_INTERVAL);
    let (waiting, again) = grant_poll_with(&env, &alice, "The laptop again", Some(&install)).await;
    assert_eq!(state(&again), "approved", "{}", again.text());
    assert_eq!(device_rows(&env), 21);
    let new_token = again.json()["token"].as_str().expect("a token").to_owned();
    assert_eq!(grant_rows(&env), 2, "the two refused grants wait, the delivered one is gone: {}", waiting.user_code);

    // A second one before the confirmation uses the slack up: it waits.
    env.clock.advance(POLL_INTERVAL);
    let (_, third) = grant_poll_with(&env, &alice, "The laptop a third time", Some(&install)).await;
    assert_eq!(state(&third), "too_many", "{}", third.text());
    assert_eq!(device_rows(&env), 21);

    // The confirmation takes the older device of the installation away: back to 20.
    assert_eq!(kept(&env, &new_token).await.status, 204);
    assert!(!works(&env, &mine.token).await);
    assert_eq!(device_rows(&env), 20);
    assert_eq!(devices_of(&env, account).len(), 20);
    assert_eq!(replaced_lines(&env).len(), 1);
}

#[tokio::test]
async fn the_install_member_is_exactly_64_lowercase_hex_characters_or_the_start_is_refused_naming_it() {
    let env = env();
    open(&env);
    let good = install_value(0xab);
    let cases = [
        json!(good[..63]),
        json!(format!("{good}a")),
        json!(good.to_uppercase()),
        json!(format!("g{}", &good[1..])),
        json!(format!(" {}", &good[1..])),
        json!(format!("{}é", &good[2..])),
        json!(""),
        json!(7),
        json!(null),
        json!(true),
        json!([good.clone()]),
        json!({ "value": good.clone() }),
    ];
    for install in cases {
        let body = json!({ "name": "Laptop", "platform": "linux", "install": install });
        let resp = env.send(device_env::native_post(device_env::CODE, &body)).await;
        assert_eq!((resp.status.as_u16(), code(&resp).as_str()), (400, "bad_request"), "{install}: {}", resp.text());
        assert_eq!(resp.json()["field"], "install", "{install}: {}", resp.text());
    }
    let unknown = json!({ "name": "Laptop", "platform": "linux", "install": good, "more": 1 });
    let resp = env.send(device_env::native_post(device_env::CODE, &unknown)).await;
    assert_eq!((resp.status.as_u16(), code(&resp).as_str()), (400, "bad_request"), "{}", resp.text());
    assert_eq!(grant_rows(&env), 0, "no grant was made by a refused start");
    // The right shape, and a start without the member, are both fine.
    for body in [device_env::start_body_with("Laptop", "linux", &good), device_env::start_body("Laptop", "linux")] {
        let resp = env.send(device_env::native_post(device_env::CODE, &body)).await;
        assert_eq!(resp.status, 200, "{body}: {}", resp.text());
        assert!(!resp.text().contains(&good), "the value is not repeated");
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// A sign-in that its app never kept ends by itself, ten minutes after the poll that delivered it
// ---------------------------------------------------------------------------------------------------------------------

fn expires_of(env: &ApiEnv, account: holzwave_server::store::AccountId, id: i64) -> i64 {
    devices_of(env, account).iter().find(|d| d.id == id).expect("the device is live").expires_at
}

#[tokio::test]
async fn an_unconfirmed_device_ends_ten_minutes_after_the_poll_and_a_use_does_not_extend_it() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let account = account_of(&env, "alice");
    assert_eq!(UNCONFIRMED_DEVICE_TTL, 600);
    let install = install_value(0x66);

    let unconfirmed = grant_flow_with(&env, &alice, "Laptop", Some(&install)).await;
    let made = env.clock.unix();
    assert_eq!(expires_of(&env, account, unconfirmed.device_id), made + 600, "ten minutes from the poll");

    // It is used every minute, by the route and (the same function) by the socket's look; its end does not move.
    for _ in 0..9 {
        env.clock.advance(60);
        assert!(works(&env, &unconfirmed.token).await);
        assert_eq!(expires_of(&env, account, unconfirmed.device_id), made + 600, "a use does not extend it");
    }
    env.clock.advance(59);
    assert_eq!(env.clock.unix(), made + 599);
    assert!(works(&env, &unconfirmed.token).await, "still works at 599 seconds");
    env.clock.advance(2);
    assert!(!works(&env, &unconfirmed.token).await, "refused at 601 seconds");
    assert!(devices_of(&env, account).is_empty());
}

#[tokio::test]
async fn an_unconfirmed_device_stops_counting_against_the_cap_when_its_ten_minutes_are_over() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let account = account_of(&env, "alice");
    for n in 0..MAX_DEVICES_PER_ACCOUNT - 1 {
        grant_flow_with(&env, &alice, &format!("Device {n}"), None).await;
    }
    let unconfirmed = grant_flow_with(&env, &alice, "Never kept", Some(&install_value(0x77))).await;
    assert_eq!(devices_of(&env, account).len(), 20);

    // Another installation is held back at 20 live devices.
    let (waiting, held) = grant_poll_with(&env, &alice, "Another computer", Some(&install_value(0x78))).await;
    assert_eq!(state(&held), "too_many", "{}", held.text());
    // The ten minutes pass: the row no longer counts, and the same grant now delivers.
    env.clock.advance(601);
    // The grant itself lives ten minutes from its start; make it a fresh one so that its own end is not what is tested.
    assert_eq!(state(&poll(&env, &waiting.device_code).await), "expired", "the waiting grant ran out as well");
    let alice = env.another_session("alice");
    let (_, delivered) = grant_poll_with(&env, &alice, "Another computer", Some(&install_value(0x78))).await;
    assert_eq!(state(&delivered), "approved", "{}", delivered.text());
    assert!(!works(&env, &unconfirmed.token).await);
    assert_eq!(devices_of(&env, account).len(), 20, "19 kept devices and the new one");
}

#[tokio::test]
async fn the_confirmation_gives_an_unconfirmed_device_the_idle_time_and_a_slow_sign_in_still_completes() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let account = account_of(&env, "alice");
    let install = install_value(0x88);

    // A slow sign-in: started now, approved 590 seconds later (inside the 600 of the grant), polled 5 seconds after that.
    let slow = {
        let resp = env.send(device_env::native_post(device_env::CODE, &device_env::start_body_with("Slow", "linux", &install))).await;
        assert_eq!(resp.status, 200, "{}", resp.text());
        resp.json()
    };
    env.clock.advance(590);
    // Approving wants a sign-in from the last few minutes; the person signs in again while the app waits.
    let alice = env.another_session("alice");
    let approved = approve(&env, &alice, slow["user_code"].as_str().expect("a code")).await;
    assert_eq!(approved.status, 204, "{}", approved.text());
    env.clock.advance(5);
    let polled = poll(&env, slow["device_code"].as_str().expect("a code")).await;
    assert_eq!(state(&polled), "approved", "{}", polled.text());
    let (token, id) = (polled.json()["token"].as_str().expect("a token").to_owned(), polled.json()["device_id"].as_i64().expect("an id"));
    let delivered_at = env.clock.unix();
    assert_eq!(expires_of(&env, account, id), delivered_at + 600, "the ten minutes run from the poll, not from the start");
    assert_eq!(polled.json()["expires_at"], rfc3339(from_unix(delivered_at + 600)));

    // The app confirms 540 seconds later, which is more than 600 seconds after the start of the grant.
    env.clock.advance(540);
    assert!(works(&env, &token).await);
    let said = kept(&env, &token).await;
    assert_eq!(said.status, 204, "{}", said.text());
    let confirmed_at = env.clock.unix();
    assert_eq!(expires_of(&env, account, id), confirmed_at + DEVICE_IDLE_DEFAULT, "the normal idle time from the confirmation");

    // It works well past the ten minutes, and a use now extends it like any device.
    env.clock.advance(61);
    assert!(works(&env, &token).await);
    assert_eq!(expires_of(&env, account, id), env.clock.unix() + DEVICE_IDLE_DEFAULT);
    env.clock.advance(3_600);
    assert!(works(&env, &token).await);
    // Said again, it is the same as a use.
    assert_eq!(kept(&env, &token).await.status, 204);
}

#[tokio::test]
async fn a_device_made_without_an_installation_value_is_confirmed_from_the_start_and_a_use_extends_it_as_before() {
    let env = env();
    open(&env);
    let alice = env.member("alice");
    let account = account_of(&env, "alice");
    let granted = grant_flow(&env, &alice, "An older app").await;
    let made = env.clock.unix();
    assert_eq!(expires_of(&env, account, granted.device_id), made + DEVICE_IDLE_DEFAULT);
    env.clock.advance(61);
    assert!(works(&env, &granted.token).await);
    assert_eq!(expires_of(&env, account, granted.device_id), made + 61 + DEVICE_IDLE_DEFAULT, "a use extends it");
    env.clock.advance(601);
    assert!(works(&env, &granted.token).await, "no ten-minute bound");
    assert!(devices_of(&env, account)[0].confirmed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn wrong_codes_sent_at_the_same_moment_stay_within_the_limit() {
    let env = std::sync::Arc::new(env());
    open(&env);
    let alice = std::sync::Arc::new(env.member("alice"));

    let mut set = tokio::task::JoinSet::new();
    for _ in 0..60 {
        let (env, alice) = (env.clone(), alice.clone());
        set.spawn(async move { lookup_from(&env, &alice, NOBODY_MADE, peer(1)).await.status.as_u16() });
    }
    let mut looked_up = 0;
    while let Some(status) = set.join_next().await {
        match status.expect("the task finished") {
            410 => looked_up += 1,
            429 | 503 => {}
            other => panic!("status {other}"),
        }
    }

    assert!((1..=5).contains(&looked_up), "the limit is 5, {looked_up} codes were looked up");
}
