// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The open invitations through the real router: what the list of an administrator holds (and that it holds no part of a link), and
//! the withdrawal, after which a link is as unknown as one that never was.
//!
//! The services are the real ones over a scratch store and a manual clock. See `support/api_env.rs`.

#[path = "support/api_env.rs"]
mod api_env;
#[path = "support/auth_env.rs"]
mod auth_env;
#[path = "support/edge.rs"]
mod edge;

use api_env::{ApiEnv, PUBLIC_URL};
use auth_env::{PASSWORD, WithCookies, set_cookie_value};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use edge::{Resp, Signed};
use holzwave_server::clock::{Clock as _, from_unix, rfc3339};
use holzwave_server::store::{AccountState, Role, hash_token};
use serde_json::{Value, json};

const INVITATIONS: &str = "/api/admin/invitations";
const DAY: i64 = 86_400;

/// Makes an invitation through the route and answers its token.
async fn invite(env: &ApiEnv, who: &Signed, body: &Value) -> String {
    let response = env.send(env.post_json(INVITATIONS, body, who)).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let link = response.json()["link"].as_str().expect("a link").to_owned();
    link.strip_prefix(&format!("{PUBLIC_URL}/#invite=")).expect("the shape of a link").to_owned()
}

async fn list(env: &ApiEnv, who: &Signed) -> Vec<Value> {
    let response = env.send(env.get_as(INVITATIONS, who)).await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.header("cache-control").as_deref(), Some("no-store"));
    let body = response.json();
    assert_eq!(body.as_object().expect("an object").len(), 1, "one member: {body}");
    body["invitations"].as_array().expect("a list").clone()
}

async fn withdraw(env: &ApiEnv, who: &Signed, id: &str) -> Resp {
    env.send(env.delete_as(&format!("{INVITATIONS}/{id}"), who)).await
}

async fn peek(env: &ApiEnv, token: &str) -> Resp {
    env.send(env.post("/auth/invite/redeem", &json!({"step": "peek", "token": token}))).await
}

fn lines(env: &ApiEnv) -> Vec<Value> {
    env.audit_lines().into_iter().filter(|l| l["action"] == "account.invite_revoke").collect()
}

/// A token of the right shape that was never issued.
fn unknown_token() -> String {
    format!("hwi_{}", URL_SAFE_NO_PAD.encode([7u8; 32]))
}

#[tokio::test]
async fn the_list_holds_the_open_invitations_newest_first_and_no_part_of_a_link() {
    let env = ApiEnv::new();
    let alice = env.admin_fresh("alice");
    let erin = env.admin_fresh("erin");
    assert_eq!(list(&env, &alice).await, Vec::<Value>::new(), "none at first");

    let now = env.clock.unix();
    let short = invite(&env, &alice, &json!({"role": "member", "days": 1})).await;
    let by_erin = invite(&env, &erin, &json!({"role": "admin", "days": 7})).await;
    let for_bob = invite(&env, &alice, &json!({"role": "member", "days": 30, "username": "bob", "display_name": "Bob Ito"})).await;
    let used = invite(&env, &alice, &json!({"role": "member"})).await;
    let (finish, _) = env.redeem_with_password(&used, "carol").await;
    assert_eq!(finish.status, 200, "{}", finish.text());
    // Its maker is no administrator any more: it works again when the role comes back, so it stays in the list.
    env.store.write(|tx| tx.account_set_role(erin.account, Role::Member)).expect("demote");
    assert_eq!(peek(&env, &by_erin).await.status, 410, "it does not work now");

    let row = |id: &Value, role: &str, by: &str, person: Value, days: i64| {
        json!({"id": id, "role": role, "made_by": by, "for": person, "expires_at": rfc3339(from_unix(now + days * DAY))})
    };
    let open = list(&env, &alice).await;
    assert_eq!(open.len(), 3, "the redeemed one is not in the list: {open:?}");
    assert!(open.iter().all(|i| i["id"].is_i64()), "an id is a number");
    assert_eq!(
        open,
        [
            row(&open[0]["id"], "member", "alice", json!("Bob Ito"), 30),
            row(&open[1]["id"], "admin", "erin", Value::Null, 7),
            row(&open[2]["id"], "member", "alice", Value::Null, 1),
        ]
    );

    let text = env.send(env.get_as(INVITATIONS, &alice)).await.text();
    for token in [&short, &by_erin, &for_bob, &used] {
        let bytes = URL_SAFE_NO_PAD.decode(token.strip_prefix("hwi_").expect("the prefix")).expect("base64url");
        let hash = hash_token(&bytes);
        let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        for part in [&token[4..20], &hex[..16], &URL_SAFE_NO_PAD.encode(hash)[..16], &STANDARD.encode(hash)[..16]] {
            assert!(!text.contains(part), "the answer holds a part of a token or of its hash");
        }
    }
    assert!(!text.contains("hwi_") && !text.contains("invite="), "{text}");

    // The one of a day has run out, exactly at its end.
    env.clock.advance(DAY - 1);
    let alice = env.another_session("alice");
    assert_eq!(list(&env, &alice).await.len(), 3, "one second before its end");
    env.clock.advance(1);
    assert_eq!(list(&env, &alice).await.len(), 2, "at its end");
}

#[tokio::test]
async fn only_an_administrator_sees_or_withdraws_an_invitation_and_a_withdrawal_needs_a_recent_sign_in() {
    let env = ApiEnv::new();
    let alice = env.admin_fresh("alice");
    let bob = env.member("bob");
    let token = invite(&env, &alice, &json!({"role": "member"})).await;
    let id = list(&env, &alice).await[0]["id"].to_string();
    let path = format!("{INVITATIONS}/{id}");

    let nobody = env.send(env.get(INVITATIONS)).await;
    assert_eq!((nobody.status.as_u16(), nobody.json()), (401, json!({"code": "invalid"})));
    for refused in [env.send(env.get_as(INVITATIONS, &bob)).await, env.send(env.delete_as(&path, &bob)).await] {
        assert_eq!((refused.status.as_u16(), refused.json()), (403, json!({"code": "forbidden"})));
    }

    env.bare("old", Role::Admin);
    let old = env.signed_aged("old", api_env::SIX_MINUTES);
    assert_eq!(list(&env, &old).await.len(), 1, "a read does not need a recent sign-in");
    let refused = env.send(env.delete_as(&path, &old)).await;
    assert_eq!((refused.status.as_u16(), refused.json()), (403, json!({"code": "forbidden", "step_up": true})));
    assert_eq!(env.invitation_rows(), 1);
    assert_eq!(peek(&env, &token).await.status, 200, "the link still works");
    assert!(lines(&env).is_empty(), "nothing was written down");

    // An administrator who was demoted after the session began.
    env.bare("dave", Role::Admin);
    let dave = env.signed_aged("dave", 0);
    env.store.write(|tx| tx.account_set_role(dave.account, Role::Member)).expect("demote");
    assert_eq!(env.send(env.delete_as(&path, &dave)).await.status, 403);
    assert_eq!(env.invitation_rows(), 1);
}

#[tokio::test]
async fn a_withdrawn_link_is_as_unknown_as_one_that_never_was_also_in_the_middle_of_an_enrolment() {
    let env = ApiEnv::new();
    let alice = env.admin_fresh("alice");
    let token = invite(&env, &alice, &json!({"role": "admin"})).await;
    let other = invite(&env, &alice, &json!({"role": "member"})).await;

    // The person has begun: the password is given, and the code of the authenticator is still missing.
    let begin = json!({"step": "begin", "token": token, "username": "bob", "display_name": "Bob", "method": "password", "password": PASSWORD});
    let begun = env.send(env.post("/auth/invite/redeem", &begin)).await;
    assert_eq!(begun.status, 200, "{}", begun.text());
    let pending = set_cookie_value(&begun, "__Host-hw_pending").expect("a pending cookie");
    let secret = totp_rs::Secret::try_from_base32(begun.json()["secret"].as_str().expect("a secret")).expect("base32").as_bytes().to_vec();

    let id = list(&env, &alice).await[1]["id"].to_string();
    let done = withdraw(&env, &alice, &id).await;
    assert_eq!((done.status.as_u16(), done.text()), (204, String::new()));
    assert_eq!(list(&env, &alice).await.len(), 1, "the other one stays");

    let unknown = peek(&env, &unknown_token()).await;
    let gone = peek(&env, &token).await;
    assert_eq!((gone.status, gone.json()), (unknown.status, unknown.json()));
    assert_eq!(gone.status, 410);
    let mut never = begin.clone();
    never["token"] = json!(unknown_token());
    let (again, unknown) = (env.send(env.post("/auth/invite/redeem", &begin)).await, env.send(env.post("/auth/invite/redeem", &never)).await);
    assert_eq!((again.status, again.json()), (unknown.status, unknown.json()));

    let code = holzwave_server::auth::totp::code_at(&secret, env.clock.unix()).expect("a code").to_string();
    let finish = env
        .send(env.post("/auth/invite/redeem", &json!({"step": "finish", "code": code})).set_cookies(&[("__Host-hw_pending", &pending)]))
        .await;
    assert_eq!(finish.status, 410, "{}", finish.text());
    assert!(env.store.account_by_username("bob").expect("read").is_none(), "no account was made");
    assert_eq!(peek(&env, &other).await.status, 200, "the other link works");

    let written = lines(&env);
    assert_eq!(written.len(), 1, "one line: {written:?}");
    assert_eq!(written[0]["result"], "ok");
    assert_eq!(written[0]["actor"], alice.account.get().to_string());
    assert_eq!(written[0]["detail"], json!({"role": "admin"}));
    assert_eq!(written[0]["target"], "", "an invitation for a new person has no target");
    assert!(!env.audit_text().contains(&token[4..]), "the token is in no line");
}

#[tokio::test]
async fn the_withdrawal_of_an_invitation_for_an_account_names_it_and_leaves_it_as_it_is() {
    let env = ApiEnv::new();
    let alice = env.admin_fresh("alice");
    let token = invite(&env, &alice, &json!({"role": "member", "username": "bob"})).await;
    let bob = env.store.account_by_username("bob").expect("read").expect("bob");
    let id = list(&env, &alice).await[0]["id"].to_string();
    assert_eq!(withdraw(&env, &alice, &id).await.status, 204);
    assert_eq!(peek(&env, &token).await.status, 410);
    assert_eq!(lines(&env)[0]["target"], bob.id.get().to_string());
    assert_eq!(env.store.account_by_username("bob").expect("read").expect("bob").state, AccountState::Active);
}

#[tokio::test]
async fn an_invitation_that_is_not_open_is_404_and_writes_no_line() {
    let env = ApiEnv::new();
    let alice = env.admin_fresh("alice");
    let mut ids = Vec::new();
    let used = invite(&env, &alice, &json!({"role": "member"})).await;
    ids.push(("redeemed", list(&env, &alice).await[0]["id"].to_string()));
    assert_eq!(env.redeem_with_password(&used, "bob").await.0.status, 200);
    invite(&env, &alice, &json!({"role": "member"})).await;
    let twice = list(&env, &alice).await[0]["id"].to_string();
    assert_eq!(withdraw(&env, &alice, &twice).await.status, 204);
    ids.push(("withdrawn already", twice));
    invite(&env, &alice, &json!({"role": "member", "days": 1})).await;
    ids.push(("expired", list(&env, &alice).await[0]["id"].to_string()));
    invite(&env, &alice, &json!({"role": "member", "days": 7})).await;
    let open = list(&env, &alice).await[0]["id"].to_string();
    for text in ["0", "999999", "-1", "+1", "1.0", "1e0", "%201", "one", "99999999999999999999", "999999999999999999999"] {
        ids.push(("no open invitation", text.to_owned()));
    }
    ids.push(("a sign before an open one", format!("+{open}")));

    env.clock.advance(DAY);
    let alice = env.another_session("alice");
    let before = lines(&env).len();
    for (what, id) in &ids {
        let answer = withdraw(&env, &alice, id).await;
        assert_eq!((answer.status.as_u16(), answer.json()), (404, json!({"code": "not_found"})), "{what}: {id}");
    }
    assert_eq!(lines(&env).len(), before, "nothing was there to change, so nothing is written down");
    assert_eq!(list(&env, &alice).await.len(), 1, "the open one is untouched");
}
