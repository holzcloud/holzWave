// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What becomes of the devices of a person whose account an administrator disables: without the choice they are refused until the
//! account is enabled and work again then, and with it they are gone, together with the requests that were approved and not
//! collected.
//!
//! Most of it goes through the real router as a `tower` service (`support/api_env.rs`); the open socket of a device goes through a
//! real listener (`support/ws_env.rs`).

#![cfg(feature = "in-process-workers")]

#[path = "support/api_env.rs"]
mod api_env;
#[path = "support/auth_env.rs"]
mod auth_env;
#[path = "support/device_env.rs"]
mod device_env;
#[path = "support/device_socket.rs"]
mod device_socket;
#[path = "support/edge.rs"]
mod edge;
#[path = "support/edge_tls.rs"]
mod edge_tls;
#[path = "support/ws_env.rs"]
mod ws_env;

use std::time::Duration;

use api_env::ApiEnv;
use device_env::{ME, approve, bearer_get, device_rows, grant_flow, grant_rows, open, poll, start};
use device_socket::{Device, mint};
use edge::{ORIGIN, Resp, Signed};
use edge_tls::Request;
use holzwave_core::remote::proto::{Answer, Op};
use holzwave_server::store::{AccountId, AccountState, Role};
use serde_json::{Value, json};

async fn act(env: &ApiEnv, who: &Signed, id: AccountId, word: &str, body: &Value) -> Resp {
    env.send(env.post_json(&format!("/api/admin/accounts/{id}/{word}"), body, who)).await
}

fn state_of(env: &ApiEnv, name: &str) -> AccountState {
    env.store.account_by_username(name).expect("read").expect("the account").state
}

fn revoke_lines(env: &ApiEnv) -> Vec<Value> {
    env.audit_lines().into_iter().filter(|l| l["action"] == "device.revoke").collect()
}

#[tokio::test]
async fn without_the_choice_the_devices_are_refused_until_the_account_is_enabled_and_work_again_then() {
    for body in [json!({}), json!({ "devices": false })] {
        let env = ApiEnv::new();
        open(&env);
        let root = env.admin_fresh("root");
        let bob = env.member("bob");
        let phone = grant_flow(&env, &bob, "Phone").await;
        let waiting = start(&env, "Tablet", "linux").await;
        assert_eq!(approve(&env, &bob, &waiting.user_code).await.status, 204);

        let done = act(&env, &root, bob.account, "disable", &body).await;
        assert_eq!(done.status, 204, "{}", done.text());
        assert_eq!(env.send(bearer_get(ME, &phone.token)).await.status, 401, "refused while the account is disabled");
        assert_eq!(act(&env, &root, bob.account, "enable", &json!({})).await.status, 204);
        assert_eq!(env.send(bearer_get(ME, &phone.token)).await.status, 200, "{body}: it works again");
        assert_eq!(poll(&env, &waiting.device_code).await.json()["state"], "approved", "{body}: and so does the request");
        assert!(revoke_lines(&env).is_empty());
    }
}

#[tokio::test]
async fn with_the_choice_every_device_of_the_person_is_gone_for_good_and_each_has_its_line() {
    let env = ApiEnv::new();
    open(&env);
    let root = env.admin_fresh("root");
    let bob = env.member("bob");
    let carol = env.member("carol");
    let phone = grant_flow(&env, &bob, "Phone").await;
    let laptop = grant_flow(&env, &bob, "Laptop").await;
    let hers = grant_flow(&env, &carol, "Hers").await;
    let waiting = start(&env, "Tablet", "linux").await;
    assert_eq!(approve(&env, &bob, &waiting.user_code).await.status, 204);
    let before = env.audit_lines().len();

    let done = act(&env, &root, bob.account, "disable", &json!({ "devices": true })).await;
    assert_eq!(done.status, 204, "{}", done.text());
    let lines = env.audit_lines().split_off(before);
    let of = |line: &Value| (line["action"].clone(), line["actor"].clone(), line["target"].clone(), line["detail"].clone());
    let (actor, target) = (json!(root.account.to_string()), json!(bob.account.to_string()));
    let revoked = |id: i64| (json!("device.revoke"), actor.clone(), target.clone(), json!({ "device": id }));
    assert_eq!(
        lines.iter().map(of).collect::<Vec<_>>(),
        [
            (json!("account.disable"), actor.clone(), target.clone(), json!({ "state": "disabled" })),
            revoked(phone.device_id),
            revoked(laptop.device_id),
        ]
    );
    assert_eq!(env.observer.ended().len(), 1, "the workers are told once, which ends the open sockets");

    assert_eq!(act(&env, &root, bob.account, "enable", &json!({})).await.status, 204);
    for device in [&phone, &laptop] {
        assert_eq!(env.send(bearer_get(ME, &device.token)).await.status, 401, "gone for good");
    }
    let polled = poll(&env, &waiting.device_code).await;
    assert!(polled.json().get("token").is_none(), "a request approved before gives no token: {}", polled.text());
    assert_eq!(env.send(bearer_get(ME, &hers.token)).await.status, 200, "another person's device stays");
    assert_eq!(device_rows(&env), 1);
}

#[tokio::test]
async fn another_kind_of_choice_is_refused_and_changes_nothing() {
    let env = ApiEnv::new();
    open(&env);
    let root = env.admin_fresh("root");
    let bob = env.member("bob");
    let phone = grant_flow(&env, &bob, "Phone").await;
    let lines = env.audit_lines().len();
    for wrong in [json!("true"), json!(1), Value::Null, json!([true]), json!({})] {
        let refused = act(&env, &root, bob.account, "disable", &json!({ "devices": wrong })).await;
        assert_eq!((refused.status.as_u16(), refused.json()), (400, json!({ "code": "bad_request", "field": "devices" })), "{wrong}");
    }
    for body in [json!({ "device": true }), json!({ "devices": true, "id": 1 }), json!([])] {
        assert_eq!(act(&env, &root, bob.account, "disable", &body).await.status, 400, "{body}");
    }
    assert_eq!(act(&env, &root, bob.account, "enable", &json!({ "devices": true })).await.status, 400, "only a disable has the choice");
    assert_eq!(state_of(&env, "bob"), AccountState::Active);
    assert_eq!(env.send(bearer_get(ME, &phone.token)).await.status, 200);
    assert_eq!(env.audit_lines().len(), lines, "nothing was written down");
}

#[tokio::test]
async fn a_disable_that_is_refused_or_cannot_be_stored_removes_no_device() {
    let env = ApiEnv::new();
    open(&env);
    let root = env.admin_fresh("root");
    let bob = env.member("bob");
    let own = grant_flow(&env, &root, "Own").await;
    let phone = grant_flow(&env, &bob, "Phone").await;
    let (devices, grants) = (device_rows(&env), grant_rows(&env));

    let last = act(&env, &root, root.account, "disable", &json!({ "devices": true })).await;
    assert_eq!((last.status.as_u16(), last.json()), (409, json!({ "code": "conflict", "field": "role" })));
    for table in ["devices", "sessions"] {
        env.break_writes("hw_broken", "DELETE", table, "");
        let broken = act(&env, &root, bob.account, "disable", &json!({ "devices": true })).await;
        env.repair("hw_broken");
        assert_eq!(broken.status, 503, "{table}: {}", broken.text());
        assert_eq!(state_of(&env, "bob"), AccountState::Active, "{table}");
    }
    for token in [&own.token, &phone.token] {
        assert_eq!(env.send(bearer_get(ME, token)).await.status, 200);
    }
    assert_eq!((device_rows(&env), grant_rows(&env)), (devices, grants));
    assert!(revoke_lines(&env).is_empty());
    assert!(env.observer.ended().is_empty(), "nobody is told of an end");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_open_socket_of_a_removed_device_ends_and_another_persons_goes_on() {
    let env = device_socket::env().await;
    let root = env.person("root");
    env.test.store.write(|tx| tx.account_set_role(root.key.id, Role::Admin)).expect("promote");
    let bob = env.person("bob");
    let carol = env.person("carol");
    let phone = mint(&env, &bob, "phone");
    let hers = mint(&env, &carol, "hers");
    let mut ends = Device::connect(&env, &phone.token).await;
    let mut stays = Device::connect(&env, &hers.token).await;
    ends.new_session().await;

    let mut request = Request::new("POST", &format!("/api/admin/accounts/{}/disable", bob.key.id))
        .header("Origin", ORIGIN)
        .header("Content-Type", "application/json")
        .cookie(&root.signed.cookie)
        .header("X-CSRF-Token", &root.signed.csrf);
    request.body = json!({ "devices": true }).to_string().into_bytes();
    let reply = env.plain(request).await;
    assert_eq!(reply.status, 204, "{}", reply.text());
    // The times of the real settings: the account's end is announced, so no periodic look is needed.
    let code = ends.close_code(Duration::from_secs(5)).await.expect("the socket is closed");
    assert_eq!(code.0, 4401);
    assert_eq!(stays.ok(Op::List).await, Answer::List(vec![]));
}
