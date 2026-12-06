// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! [`WindowCache`]: the size of the model's context window, read once in the background and answered from memory.
//!
//! Reading the window from the system model can take more than a minute (70 to 108 s on macOS 27.2). The request path
//! and the settings path of the host call for the budget often (several times per turn, and once while the host holds
//! its settings lock), so none of them may wait for the read. The cache is told what the availability of the model is
//! ([`WindowCache::observe`]); when the model turns up as available it starts one thread that asks the backend, and until
//! that thread has answered the budget is the one of [`FALLBACK_CONTEXT_TOKENS`], which can only make a prompt smaller.
//! When the model is not available the size is dropped, and when it is available again it is read once more.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::Availability;
use crate::backend::Backend;
use crate::prompt::{Budget, FALLBACK_CONTEXT_TOKENS};

/// The name of the thread that reads the window, so it can be told apart in a debugger or a process sample.
const READER_THREAD: &str = "holzwave-apple-window";

#[derive(Default)]
struct State {
    /// The availability the cache was last told. `None` until the first [`WindowCache::observe`].
    last: Option<Availability>,
    /// The window of the model, once a read has answered for the current state.
    size: Option<u32>,
    /// A read is going: never more than one at a time.
    reading: bool,
    /// Counts the changes of the availability. A read stores its answer only when this is still the number it started
    /// under, so an answer that belongs to an older state is dropped.
    generation: u64,
}

/// The window of the model in tokens, shared by everything that needs a budget. Cheap to ask, never blocks on the
/// backend.
pub struct WindowCache {
    backend: Arc<dyn Backend>,
    state: Arc<Mutex<State>>,
}

impl WindowCache {
    /// A cache over `backend`. Nothing is read until [`WindowCache::observe`] is told the model is available.
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        Self { backend, state: Arc::new(Mutex::new(State::default())) }
    }

    fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
        state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the cache the availability the model has now. Does not block and does not call the backend on this thread.
    ///
    /// A change of state drops the size. A change to [`Availability::Available`] starts the one background read; a state
    /// that is the same as the last one starts nothing, so the window is read once per change to available.
    pub fn observe(&self, availability: Availability) {
        let mut state = Self::lock(&self.state);
        if state.last == Some(availability) {
            return;
        }
        state.last = Some(availability);
        state.generation += 1;
        state.size = None;
        if availability == Availability::Available && !state.reading {
            state.reading = true;
            let generation = state.generation;
            drop(state);
            self.start_read(generation);
        }
        // A read that is going while the state changes again finds out by itself, see `read_until_current`.
    }

    /// The budget of the window as far as it is known: the read size, or the fallback until the read has answered.
    pub fn budget(&self) -> Budget {
        Budget::for_context(Self::lock(&self.state).size.unwrap_or(FALLBACK_CONTEXT_TOKENS))
    }

    fn start_read(&self, generation: u64) {
        let backend = Arc::clone(&self.backend);
        let state = Arc::clone(&self.state);
        let spawned = std::thread::Builder::new()
            .name(READER_THREAD.to_owned())
            .spawn(move || read_until_current(&*backend, &state, generation));
        if spawned.is_err() {
            // No thread: the fallback stays, and the next change to available tries again.
            Self::lock(&self.state).reading = false;
        }
    }
}

/// Reads the window and stores the answer when it still belongs to the current state. When the state changed while the
/// backend was answering, the answer is dropped and, if the model is available now, the size is read again for the
/// state that is current, so there is never more than one read and never a stale size.
fn read_until_current(backend: &dyn Backend, state: &Mutex<State>, mut generation: u64) {
    loop {
        // A backend that panics counts as one that cannot say; the flag must not stay set.
        let size = catch_unwind(AssertUnwindSafe(|| backend.context_size())).unwrap_or(None);
        let mut guard = WindowCache::lock(state);
        if guard.generation == generation {
            guard.size = size;
            guard.reading = false;
            return;
        }
        if guard.last == Some(Availability::Available) {
            generation = guard.generation;
            continue;
        }
        guard.reading = false;
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ScriptedBackend;

    #[test]
    fn observing_the_same_state_twice_changes_nothing() {
        let cache = WindowCache::new(Arc::new(ScriptedBackend::new().with_availability(Availability::ModelNotReady)));
        cache.observe(Availability::ModelNotReady);
        let first = WindowCache::lock(&cache.state).generation;
        cache.observe(Availability::ModelNotReady);
        assert_eq!(WindowCache::lock(&cache.state).generation, first);
        assert_eq!(cache.budget(), Budget::for_context(FALLBACK_CONTEXT_TOKENS));
    }
}
