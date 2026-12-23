// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The desktop's expansion of the command table (`holzwave_host::commands::table`).
//!
//! The host crate owns the one list of commands. This file feeds it to a macro that writes, for every row whose shell
//! part is `generated`, the command wrapper of the window shell and a call of the row's plain function, and a handler
//! that answers those wrappers. A row whose shell part is `hand` has its wrapper in `commands.rs`, because it needs the
//! clipboard or the window; this file only makes the build fail when that wrapper is missing.
//!
//! The wrappers are what the old hand-written ones were: the argument names stay snake_case (the page and the protocol
//! golden depend on them), a window-scoped row takes the calling window and passes its label, a row that waits is
//! `async`, and the core comes from the shell's managed state. The page therefore sees the same command, with the same
//! answer and the same error.
//!
//! The wrappers are private to this module: nothing but the handler below names them. The shell's command attribute
//! exports two helper macros for a `pub` function, and a macro that is written by a macro and exported would be reached
//! by an absolute path (a lint that is an error today); a private function exports nothing, so the question does not come
//! up. (A `pub` wrapper compiles today as well.)

use std::sync::Arc;

use holzwave_host::commands::prelude::*;
use holzwave_host::commands::registry::{Command, TOO_LARGE, lookup};
use holzwave_host::state::AppCore;
use tauri::ipc::{Invoke, InvokeBody};
use tauri::{DynRuntime, State, WebviewWindow};

/// The cap of a row, applied before its command runs: a call whose arguments are over it is answered with the server's
/// sentence and `run` does not see it. The shell has read the whole message by then, so this bounds what a command is
/// given, not what the webview may send. A name that is no row is left to `run`.
fn capped(
    run: impl Fn(Invoke<DynRuntime>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<DynRuntime>) -> bool + Send + Sync + 'static {
    move |invoke| {
        if let Some(row) = lookup(invoke.message.command())
            && !within_cap(row, invoke.message.payload())
        {
            invoke.resolver.reject(TOO_LARGE);
            return true;
        }
        run(invoke)
    }
}

/// Whether the arguments of a call are within the cap of its row: a JSON value by its length as text, bytes by their number.
fn within_cap(row: &Command, payload: &InvokeBody) -> bool {
    match payload {
        InvokeBody::Json(args) => row.admits_json(args),
        InvokeBody::Raw(bytes) => row.admits(bytes.len()),
    }
}

/// Gives a function the shell's command attribute: `async` for a row that waits, off the main thread, and the snake_case
/// rename for every row.
macro_rules! attributed {
    (sync; $($item:tt)*) => {
        #[tauri::command(rename_all = "snake_case")]
        $($item)*
    };
    (async; $($item:tt)*) => {
        #[tauri::command(async, rename_all = "snake_case")]
        $($item)*
    };
}

/// The wrapper of one row, or the check that the hand-written one exists.
macro_rules! desktop_wrapper {
    // The wrapper stays in `commands.rs`; the build fails here when it is gone.
    (name: $name:ident, shell: hand, $($rest:tt)*) => {
        const _: () = {
            #[allow(unused_imports)]
            use crate::commands::$name;
        };
    };
    // A raw (binary) answer: the plain function returns the bytes and the wrapper wraps them as the shell's raw response,
    // which the page reads as an `ArrayBuffer`.
    (
        name: $name:ident, shell: generated, group: $group:ident, scope: none, mode: $mode:ident, cap: $cap:expr,
        args: [$($arg:ident : $aty:ty),* $(,)?],
        answers: raw $ok:ty, fails: $err:ty,
        run: $run:path, web: $($web:tt)*
    ) => {
        attributed! { $mode;
            #[allow(clippy::too_many_arguments)]
            fn $name(core: State<Arc<AppCore>> $(, $arg: $aty)*) -> Result<$ok, $err> {
                $run(&core $(, $arg)*).map(<$ok>::new)
            }
        }
    };
    (
        name: $name:ident, shell: generated, group: $group:ident, scope: window, mode: $mode:ident, cap: $cap:expr,
        args: [$($arg:ident : $aty:ty),* $(,)?],
        answers: $ok:ty, fails: $err:ty,
        run: $run:path, web: $($web:tt)*
    ) => {
        attributed! { $mode;
            #[allow(clippy::too_many_arguments)]
            fn $name(core: State<Arc<AppCore>>, window: WebviewWindow $(, $arg: $aty)*) -> Result<$ok, $err> {
                $run(&core, window.label() $(, $arg)*)
            }
        }
    };
    (
        name: $name:ident, shell: generated, group: $group:ident, scope: window, mode: $mode:ident, cap: $cap:expr,
        args: [$($arg:ident : $aty:ty),* $(,)?],
        answers: $ok:ty,
        run: $run:path, web: $($web:tt)*
    ) => {
        attributed! { $mode;
            #[allow(clippy::too_many_arguments)]
            fn $name(core: State<Arc<AppCore>>, window: WebviewWindow $(, $arg: $aty)*) -> $ok {
                $run(&core, window.label() $(, $arg)*)
            }
        }
    };
    (
        name: $name:ident, shell: generated, group: $group:ident, scope: none, mode: $mode:ident, cap: $cap:expr,
        args: [$($arg:ident : $aty:ty),* $(,)?],
        answers: $ok:ty, fails: $err:ty,
        run: $run:path, web: $($web:tt)*
    ) => {
        attributed! { $mode;
            #[allow(clippy::too_many_arguments)]
            fn $name(core: State<Arc<AppCore>> $(, $arg: $aty)*) -> Result<$ok, $err> {
                $run(&core $(, $arg)*)
            }
        }
    };
    (
        name: $name:ident, shell: generated, group: $group:ident, scope: none, mode: $mode:ident, cap: $cap:expr,
        args: [$($arg:ident : $aty:ty),* $(,)?],
        answers: $ok:ty,
        run: $run:path, web: $($web:tt)*
    ) => {
        attributed! { $mode;
            #[allow(clippy::too_many_arguments)]
            fn $name(core: State<Arc<AppCore>> $(, $arg: $aty)*) -> $ok {
                $run(&core $(, $arg)*)
            }
        }
    };
}

/// The handler of every row: the names of the rows, each with the path of its wrapper (a generated one is in this
/// module, a hand-written one in `commands.rs`), collected and then written once as the names `HANDLED` and the
/// shell's invoke handler. Nothing else lists a command.
macro_rules! table_handler {
    ([$(($name:ident, $path:path))*];) => {
        /// The names of the commands the handler answers, in the order of the table.
        #[cfg(test)]
        pub(crate) const HANDLED: &[&str] = &[$(stringify!($name)),*];

        /// The invoke handler of the app: the generated wrappers and the hand-written ones, from the table alone, each
        /// behind the cap of its row. It answers `false` for a name that is not a row.
        pub fn handler() -> impl Fn(Invoke<DynRuntime>) -> bool + Send + Sync + 'static {
            capped(tauri::generate_handler![$($path),*])
        }
    };
    ([$($done:tt)*]; { name: $name:ident, shell: generated, $($more:tt)* } $($rest:tt)*) => {
        table_handler! { [$($done)* ($name, $name)]; $($rest)* }
    };
    ([$($done:tt)*]; { name: $name:ident, shell: hand, $($more:tt)* } $($rest:tt)*) => {
        table_handler! { [$($done)* ($name, crate::commands::$name)]; $($rest)* }
    };
}

/// The callback of the table: the wrappers and the handler.
macro_rules! desktop_commands {
    ($({ $($row:tt)* })*) => {
        $(desktop_wrapper! { $($row)* })*

        table_handler! { []; $({ $($row)* })* }
    };
}

holzwave_host::host_commands!(desktop_commands);

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc;

    use holzwave_host::commands::registry::{COMMANDS, lookup};
    use holzwave_host::state::{AppCore, Out, ShellSpec, Sink, Target};
    use holzwave_host::windows::{CursorSpot, Place};
    use serde_json::{Value, json};
    use tauri::ipc::{CallbackFn, InvokeBody, InvokeResponse};
    use tauri::test::{MockRuntimeInitAttrs, mock_context, noop_assets};
    use tauri::webview::InvokeRequest;
    use tauri::{App, DynRuntime, WebviewWindow, WebviewWindowBuilder};

    use super::{HANDLED, handler};

    struct Quiet;

    impl Sink for Quiet {
        fn send(&self, _target: Target, _out: Out) {}

        fn close_window(&self, _label: &str) {}

        fn open_window(&self, _label: &str, _place: &Place) -> Result<(), String> {
            Ok(())
        }

        fn cursor_spot(&self, _source: &str) -> CursorSpot {
            CursorSpot::Unknown
        }
    }

    /// An app of the mock runtime with the handler of the shell and a core in a throwaway folder. No window system.
    struct Shell {
        app: App<DynRuntime>,
        window: WebviewWindow<DynRuntime>,
        core: std::sync::Arc<AppCore>,
        dir: PathBuf,
    }

    impl Shell {
        fn new(name: &str) -> Shell {
            let dir = std::env::temp_dir().join(format!("holzwave-app-cap-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir(&dir).expect("scratch dir");
            let core = AppCore::new(dir.clone(), std::sync::Arc::new(Quiet), ShellSpec::new("/bin/cat", &[]));
            let app = tauri::Builder::default()
                .runtime(MockRuntimeInitAttrs::default())
                // The menu of macOS can be made on the main thread only, and a test is not on it.
                .enable_macos_default_menu(false)
                .manage(core.clone())
                .invoke_handler(handler())
                .build(mock_context(noop_assets()))
                .expect("the mock app");
            let window = WebviewWindowBuilder::new(&app, "main", Default::default()).build().expect("a window");
            Shell { app, window, core, dir }
        }

        /// What the page gets for `command`: the answer, or the error value.
        fn invoke(&self, command: &str, body: InvokeBody) -> Result<(), Value> {
            let request = InvokeRequest {
                cmd: command.into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: "tauri://localhost".parse().expect("the app's origin"),
                body,
                headers: Default::default(),
                invoke_key: self.app.invoke_key().to_owned(),
            };
            let (tx, rx) = mpsc::channel();
            self.window.as_ref().clone().on_message(
                request,
                Box::new(move |_window, _command, response, _callback, _error| {
                    let _ = tx.send(response);
                }),
            );
            match rx.recv_timeout(std::time::Duration::from_secs(30)).expect("an answer") {
                InvokeResponse::Ok(_) => Ok(()),
                InvokeResponse::Err(error) => Err(error.0),
            }
        }

        fn workspaces(&self) -> usize {
            self.core.view_in("main").expect("a view").workspaces.len()
        }
    }

    impl Drop for Shell {
        fn drop(&mut self) {
            self.core.shutdown();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// `{"name":"nnn..."}` of exactly `len` bytes.
    fn named(len: usize) -> Value {
        let args = json!({ "name": "n".repeat(len - r#"{"name":""}"#.len()) });
        assert_eq!(args.to_string().len(), len);
        args
    }

    #[test]
    fn arguments_over_the_cap_of_a_row_are_refused_and_the_command_does_not_run() {
        let shell = Shell::new("over");
        let cap = lookup("new_workspace").expect("a row").cap;
        let before = shell.workspaces();
        let refused = shell.invoke("new_workspace", InvokeBody::Json(named(cap + 1)));
        assert_eq!(refused, Err(json!("The message is too large.")), "a fixed sentence, nothing of what was sent");
        assert_eq!(shell.workspaces(), before, "the command did not run");
    }

    #[test]
    fn arguments_at_the_cap_of_a_row_run() {
        let shell = Shell::new("at");
        let cap = lookup("new_workspace").expect("a row").cap;
        let before = shell.workspaces();
        assert_eq!(shell.invoke("new_workspace", InvokeBody::Json(named(cap))), Ok(()));
        assert_eq!(shell.workspaces(), before + 1);
    }

    /// The text is counted as it is on the wire: a byte that JSON writes as six is six.
    #[test]
    fn escaped_bytes_count_as_they_are_written() {
        let shell = Shell::new("escaped");
        let cap = lookup("new_workspace").expect("a row").cap;
        let args = json!({ "name": "\u{1}".repeat(cap / 6) });
        assert!(args.to_string().len() > cap);
        assert_eq!(shell.invoke("new_workspace", InvokeBody::Json(args)), Err(json!("The message is too large.")));
    }

    #[test]
    fn a_raw_payload_is_measured_by_its_length() {
        let shell = Shell::new("raw");
        let cap = lookup("new_workspace").expect("a row").cap;
        let over = shell.invoke("new_workspace", InvokeBody::Raw(vec![0; cap + 1]));
        assert_eq!(over, Err(json!("The message is too large.")));
        let at = shell.invoke("new_workspace", InvokeBody::Raw(vec![0; cap])).expect_err("bytes are no arguments");
        assert_ne!(at, json!("The message is too large."));
    }

    #[test]
    fn a_name_that_is_no_row_is_left_to_the_handler() {
        let shell = Shell::new("unknown");
        let answer = shell.invoke("no_such_command", InvokeBody::Json(named(1 << 20))).expect_err("unknown");
        assert!(answer.to_string().contains("not found"), "{answer}");
    }

    /// The two commands whose legitimate arguments are the largest: what the core takes is never refused for its size.
    #[test]
    fn the_largest_paste_and_the_largest_save_the_core_takes_are_within_their_caps() {
        let paste = lookup("paste").expect("a row");
        let text = "\u{1b}".repeat(holzwave_core::pane::MAX_PASTE_BYTES);
        let args = json!({ "pane": u32::MAX, "text": text, "allow_unsafe": false });
        assert!(paste.admits(args.to_string().len()), "paste");
        let save = lookup("file_save").expect("a row");
        let text = "\u{1b}".repeat(holzwave_core::blocks::EDIT_LIMIT as usize);
        let args = json!({
            "source": "local", "path": "p".repeat(4096), "text": text,
            "expected_modified": i64::MIN, "expected_digest": "0".repeat(64),
        });
        assert!(save.admits(args.to_string().len()), "file_save");
    }

    #[test]
    fn the_handler_answers_every_row_of_the_table_once_and_nothing_else() {
        let rows: Vec<&str> = COMMANDS.iter().map(|row| row.name).collect();
        assert_eq!(HANDLED, rows.as_slice(), "the handler is the table, in its order");
        let mut sorted = rows.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), rows.len(), "a name twice");
    }
}
