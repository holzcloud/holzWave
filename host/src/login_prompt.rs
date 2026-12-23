// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The questions of a login, raised for the person and answered by them: those of a keyboard-interactive login (a one-time
//! code, a PAM prompt) and the one about a host key seen for the first time.
//!
//! The core runs the login and asks a [`Prompter`]; the host turns each question into the event `login-prompt` and waits
//! for the page's `login_prompt_answer` or `login_prompt_cancel`, or for the time to run out (`login-prompt-end` says how it
//! ended, so every window that drew the dialog takes it away).
//!
//! What the server wrote is untrusted: the core already cleaned and bounded it, and it travels as text only. What names the
//! connection in the dialog is looked up in the person's own list by the id the core stamped into the round, never taken
//! from the server. An answer is moved from the command into the login and is kept nowhere: not in this host, not in an
//! event, not in a log, not in a `Debug` text. A question that comes with an id that is not a saved connection is not
//! shown and ends the login as cancelled.
//!
//! A new host key is the event `host-key-prompt`, the answer is `host_key_answer` and the end is `host-key-prompt-end`. Its
//! question shares the table, its bound and the time with the others. What it carries is the saved connection's name, host
//! and port, and the type and fingerprint of the key as the core computed them: nothing secret, and nothing the server wrote.

use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use holzwave_core::ssh::{HostKeyAnswer, HostKeyRound, PROMPT_LINES, PROMPT_WAIT, PromptAnswer, PromptRound, Prompter};
use serde::Serialize;

use crate::state::{Out, Sink, Target};

/// The most questions that wait for an answer at once: one per saved connection that is logging in, and the pool holds
/// that many connections at most. A round that arrives when the table is full is cancelled, so a flood cannot fill it.
const MAX_PENDING: usize = 16;

/// The most bytes of one answer. A password or a code is short; the bound keeps a misbehaving page from sending a book.
const MAX_ANSWER: usize = 1024;

/// How a question ended, as `login-prompt-end` and `host-key-prompt-end` say it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptEnd {
    Answered,
    Cancelled,
    TimedOut,
}

/// A question that waits for the person, with where its answer goes: a channel of capacity one, and a second answer finds
/// the entry gone.
enum Pending {
    Login {
        to: SyncSender<PromptAnswer>,
        /// How many answers the round needs.
        lines: usize,
    },
    HostKey {
        to: SyncSender<HostKeyAnswer>,
    },
}

/// The id, the name and the host of a saved connection, looked up by the id the core stamped into the round.
type Lookup = dyn Fn(&str) -> Option<(String, String)> + Send + Sync;

pub struct PromptHost {
    sink: Arc<dyn Sink>,
    /// The name and the host of the connection with this id, from the saved list.
    lookup: Box<Lookup>,
    wait: Duration,
    pending: Mutex<HashMap<String, Pending>>,
}

impl PromptHost {
    pub fn new(sink: Arc<dyn Sink>, lookup: Box<Lookup>) -> Arc<Self> {
        Self::with_wait(sink, lookup, PROMPT_WAIT)
    }

    /// [`PromptHost::new`] with the time a person has, so a test need not wait two minutes.
    pub fn with_wait(sink: Arc<dyn Sink>, lookup: Box<Lookup>, wait: Duration) -> Arc<Self> {
        Arc::new(Self { sink, lookup, wait, pending: Mutex::new(HashMap::new()) })
    }

    fn table(&self) -> std::sync::MutexGuard<'_, HashMap<String, Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `id` could be one this host issued: 32 lowercase hex characters.
    fn well_formed(id: &str) -> bool {
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    /// The person answered the question `id`. Moves the answers into the login and returns true; an id that was never
    /// issued, that ended, that is not an id, or answers of another count or an absurd size change nothing and return false.
    /// Never blocks.
    pub fn answer(&self, id: &str, answers: Vec<String>) -> bool {
        if !Self::well_formed(id) || answers.len() > PROMPT_LINES || answers.iter().any(|a| a.len() > MAX_ANSWER) {
            return false;
        }
        let mut table = self.table();
        if !matches!(table.get(id), Some(Pending::Login { lines, .. }) if *lines == answers.len()) {
            return false;
        }
        let Some(Pending::Login { to, .. }) = table.remove(id) else { return false };
        drop(table);
        to.try_send(PromptAnswer::Answers(answers)).is_ok()
    }

    /// The person gave up on the question `id`. Returns true when it was waiting; an unknown or ended id changes nothing.
    pub fn cancel(&self, id: &str) -> bool {
        if !Self::well_formed(id) {
            return false;
        }
        let mut table = self.table();
        if !matches!(table.get(id), Some(Pending::Login { .. })) {
            return false;
        }
        let Some(Pending::Login { to, .. }) = table.remove(id) else { return false };
        drop(table);
        to.try_send(PromptAnswer::Cancelled).is_ok()
    }

    /// The person decided about the host key of question `id`. Returns true when it was waiting; an id that was never
    /// issued, that ended, that is not an id or that belongs to a login question changes nothing. Never blocks.
    pub fn host_key_answer(&self, id: &str, trust: bool) -> bool {
        if !Self::well_formed(id) {
            return false;
        }
        let mut table = self.table();
        if !matches!(table.get(id), Some(Pending::HostKey { .. })) {
            return false;
        }
        let Some(Pending::HostKey { to }) = table.remove(id) else { return false };
        drop(table);
        to.try_send(if trust { HostKeyAnswer::Trust } else { HostKeyAnswer::Refuse }).is_ok()
    }

    /// How many questions wait now.
    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        self.table().len()
    }

    /// Show a question to every window and wait for what the person does with it. `None` when nothing was shown (no id
    /// could be made, or the table is full); else the id and the answer, or how the question ended without one. The entry
    /// is gone when this returns, so the caller may then say that the question is over.
    fn raise<T>(
        &self,
        entry: impl FnOnce(SyncSender<T>) -> Pending,
        event: impl FnOnce(String) -> Out,
    ) -> Option<(String, Result<T, PromptEnd>)> {
        let id = holzwave_ipc::new_token().ok()?;
        let (to, from) = mpsc::sync_channel(1);
        {
            let mut table = self.table();
            if table.len() >= MAX_PENDING {
                return None;
            }
            table.insert(id.clone(), entry(to));
        }
        self.sink.send(Target::All, event(id.clone()));
        let answer = match from.recv_timeout(self.wait) {
            Ok(answer) => Ok(answer),
            Err(RecvTimeoutError::Disconnected) => Err(PromptEnd::Cancelled),
            // An answer may have taken the entry at this very moment: it is in the channel then and is used.
            Err(RecvTimeoutError::Timeout) => match self.table().remove(&id) {
                Some(_) => Err(PromptEnd::TimedOut),
                None => from.try_recv().map_err(|_| PromptEnd::TimedOut),
            },
        };
        // Whatever the way out, the entry is gone before anyone is told it ended.
        self.table().remove(&id);
        Some((id, answer))
    }
}

impl Prompter for PromptHost {
    fn ask(&self, round: PromptRound) -> PromptAnswer {
        // The title is the person's own, and it has to name the host that gets the answer: a connection that is gone, or
        // that was changed while it logged in, is not asked about.
        let saved = (self.lookup)(&round.connection).filter(|(_, host)| *host == round.host);
        let Some((connection, host)) = saved else { return PromptAnswer::Cancelled };
        let lines = round.prompts.len();
        let raised = self.raise(
            |to| Pending::Login { to, lines },
            |id| Out::LoginPrompt {
                id,
                connection,
                host,
                name: round.name,
                instructions: round.instructions,
                prompts: round.prompts,
            },
        );
        let Some((id, answer)) = raised else { return PromptAnswer::Cancelled };
        let (answer, outcome) = match answer {
            Ok(PromptAnswer::Answers(answers)) => (PromptAnswer::Answers(answers), PromptEnd::Answered),
            Ok(PromptAnswer::Cancelled) => (PromptAnswer::Cancelled, PromptEnd::Cancelled),
            Err(outcome) => (PromptAnswer::Cancelled, outcome),
        };
        self.sink.send(Target::All, Out::LoginPromptEnd { id, outcome });
        answer
    }

    fn confirm_host_key(&self, round: HostKeyRound) -> HostKeyAnswer {
        // The title is the person's own, and it has to name the host that presented this key: a connection that is gone,
        // or that was changed while it logged in, is not asked about.
        let saved = (self.lookup)(&round.connection).filter(|(_, host)| *host == round.host);
        let Some((connection, host)) = saved else { return HostKeyAnswer::Refuse };
        let raised = self.raise(
            |to| Pending::HostKey { to },
            |id| Out::HostKeyPrompt {
                id,
                connection,
                host,
                port: round.port,
                algorithm: round.key_type,
                fingerprint: round.fingerprint,
                known_types: round.known_types,
            },
        );
        let Some((id, answer)) = raised else { return HostKeyAnswer::Refuse };
        let (answer, outcome) = match answer {
            Ok(HostKeyAnswer::Trust) => (HostKeyAnswer::Trust, PromptEnd::Answered),
            Ok(HostKeyAnswer::Refuse) => (HostKeyAnswer::Refuse, PromptEnd::Cancelled),
            Err(outcome) => (HostKeyAnswer::Refuse, outcome),
        };
        self.sink.send(Target::All, Out::HostKeyPromptEnd { id, outcome });
        answer
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::Instant;

    use super::*;
    use crate::windows::{CursorSpot, Place};
    use holzwave_core::ssh::PromptLine;

    /// Records what is sent.
    #[derive(Default)]
    struct Log(Mutex<Vec<(Target, Out)>>);

    impl Sink for Log {
        fn send(&self, target: Target, out: Out) {
            self.0.lock().unwrap().push((target, out));
        }
        fn close_window(&self, _label: &str) {}
        fn open_window(&self, _label: &str, _place: &Place) -> Result<(), String> {
            Err("no windows here".into())
        }
        fn cursor_spot(&self, _source: &str) -> CursorSpot {
            CursorSpot::Unknown
        }
    }

    impl Log {
        fn events(&self) -> Vec<(Target, Out)> {
            self.0.lock().unwrap().clone()
        }
        fn prompts(&self) -> Vec<Out> {
            self.events().into_iter().map(|(_, o)| o).filter(|o| matches!(o, Out::LoginPrompt { .. })).collect()
        }
        fn ends(&self) -> Vec<(String, PromptEnd)> {
            self.events()
                .into_iter()
                .filter_map(|(_, o)| match o {
                    Out::LoginPromptEnd { id, outcome } => Some((id, outcome)),
                    _ => None,
                })
                .collect()
        }
    }

    fn lookup() -> Box<Lookup> {
        Box::new(|id| (id == "talos").then(|| ("Talos".to_owned(), "talos.example".to_owned())))
    }

    fn round(connection: &str) -> PromptRound {
        PromptRound {
            connection: connection.into(),
            // The host the login goes to, as the core takes it from the saved connection.
            host: "talos.example".into(),
            name: "Two-factor".into(),
            instructions: "Enter the code.".into(),
            prompts: vec![PromptLine { text: "Password:".into(), echo: false }, PromptLine { text: "Code:".into(), echo: true }],
        }
    }

    /// Ask from a thread, and wait until the question is on the wire; returns the thread's result and the id.
    fn ask_in_thread(host: &Arc<PromptHost>, log: &Arc<Log>, connection: &str) -> (thread::JoinHandle<PromptAnswer>, String) {
        let (h, c) = (host.clone(), connection.to_owned());
        let before = log.prompts().len();
        let handle = thread::spawn(move || h.ask(round(&c)));
        let started = Instant::now();
        loop {
            if log.prompts().len() > before {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(5), "the question never arrived");
            thread::sleep(Duration::from_millis(2));
        }
        let Some(Out::LoginPrompt { id, .. }) = log.prompts().into_iter().last() else { unreachable!() };
        (handle, id)
    }

    fn host(wait: Duration) -> (Arc<PromptHost>, Arc<Log>) {
        let log = Arc::new(Log::default());
        (PromptHost::with_wait(log.clone(), lookup(), wait), log)
    }

    #[test]
    fn a_prompt_becomes_one_event_and_an_answer_completes_it() {
        let (host, log) = host(Duration::from_secs(30));
        let (asking, id) = ask_in_thread(&host, &log, "talos");

        let sent = log.events();
        assert_eq!(sent.len(), 1, "one event");
        assert_eq!(sent[0].0, Target::All, "every window");
        let Out::LoginPrompt { id: sent_id, connection, host: shown_host, name, instructions, prompts } = &sent[0].1 else {
            panic!("not a prompt: {:?}", sent[0].1)
        };
        assert_eq!(sent_id.len(), 32);
        assert!(sent_id.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!((connection.as_str(), shown_host.as_str()), ("Talos", "talos.example"), "from the saved connection, not the server");
        assert_eq!((name.as_str(), instructions.as_str()), ("Two-factor", "Enter the code."));
        assert_eq!(prompts.iter().map(|p| (p.text.as_str(), p.echo)).collect::<Vec<_>>(), [("Password:", false), ("Code:", true)]);
        assert_eq!(host.waiting(), 1);

        assert!(host.answer(&id, vec!["pw".into(), "123456".into()]));
        let PromptAnswer::Answers(answers) = asking.join().unwrap() else { panic!("not answered") };
        assert_eq!(answers, ["pw", "123456"]);
        assert_eq!(log.ends(), [(id.clone(), PromptEnd::Answered)]);
        assert_eq!(host.waiting(), 0, "the entry is gone");
        assert!(!host.answer(&id, vec!["pw".into(), "123456".into()]), "a second answer for the same id");
        assert!(!host.cancel(&id));
    }

    #[test]
    fn cancel_and_timeout_end_the_prompt() {
        let (host, log) = host(Duration::from_secs(30));
        let (asking, id) = ask_in_thread(&host, &log, "talos");
        assert!(host.cancel(&id));
        assert!(matches!(asking.join().unwrap(), PromptAnswer::Cancelled));
        assert_eq!(log.ends(), [(id, PromptEnd::Cancelled)]);
        assert_eq!(host.waiting(), 0);

        // No answer in the (shortened) time.
        let (host, log) = host_with_short_wait();
        let started = Instant::now();
        let answer = host.ask(round("talos"));
        assert!(matches!(answer, PromptAnswer::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(5));
        let ends = log.ends();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].1, PromptEnd::TimedOut);
        assert_eq!(host.waiting(), 0);
        assert!(!host.answer(&ends[0].0, vec!["a".into(), "b".into()]), "too late");
    }

    fn host_with_short_wait() -> (Arc<PromptHost>, Arc<Log>) {
        host(Duration::from_millis(150))
    }

    #[test]
    fn an_unknown_or_old_id_changes_nothing() {
        let (host, log) = host(Duration::from_secs(30));
        let two = || vec!["a".to_owned(), "b".to_owned()];
        for bad in ["", "nope", &"0".repeat(32), &"g".repeat(32), &"A".repeat(32), &"0".repeat(33)] {
            assert!(!host.answer(bad, two()), "{bad:?}");
            assert!(!host.cancel(bad), "{bad:?}");
        }
        assert!(log.events().is_empty(), "no event for an id nobody was asked about");

        // A question that waits is not touched by wrong calls: another id, the wrong count, an absurd answer.
        let (asking, id) = ask_in_thread(&host, &log, "talos");
        assert!(!host.answer(&"1".repeat(32), two()));
        assert!(!host.answer(&id, vec!["only one".into()]));
        assert!(!host.answer(&id, vec!["x".repeat(MAX_ANSWER + 1), "b".into()]));
        assert!(!host.answer(&id, vec!["a".into(); PROMPT_LINES + 1]));
        assert_eq!(host.waiting(), 1, "still waiting");
        assert!(host.answer(&id, two()));
        assert!(matches!(asking.join().unwrap(), PromptAnswer::Answers(_)));
        assert!(!host.answer(&id, two()), "an old id");
    }

    #[test]
    fn a_connection_that_is_not_saved_is_never_asked_about() {
        let (host, log) = host(Duration::from_secs(30));
        // What the server calls itself is not a saved connection's id.
        let answer = host.ask(round("evil.example"));
        assert!(matches!(answer, PromptAnswer::Cancelled));
        let answer = host.ask(round(""));
        assert!(matches!(answer, PromptAnswer::Cancelled));
        assert!(log.events().is_empty(), "no dialog without a saved connection");
        assert_eq!(host.waiting(), 0);
    }

    #[test]
    fn a_question_for_a_connection_that_now_points_elsewhere_is_not_shown() {
        let (host, log) = host(Duration::from_secs(30));
        // The connection was changed while it logged in: its title would name another host than the one that gets the answer.
        let mut moved = round("talos");
        moved.host = "old.example".into();
        assert!(matches!(host.ask(moved), PromptAnswer::Cancelled));
        assert!(log.events().is_empty(), "no dialog");
        assert_eq!(host.waiting(), 0);
    }

    #[test]
    fn answers_are_never_kept() {
        let (host, log) = host(Duration::from_secs(30));
        let (asking, id) = ask_in_thread(&host, &log, "talos");
        let secret = "s3cr3t-4711";
        assert!(host.answer(&id, vec![secret.into(), "424242".into()]));
        let _ = asking.join().unwrap();
        assert_eq!(host.waiting(), 0, "the table that held the question is empty");
        // The events, the table and the host's Debug-able parts hold no answer.
        let everything = format!("{:?}", log.events());
        assert!(!everything.contains(secret) && !everything.contains("424242"), "{everything}");
        let json = serde_json::to_string(&log.events().iter().map(|(_, o)| o).collect::<Vec<_>>()).unwrap();
        assert!(!json.contains(secret) && !json.contains("424242"), "{json}");
        assert_eq!(format!("{:?}", PromptAnswer::Answers(vec![secret.into()])), "Answers(<1 hidden>)");
    }

    #[test]
    fn a_flood_of_questions_cannot_fill_the_table() {
        let (host, log) = host(Duration::from_secs(30));
        let count = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for _ in 0..MAX_PENDING {
            let (h, c) = (host.clone(), count.clone());
            threads.push(thread::spawn(move || {
                let answer = h.ask(round("talos"));
                c.fetch_add(1, Ordering::SeqCst);
                answer
            }));
        }
        let started = Instant::now();
        while log.prompts().len() < MAX_PENDING {
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(2));
        }
        // The table is full: the next one is cancelled at once and raises nothing.
        assert!(matches!(host.ask(round("talos")), PromptAnswer::Cancelled));
        assert_eq!(log.prompts().len(), MAX_PENDING);
        for (_, out) in log.events() {
            if let Out::LoginPrompt { id, .. } = out {
                assert!(host.cancel(&id));
            }
        }
        for t in threads {
            assert!(matches!(t.join().unwrap(), PromptAnswer::Cancelled));
        }
        assert_eq!(host.waiting(), 0);
    }

    // ---- a host key seen for the first time ---------------------------------------------------------------------------

    const FINGERPRINT: &str = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s";

    fn key(connection: &str) -> HostKeyRound {
        HostKeyRound {
            connection: connection.into(),
            host: "talos.example".into(),
            port: 2222,
            key_type: "ssh-ed25519".into(),
            fingerprint: FINGERPRINT.into(),
            known_types: vec!["ecdsa-sha2-nistp256".into()],
        }
    }

    fn key_prompts(log: &Log) -> Vec<Out> {
        log.events().into_iter().map(|(_, o)| o).filter(|o| matches!(o, Out::HostKeyPrompt { .. })).collect()
    }

    fn key_ends(log: &Log) -> Vec<(String, PromptEnd)> {
        log.events()
            .into_iter()
            .filter_map(|(_, o)| match o {
                Out::HostKeyPromptEnd { id, outcome } => Some((id, outcome)),
                _ => None,
            })
            .collect()
    }

    /// Ask about a key from a thread, and wait until the question is on the wire.
    fn confirm_in_thread(host: &Arc<PromptHost>, log: &Arc<Log>) -> (thread::JoinHandle<HostKeyAnswer>, String) {
        let h = host.clone();
        let before = key_prompts(log).len();
        let handle = thread::spawn(move || h.confirm_host_key(key("talos")));
        let started = Instant::now();
        while key_prompts(log).len() <= before {
            assert!(started.elapsed() < Duration::from_secs(5), "the question never arrived");
            thread::sleep(Duration::from_millis(2));
        }
        let Some(Out::HostKeyPrompt { id, .. }) = key_prompts(log).into_iter().last() else { unreachable!() };
        (handle, id)
    }

    #[test]
    fn a_new_host_key_becomes_one_event_for_every_window_and_a_yes_trusts_it() {
        let (host, log) = host(Duration::from_secs(30));
        let (asking, id) = confirm_in_thread(&host, &log);

        let sent = log.events();
        assert_eq!(sent.len(), 1, "one event");
        assert_eq!(sent[0].0, Target::All, "every window");
        assert_eq!(sent[0].1.name(), "host-key-prompt");
        assert_eq!(
            sent[0].1,
            Out::HostKeyPrompt {
                id: id.clone(),
                connection: "Talos".into(),
                host: "talos.example".into(),
                port: 2222,
                algorithm: "ssh-ed25519".into(),
                fingerprint: FINGERPRINT.into(),
                known_types: vec!["ecdsa-sha2-nistp256".into()],
            }
        );
        assert_eq!(id.len(), 32);

        assert!(host.host_key_answer(&id, true));
        assert_eq!(asking.join().unwrap(), HostKeyAnswer::Trust);
        assert_eq!(key_ends(&log), [(id.clone(), PromptEnd::Answered)]);
        assert_eq!(log.events().last().unwrap().1.name(), "host-key-prompt-end");
        assert_eq!(host.waiting(), 0);
        assert!(!host.host_key_answer(&id, true), "an ended question cannot be touched");
    }

    #[test]
    fn a_no_and_silence_refuse_the_key() {
        let (host, log) = host(Duration::from_secs(30));
        let (asking, id) = confirm_in_thread(&host, &log);
        assert!(host.host_key_answer(&id, false));
        assert_eq!(asking.join().unwrap(), HostKeyAnswer::Refuse);
        assert_eq!(key_ends(&log), [(id, PromptEnd::Cancelled)]);

        let (host, log) = host_with_short_wait();
        assert_eq!(host.confirm_host_key(key("talos")), HostKeyAnswer::Refuse);
        let ends = key_ends(&log);
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].1, PromptEnd::TimedOut);
        assert_eq!(host.waiting(), 0);
        assert!(!host.host_key_answer(&ends[0].0, true), "too late");
    }

    #[test]
    fn a_key_for_a_connection_that_is_not_saved_so_is_never_shown() {
        let (host, log) = host(Duration::from_secs(30));
        assert_eq!(host.confirm_host_key(key("evil.example")), HostKeyAnswer::Refuse);
        assert_eq!(host.confirm_host_key(key("")), HostKeyAnswer::Refuse);
        // The connection was changed while it logged in: its title would name another host than the one with this key.
        let mut moved = key("talos");
        moved.host = "old.example".into();
        assert_eq!(host.confirm_host_key(moved), HostKeyAnswer::Refuse);
        assert!(log.events().is_empty(), "no dialog");
        assert_eq!(host.waiting(), 0);
    }

    #[test]
    fn an_answer_of_the_other_kind_changes_nothing() {
        let (host, log) = host(Duration::from_secs(30));
        let (asking, id) = confirm_in_thread(&host, &log);
        assert!(!host.answer(&id, Vec::new()), "a login answer is not a decision about a key");
        assert!(!host.cancel(&id));
        assert!(!host.host_key_answer("nope", true));
        assert!(!host.host_key_answer(&"1".repeat(32), true));
        assert_eq!(host.waiting(), 1, "still waiting");
        assert!(host.host_key_answer(&id, true));
        assert_eq!(asking.join().unwrap(), HostKeyAnswer::Trust);

        let (asking, id) = ask_in_thread(&host, &log, "talos");
        assert!(!host.host_key_answer(&id, true), "a decision about a key is not a login answer");
        assert_eq!(host.waiting(), 1);
        assert!(host.cancel(&id));
        assert!(matches!(asking.join().unwrap(), PromptAnswer::Cancelled));
    }

    #[test]
    fn host_key_questions_count_towards_the_bound_of_the_table() {
        let (host, log) = host(Duration::from_secs(30));
        let asking: Vec<_> = (0..MAX_PENDING).map(|_| confirm_in_thread(&host, &log)).collect();
        assert_eq!(host.confirm_host_key(key("talos")), HostKeyAnswer::Refuse, "the table is full");
        assert!(matches!(host.ask(round("talos")), PromptAnswer::Cancelled));
        assert_eq!(key_prompts(&log).len(), MAX_PENDING);
        for (thread, id) in asking {
            assert!(host.host_key_answer(&id, false));
            assert_eq!(thread.join().unwrap(), HostKeyAnswer::Refuse);
        }
    }
}
