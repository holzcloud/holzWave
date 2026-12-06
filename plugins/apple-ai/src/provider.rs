// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! [`AppleProvider`]: the Apple on-device model as a [`Provider`] of the AI core.
//!
//! One turn runs in this order: the consent check, the availability gate, the turn lock, the prompt, one call to the
//! backend, the usage report. The provider chooses no other provider, retries nothing, keeps no session between
//! requests and caches the window size of the model and nothing else: the size is read once in the background (see
//! [`WindowCache`]), and nothing on the request path waits for it.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use holzwave_core::ai::provider::{AiError, CancelToken, ChatRequest, Completion, Detail, Flow, Provider, StreamEvent};
use holzwave_core::ai::types::{Capabilities, Locality, StopReason, Usage};

use crate::backend::{AppleError, Backend, GenerateRequest};
use crate::Availability;
use crate::prompt::{Budget, Estimator, render};
use crate::window::WindowCache;

/// The id the provider has in the registry and the one a context is approved for.
pub const PROVIDER_ID: &str = "apple";

/// The one model: Apple's default on-device system model.
pub const MODEL_ID: &str = "system";

/// How often a turn that waits for the turn lock looks at its cancel token.
const LOCK_POLL: Duration = Duration::from_millis(25);

/// The Apple on-device model as a provider. Chat only: it declares no tools and refuses a request that does.
pub struct AppleProvider {
    backend: Arc<dyn Backend>,
    /// The window of the model, read in the background and answered from memory.
    window: Arc<WindowCache>,
    /// One request at a time: the framework serves a session one request at a time and a second call is an error.
    turn: Mutex<()>,
}

impl fmt::Debug for AppleProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppleProvider").field("id", &PROVIDER_ID).finish()
    }
}

impl AppleProvider {
    /// A provider over `backend`, with a window cache of its own.
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        let window = Arc::new(WindowCache::new(backend.clone()));
        Self::with_window(backend, window)
    }

    /// A provider over `backend` that shares `window` with whoever else reports the availability of the model to it, so
    /// the window is read once for all of them. `window` must be over the same backend.
    pub fn with_window(backend: Arc<dyn Backend>, window: Arc<WindowCache>) -> Self {
        Self { backend, window, turn: Mutex::new(()) }
    }

    /// A provider over the system model of this Mac.
    #[cfg(target_os = "macos")]
    pub fn system() -> Self {
        Self::new(Arc::new(crate::native::SystemBackend::new()))
    }

    /// The budget of the model's window as far as it is known: from memory, never from the backend. Until the background
    /// read has answered, and whenever the model cannot say, it is the one of the fallback size.
    fn budget(&self) -> Budget {
        self.window.budget()
    }

    /// What the instructions and the prompt of one request may take together, in tokens, for the window the model
    /// reports. A consent card can compare the size of a selection with it. Answers from memory and never waits.
    pub fn input_budget_tokens(&self) -> u32 {
        self.budget().input
    }

    /// Whether the model can be used now. Asked from the backend on every call, never cached; the answer is also told to
    /// the window cache, which starts its one background read when the model has just become available.
    pub fn availability(&self) -> Availability {
        let state = self.backend.availability();
        self.window.observe(state);
        state
    }

    /// Takes the turn lock, looking at `cancel` while it waits. A lock that a panicking turn poisoned is recovered: the
    /// lock guards no data.
    fn take_turn(&self, cancel: &CancelToken) -> Result<MutexGuard<'_, ()>, AiError> {
        loop {
            match self.turn.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::Poisoned(poisoned)) => return Ok(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) => {
                    if cancel.wait_cancelled(LOCK_POLL) {
                        return Err(AiError::Cancelled);
                    }
                }
            }
        }
    }
}

impl Provider for AppleProvider {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    /// Answers from memory: the host calls it while it holds its settings lock.
    fn capabilities(&self, _model: &str) -> Capabilities {
        let budget = self.budget();
        Capabilities {
            tools: false,
            reasoning: false,
            vision: false,
            context_tokens: Some(budget.context),
            max_output_tokens: Some(budget.reply),
            locality: Locality::OnDevice,
        }
    }

    fn stream(
        &self,
        req: &ChatRequest,
        out: &mut dyn FnMut(StreamEvent) -> Flow,
        cancel: &CancelToken,
    ) -> Result<Completion, AiError> {
        req.check_consent(self.id())?;
        if cancel.is_cancelled() {
            return Err(AiError::Cancelled);
        }
        if !req.tools.is_empty() {
            return Err(AiError::InvalidRequest(Detail::new("tools_not_supported")));
        }
        if req.model != MODEL_ID {
            return Err(AiError::InvalidRequest(Detail::new("unknown_model")));
        }
        let state = self.availability();
        if state != Availability::Available {
            return Err(AiError::Unavailable(Detail::new(state.as_str())));
        }
        let _turn = self.take_turn(cancel)?;
        let backend = &self.backend;
        let rendered = render(req, &self.budget(), &|text| backend.count_tokens(text))?;

        let request = GenerateRequest {
            instructions: rendered.instructions.clone(),
            prompt: rendered.prompt.clone(),
            max_response_tokens: rendered.max_response_tokens,
        };
        let mut reply_tokens = Estimator::new();
        let mut sink = |delta: &str| {
            reply_tokens.push(delta);
            out(StreamEvent::TextDelta(delta.to_owned()))
        };
        // The backend is called at most once per turn: nothing here retries.
        match self.backend.generate(&request, &mut sink, cancel) {
            Err(AppleError::Cancelled) => return Err(AiError::Cancelled),
            Err(_) if cancel.is_cancelled() => return Err(AiError::Cancelled),
            Err(error) => return Err(error.to_ai_error()),
            Ok(()) => {}
        }
        let usage = Usage { input_tokens: rendered.input_tokens, output_tokens: reply_tokens.total() };
        if out(StreamEvent::Usage(usage)) == Flow::Stop {
            return Err(AiError::Cancelled);
        }
        Ok(Completion { stop_reason: StopReason::EndTurn, usage, native: None })
    }
}
