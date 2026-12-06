// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The worker: the process that runs as one person and holds that person's panes and files.

pub mod dispatch;
pub mod files;
pub mod lease;
pub mod paste;
pub mod local_attach;
pub mod runtime;
pub mod secretstore;
pub mod sessions;
