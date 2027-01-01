// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The secrets of the panes: which pane a token on the local socket stands for.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::{new_token, same};

/// The token of every local pane that runs. The app issues one when it starts a pane and revokes it when the pane ends; the
/// server finds the pane of a request by it. The tokens live in memory only and never show in a debug print.
#[derive(Default)]
pub struct PaneTokens {
    of: Mutex<BTreeMap<u64, String>>,
}

impl PaneTokens {
    /// No pane has a token.
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry with tokens that were chosen beforehand, as pairs of pane and token. For tests only: a token of the app is
    /// always random ([`PaneTokens::issue`]).
    pub fn fixed_for_tests<'a>(pairs: impl IntoIterator<Item = (u64, &'a str)>) -> Self {
        Self { of: Mutex::new(pairs.into_iter().map(|(pane, token)| (pane, token.to_owned())).collect()) }
    }

    /// A new random token for `pane`. It takes the place of the one the pane had, which is refused from here on.
    pub fn issue(&self, pane: u64) -> io::Result<String> {
        let token = new_token()?;
        self.lock().insert(pane, token.clone());
        Ok(token)
    }

    /// `pane` ended: its token is refused from here on.
    pub fn revoke(&self, pane: u64) {
        self.lock().remove(&pane);
    }

    /// The pane `token` was issued for. Every entry is compared, each in constant time, so the time tells neither how much
    /// of a guess was right nor which pane it came close to.
    pub fn pane_of(&self, token: &str) -> Option<u64> {
        let mut found = None;
        for (pane, secret) in self.lock().iter() {
            if same(secret, token) {
                found = Some(*pane);
            }
        }
        found
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<u64, String>> {
        self.of.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for PaneTokens {
    /// The tokens are secrets: only how many there are is printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PaneTokens").field("panes", &self.lock().len()).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_stands_for_its_pane_until_it_is_replaced_or_revoked() {
        let tokens = PaneTokens::new();
        let (one, two) = (tokens.issue(1).unwrap(), tokens.issue(2).unwrap());
        assert!(one.len() == 32 && one.bytes().all(|b| b.is_ascii_hexdigit()) && one != two);
        assert_eq!((tokens.pane_of(&one), tokens.pane_of(&two)), (Some(1), Some(2)));

        let again = tokens.issue(1).unwrap();
        assert_ne!(again, one);
        assert_eq!((tokens.pane_of(&one), tokens.pane_of(&again)), (None, Some(1)), "the old token of a pane is refused");

        tokens.revoke(1);
        tokens.revoke(9);
        assert_eq!((tokens.pane_of(&again), tokens.pane_of(&two)), (None, Some(2)));
    }

    #[test]
    fn nothing_but_a_whole_token_stands_for_a_pane() {
        assert_eq!(PaneTokens::new().pane_of(""), None);
        let tokens = PaneTokens::fixed_for_tests([(1, "first"), (2, "second")]);
        for guess in ["", "f", "firs", "first ", "firstsecond", "FIRST"] {
            assert_eq!(tokens.pane_of(guess), None, "{guess:?}");
        }
        assert_eq!((tokens.pane_of("first"), tokens.pane_of("second")), (Some(1), Some(2)));
    }

    #[test]
    fn the_debug_text_counts_the_tokens_and_shows_none() {
        let tokens = PaneTokens::new();
        let issued = [tokens.issue(1).unwrap(), tokens.issue(2).unwrap()];
        for shown in [format!("{tokens:?}"), format!("{tokens:#?}")] {
            assert!(shown.contains("panes: 2"), "{shown}");
            assert!(issued.iter().all(|token| !shown.contains(token.as_str())), "a token is in the debug text");
        }
    }
}
