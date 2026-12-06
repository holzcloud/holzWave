// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Sign-in: the methods, the sessions and the throttling that protect them.

pub mod oidc;
pub mod oidc_http;
pub mod passkey;
pub mod password;
pub mod session;
pub mod signin;
pub mod throttle;
pub mod totp;
