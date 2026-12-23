// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The `secrets.lock` line when the worker ends while the gate locks: the real gate and supervisor over a worker that the test
//! plays frame by frame, so that the moment the worker is at is chosen and not left to the machine.

#[path = "support/edge.rs"]
mod edge;
#[path = "support/scratch.rs"]
mod scratch;
#[path = "support/sup_env.rs"]
mod sup_env;

use std::sync::Arc;

use edge::TestApp;
use holzwave_server::accounts::{AccountObserver, Ending};
use holzwave_server::auth::password::ArgonGate;
use holzwave_server::clock::Clock;
use holzwave_server::http::routes_unlock::{ProvisionKey, UnlockGate};
use holzwave_server::store::{AccountId, AccountState, Role, UnlockKind};
use holzwave_server::supervisor::gate::{GateServices, SupervisorGate};
use holzwave_server::supervisor::{AccountKey, SupervisorSettings};
use holzwave_server::unlock::{Kdf, kek_from_prf};
use holzwave_server::wire::{Ctl, CtlOutcome, Frame, Note, StoreState};
use sup_env::{PATIENCE, ScriptEnv, ScriptHandle};

/// A gate over one scripted worker that holds the open store of `bob`.
struct Open {
    app: TestApp,
    env: ScriptEnv,
    gate: Arc<SupervisorGate>,
    bob: AccountKey,
    script: ScriptHandle,
}

impl Open {
    async fn start() -> Open {
        let app = TestApp::new();
        // The test ends long before a worker that was asked to end would be killed.
        let settings = SupervisorSettings { shutdown_timeout: PATIENCE * 6, ..SupervisorSettings::default() };
        let env = ScriptEnv::start_with(settings).await;
        let clock: Arc<dyn Clock> = app.clock.clone();
        let gate = Arc::new(SupervisorGate::new(GateServices {
            supervisor: env.supervisor.clone(),
            store: app.store.clone(),
            sessions: app.sessions.clone(),
            audit: app.app.audit.clone(),
            clock,
            argon: ArgonGate::new(1, Kdf::lower_bound()),
        }));
        let id: AccountId = app.create_account("bob", Role::Member);
        let uid = app.store.account_get(id).expect("read").expect("the account").uid;
        let bob = AccountKey { id, uid };

        let provisioning = tokio::spawn({
            let gate = gate.clone();
            let key = ProvisionKey::new(UnlockKind::Password, None, &kek_from_prf(&[7u8; 32], &[1u8; 16]).expect("a key"));
            async move { gate.provision(id, vec![key]).await }
        });
        let launcher = env.launcher.clone();
        let mut script = tokio::task::spawn_blocking(move || launcher.script(PATIENCE)).await.expect("a worker");
        let ctl = tokio::task::block_in_place(|| {
            match script.wait_for("the provision", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Provision { .. }))) {
                Frame::Ctl(Ctl::Provision { ctl, .. }) => ctl,
                other => panic!("not a provision: {other:?}"),
            }
        });
        script.send(Frame::Note(Note::StoreState(StoreState::Unlocked)));
        script.send(Frame::Note(Note::CtlDone { ctl, outcome: CtlOutcome::Done }));
        provisioning.await.expect("the task").expect("the store is made");
        Open { app, env, gate, bob, script }
    }

    fn lock_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for file in std::fs::read_dir(&self.app.audit_dir).expect("the audit folder").flatten() {
            let text = std::fs::read_to_string(file.path()).expect("an audit file");
            lines.extend(text.lines().filter(|l| l.contains("secrets.lock")).map(str::to_owned));
        }
        lines
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lock_decided_while_the_worker_of_an_ended_account_is_ending_is_recorded() {
    let mut open = Open::start().await;
    open.app.set_state("bob", AccountState::Disabled);
    open.env.supervisor.account_ended(open.bob.id, open.bob.uid, Ending::Disabled);
    // The worker was asked to end and has not left: it still says that the store is open, and takes no control.
    tokio::task::block_in_place(|| {
        open.script.wait_for("the shutdown", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Shutdown)));
    });
    open.gate.sweep_locks(open.app.clock.unix()).await;
    let lines = open.lock_lines();
    assert_eq!(lines.len(), 1, "one line for the key that goes with the worker: {lines:?}");
    assert!(lines[0].contains(r#""reason":"disabled""#), "{lines:?}");
    open.gate.sweep_locks(open.app.clock.unix()).await;
    assert_eq!(open.lock_lines().len(), 1, "and no second one");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lock_whose_worker_is_gone_right_after_it_is_recorded() {
    let mut open = Open::start().await;
    let sweep = tokio::spawn({
        let gate = open.gate.clone();
        let now = open.app.clock.unix();
        async move { gate.sweep_locks(now).await }
    });
    let ctl = tokio::task::block_in_place(|| {
        match open.script.wait_for("the lock", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Lock { .. }))) {
            Frame::Ctl(Ctl::Lock { ctl }) => ctl,
            other => panic!("not a lock: {other:?}"),
        }
    });
    // The answer, and no state any more: what the supervisor knows of a worker that answered and left.
    open.script.send(Frame::Note(Note::CtlDone { ctl, outcome: CtlOutcome::Done }));
    assert_eq!(sweep.await.expect("the sweep"), 1);
    assert_eq!(open.lock_lines().len(), 1, "{:?}", open.lock_lines());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gate_that_is_stopped_right_after_a_sign_out_has_written_the_line() {
    let mut open = Open::start().await;
    let _signed = open.app.sign_in("bob");
    assert_eq!(open.app.sessions.end_all(open.bob.id).expect("the sessions end"), 1);
    let stopping = tokio::spawn({
        let gate = open.gate.clone();
        async move { gate.stop().await }
    });
    let ctl = tokio::task::block_in_place(|| {
        match open.script.wait_for("the lock", PATIENCE, |f| matches!(f, Frame::Ctl(Ctl::Lock { .. }))) {
            Frame::Ctl(Ctl::Lock { ctl }) => ctl,
            other => panic!("not a lock: {other:?}"),
        }
    });
    assert!(!stopping.is_finished(), "the stop waits for the look that the sign-out started");
    open.script.send(Frame::Note(Note::StoreState(StoreState::Locked)));
    open.script.send(Frame::Note(Note::CtlDone { ctl, outcome: CtlOutcome::Done }));
    stopping.await.expect("the stop");
    let lines = open.lock_lines();
    assert_eq!(lines.len(), 1, "written before the stop returns: {lines:?}");
    assert!(lines[0].contains(r#""reason":"signout""#), "{lines:?}");
}
