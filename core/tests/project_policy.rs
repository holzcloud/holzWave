// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The guard of the privacy promise (no telemetry and no account) and of the dependency budget.
//!
//! A negative claim such as "nothing phones home" needs a test that fails when someone adds the wrong crate or relaxes
//! the policy. This file does that with std only (no crate is added for it): it reads `Cargo.lock`, the
//! manifests, `tauri.conf.json`, `app/package.json` and the first-party sources as text, from the workspace root that
//! `CARGO_MANIFEST_DIR` points into.
//!
//! What is pinned:
//!
//! * the direct dependency list of every workspace crate (the members are read from the manifests) and the dev
//!   dependencies of the app package, each entry with a reason (a new dependency fails the test with its name, which
//!   forces a conscious decision in this file);
//! * the dependency closure of the app: no telemetry or network client crate, except the named exceptions with a
//!   reason and their exact set of parents;
//! * the lock holds one TLS stack, rustls with the aws-lc-rs provider: no second crypto provider, no native TLS, no OpenSSL,
//!   and the C library behind it is built from the lock and never taken from the machine;
//! * the sources: no network API in the production Rust of every workspace member or in the page, except the named
//!   hits with a reason (a file is skipped only when it is a declared `#[cfg(test)] mod tests;`);
//! * the page policy (no remote origin in the CSP except the named ones, no dev server URL, no updater) and the
//!   absence of CI;
//! * the examples of `docs/config.md`, which are parsed by the real loaders, so the document cannot drift from the code;
//! * the documents themselves: no label of the private planning tree and no hidden
//!   character in a public file, the command and event counts and names of the architecture against the protocol golden,
//!   and the test targets that the documents name.
//! * the three planning documents and the private planning tree are never tracked in the public tree.
//!
//! Every exception is data with a reason and an exact scope, and every guard is a small function that returns
//! sentences, so a test can hand it a wrong input and see it fail. An exception that matches nothing any more fails
//! too: a list can only shrink by deleting a line, never by being forgotten.
//!
//! The capability allow-list and the exact CSP are pinned by `app/src-tauri/tests/acl.rs`; this file does not repeat
//! them, it only re-checks the properties that the privacy promise depends on.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use holzwave_core::ai::profiles::AiConfig;
use holzwave_core::integrate::profiles::IntegrationProfiles;
use holzwave_core::keybindings::{Keybindings, actions_for};
use holzwave_core::layout::{Layout, LoadStatus};
use holzwave_core::local_network::{Choice, LocalNetwork};
use holzwave_core::session::Session;
use holzwave_core::settings::Settings;
use holzwave_core::theme::{ThemeRegistry, blend, contrast};

// ---- the policy -----------------------------------------------------------------------------------------

/// A direct dependency of a workspace crate and the reason it is there.
type Dependency = (&'static str, &'static str);

/// The direct dependencies of the workspace crates, as `Cargo.lock` lists them (normal, build, optional and dev ones),
/// each with its reason. The crates themselves are the members of the workspace, read from the manifests.
///
/// Adding a crate here is a conscious decision: say why std and the platform are not enough, in the reason and in the
/// plan. A later plan adds one `(name, reason)` line to the list of its crate, and one entry for a new member.
const WORKSPACE_ALLOWLIST: &[(&str, &[Dependency])] = &[
    (
        "holzwave-core",
        &[
            ("ammonia", "allow-list sanitiser for the Markdown HTML of previews (preview.rs)"),
            ("argon2", "Argon2id stretching of the sync passphrase into the file key (sync/crypto.rs)"),
            ("chacha20poly1305", "XChaCha20-Poly1305 authenticated encryption of every synced file (sync/crypto.rs)"),
            (
                "csv",
                "the reader of GAM's CSV output (integrate/gam.rs), which has quoted multi-line cells holding JSON that a \
                 line splitter cannot read; a hand-written reader was rejected because it would parse text that other \
                 people wrote into a directory; pinned to an exact version, it brings csv-core and ryu",
            ),
            (
                "getrandom",
                "operating-system randomness: the 128-bit tokens of file grants (blocks.rs) and the salts and nonces of \
                 the sync (sync/crypto.rs)",
            ),
            (
                "futures-core",
                "dev dependency only: russh's in-process agent server takes a futures_core::Stream of accepted \
                 connections, which the ssh-agent tests of tests/ssh_agent.rs cannot name without a direct entry; the \
                 crate is already in the lock through russh and reaches no shipped build",
            ),
            (
                "hmac",
                "HMAC-SHA1 of the hashed host names in the person's own known hosts, compared in constant time \
                 (known_hosts.rs); the format is OpenSSH's and the primitive is not written by hand. Exact version, already \
                 in the lock through russh's key handling",
            ),
            ("infer", "content type of a file by its magic bytes (preview.rs)"),
            ("keyring", "OS keychain backend of SecretStore, optional through the keyring feature (secrets.rs)"),
            (
                "libghostty-vt",
                "the terminal engine behind TerminalEngine, optional through the ghostty feature, pinned by revision",
            ),
            ("nucleo-matcher", "fuzzy matcher of the history search (history.rs)"),
            ("portable-pty", "PTY and child process of local panes (pty.rs)"),
            (
                "libc",
                "the kernel's answer for a shell's working directory on macOS (proc_pidinfo, pty.rs), so that no helper \
                 process is started; std has no such call. The version the lock already holds, pinned, macOS target table only",
            ),
            (
                "windows-sys",
                "Microsoft's declaration of the wait for a process handle, so that a Windows pane sleeps on its shell instead \
                 of asking it on a timer (pty.rs). Exact version, already in the lock through interprocess, Windows target \
                 table only",
            ),
            (
                "proptest",
                "dev dependency only: generates and shrinks hostile terminal streams for the input-path test \
                 (tests/input_path.rs), which the hand-rolled generator of the other tests cannot shrink; exact version, \
                 std feature only, reaches no shipped build",
            ),
            ("pulldown-cmark", "Markdown parser of previews (preview.rs)"),
            ("quick-xml", "parser of the WebDAV multistatus answers (sync/webdav.rs)"),
            ("rand", "dev dependency only: random SSH host keys for the in-process test servers (ssh.rs, files.rs tests)"),
            (
                "regex",
                "the secret redactor of ai/redact.rs matches key formats in untrusted terminal output with a linear-time \
                 engine that has no backreferences; it was already in the lock through the Tauri crates and is now direct",
            ),
            (
                "reqwest",
                "the HTTP client of the AI chat, built in ai/http.rs and named in that file only (see EXCEPTIONS and \
                 PERMITTED_HITS)",
            ),
            ("rusqlite", "SQLite store of the command history, bundled (history.rs)"),
            ("russh", "SSH client for shell and SFTP connections (ssh.rs, files.rs)"),
            ("russh-sftp", "SFTP file access over an SSH connection (files.rs)"),
            (
                "rustls",
                "TLS of the AI client (ai/http.rs): the aws-lc-rs provider is passed to the configuration explicitly and no \
                 process default is installed; the rustls that ureq already links, so the lock holds one TLS stack",
            ),
            (
                "rustls-platform-verifier",
                "certificate checks of the AI client against the operating system's trust store (ai/http.rs), the choice \
                 the WebDAV transport made",
            ),
            ("serde", "derive of every file format and wire type the user or the page can send"),
            ("serde_json", "JSON of every file format the user can edit and of the wire to the page"),
            (
                "sha1",
                "the hash under that HMAC (known_hosts.rs), for reading hashed host names only: nothing holzWave writes or \
                 trusts is made with SHA-1. Exact version, already in the lock through russh's key handling and tungstenite",
            ),
            ("sha2", "SHA-256 content hashes of the sync engine (sync/engine)"),
            ("sysinfo", "the numbers of the local system monitor (monitor.rs)"),
            ("tokio", "runtime of the SSH and SFTP connections (ssh.rs, files.rs)"),
            (
                "tungstenite",
                "the client side of the byte bridge to a holzWave server (remote/ws.rs): WebSocket framing, the handshake, \
                 masking and the close handshake. Handshake feature only, exact version: the TLS is the core's own rustls \
                 stream with the platform verifier and none of the library's TLS features is on. The server keeps its own \
                 copy only as a dev dependency",
            ),
            ("ureq", "WebDAV transport of the sync and its transport to a holzWave server, a named exception in EXCEPTIONS (sync/webdav.rs, sync/server.rs)"),
            ("zeroize", "wipes the derived sync key and the decrypted content from memory (sync/crypto.rs)"),
        ],
    ),
    (
        "holzwave-app",
        &[
            (
                "holzwave-apple-ai",
                "the on-device model of macOS: a Swift package behind a C ABI; the dependency sits in the macOS target \
                 table so Windows, Linux and mobile builds never compile it",
            ),
            ("holzwave-core", "everything the shell shows and controls"),
            ("holzwave-host", "the application logic the shell wraps in its commands"),
            ("holzwave-ipc", "server side of the local socket that wsh talks to (lib.rs, state.rs)"),
            (
                "holzwave-local-network",
                "the Local Network privacy probe of macOS: a Swift package behind a C ABI of two integer functions; the \
                 dependency sits in the macOS target table so Windows, Linux and mobile builds never compile it",
            ),
            (
                "jni",
                "the platform certificate verifier on Android needs a JNI environment of the same crate version to receive the \
                 Android context once (android/tls.rs); already in the lock file through the verifier, Android target table only",
            ),
            (
                "log",
                "the platform certificate verifier writes its reason for a refused certificate through this facade, and the \
                 backend of android/verifier_log.rs prints its warnings to logcat for diagnosis; already in the lock file \
                 through the verifier, Android target table only, no new crate",
            ),
            (
                "objc2",
                "autorelease pool around the macOS pasteboard calls (clipboard.rs); already in the lock file through tao and \
                 muda, macOS target table only",
            ),
            (
                "objc2-app-kit",
                "NSPasteboard, the system clipboard of macOS, read and written in process (clipboard.rs); already in the lock \
                 file through tao and muda, macOS target table only, no Tauri clipboard plugin",
            ),
            (
                "objc2-foundation",
                "NSString for the pasteboard calls (clipboard.rs); already in the lock file through tao and muda, macOS \
                 target table only",
            ),
            ("serde", "arguments of the commands and the events to the page"),
            ("serde_json", "JSON of the event payloads and of the small app files (state.rs, sync.rs)"),
            ("tauri", "the app shell"),
            ("tauri-build", "build script of the shell: the command manifest and the capabilities (build.rs)"),
            ("tauri-runtime-wry", "the wry runtime (the system web view) handed to the Tauri builder (lib.rs)"),
        ],
    ),
    (
        "holzwave-ipc",
        &[
            ("getrandom", "the per-run token of the local socket (new_token)"),
            ("interprocess", "local sockets: a Unix socket or a named pipe, no TCP"),
            ("serde", "the request and answer lines"),
            ("serde_json", "the request and answer lines"),
            (
                "widestring",
                "the UTF-16 strings of Windows: interprocess takes the security descriptor of the pipe as one, and the user \
                 id comes back as one (winpipe.rs). Exact version, already in the lock through interprocess, Windows target \
                 table only",
            ),
            (
                "windows-sys",
                "Microsoft's declarations of the calls that read which user a process runs as, for the owner-only pipe and \
                 the check of its server (winpipe.rs); neither std nor interprocess reads a user. Exact version, already in \
                 the lock through interprocess, Windows target table only, three feature groups",
            ),
        ],
    ),
    (
        "holzwave-host",
        &[
            (
                "holzwave-core",
                "the terminal, layout, settings and every other part of the application logic that the host serves as \
                 commands; used without the keyring feature, which only the desktop app turns on",
            ),
            ("holzwave-ipc", "the local socket that the command line client talks to, served by the application logic"),
            ("serde", "arguments and results of the commands"),
            ("serde_json", "JSON of the command arguments, results and event payloads"),
        ],
    ),
    (
        "holzwave-server",
        &[
            (
                "argon2",
                "the password verifier and the key-encryption key from one Argon2id pass (auth/password.rs), the same crate \
                 the sync uses",
            ),
            (
                "aws-lc-rs",
                "dev dependency only: signs the test ID tokens of the OIDC tests and checks the signature of an ACME request; it \
                 is the provider rustls already uses",
            ),
            (
                "axum",
                "routing and the WebSocket upgrade (http/router.rs, http/ws.rs), with HTTP/2, forms and tracing off; the \
                 accept loop under it is the server's own, so every connection has a known peer",
            ),
            ("base64", "the encodings of tokens, cookies and the secret-store envelope (auth/session.rs, sealed.rs)"),
            (
                "chacha20poly1305",
                "authenticated encryption of the secret store and of the sealed server secrets (sealed.rs, \
                 worker/secretstore.rs), the AEAD the sync uses",
            ),
            ("cookie", "builds every Set-Cookie header with its flags instead of formatting strings (http/cookies.rs)"),
            ("getrandom", "operating-system randomness for session tokens, salts and nonces (auth/session.rs, sealed.rs)"),
            ("hkdf", "separate keys for sealing, cookies and the secret store from one source key (sealed.rs, keyfile.rs)"),
            ("holzwave-core", "the terminal engine, panes, files and settings that every worker runs for its person"),
            (
                "holzwave-host",
                "the command table and the plain command functions that the worker dispatches; the server never turns on \
                 the keyring feature",
            ),
            (
                "holzwave-spawn-helper",
                "the helper's request and answer types, so that the client of the supervisor and the helper cannot drift apart \
                 (supervisor/helper_client.rs)",
            ),
            ("http", "the request and response types shared by the router and the accept loop (http/app.rs)"),
            ("http-body-util", "reads request bodies with a hard size cap and builds response bodies (http/app.rs)"),
            (
                "hyper",
                "the HTTP/1 server connection of the accept loop, with upgrades for the WebSocket (http/transport.rs); \
                 the dev entry adds the client and HTTP/2 so the tests can speak both versions to the server",
            ),
            (
                "hyper-util",
                "the runtime adapter and the tower service adapter of the accept loop (http/transport.rs); a named parent of \
                 hyper-util in reqwest_parents_are_the_documented_set",
            ),
            (
                "instant-acme",
                "the ACME client for the server's own certificate (acme.rs), aws-lc-rs provider only; its hyper-rustls connector \
                 makes it a parent of hyper-util and hyper-rustls, named in reqwest_parents_are_the_documented_set",
            ),
            (
                "openidconnect",
                "the OIDC client: discovery, code flow with PKCE, ID token and key set checks (auth/oidc.rs); it shares \
                 `rsa` and the rest of the RustCrypto stack with the SSH client; default features off, the exchange runs \
                 through auth/oidc_http.rs",
            ),
            (
                "rcgen",
                "the certificate request and the challenge certificate of the ACME TLS-ALPN-01 flow (acme.rs), \
                 aws-lc-rs provider and PEM only",
            ),
            (
                "reqwest",
                "the outgoing HTTP client of the OIDC exchange (auth/oidc_http.rs), built with the core's feature set: \
                 rustls with the aws-lc-rs provider and the platform verifier; a named parent in EXCEPTIONS",
            ),
            ("rusqlite", "the SQLite store of accounts, sessions and credentials (store.rs), bundled as in the core"),
            (
                "rust-embed",
                "embeds the built page in the binary and gives each file an ETag (http/embed.rs); the repository moved \
                 off GitHub, confirmed on the crates.io page",
            ),
            (
                "rustix",
                "the safe wrappers for descriptors, process groups, signals and the worker self-check (worker/runtime.rs, \
                 supervisor/launcher.rs), instead of variadic libc calls",
            ),
            (
                "rustls",
                "the TLS of the listener (tls.rs): the aws-lc-rs provider is passed explicitly and no process default is \
                 installed; the one stack the lock holds",
            ),
            ("rustls-pki-types", "certificate and key types read from PEM files for the listener (tls.rs)"),
            ("serde", "the configuration, the wire between the page and the server and the frames between server processes"),
            ("serde_json", "JSON of the configuration, the wire and the frames"),
            ("sha2", "SHA-256 of session tokens before they are stored, and of ACME key authorizations (auth/session.rs)"),
            ("subtle", "constant-time comparison of tokens and codes (auth/session.rs, auth/totp.rs)"),
            ("time", "formatting of timestamps in the audit log and the file names of its days (audit.rs, clock.rs)"),
            (
                "tokio",
                "the runtime of the supervisor, the accept loop and the workers; the core's feature set plus signals, files \
                 and child processes",
            ),
            (
                "tokio-rustls",
                "the TLS acceptor of the accept loop (tls.rs); its default features are off and aws-lc-rs is the \
                 one provider named",
            ),
            (
                "tokio-tungstenite",
                "dev dependency only: the WebSocket client of the tests, over a stream the test opens itself; axum brings \
                 its own version for the server",
            ),
            ("tokio-util", "the length-delimited codec of the frames between supervisor and worker (supervisor/socket.rs)"),
            (
                "totp-rs",
                "time-based one-time codes (auth/totp.rs); the QR feature is off because it pulls an image stack",
            ),
            ("tower", "the service traits and the oneshot helper that join the router and the accept loop (http/router.rs)"),
            (
                "webauthn-authenticator-rs",
                "dev dependency only: the software passkey that drives the registration and sign-in ceremonies in the \
                 tests (auth/passkey.rs); same project as webauthn-rs, softpasskey feature only",
            ),
            (
                "webauthn-rs",
                "passkey registration and sign-in with challenge state and counters (auth/passkey.rs); the pre-release line \
                 is the only one without OpenSSL (the stable 0.5 line needs it), pinned exactly",
            ),
            ("zeroize", "wipes passwords, keys and decrypted secrets from memory (auth/password.rs, worker/secretstore.rs)"),
        ],
    ),
    (
        "holzwave-spawn-helper",
        &[
            ("rustix", "the capability, uid and signal calls of the helper as safe wrappers (main.rs); nothing else is linked"),
            ("serde", "the request and answer frames on the helper's socket"),
            ("serde_json", "the request and answer frames on the helper's socket"),
        ],
    ),
    (
        "holzwave-engine-verify",
        &[
            (
                "minisign-verify",
                "verifies the upstream signature of the engine source release before it is unpacked; a signature check is \
                 not written by hand. No dependencies, pinned to an exact version, never part of a shipped build",
            ),
            ("sha2", "the pinned checksum of the same archives"),
        ],
    ),
    (
        "holzwave-perf-probe",
        &[(
            "libc",
            "the system's process calls (the process list, per-process CPU time, wake-ups and memory footprint, the mach \
             time base) for the measurement command; std has none of them. The version the lock already holds, pinned, \
             never part of a shipped build",
        )],
    ),
    (
        "holzwave-apple-ai",
        &[
            (
                "holzwave-core",
                "implements the Provider trait of the AI core; used without its engine feature so no Zig is needed",
            ),
            (
                "swift-rs",
                "builds the first-party Swift package and links the Swift runtime from build.rs; macOS targets only; \
                 the version the Tauri build tooling already locks",
            ),
        ],
    ),
    (
        "holzwave-local-network",
        &[(
            "swift-rs",
            "builds the first-party Swift package of the Local Network probe and links the Swift runtime from build.rs; \
             macOS targets only; the version the Tauri build tooling already locks",
        )],
    ),
    ("wsh", &[("holzwave-ipc", "the client of the local socket")]),
];

/// The only git repository the lock file may fetch from: the terminal engine, pinned by revision.
const ENGINE_REPOSITORY: &str = "https://github.com/Uzaaft/libghostty-rs";

/// The dev dependencies of the app package, each with the reason it is there, pinned to an exact version. The package
/// has no `dependencies` at all and `app/src` has no third-party code; `dist/vendor` carries the code editor bundle
/// (with a collected licence file) and PDF.js, both built from these packages.
const NPM_DEV_DEPENDENCIES: &[(&str, &str)] = &[
    ("@codemirror/commands", "editing commands of the code editor block"),
    ("@codemirror/lang-cpp", "syntax highlighting of C and C++ files in the editor"),
    ("@codemirror/lang-css", "syntax highlighting of CSS files in the editor"),
    ("@codemirror/lang-go", "syntax highlighting of Go files in the editor"),
    ("@codemirror/lang-html", "syntax highlighting of HTML files in the editor"),
    ("@codemirror/lang-java", "syntax highlighting of Java files in the editor"),
    ("@codemirror/lang-javascript", "syntax highlighting of JavaScript and TypeScript files in the editor"),
    ("@codemirror/lang-json", "syntax highlighting of JSON files in the editor"),
    ("@codemirror/lang-markdown", "syntax highlighting of Markdown files in the editor"),
    ("@codemirror/lang-python", "syntax highlighting of Python files in the editor"),
    ("@codemirror/lang-rust", "syntax highlighting of Rust files in the editor"),
    ("@codemirror/lang-sql", "syntax highlighting of SQL files in the editor"),
    ("@codemirror/lang-xml", "syntax highlighting of XML files in the editor"),
    ("@codemirror/lang-yaml", "syntax highlighting of YAML files in the editor"),
    ("@codemirror/language", "languages, highlighting, folding and bracket matching of the code editor block"),
    (
        "@codemirror/legacy-modes",
        "stream modes for languages without a Lezer grammar (shell, TOML, Swift, Ruby, Kotlin, Zig)",
    ),
    ("@codemirror/search", "search and selection matches of the code editor block"),
    ("@codemirror/state", "editor state of the code editor block"),
    ("@codemirror/view", "editor view of the code editor block"),
    ("@lezer/highlight", "highlight tags of the editor theme (vendor-src/editor.mjs)"),
    ("@tauri-apps/cli", "builds and bundles the app"),
    ("esbuild", "bundles the editor in scripts/vendor-editor.mjs, the one place the page uses a bundler"),
    ("pdfjs-dist", "PDF previews, copied to dist/vendor/pdfjs by scripts/copy-static.mjs"),
    ("playwright-core", "the browser tests"),
    ("typescript", "compiles the page"),
];

/// Crates that talk to a network or report somewhere. None of them may be in the dependency closure of the app
/// unless it is named in [`EXCEPTIONS`].
const DENIED_CRATES: [&str; 14] = [
    "reqwest",
    "hyper-util",
    "ureq",
    "isahc",
    "surf",
    "attohttpc",
    "curl",
    "sentry",
    "sentry-core",
    "posthog-rs",
    "opentelemetry",
    "tauri-plugin-updater",
    "tauri-plugin-http",
    "tauri-plugin-opener",
];

/// Name prefixes that are denied as well: any sentry or opentelemetry crate, and any Tauri plugin (the app uses none,
/// so a plugin in the closure is a decision, not an accident).
const DENIED_PREFIXES: [&str; 3] = ["sentry", "opentelemetry", "tauri-plugin-"];

/// A denied crate that is in the closure anyway: its name, the exact set of packages allowed to depend on it, and why.
type Exception = (&'static str, &'static [&'static str], &'static str);

/// Honest evidence, not a weakened list. `tauri` 3.0.0-alpha.6 lists `reqwest` as a plain dependency (`default-features
/// = false`, features `json` and `stream`: no TLS backend is selected, so it cannot even speak https). Its only use is
/// `protocol/tauri.rs`, the proxy to a dev server URL, which `manager/webview.rs` switches on with
/// `PROXY_DEV_SERVER = cfg!(all(dev, mobile))`: a desktop build never creates the client, and `tauri.conf.json`
/// sets no `devUrl` (checked by `page_policy_has_no_remote_origin`). `hyper-util` is below `reqwest` only.
///
/// `holzwave-core` is the second parent of `reqwest` since the AI chat: the HTTP client of the AI chat, built in
/// `core/src/ai/http.rs` (the one file `PERMITTED_HITS` lets name it). `hyper-rustls` is its rustls connector and the
/// second parent of `hyper-util`.
///
/// `ureq` is the WebDAV client of the sync and has exactly one parent, `holzwave-core`. A slice, so that a later plan
/// appends one entry without editing a length; every entry needs a reason and a crate that is still in the closure.
const EXCEPTIONS: &[Exception] = &[
    (
        "reqwest",
        &["holzwave-core", "holzwave-server", "tauri"],
        "three uses: tauri's dev-server proxy, which is not instantiated on desktop and has no devUrl; the HTTP client \
         of the AI chat in core/src/ai/http.rs, rustls with the aws-lc-rs provider and the platform verifier, no redirects; and \
         the OIDC exchange of the server, which is not in the closure of the desktop (see desktop_closure_problems)",
    ),
    (
        "hyper-util",
        &["axum", "holzwave-server", "hyper-rustls", "instant-acme", "reqwest"],
        "the HTTP client below reqwest and its rustls connector; the other parents are the server and its libraries, which \
         the desktop closure guard keeps out of the desktop",
    ),
    (
        "ureq",
        &["holzwave-core"],
        "WebDAV and Nextcloud transport of the sync (core/src/sync/webdav.rs): it connects only to the endpoint the user \
         entered, when the account is saved or a run is started, and in the background only while sync is set up \
         (SyncRuntime::background does nothing while sync is off); https is required except for a loopback address, \
         redirects are not followed and every answer is bounded. The client now also talks to the holzWave server the \
         person signed in to (core/src/sync/server.rs), only when sync is set up with that transport, with the same rules: \
         https, no redirects, bounded answers",
    ),
];

/// Hits of the network scan that are named and explained: `(file, token, reason)`, one entry per file and token, with
/// the file relative to the workspace root and written with `/`. Each entry must match a real hit, or the scan names it
/// as stale. The platform opener starts `open`, `xdg-open` or `explorer` through `std::process::Command` and holds no
/// URL literal, so it is not here.
const PERMITTED_HITS: &[(&str, &str, &str)] = &[
    (
        "core/src/sync/webdav.rs",
        "ureq",
        "the WebDAV transport of the sync, a named exception of the closure guard (see EXCEPTIONS)",
    ),
    (
        "core/src/remote/ws.rs",
        "std::net",
        "the address types and the resolver of the standard library, for the one WebSocket connection to the holzWave server \
         the person signed in to: the file resolves the host of that address, uses only loopback addresses for a plain \
         connection and listens on no port",
    ),
    (
        "core/src/remote/ws.rs",
        "TcpStream",
        "the one socket of the WebSocket client of the byte bridge: it connects to the holzWave server the person signed in \
         to, only when the person asks for a remote session after sign-in, over TLS with the platform verifier (a plain \
         connection only to a loopback address), with bounded connects, handshakes, reads, writes and messages",
    ),
    (
        "core/src/sync/server.rs",
        "ureq",
        "the transport of the sync to the holzWave server the person signed in to, a named exception of the closure guard \
         (see EXCEPTIONS): it connects only when sync is set up with that transport, over https (a plain connection only to a \
         loopback address), without redirects and with bounded answers",
    ),
    (
        "core/src/server_signin.rs",
        "ureq",
        "the client of the device sign-in to the holzWave server the person entered, a named exception of the closure guard \
         (see EXCEPTIONS): it connects only when the person starts a sign-in, asks who this device is or signs it out, over \
         https (a plain connection only to a loopback address), without redirects and cookies and with bounded answers; it \
         shares the agent of the sync transport",
    ),
    (
        "core/src/server_link.rs",
        "ureq",
        "the one function that reads the error of the two clients of a holzWave server (core/src/sync/server.rs and \
         core/src/server_signin.rs) and tells a refused certificate from a server that cannot be reached: it names the type of \
         the error and opens no connection and sends nothing",
    ),
    (
        "host/src/server.rs",
        "std::net",
        "the in-memory stand-in for a server in the test module of the host's link (compiled for tests only, never in a build of the app): it listens on a loopback port the test chose and speaks the routes of the server to the runtimes under test",
    ),
    (
        "host/src/server.rs",
        "TcpStream",
        "the in-memory stand-in for a server in the test module of the host's link (compiled for tests only, never in a build of the app): it listens on a loopback port the test chose and speaks the routes of the server to the runtimes under test",
    ),
    (
        "host/src/server.rs",
        "TcpListener",
        "the in-memory stand-in for a server in the test module of the host's link (compiled for tests only, never in a build of the app): it listens on a loopback port the test chose and speaks the routes of the server to the runtimes under test",
    ),
    (
        "host/src/server.rs",
        "http://",
        "the in-memory stand-in for a server in the test module of the host's link (compiled for tests only, never in a build of the app): it listens on a loopback port the test chose and speaks the routes of the server to the runtimes under test",
    ),
    (
        "host/src/server.rs",
        "https://",
        "the in-memory stand-in for a server in the test module of the host's link (compiled for tests only, never in a build of the app): it listens on a loopback port the test chose and speaks the routes of the server to the runtimes under test",
    ),
    (
        "core/src/ai/http.rs",
        "reqwest",
        "the one HTTP chokepoint of the AI client: it builds the client and opens no socket by itself (building a client \
         connects to nothing); no other first-party file may name the client crate",
    ),
    (
        "core/src/ai/http.rs",
        "std::net",
        "the address types of the standard library: the file classifies a resolved address, pins the checked addresses \
         and asks the system resolver for the addresses of a host name; it opens no socket and listens on none",
    ),
    (
        "core/src/reach.rs",
        "std::net",
        "the address types of the standard library: the file tells a local address from a public one and asks the system \
         resolver for the addresses of a host name before a connection of the SSH, sync or chat code; it opens no socket \
         and listens on none",
    ),
    (
        "core/src/integrate/args.rs",
        "std::net",
        "`IpAddr` only as the standard library's own address parser, to tell a node given as an IP literal from a host \
         name; the file opens no socket and resolves nothing",
    ),
    (
        "core/src/ai/profiles.rs",
        "https://",
        "the preset table holds the default addresses of the providers and gateways; the file connects to none of them, \
         the chokepoint does, and only for a request the user sent",
    ),
    (
        "core/src/ai/profiles.rs",
        "http://",
        "the preset table holds the default addresses of the local servers; the file connects to none of them, the \
         chokepoint does, and only for a request the user sent",
    ),
    (
        "core/src/widgets.rs",
        "https://",
        "the scheme check valid_url of a list item: it fetches nothing, the page passes the address to open_url \
         after a click",
    ),
    (
        "core/src/widgets.rs",
        "http://",
        "the scheme check valid_url of a list item: it fetches nothing, the page passes the address to open_url \
         after a click",
    ),
    (
        "app/src-tauri/src/files_protocol.rs",
        "http://",
        "Windows and Android spell the custom scheme holzfile as http://holzfile.localhost; the in-process handler answers \
         it and no socket is opened",
    ),
    (
        "app/src-tauri/src/android/selftest.rs",
        "https://",
        "the emulator self-test (compiled for debug builds of the Android app only) names three addresses for its TLS checks: a \
         public site and the loopback address behind which the emulator script forwards a throwaway test server of the \
         development machine; the file connects to none of them, the core's own two clients do, and only when a script launches that step",
    ),
    (
        "app/src/sync.ts",
        "https://",
        "the example address shown inside the endpoint field of the sync form, not a request",
    ),
    (
        "app/src/serverstate.ts",
        "https://",
        "the two sentences of the sign-in dialog that tell a person to type an address that starts with this scheme; the page only \
         displays them and checks the typed text with the URL parser before any command is called, and the request itself is made \
         by the host, never by the page",
    ),
    (
        "app/src/bridge.ts",
        "fetch(",
        "the one same-origin request function of the page (`http`): the path is checked against the page's own origin before \
         anything is sent (webhttp.ts), the request carries no credentials of another site and follows no redirect, and the \
         desktop build never calls it (it has no server)",
    ),
    (
        "app/src/bridge.ts",
        "WebSocket",
        "the one socket of the page, to `/ws` of the page's own host: the address is built from `location` only (socketUrl in \
         webtransport.ts, `wss` for an https page), the socket is opened at the first command or listener of a browser page \
         and the desktop build never opens it",
    ),
    (
        "app/src/links.ts",
        "http://",
        "the scheme put before a written authority so that `new URL` reads its host and gives the punycode form for the \
         question before a link opens; nothing is requested",
    ),
];

/// Remote origins the CSP may list: `(directive, source, reason)`. Everything else that names an origin fails
/// `page_policy_has_no_remote_origin`. The exact string is pinned by `app/src-tauri/tests/acl.rs`.
const REMOTE_ORIGIN_EXCEPTIONS: &[(&str, &str, &str)] = &[
    (
        "connect-src",
        "http://ipc.localhost",
        "the Tauri IPC bridge, which Windows and Android spell as the origin http://ipc.localhost",
    ),
    (
        "img-src",
        "http://holzfile.localhost",
        "Windows and Android spell the holzfile scheme this way (files_protocol.rs url_of); the app's own handler \
         answers it",
    ),
    (
        "media-src",
        "http://holzfile.localhost",
        "Windows and Android spell the holzfile scheme this way (files_protocol.rs url_of); the app's own handler \
         answers it",
    ),
];

/// Network APIs and clients that must not appear in non-test first-party Rust code.
const RUST_NETWORK_TOKENS: [&str; 10] = [
    "std::net",
    "TcpStream",
    "TcpListener",
    "UdpSocket",
    "reqwest",
    "hyper",
    "ureq",
    "curl",
    "http://",
    "https://",
];

/// Network APIs that must not appear in the page: `fetch(` and friends, and any absolute http(s) URL.
const PAGE_NETWORK_TOKENS: [&str; 7] =
    ["fetch(", "XMLHttpRequest", "WebSocket", "EventSource", "sendBeacon", "http://", "https://"];

/// Build and CI configurations that must not exist (local only, no push-triggered CI). GitHub Actions has one
/// exception, the manual workflow below.
const CI_PATHS: [&str; 5] = [
    ".circleci",
    ".gitlab-ci.yml",
    ".travis.yml",
    "azure-pipelines.yml",
    "Jenkinsfile",
];

// ---- reading ----------------------------------------------------------------------------------------------

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("core/ has a parent: the workspace root").to_path_buf()
}

fn read(relative: &str) -> String {
    let path = root().join(relative);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

/// Every file below `dir` (relative to the workspace root) with one of `extensions`, sorted.
fn files_below(dir: &str, extensions: &[&str]) -> Vec<PathBuf> {
    fn walk(dir: &Path, extensions: &[&str], out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, extensions, out);
            } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| extensions.contains(&e)) {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(&root().join(dir), extensions, &mut out);
    out.sort();
    out
}

/// `path` relative to the workspace root, written with `/` on every OS, so the keys of [`PERMITTED_HITS`] match on
/// Windows as well.
fn shown(path: &Path) -> String {
    match path.strip_prefix(root()) {
        Ok(relative) => {
            relative.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")
        }
        Err(_) => path.display().to_string().replace('\\', "/"),
    }
}

// ---- the workspace ----------------------------------------------------------------------------------------

/// The quoted strings of the `members` array of the `[workspace]` table of a root manifest, in order; empty if the
/// manifest has no such array. The array may span lines. A member written as a glob is refused: the policy test cannot
/// guard a crate it cannot name.
fn members_of(manifest: &str) -> Vec<String> {
    let mut in_workspace = false;
    let mut collecting = false;
    let mut text = String::new();
    for line in manifest.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if collecting {
            text.push(' ');
            text.push_str(line);
        } else if line.starts_with('[') {
            in_workspace = line == "[workspace]";
        } else if in_workspace {
            let Some(rest) = line.strip_prefix("members").map(str::trim_start).and_then(|r| r.strip_prefix('=')) else {
                continue;
            };
            collecting = true;
            text.push_str(rest);
        }
        if collecting && text.contains(']') {
            break;
        }
    }
    let members: Vec<String> =
        text.split('"').skip(1).step_by(2).map(str::to_owned).filter(|member| !member.is_empty()).collect();
    for member in &members {
        assert!(
            !member.contains('*'),
            "the workspace member {member:?} is a glob: list every crate by name, so that this test can guard it"
        );
    }
    members
}

/// The name under the `[package]` header of a crate manifest: the first `name = "..."` before the next header, never
/// the name of a dependency or of a library target.
fn package_name_of(manifest: &str) -> Option<String> {
    let mut in_package = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package {
            let Some(value) = line.strip_prefix("name").map(str::trim_start).and_then(|rest| rest.strip_prefix('=')) else {
                continue;
            };
            return value.trim().strip_prefix('"').and_then(|rest| rest.split('"').next()).map(str::to_owned);
        }
    }
    None
}

/// The package names of the workspace members, read from the root manifest and the manifest of each member.
fn workspace_member_names() -> BTreeSet<String> {
    let members = members_of(&read("Cargo.toml"));
    assert!(!members.is_empty(), "Cargo.toml lists no workspace members: is the reader broken?");
    members
        .iter()
        .map(|member| {
            let manifest = format!("{member}/Cargo.toml");
            package_name_of(&read(&manifest)).unwrap_or_else(|| panic!("{manifest} has no package name"))
        })
        .collect()
}

// ---- Cargo.lock -------------------------------------------------------------------------------------------

/// Package name to the names of the packages it lists as dependencies, merged over all versions of the name.
type Graph = BTreeMap<String, BTreeSet<String>>;

/// The `[[package]]` blocks of a lock file: names and `dependencies` lists. A dependency entry is `"name"`,
/// `"name version"` or `"name version (source)"`; only the name matters here.
fn parse_lock(text: &str) -> Graph {
    let mut graph = Graph::new();
    let mut current: Option<String> = None;
    let mut in_dependencies = false;
    for line in text.lines() {
        if line == "[[package]]" {
            current = None;
            in_dependencies = false;
        } else if in_dependencies {
            if line.trim() == "]" {
                in_dependencies = false;
            } else if let Some(owner) = &current {
                let entry = line.trim().trim_end_matches(',').trim_matches('"');
                if let Some(name) = entry.split_whitespace().next() {
                    graph.entry(owner.clone()).or_default().insert(name.to_owned());
                }
            }
        } else if let Some(rest) = line.strip_prefix("name = \"") {
            let name = rest.trim_end_matches('"').to_owned();
            graph.entry(name.clone()).or_default();
            current = Some(name);
        } else if line == "dependencies = [" {
            in_dependencies = true;
        }
    }
    graph
}

fn lock_graph() -> Graph {
    let graph = parse_lock(&read("Cargo.lock"));
    assert!(graph.len() > 100, "only {} packages parsed from Cargo.lock: is the parser broken?", graph.len());
    graph
}

/// `start` and everything reachable from it.
fn closure(graph: &Graph, start: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![start.to_owned()];
    while let Some(name) = todo.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(dependencies) = graph.get(&name) {
            todo.extend(dependencies.iter().cloned());
        }
    }
    seen
}

/// The packages of the lock file that list `name` as a dependency.
fn parents_of(graph: &Graph, name: &str) -> BTreeSet<String> {
    graph.iter().filter(|(_, deps)| deps.contains(name)).map(|(owner, _)| owner.clone()).collect()
}

/// TLS stacks that must not be in the lock, each with the reason: the AI client and the SSH and WebDAV clients share
/// one stack, rustls with the aws-lc-rs provider. Whole package names only (`openssl-probe`, which finds certificate paths,
/// is not `openssl`).
const FORBIDDEN_TLS_STACKS: &[(&str, &str)] = &[
    ("ring", "a second crypto provider, without the post-quantum key exchange that aws-lc-rs offers"),
    ("native-tls", "a second TLS backend that bypasses the pinned rustls configuration"),
    ("hyper-tls", "the native TLS connector of hyper, a second TLS backend"),
    ("tokio-native-tls", "the native TLS adapter of tokio, a second TLS backend"),
    ("openssl", "the system OpenSSL: absent on Windows and a supply-chain surface of its own"),
    ("openssl-sys", "the bindings to the system OpenSSL: absent on Windows and a supply-chain surface of its own"),
];

/// The one package that may name `ring` in the lock. Its feature `alloc` holds `ring?/alloc`, and Cargo writes the package of
/// such a conditional feature into the lock although nothing turns it on, so nothing builds it (`cargo tree --target all -i ring`
/// prints nothing). The provider itself reaches a build only through `rustls`, which then depends on `ring` in the lock too.
const RING_LEFTOVER: &str = "rustls-webpki";

/// What is wrong with the TLS stacks of a lock, one sentence each: every forbidden package that exists in `graph`,
/// naming the packages that depend on it (except `ring` with [`RING_LEFTOVER`] as its only parent), and a graph in which
/// `rustls` is absent or does not depend on `aws-lc-rs` (the one stack must be there, and it must be aws-lc-rs).
fn tls_stack_problems(graph: &Graph) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, why) in FORBIDDEN_TLS_STACKS {
        let parents = parents_of(graph, name);
        if graph.contains_key(*name) && !(*name == "ring" && parents == set(&[RING_LEFTOVER])) {
            problems.push(format!(
                "{name} is in the lock (parents: {parents:?}) and the lock must hold one TLS stack, rustls with aws-lc-rs: {why}"
            ));
        }
    }
    match graph.get("rustls") {
        None => problems.push("rustls is not in the lock: the one TLS stack is missing".to_owned()),
        Some(dependencies) if !dependencies.contains("aws-lc-rs") => {
            problems.push("rustls does not depend on aws-lc-rs: the one TLS stack must use the aws-lc-rs provider".to_owned());
        }
        Some(_) => {}
    }
    problems
}

#[test]
fn the_lock_has_one_tls_stack_rustls_with_aws_lc_rs() {
    let problems = tls_stack_problems(&lock_graph());
    assert!(problems.is_empty(), "the TLS stack of the lock changed:\n  {}", problems.join("\n  "));
}

/// The line of `.cargo/config.toml` that makes the build script of `aws-lc-sys` compile the library of the crate. Without it
/// the script links an installed AWS-LC when it finds one; `force` keeps the environment from changing it.
const NO_SYSTEM_AWS_LC: &str = r#"AWS_LC_SYS_USE_SYSTEM = { value = "0", force = true }"#;

/// Whether the `[env]` table of a Cargo configuration holds [`NO_SYSTEM_AWS_LC`].
fn builds_aws_lc_from_the_lock(config: &str) -> bool {
    config
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[env]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .any(|line| line == NO_SYSTEM_AWS_LC)
}

#[test]
fn no_build_links_an_installed_aws_lc() {
    let config = read(".cargo/config.toml");
    assert!(builds_aws_lc_from_the_lock(&config), "the [env] table of .cargo/config.toml must hold: {NO_SYSTEM_AWS_LC}");

    for bad in [
        config.replace(NO_SYSTEM_AWS_LC, ""),
        config.replace(NO_SYSTEM_AWS_LC, r#"AWS_LC_SYS_USE_SYSTEM = "0""#),
        config.replace(NO_SYSTEM_AWS_LC, &format!("# {NO_SYSTEM_AWS_LC}")),
        config.replace("[env]", "[other]"),
    ] {
        assert!(!builds_aws_lc_from_the_lock(&bad), "accepted:\n{bad}");
    }
}

fn is_denied(name: &str) -> bool {
    DENIED_CRATES.contains(&name) || DENIED_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

/// The repositories (without revision) of all `git+` sources of a lock file.
fn git_repositories(lock: &str) -> BTreeSet<String> {
    lock.lines()
        .filter_map(|line| line.strip_prefix("source = \"git+"))
        .map(|rest| rest.split(['?', '#', '"']).next().unwrap_or_default().to_owned())
        .collect()
}

// ---- source scanning --------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Syntax {
    Rust,
    Script,
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

/// `source` with every comment replaced by spaces (newlines are kept, so line numbers stay) and string literals left
/// as they are. Rust: nested block comments, raw strings, char literals against lifetimes. Script (TypeScript, HTML,
/// CSS): block comments do not nest, `'` and `"` strings end at a line break, template strings may span lines.
fn without_comments(source: &str, syntax: Syntax) -> String {
    let chars: Vec<char> = source.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < len {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < len && chars[i] != '\n' {
                out.push(' ');
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0usize;
            while i < len {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') && (syntax == Syntax::Rust || depth == 0) {
                    depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth = depth.saturating_sub(1);
                    out.push_str("  ");
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    out.push(if chars[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
            }
        } else if syntax == Syntax::Rust && c == 'r' && (i == 0 || !is_word(chars[i - 1])) && raw_string_end(&chars, i).is_some()
        {
            let end = raw_string_end(&chars, i).unwrap_or(len);
            out.extend(&chars[i..end]);
            i = end;
        } else if syntax == Syntax::Rust && c == '\'' {
            // `'\n'`, `'"'` and `'\u{1F600}'` are char literals, `'a` is a lifetime or a label.
            let literal_end = if next == Some('\\') {
                (i + 3..(i + 14).min(len)).find(|&j| chars[j] == '\'').map(|j| j + 1)
            } else if chars.get(i + 2) == Some(&'\'') {
                Some(i + 3)
            } else {
                None
            };
            let end = literal_end.unwrap_or(i + 1);
            out.extend(&chars[i..end]);
            i = end;
        } else if c == '"' || (syntax == Syntax::Script && (c == '\'' || c == '`')) {
            out.push(c);
            i += 1;
            while i < len {
                let d = chars[i];
                out.push(d);
                i += 1;
                if d == '\\' && i < len {
                    out.push(chars[i]);
                    i += 1;
                } else if d == c || (d == '\n' && syntax == Syntax::Script && c != '`') {
                    break;
                }
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// The index just past a raw string literal (`r"..."`, `r#"..."#`) that starts at `start`, or `None` if none does.
fn raw_string_end(chars: &[char], start: usize) -> Option<usize> {
    let mut j = start + 1;
    let mut hashes = 0;
    while chars.get(j) == Some(&'#') {
        hashes += 1;
        j += 1;
    }
    if chars.get(j) != Some(&'"') {
        return None;
    }
    j += 1;
    while j < chars.len() {
        if chars[j] == '"' && (0..hashes).all(|k| chars.get(j + 1 + k) == Some(&'#')) {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(chars.len())
}

/// The part of a Rust file before its test module: everything that ships.
fn production_part(source: &str) -> &str {
    source.split("\n#[cfg(test)]\nmod ").next().unwrap_or(source)
}

/// Whether `line` holds `token` with a word boundary on every side where the token itself ends in a word character
/// (`hyper` must not match `hyperlink`, `curl` not `curly`; `https://` is followed by anything).
fn contains_token(line: &str, token: &str) -> bool {
    let first_is_word = token.chars().next().is_some_and(is_word);
    let last_is_word = token.chars().next_back().is_some_and(is_word);
    let mut from = 0;
    while let Some(found) = line[from..].find(token) {
        let start = from + found;
        let end = start + token.len();
        let before_ok = !first_is_word || line[..start].chars().next_back().is_none_or(|c| !is_word(c));
        let after_ok = !last_is_word || line[end..].chars().next().is_none_or(|c| !is_word(c));
        if before_ok && after_ok {
            return true;
        }
        from = start + token.len().max(1);
    }
    false
}

/// `(line, token)` for every token found in the code lines of `code` (comments already removed).
fn token_hits(code: &str, tokens: &[&'static str]) -> Vec<(usize, &'static str)> {
    let mut hits = Vec::new();
    for (index, line) in code.lines().enumerate() {
        for token in tokens {
            if contains_token(line, token) {
                hits.push((index + 1, *token));
            }
        }
    }
    hits
}

/// The network hits of one Rust source text: comments and the test module are not code that ships.
fn rust_network_hits(source: &str) -> Vec<(usize, &'static str)> {
    token_hits(&without_comments(production_part(source), Syntax::Rust), &RUST_NETWORK_TOKENS)
}

/// The hits of one page file. TypeScript loses its comments; HTML and CSS are scanned as they are, because an unquoted
/// `url(https://...)` or `href=https://...` holds `//` that is not a comment there, and a hit in a comment of those
/// files is only a reason to reword it.
fn page_network_hits(source: &str, is_script: bool) -> Vec<(usize, &'static str)> {
    let code = if is_script { without_comments(source, Syntax::Script) } else { source.to_owned() };
    token_hits(&code, &PAGE_NETWORK_TOKENS)
}

/// What is wrong with the hits of a scan against `permitted`, one sentence each: a hit that no entry permits
/// (`file:line: token`), an entry without a reason, and an entry that matched no hit at all (stale: the code it excused
/// is gone or changed, so the entry must go too). `hits` are `(file, line, token)` as found.
fn permitted_hit_problems(hits: &[(String, usize, &str)], permitted: &[(&str, &str, &str)]) -> Vec<String> {
    let mut problems = Vec::new();
    for (file, line, token) in hits {
        if !permitted.iter().any(|(f, t, _)| f == file && t == token) {
            problems.push(format!("{file}:{line}: {token}"));
        }
    }
    for (file, token, reason) in permitted {
        if reason.trim().is_empty() {
            problems.push(format!("the permitted hit {token} in {file} has no reason: say why it is not a network call"));
        }
        if !hits.iter().any(|(f, _, t)| f == file && t == token) {
            problems.push(format!(
                "the permitted hit {token} in {file} matches nothing: it is stale, remove it from PERMITTED_HITS"
            ));
        }
    }
    problems
}

/// Whether `file` is an out-of-line test module: it is named `tests.rs`, and the module that owns it (`mod.rs` of the
/// same directory, or the `.rs` file named like the directory next to it) declares it with the line `#[cfg(test)]`
/// directly followed by the line `mod tests;`. A file is never skipped by its name alone.
fn is_declared_test_module(file: &Path) -> bool {
    if file.file_name().and_then(|n| n.to_str()) != Some("tests.rs") {
        return false;
    }
    let Some(dir) = file.parent() else { return false };
    let mut owners = vec![dir.join("mod.rs")];
    if let (Some(grandparent), Some(name)) = (dir.parent(), dir.file_name()) {
        owners.push(grandparent.join(name).with_extension("rs"));
    }
    owners.iter().filter_map(|owner| fs::read_to_string(owner).ok()).any(|text| {
        let text = text.replace("\r\n", "\n");
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        lines.windows(2).any(|pair| pair[0] == "#[cfg(test)]" && pair[1] == "mod tests;")
    })
}

/// The Rust files that ship: the `.rs` files below `src` and the `build.rs` of every workspace member, minus the
/// declared out-of-line test modules.
fn first_party_rust_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for member in members_of(&read("Cargo.toml")) {
        files.extend(files_below(&format!("{member}/src"), &["rs"]));
        let build = root().join(&member).join("build.rs");
        if build.is_file() {
            files.push(build);
        }
    }
    files.retain(|file| !is_declared_test_module(file));
    files.sort();
    files.dedup();
    files
}

/// The workspace crates whose source is the network product: `(directory, reason)`. The network scan of the first-party
/// Rust skips the `src` directory of exactly these crates, because listeners and clients are the point of them. Every
/// other member, the application logic crate `host` included, stays scanned. The closure guard
/// ([`desktop_closure_problems`]) is what keeps these crates and their libraries out of the desktop.
const NETWORK_PRODUCT_CRATES: &[(&str, &str)] = &[
    (
        "server",
        "the server of the browser build: its listeners, its TLS and its HTTP clients (sign-in, certificate requests) are \
         the product; the desktop closure guard keeps the crate and its libraries out of the desktop app",
    ),
    (
        "spawn-helper",
        "the privileged helper of the server: it listens on a Unix socket for the server only; the desktop closure guard \
         keeps the crate out of the desktop app",
    ),
];

/// What is wrong with a list of network product crates, one sentence each: an entry without a reason, an entry whose
/// directory is not a workspace member, and an entry whose `src` directory holds no Rust file (so it exempts nothing).
/// `member_dirs` are the member directories of the root manifest, `rust_files` the first-party Rust files as
/// [`shown`] writes them.
fn network_product_crate_problems(
    entries: &[(&str, &str)],
    member_dirs: &[String],
    rust_files: &[String],
) -> Vec<String> {
    let mut problems = Vec::new();
    for (directory, reason) in entries {
        if reason.trim().is_empty() {
            problems.push(format!("the network product crate {directory} has no reason: say why its source may use sockets"));
        }
        if !member_dirs.iter().any(|member| member == directory) {
            problems.push(format!(
                "the network product crate {directory} is no workspace member: remove it from NETWORK_PRODUCT_CRATES"
            ));
        }
        let prefix = format!("{directory}/src/");
        if !rust_files.iter().any(|file| file.starts_with(&prefix)) {
            problems.push(format!(
                "the network product crate {directory} has no Rust file below {prefix}: the entry exempts nothing, remove it"
            ));
        }
    }
    problems
}

/// Whether the network scan skips `file` (as [`shown`] writes it): it lies below the `src` directory of an entry.
fn is_network_product_source(file: &str, entries: &[(&str, &str)]) -> bool {
    entries.iter().any(|(directory, _)| file.starts_with(&format!("{directory}/src/")))
}

/// The Rust files the network scan reads: [`first_party_rust_files`] minus the `src` directories of the network product
/// crates. Every other guard keeps the full list.
fn network_scanned_rust_files() -> Vec<PathBuf> {
    let mut files = first_party_rust_files();
    files.retain(|file| !is_network_product_source(&shown(file), NETWORK_PRODUCT_CRATES));
    files
}

/// The crates that must never be in the dependency closure of the desktop app, the core, the socket protocol, the
/// command line client or the application logic: the server and the helper, and the libraries only they use.
const SERVER_ONLY_CRATES: &[&str] = &[
    "holzwave-server",
    "holzwave-spawn-helper",
    "axum",
    "webauthn-rs",
    "webauthn-rs-core",
    "webauthn-rs-proto",
    "webauthn-attestation-ca",
    "webauthn-authenticator-rs",
    "openidconnect",
    "totp-rs",
    "instant-acme",
    "rust-embed",
    "yawc",
];

/// The packages whose closure must stay free of [`SERVER_ONLY_CRATES`].
const DESKTOP_ROOTS: &[&str] = &["holzwave-app", "holzwave-core", "holzwave-ipc", "wsh", "holzwave-host"];

/// What is wrong with the closures of `roots` against `forbidden`, one sentence each: a forbidden package in the closure
/// of a root (naming both), and a root that is not in the graph (the guard would check nothing).
fn desktop_closure_problems(graph: &Graph, roots: &[&str], forbidden: &[&str]) -> Vec<String> {
    let mut problems = Vec::new();
    for root in roots {
        if !graph.contains_key(*root) {
            problems.push(format!("{root} is not in the lock: the desktop closure guard has nothing to walk"));
            continue;
        }
        let reached = closure(graph, root);
        for name in forbidden.iter().filter(|name| reached.contains(**name)) {
            problems.push(format!(
                "{name} is in the dependency closure of {root}: the server and its libraries must stay out of the desktop"
            ));
        }
    }
    problems
}

// ---- dependencies -----------------------------------------------------------------------------------------

/// What is wrong with the direct dependencies of the workspace crates, one sentence each: a member with no entry in
/// `allowlist`, an entry for a crate that is no member, a dependency the lock file has and the entry lacks, one the
/// entry has and the lock file lacks, and a dependency listed without a reason.
fn allowlist_problems(
    graph: &Graph,
    members: &BTreeSet<String>,
    allowlist: &[(&str, &[(&str, &str)])],
) -> Vec<String> {
    let mut problems = Vec::new();
    let listed: BTreeSet<String> = allowlist.iter().map(|(name, _)| (*name).to_owned()).collect();
    for member in members.difference(&listed) {
        problems.push(format!(
            "the workspace crate {member} has no entry in WORKSPACE_ALLOWLIST: list its direct dependencies, each \
             with a reason"
        ));
    }
    for extra in listed.difference(members) {
        problems.push(format!("WORKSPACE_ALLOWLIST names {extra}, which is no workspace crate: remove the entry"));
    }
    for (crate_name, allowed) in allowlist {
        let Some(actual) = graph.get(*crate_name) else {
            problems.push(format!("{crate_name} is not in Cargo.lock"));
            continue;
        };
        let names: BTreeSet<String> = allowed.iter().map(|(name, _)| (*name).to_owned()).collect();
        for added in actual.difference(&names) {
            problems.push(format!(
                "{crate_name} gained the direct dependency {added}: the project keeps as few dependencies as possible; if \
                 it is wanted, name it in WORKSPACE_ALLOWLIST of this test with the reason in the plan"
            ));
        }
        for gone in names.difference(actual) {
            problems.push(format!("{crate_name} no longer depends on {gone}: remove it from WORKSPACE_ALLOWLIST"));
        }
        for (dependency, reason) in *allowed {
            if reason.trim().is_empty() {
                problems.push(format!(
                    "{crate_name} lists the dependency {dependency} without a reason: say why it is needed"
                ));
            }
        }
    }
    problems
}

#[test]
fn workspace_crates_keep_their_dependency_allowlist() {
    let problems = allowlist_problems(&lock_graph(), &workspace_member_names(), WORKSPACE_ALLOWLIST);
    assert!(problems.is_empty(), "the dependency allowlist is out of step:\n  {}", problems.join("\n  "));
}

#[test]
fn the_lock_file_fetches_from_crates_io_and_one_pinned_engine_repository_only() {
    let lock = read("Cargo.lock");
    assert_eq!(git_repositories(&lock), set(&[ENGINE_REPOSITORY]), "a git dependency other than the engine appeared");
    for line in lock.lines().filter(|l| l.starts_with("source = ")) {
        let ok = line.starts_with("source = \"registry+https://github.com/rust-lang/crates.io-index\"")
            || line.starts_with(&format!("source = \"git+{ENGINE_REPOSITORY}?rev="));
        assert!(ok, "an unexpected package source: {line}");
    }
}

/// What is wrong with the denied crates in the closure of `start`, one sentence each: a denied crate with no exception,
/// one whose parents differ from the set its exception names, an exception without a reason, and an exception for a
/// crate that is not in the closure any more.
fn closure_problems(graph: &Graph, start: &str, exceptions: &[Exception]) -> Vec<String> {
    let reached = closure(graph, start);
    let mut problems = Vec::new();
    for name in reached.iter().filter(|name| is_denied(name)) {
        let parents = parents_of(graph, name);
        match exceptions.iter().find(|(exception, _, _)| exception == name) {
            None => problems.push(format!(
                "{name} is in the dependency closure of {start} and denied (parents: {parents:?}): the privacy promise says \
                 nothing phones home; remove it, or record a commented exception in EXCEPTIONS with its exact parents"
            )),
            Some((_, allowed, reason)) if parents != set(allowed) => problems.push(format!(
                "{name} ({reason}) has the parents {parents:?}, the exception allows exactly {allowed:?}"
            )),
            Some(_) => {}
        }
    }
    for (name, _, reason) in exceptions {
        if reason.trim().is_empty() {
            problems.push(format!("the exception for {name} has no reason: say why the crate is allowed"));
        }
        if !reached.contains(*name) {
            problems.push(format!(
                "the exception for {name} matches nothing: it is not in the dependency closure of {start} any more, \
                 remove the exception from EXCEPTIONS"
            ));
        }
    }
    problems
}

#[test]
fn app_closure_contains_no_telemetry_or_network_client_crates() {
    let graph = lock_graph();
    let closure = closure(&graph, "holzwave-app");
    assert!(closure.contains("tauri") && closure.contains("holzwave-core"), "the walk did not reach the dependencies");
    let problems = closure_problems(&graph, "holzwave-app", EXCEPTIONS);
    assert!(problems.is_empty(), "the telemetry and network guard failed:\n  {}", problems.join("\n  "));
}

#[test]
fn reqwest_parents_are_the_documented_set() {
    // tauri links reqwest for its dev-server proxy, holzwave-core for the HTTP client of the AI chat and holzwave-server
    // for the OIDC exchange (see EXCEPTIONS). The set of crates that depend on it must stay exactly these three: a
    // fourth parent means another crate brought an HTTP client in.
    let graph = lock_graph();
    let parents = parents_of(&graph, "reqwest");
    if !graph.contains_key("reqwest") {
        assert!(parents.is_empty(), "reqwest is absent from the lock but listed as a dependency of {parents:?}");
        return;
    }
    assert_eq!(parents, set(&["holzwave-core", "holzwave-server", "tauri"]), "the parents of reqwest changed");
    // hyper-util is the HTTP client below reqwest and its rustls connector: nothing else may reach it.
    assert_eq!(
        parents_of(&graph, "hyper-util"),
        set(&["axum", "holzwave-server", "hyper-rustls", "instant-acme", "reqwest"]),
        "hyper-util has a parent besides the connector, reqwest, axum, instant-acme and the server"
    );
    // hyper-rustls is the connector of reqwest and of the ACME client: nothing else may use it.
    assert_eq!(
        parents_of(&graph, "hyper-rustls"),
        set(&["instant-acme", "reqwest"]),
        "hyper-rustls has a parent besides reqwest and instant-acme"
    );
}

/// Whether `version` is an exact pin: it starts with an ASCII digit, holds only ASCII letters, digits, `.`, `-` and
/// `+`, and the part before any `-` or `+` is dot-separated numbers. A range (`^1.2.3`, `>=1`, `1.x`, `*`), a tag
/// (`latest`) or an address is not.
fn is_exact_version(version: &str) -> bool {
    let core = version.split(['-', '+']).next().unwrap_or_default();
    version.starts_with(|c: char| c.is_ascii_digit())
        && version.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        && core.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// What is wrong with the `devDependencies` of a package.json against `expected`, one sentence each: a package that is
/// not expected, one that is missing, one expected without a reason, and a version that is not an exact pin.
fn npm_dev_problems(package: &serde_json::Value, expected: &[(&str, &str)]) -> Vec<String> {
    let Some(dev) = package.get("devDependencies").and_then(|d| d.as_object()) else {
        return vec!["package.json has no devDependencies object".to_owned()];
    };
    let mut problems = Vec::new();
    let names: BTreeSet<&str> = expected.iter().map(|(name, _)| *name).collect();
    for added in dev.keys().filter(|name| !names.contains(name.as_str())) {
        problems.push(format!(
            "the dev dependency {added} is not in NPM_DEV_DEPENDENCIES: the project keeps as few dependencies as possible; \
             if it is wanted, name it there with a reason"
        ));
    }
    for (name, reason) in expected {
        match dev.get(*name) {
            None => problems.push(format!("{name} is no longer a dev dependency: remove it from NPM_DEV_DEPENDENCIES")),
            Some(version) => match version.as_str() {
                Some(version) if is_exact_version(version) => {}
                other => problems.push(format!("{name} is not pinned to an exact version: {other:?}")),
            },
        }
        if reason.trim().is_empty() {
            problems.push(format!("the dev dependency {name} has no reason in NPM_DEV_DEPENDENCIES"));
        }
    }
    problems
}

#[test]
fn npm_package_has_only_the_expected_dev_dependencies() {
    let package: serde_json::Value = serde_json::from_str(&read("app/package.json")).expect("package.json is JSON");
    let problems = npm_dev_problems(&package, NPM_DEV_DEPENDENCIES);
    assert!(problems.is_empty(), "the dev dependencies of the app package changed:\n  {}", problems.join("\n  "));

    // No runtime dependency of any kind: `app/src` has no third-party code. The editor bundle and PDF.js in
    // `dist/vendor` are built from the dev dependencies above.
    for key in ["dependencies", "optionalDependencies", "peerDependencies", "bundledDependencies", "bundleDependencies"] {
        let empty = match package.get(key) {
            None => true,
            Some(value) => {
                value.as_object().is_some_and(|o| o.is_empty()) || value.as_array().is_some_and(|a| a.is_empty())
            }
        };
        assert!(empty, "package.json has {key}: {:?}", package.get(key));
    }

    // Install hooks run code of whoever published a dependency; there are none to run.
    let scripts = package.get("scripts").and_then(|s| s.as_object()).expect("package.json has scripts");
    for hook in ["preinstall", "install", "postinstall", "prepare", "prepublish", "prepublishOnly"] {
        assert!(!scripts.contains_key(hook), "package.json has the install hook {hook}");
    }
}

// ---- the page policy and CI -------------------------------------------------------------------------------

/// What is wrong with a content security policy, one sentence each: a `default-src` that is not `'self'` alone, a
/// remote origin that no entry of `exceptions` allows in that directive, a forbidden source, an exception the policy
/// no longer lists, and an exception without a reason. `exceptions` are `(directive, source, reason)`.
fn csp_origin_problems(csp: &str, exceptions: &[(&str, &str, &str)]) -> Vec<String> {
    let directives: BTreeMap<&str, Vec<&str>> = csp
        .split(';')
        .filter_map(|directive| {
            let mut parts = directive.split_whitespace();
            Some((parts.next()?, parts.collect()))
        })
        .collect();
    let mut problems = Vec::new();
    if directives.get("default-src") != Some(&vec!["'self'"]) {
        problems.push("default-src must be 'self' alone".to_owned());
    }
    for (directive, sources) in &directives {
        for source in sources {
            let remote = source.contains("://") || source.starts_with("http:") || source.starts_with("https:");
            if remote && !exceptions.iter().any(|(d, s, _)| d == directive && s == source) {
                problems.push(format!("{directive} lists the remote origin {source}"));
            }
            for scheme in ["ws:", "wss:", "*", "data:", "blob:", "'unsafe-inline'", "'unsafe-eval'"] {
                if *source == scheme {
                    problems.push(format!("{directive} lists {scheme}"));
                }
            }
        }
    }
    for (directive, source, reason) in exceptions {
        if !directives.get(directive).is_some_and(|sources| sources.contains(source)) {
            problems.push(format!(
                "the exception for {source} in {directive} matches nothing: the policy no longer lists it, remove it \
                 from REMOTE_ORIGIN_EXCEPTIONS"
            ));
        }
        if reason.trim().is_empty() {
            problems.push(format!("the exception for {source} in {directive} has no reason"));
        }
    }
    problems
}

#[test]
fn page_policy_has_no_remote_origin() {
    let conf: serde_json::Value = serde_json::from_str(&read("app/src-tauri/tauri.conf.json")).expect("conf is JSON");
    let csp = conf["app"]["security"]["csp"].as_str().expect("tauri.conf.json sets a CSP");

    // The IPC host of the Tauri bridge (to connect to) and the holzfile host (images and media) are the only origins
    // that may appear, each in its own directive.
    let problems = csp_origin_problems(csp, REMOTE_ORIGIN_EXCEPTIONS);
    assert!(problems.is_empty(), "the page policy is out of step:\n  {}", problems.join("\n  "));

    // The dev-server proxy (and with it the HTTP client of tauri) is only used with a devUrl; there is none, and no
    // window loads a remote page and no updater is configured.
    assert!(conf["build"].get("devUrl").is_none(), "tauri.conf.json sets build.devUrl");
    for window in conf["app"]["windows"].as_array().expect("conf lists windows") {
        let url = window.get("url").and_then(|u| u.as_str()).unwrap_or("index.html");
        assert!(!url.contains("://"), "a window loads the remote page {url}");
    }
    let lowered = read("app/src-tauri/tauri.conf.json").to_lowercase();
    assert!(!lowered.contains("updater"), "tauri.conf.json mentions an updater");
    assert!(!lowered.contains("endpoints"), "tauri.conf.json lists update endpoints");
}

#[test]
fn no_ci_workflows_exist() {
    for relative in CI_PATHS {
        assert!(!root().join(relative).exists(), "{relative} exists: the only CI is the GitHub workflows named below");
    }
}

/// The workflows that may exist, each with the one trigger it may have. The Linux packages are built on a native amd64
/// runner, started by hand. The release builds every package on GitHub-hosted runners, also started by hand, and only
/// ever makes a draft. The checks run on a pull request and never on a push, a schedule or the fork-trusting
/// `pull_request_target`. The Windows check of the terminal engine is started by hand.
const WORKFLOWS: [(&str, &str); 4] = [
    ("checks.yml", "pull_request:"),
    ("linux-packages.yml", "workflow_dispatch:"),
    ("release.yml", "workflow_dispatch:"),
    ("windows-engine.yml", "workflow_dispatch:"),
];

fn workflow_triggers(source: &str) -> Vec<String> {
    let on = source.split("\non:\n").nth(1).expect("the workflow has an `on:` block");
    let on_block: Vec<&str> = on.lines().take_while(|line| line.starts_with(' ') || line.is_empty()).collect();
    on_block.iter().filter(|line| line.starts_with("  ") && !line.starts_with("   ")).map(|l| l.trim().to_owned()).collect()
}

#[test]
fn only_the_named_workflows_exist_and_start_the_way_they_may() {
    let dir = root().join(".github/workflows");
    if !dir.exists() {
        return;
    }
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read .github/workflows: {e}"))
        .map(|entry| entry.expect("a directory entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let allowed: Vec<&str> = WORKFLOWS.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, allowed, "the only workflows allowed are {allowed:?}");

    for (name, trigger) in WORKFLOWS {
        let source = fs::read_to_string(dir.join(name)).expect("the workflow is readable");
        assert_eq!(workflow_triggers(&source), [trigger], "{name} may start only on {trigger}, never on a push or a schedule");
        assert!(!source.contains("pull_request_target"), "{name} uses pull_request_target, which runs with the base's rights");
        assert!(source.contains("\npermissions:\n  contents: read\n"), "{name} must set the token to contents: read");
        assert!(!source.contains("secrets."), "{name} uses a secret");
        // Every action is pinned to a full commit id, so a moved tag cannot change what runs.
        for line in source.lines().filter(|l| l.trim_start().trim_start_matches("- ").starts_with("uses:")) {
            let reference = line.split('@').nth(1).unwrap_or("");
            let id: String = reference.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
            assert!(id.len() == 40, "{name}: an action is not pinned to a commit id: {}", line.trim());
        }
    }
}

/// The text of one job of a workflow: from its `  <name>:` line to the next job.
fn workflow_job<'a>(source: &'a str, name: &str) -> &'a str {
    let head = format!("\n  {name}:\n");
    let start = source.find(&head).unwrap_or_else(|| panic!("the workflow has no job {name}")) + 1;
    let rest = &source[start..];
    let mut end = rest.len();
    let mut offset = 0;
    for (index, line) in rest.split_inclusive('\n').enumerate() {
        let is_job = line.starts_with("  ") && !line.starts_with("   ") && line.trim_end().ends_with(':') && !line.trim().starts_with('#');
        if index > 0 && is_job {
            end = offset;
            break;
        }
        offset += line.len();
    }
    &rest[..end]
}

#[test]
fn the_release_workflow_holds_each_elevated_permission_in_one_job_and_never_publishes() {
    let source = read(".github/workflows/release.yml");

    // Each elevated permission is written once, and sits in the one job that needs it (which runs no code of the build).
    let holders: [(&str, &str); 4] = [
        ("id-token: write", "attest"),
        ("attestations: write", "attest"),
        ("contents: write", "release"),
        ("packages: write", "image-push"),
    ];
    for (permission, job) in holders {
        assert_eq!(source.matches(permission).count(), 1, "release.yml must write `{permission}` exactly once");
        assert!(workflow_job(&source, job).contains(permission), "`{permission}` belongs to the job {job}");
    }
    for job in ["attest", "release", "image-push"] {
        assert!(!workflow_job(&source, job).contains("actions/setup-node"), "the job {job} runs no build");
    }
    for job in ["attest", "image-push"] {
        assert!(
            !workflow_job(&source, job).contains("actions/checkout"),
            "the job {job} checks out no code: it only handles files and images that earlier jobs built"
        );
    }
    // The image is pushed by version tag after the packages passed, and never as a floating tag.
    let push = workflow_job(&source, "image-push");
    assert!(push.contains("needs: [preflight, image, notices, macos]"), "the image is pushed only after every build and check");
    assert!(push.contains("docker push \"$IMAGE:$VERSION-$arch\""), "the image of each architecture is pushed by version tag");
    assert!(push.contains("--password-stdin"), "the registry token goes in through standard input");
    assert_eq!(source.matches("docker push").count(), 1, "one command pushes an image");

    // Nothing in it starts on its own, publishes, signs with a stored key or names a floating image.
    for forbidden in
        ["schedule:", "workflow_run", "pull_request", "\n  push:", "gh release edit", "draft=false", "secrets.", ":latest", "--clobber"]
    {
        assert!(!source.contains(forbidden), "release.yml contains `{forbidden}`");
    }
    assert!(workflow_job(&source, "release").contains("gh release create"), "the release job creates the release");
    assert!(workflow_job(&source, "release").contains("--draft"), "the release job makes a draft and nothing else");
    assert_eq!(source.matches("gh release create").count(), 1, "one command creates a release");

    // Only actions that GitHub owns.
    for line in source.lines().filter(|l| l.trim_start().trim_start_matches("- ").starts_with("uses:")) {
        let reference = line.split("uses:").nth(1).unwrap_or("").trim();
        assert!(reference.starts_with("actions/"), "release.yml uses an action that GitHub does not own: {}", line.trim());
    }

    // The scripts the workflow stands on are the ones it names.
    for script in [
        "release-preflight.sh",
        "release-notes.sh",
        "release-macos.sh",
        "release-windows.ps1",
        "check-package-notices.sh",
        "install-zig.sh",
    ] {
        assert!(source.contains(script), "release.yml does not call scripts/{script}");
        assert!(root().join("scripts").join(script).exists(), "scripts/{script} is missing");
    }
    assert!(!source.contains("--publish"), "release.yml must not make the macOS script publish");
    assert!(!source.contains("-Upload"), "release.yml must not make the Windows script upload");
}

// ---- first-party sources ----------------------------------------------------------------------------------

#[test]
fn first_party_sources_use_no_network_apis() {
    let rust_files = network_scanned_rust_files();
    assert!(rust_files.len() >= 15, "only {} Rust files found: is the walk broken?", rust_files.len());

    let mut page_files = files_below("app/src", &["ts", "html", "css"]);
    assert!(page_files.len() >= 20, "only {} page files found: is the walk broken?", page_files.len());
    page_files.sort();

    let mut hits: Vec<(String, usize, &str)> = Vec::new();
    for file in &rust_files {
        let relative = shown(file);
        let source = fs::read_to_string(file).unwrap_or_else(|e| panic!("cannot read {relative}: {e}"));
        hits.extend(rust_network_hits(&source).into_iter().map(|(line, token)| (relative.clone(), line, token)));
    }
    let mut relative_url_problems = Vec::new();
    for file in &page_files {
        let relative = shown(file);
        let source = fs::read_to_string(file).unwrap_or_else(|e| panic!("cannot read {relative}: {e}"));
        let page_hits = page_network_hits(&source, relative.ends_with(".ts"));
        hits.extend(page_hits.into_iter().map(|(line, token)| (relative.clone(), line, token)));
        if relative.ends_with(".html") {
            for attribute in ["src", "href", "action"] {
                if source.contains(&format!("{attribute}=\"//")) {
                    relative_url_problems.push(format!("{relative}: a protocol-relative {attribute} URL"));
                }
            }
        }
    }
    let mut problems = permitted_hit_problems(&hits, PERMITTED_HITS);
    problems.extend(relative_url_problems);
    assert!(
        problems.is_empty(),
        "a network API or URL appeared in first-party code; name it in PERMITTED_HITS only with a reason:\n  {}",
        problems.join("\n  ")
    );
}

// ---- the scanners can fail --------------------------------------------------------------------------------

#[test]
fn the_rust_scanner_flags_code_and_skips_comments_tests_and_words() {
    let source = [
        "use std::net::TcpStream;",
        "// reqwest is only mentioned here",
        "/// A doc comment with https://example.org in it.",
        "/* hyper and curl */ let hyperlink = \"curly\";",
        "let url = \"https://example.org\"; // trailing comment with ureq",
        "let quote = '\"'; let lifetime: &'static str = r#\"UdpSocket \"quoted\"\"#;",
        "",
        "#[cfg(test)]",
        "mod tests {",
        "    use std::net::TcpListener;",
        "}",
    ]
    .join("\n");

    let hits = rust_network_hits(&source);

    assert_eq!(
        hits,
        [(1, "std::net"), (1, "TcpStream"), (5, "https://"), (6, "UdpSocket")],
        "a comment, a longer word or the test module was flagged, or a real hit was missed"
    );
}

#[test]
fn the_rust_scanner_keeps_line_numbers_across_block_comments() {
    let source = "fn a() {}\n/* one\n   two\n   /* nested */\n   three */\nuse std::net::UdpSocket;\n";

    assert_eq!(rust_network_hits(source), [(6, "std::net"), (6, "UdpSocket")]);
}

#[test]
fn the_page_scanner_flags_network_apis_and_absolute_urls_and_skips_comments() {
    let source = [
        "const a = await fetch(\"x\");",
        "// new WebSocket(\"wss://example.org\")",
        "const b = refetch(1); /* sendBeacon */",
        "const c = new XMLHttpRequest();",
        "const d = `${EventSource}`;",
        "<script src=\"https://cdn.example.org/a.js\"></script>",
        "const e = 'it\\'s a string with http://example.org';",
    ]
    .join("\n");

    let hits = page_network_hits(&source, true);

    assert_eq!(
        hits,
        [(1, "fetch("), (4, "XMLHttpRequest"), (5, "EventSource"), (6, "https://"), (7, "http://")],
        "a comment or a longer word was flagged, or a real hit was missed"
    );
}

#[test]
fn the_css_and_html_scan_sees_an_unquoted_url() {
    assert_eq!(page_network_hits("a { background: url(https://example.org/x.png); }", false), [(1, "https://")]);
    assert_eq!(page_network_hits("<link rel=stylesheet href=http://example.org/a.css>", false), [(1, "http://")]);
    assert!(page_network_hits("a { background: url(x.png); } /* local */", false).is_empty());
}

#[test]
fn the_lock_parser_reads_versions_sources_and_the_closure() {
    let lock = "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\n \"a\",\n \"b 0.2.0\",\n \
                \"c 0.3.0 (registry+https://example.org)\",\n]\n\n[[package]]\nname = \"a\"\nversion = \"1.0.0\"\n\
                source = \"git+https://example.org/x?rev=1#1\"\ndependencies = [\n \"b 0.1.0\",\n]\n\n[[package]]\n\
                name = \"b\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"b\"\nversion = \"0.2.0\"\n\n[[package]]\n\
                name = \"c\"\nversion = \"0.3.0\"\n\n[[package]]\nname = \"unused\"\nversion = \"1.0.0\"\n\
                dependencies = [\n \"c\",\n]\n";

    let graph = parse_lock(lock);

    assert_eq!(graph["app"], set(&["a", "b", "c"]));
    assert_eq!(closure(&graph, "app"), set(&["app", "a", "b", "c"]));
    assert_eq!(parents_of(&graph, "c"), set(&["app", "unused"]));
    assert_eq!(git_repositories(lock), set(&["https://example.org/x"]));
}

#[test]
fn the_denylist_matches_names_and_prefixes() {
    for name in ["reqwest", "ureq", "sentry-tracing", "opentelemetry-sdk", "tauri-plugin-shell", "tauri-plugin-http"] {
        assert!(is_denied(name), "{name} should be denied");
    }
    for name in ["tauri", "tauri-runtime-wry", "serde", "hyperlink", "portable-pty", "holzwave-core"] {
        assert!(!is_denied(name), "{name} should be allowed");
    }
}

/// A toy lock file: each package with the names it depends on.
fn toy_lock(packages: &[(&str, &[&str])]) -> String {
    let mut lock = String::from("version = 4\n");
    for (name, dependencies) in packages {
        lock.push_str(&format!("\n[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\n"));
        if !dependencies.is_empty() {
            lock.push_str("dependencies = [\n");
            for dependency in *dependencies {
                lock.push_str(&format!(" \"{dependency}\",\n"));
            }
            lock.push_str("]\n");
        }
    }
    lock
}

/// The shape of the real `ureq` exception (one named parent), with the parent `core` of the toy locks.
const TOY_UREQ: &[Exception] = &[("ureq", &["core"], "the sync transport")];

#[test]
fn closure_guard_accepts_an_exception_with_exactly_its_parents() {
    let graph = parse_lock(&toy_lock(&[("app", &["core"]), ("core", &["ureq"]), ("ureq", &[])]));

    assert_eq!(closure_problems(&graph, "app", TOY_UREQ), Vec::<String>::new());
}

#[test]
fn closure_guard_reports_a_second_parent() {
    // `other` is in the closure and also lists ureq: the exception names `core` alone.
    let graph = parse_lock(&toy_lock(&[
        ("app", &["core", "other"]),
        ("core", &["ureq"]),
        ("other", &["ureq"]),
        ("ureq", &[]),
    ]));

    let problems = closure_problems(&graph, "app", TOY_UREQ);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains(r#"{"core", "other"}"#), "the parents found are not named: {problems:?}");
    assert!(problems[0].contains(r#"["core"]"#), "the parents allowed are not named: {problems:?}");
}

#[test]
fn closure_guard_reports_a_denied_crate_without_an_exception() {
    let graph = parse_lock(&toy_lock(&[("app", &["core"]), ("core", &["reqwest"]), ("reqwest", &[])]));

    let problems = closure_problems(&graph, "app", &[]);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].starts_with("reqwest is in the dependency closure of app and denied"), "{problems:?}");
}

#[test]
fn closure_guard_reports_an_exception_without_a_reason() {
    let graph = parse_lock(&toy_lock(&[("app", &["core"]), ("core", &["ureq"]), ("ureq", &[])]));

    for reason in ["", "   \t"] {
        let exceptions: &[Exception] = &[("ureq", &["core"], reason)];
        let problems = closure_problems(&graph, "app", exceptions);
        assert_eq!(problems.len(), 1, "reason {reason:?}: {problems:?}");
        assert!(problems[0].contains("the exception for ureq has no reason"), "{problems:?}");
    }
}

#[test]
fn closure_guard_reports_a_stale_exception() {
    // ureq is no longer reachable from app: the exception outlived its cause.
    let graph = parse_lock(&toy_lock(&[("app", &["core"]), ("core", &[]), ("ureq", &[])]));

    let problems = closure_problems(&graph, "app", TOY_UREQ);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("ureq") && problems[0].contains("remove the exception"), "{problems:?}");
}

// ---- the guards can fail ----------------------------------------------------------------------------------

#[test]
fn tls_guard_reports_a_second_tls_stack() {
    let graph = parse_lock(&toy_lock(&[
        ("app", &["rustls", "native-tls", "openssl"]),
        ("rustls", &["aws-lc-rs"]),
        ("aws-lc-rs", &[]),
        ("native-tls", &["openssl"]),
        ("openssl", &[]),
    ]));

    let problems = tls_stack_problems(&graph);

    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.iter().any(|p| p.starts_with("native-tls is in the lock")), "{problems:?}");
    assert!(problems.iter().any(|p| p.starts_with("openssl is in the lock")), "{problems:?}");
}

#[test]
fn tls_guard_names_the_parent_of_the_forbidden_crate() {
    let graph = parse_lock(&toy_lock(&[
        ("app", &["rustls"]),
        ("rustls", &["aws-lc-rs", "ring", "rustls-webpki"]),
        ("rustls-webpki", &["aws-lc-rs", "ring"]),
        ("ring", &[]),
        ("aws-lc-rs", &[]),
    ]));

    let problems = tls_stack_problems(&graph);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].starts_with("ring is in the lock"), "{problems:?}");
    assert!(problems[0].contains(r#"{"rustls", "rustls-webpki"}"#), "the parents are not named: {problems:?}");
}

#[test]
fn tls_guard_accepts_the_leftover_of_a_conditional_feature_only() {
    // What Cargo writes for `ring?/alloc` of rustls-webpki: the package is named there and nowhere else.
    let leftover = parse_lock(&toy_lock(&[
        ("app", &["rustls"]),
        ("rustls", &["aws-lc-rs", "rustls-webpki"]),
        ("rustls-webpki", &["aws-lc-rs", "ring"]),
        ("ring", &[]),
        ("aws-lc-rs", &[]),
    ]));
    assert_eq!(tls_stack_problems(&leftover), Vec::<String>::new());

    let used = parse_lock(&toy_lock(&[("app", &["ring", "rustls"]), ("rustls", &["aws-lc-rs"]), ("ring", &[]), ("aws-lc-rs", &[])]));
    let problems = tls_stack_problems(&used);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].starts_with("ring is in the lock"), "{problems:?}");
}

#[test]
fn tls_guard_matches_whole_names_only() {
    // `openssl-probe` finds certificate paths and is linked today; it is not the system OpenSSL.
    let graph = parse_lock(&toy_lock(&[
        ("app", &["rustls", "openssl-probe"]),
        ("rustls", &["aws-lc-rs"]),
        ("aws-lc-rs", &[]),
        ("openssl-probe", &[]),
    ]));

    assert_eq!(tls_stack_problems(&graph), Vec::<String>::new());
}

#[test]
fn tls_guard_reports_a_rustls_without_aws_lc_rs() {
    let without_provider = parse_lock(&toy_lock(&[("app", &["rustls"]), ("rustls", &[])]));
    let problems = tls_stack_problems(&without_provider);
    assert_eq!(problems, ["rustls does not depend on aws-lc-rs: the one TLS stack must use the aws-lc-rs provider".to_owned()]);

    let no_rustls = parse_lock(&toy_lock(&[("app", &["aws-lc-rs"]), ("aws-lc-rs", &[])]));
    let problems = tls_stack_problems(&no_rustls);
    assert_eq!(problems, ["rustls is not in the lock: the one TLS stack is missing".to_owned()]);
}

// ---- the Apple bridge -------------------------------------------------------------------------------------

/// The packages of the Apple bridges: the two crates (the on-device model and the Local Network probe) and the build tool
/// that compiles their Swift packages.
const BRIDGE_PACKAGES: &[&str] = &["holzwave-apple-ai", "holzwave-local-network", "swift-rs"];

/// The crates that must never reach the bridge, each with the reason.
const BRIDGE_KEEP_OUT: &[(&str, &str)] = &[
    ("holzwave-core", "the core is linked by the mobile shells and by the Windows and Linux builds, none of which has Swift"),
    ("holzwave-ipc", "the socket crate is shared by the app and the CLI and must stay free of a Swift toolchain"),
    ("wsh", "the CLI is built on every platform and must stay free of a Swift toolchain"),
];

/// What is wrong with the closures of the crates in [`BRIDGE_KEEP_OUT`], one sentence per crate and bridge package that
/// reaches it, naming both and the reason.
fn bridge_leak_problems(graph: &Graph) -> Vec<String> {
    let mut problems = Vec::new();
    for (start, why) in BRIDGE_KEEP_OUT {
        let reach = closure(graph, start);
        for package in BRIDGE_PACKAGES {
            if reach.contains(*package) {
                problems.push(format!("{package} is in the dependency closure of {start}: {why}"));
            }
        }
    }
    problems
}

#[test]
fn core_cli_and_ipc_closures_have_no_apple_bridge_and_no_swift_rs() {
    let problems = bridge_leak_problems(&lock_graph());
    assert!(problems.is_empty(), "the Apple bridge leaked:\n  {}", problems.join("\n  "));
}

#[test]
fn bridge_guard_reports_swift_rs_in_the_core() {
    let graph = parse_lock(&toy_lock(&[
        ("holzwave-core", &["swift-rs"]),
        ("holzwave-ipc", &[]),
        ("wsh", &["holzwave-ipc"]),
        ("swift-rs", &[]),
    ]));

    let problems = bridge_leak_problems(&graph);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("swift-rs") && problems[0].contains("holzwave-core"), "{problems:?}");
}

#[test]
fn bridge_guard_reports_a_transitive_bridge() {
    // The CLI reaches the bridge through the socket crate.
    let graph = parse_lock(&toy_lock(&[
        ("holzwave-core", &[]),
        ("holzwave-ipc", &["holzwave-apple-ai"]),
        ("wsh", &["holzwave-ipc"]),
        ("holzwave-apple-ai", &["swift-rs"]),
        ("swift-rs", &[]),
    ]));

    let problems = bridge_leak_problems(&graph);

    // The socket crate and the CLI each reach both packages.
    assert_eq!(problems.len(), 4, "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("holzwave-apple-ai") && p.contains("wsh")), "{problems:?}");
    assert!(problems.iter().all(|p| !p.contains("holzwave-core")), "{problems:?}");
}

/// What is wrong with the way a member manifest names the Apple bridge: a dependency line, or a dependency table of the
/// form `[dependencies.holzwave-apple-ai]`, that is not under a table gated to macOS (`target_os = "macos"` or
/// `apple-darwin` in the header). Comment lines are skipped. A crate that names the bridge ungated could not be built
/// on Windows or Linux, and the Cargo lock would pull the Swift tooling into those builds.
fn macos_gating_problems(manifest: &str) -> Vec<String> {
    BRIDGE_CRATES.iter().flat_map(|bridge| gating_problems_for(manifest, bridge)).collect()
}

/// The crates of the Apple bridges, each of which a member manifest may name only under a table gated to macOS.
const BRIDGE_CRATES: &[&str] = &["holzwave-apple-ai", "holzwave-local-network"];

/// [`macos_gating_problems`] for one bridge crate.
fn gating_problems_for(manifest: &str, bridge: &str) -> Vec<String> {
    let gated = |header: &str| header.contains("target_os = \"macos\"") || header.contains("apple-darwin");
    let mut problems = Vec::new();
    let mut header = String::new();
    for (index, line) in manifest.lines().enumerate() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            header = line.to_owned();
            let names_dependency_table = header.contains("dependencies");
            let is_bridge_table = header.trim_end_matches(']').trim_end_matches('"').ends_with(&format!(".{bridge}"));
            if names_dependency_table && is_bridge_table && !gated(&header) {
                problems.push(format!(
                    "line {}: {header} names {bridge} outside a table gated to macOS (target_os = \"macos\")",
                    index + 1
                ));
            }
        } else if header.contains("dependencies") && !header.trim_end_matches(']').ends_with(&format!(".{bridge}")) {
            let key = line.split(['=', '.']).next().unwrap_or_default().trim().trim_matches('"');
            if key == bridge && !gated(&header) {
                problems.push(format!(
                    "line {}: {line} sits under {header}, which is not gated to macOS (target_os = \"macos\")",
                    index + 1
                ));
            }
        }
    }
    problems
}

#[test]
fn apple_bridge_dependency_is_gated_to_macos() {
    let members = members_of(&read("Cargo.toml"));
    let mut problems = Vec::new();
    for member in &members {
        let manifest = format!("{member}/Cargo.toml");
        problems.extend(macos_gating_problems(&read(&manifest)).into_iter().map(|p| format!("{manifest}: {p}")));
    }
    assert!(problems.is_empty(), "the Apple bridge is named outside a macOS-only table:\n  {}", problems.join("\n  "));
}

#[test]
fn gating_guard_reports_an_ungated_dependency() {
    let manifest = "[package]\nname = \"app\"\n\n[dependencies]\nserde = \"1\"\nholzwave-apple-ai = { path = \"../plugins/apple-ai\" }\n";

    let problems = macos_gating_problems(manifest);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("line 6") && problems[0].contains("[dependencies]"), "{problems:?}");
}

#[test]
fn gating_guard_reports_an_ungated_dev_dependency_and_header_form() {
    let dev = "[dev-dependencies]\nholzwave-apple-ai.workspace = true\n";
    assert_eq!(macos_gating_problems(dev).len(), 1, "{:?}", macos_gating_problems(dev));

    let header = "[dependencies.holzwave-apple-ai]\npath = \"../plugins/apple-ai\"\n";
    let problems = macos_gating_problems(header);
    assert_eq!(problems.len(), 1, "{problems:?}");

    let ungated_target = "[target.'cfg(unix)'.dependencies]\nholzwave-apple-ai = \"1\"\n";
    assert_eq!(macos_gating_problems(ungated_target).len(), 1);
}

#[test]
fn gating_guard_covers_the_local_network_bridge_too() {
    let ungated = "[dependencies]\nholzwave-local-network = { path = \"../plugins/local-network\" }\n";
    let problems = macos_gating_problems(ungated);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("holzwave-local-network"), "{problems:?}");

    let header = "[dependencies.holzwave-local-network]\npath = \"../plugins/local-network\"\n";
    assert_eq!(macos_gating_problems(header).len(), 1);

    let gated = "[target.'cfg(target_os = \"macos\")'.dependencies]\nholzwave-local-network = { path = \"../plugins/local-network\" }\n";
    assert_eq!(macos_gating_problems(gated), Vec::<String>::new());
}

#[test]
fn gating_guard_accepts_a_macos_target_table() {
    let line_form = "[target.'cfg(target_os = \"macos\")'.dependencies]\nholzwave-apple-ai = { path = \"../plugins/apple-ai\" }\n";
    assert_eq!(macos_gating_problems(line_form), Vec::<String>::new());

    let header_form = "[target.'cfg(target_os = \"macos\")'.dependencies.holzwave-apple-ai]\npath = \"../plugins/apple-ai\"\n";
    assert_eq!(macos_gating_problems(header_form), Vec::<String>::new());

    let triple = "[target.aarch64-apple-darwin.dependencies]\nholzwave-apple-ai = \"1\"\n";
    assert_eq!(macos_gating_problems(triple), Vec::<String>::new());

    let comment = "[dependencies]\n# holzwave-apple-ai = \"1\"\nserde = \"1\"\n";
    assert_eq!(macos_gating_problems(comment), Vec::<String>::new());
}

/// What is wrong with the build script of a crate that depends on the bridge. The app must start on a Mac that has no
/// Apple model framework, so the framework is only ever linked weakly, and the run path of the Swift runtime must be there
/// for the process to start at all. The link arguments that a library crate prints do not reach the crates that depend on
/// it; the bridge hands them over as build metadata, and the dependent's own build script must read that metadata and print
/// the same arguments. The text is read without comments; one sentence for each thing that is missing or wrong.
fn weak_link_problems(build_rs: &str) -> Vec<String> {
    let code = without_comments(build_rs, Syntax::Rust);
    let mut problems = Vec::new();
    for (needle, what) in [
        ("DEP_HOLZWAVE_APPLE_AI_WEAK_FRAMEWORK", "reads the metadata that names the framework the bridge links weakly"),
        ("cargo:rustc-link-arg=-Wl,-weak_framework,", "prints the weak-framework link argument"),
        ("DEP_HOLZWAVE_APPLE_AI_SWIFT_RPATH", "reads the metadata that names the run path of the Swift runtime"),
        ("cargo:rustc-link-arg=-Wl,-rpath,", "prints the run path argument"),
    ] {
        if !code.contains(needle) {
            problems.push(format!(
                "the build script does not name {needle}: it must repeat what the bridge links, because a library crate's \
                 link arguments do not reach its dependents (it {what})"
            ));
        }
    }
    // `-weak_framework` has `weak_` between the dash and the word, so any `-framework` is a strong link, as is the
    // `framework=` kind of the link library argument.
    for (needle, what) in [
        ("cargo:rustc-link-lib=framework=", "a link library argument of the kind framework"),
        ("-framework", "a -framework argument"),
    ] {
        if code.contains(needle) {
            problems.push(format!(
                "the build script holds {what} ({needle}): a strong link makes the app fail to start where the framework \
                 does not exist; link it with -weak_framework only"
            ));
        }
    }
    problems
}

#[test]
fn app_build_script_repeats_the_weak_link_of_the_bridge() {
    let problems = weak_link_problems(&read("app/src-tauri/build.rs"));
    assert!(problems.is_empty(), "app/src-tauri/build.rs:\n  {}", problems.join("\n  "));
}

const GOOD_BUILD_SCRIPT: &str = r#"
fn main() {
    if let Ok(framework) = std::env::var("DEP_HOLZWAVE_APPLE_AI_WEAK_FRAMEWORK") {
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,{framework}");
    }
    if let Ok(path) = std::env::var("DEP_HOLZWAVE_APPLE_AI_SWIFT_RPATH") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{path}");
    }
}
"#;

#[test]
fn weak_link_guard_accepts_the_metadata_form() {
    assert_eq!(weak_link_problems(GOOD_BUILD_SCRIPT), Vec::<String>::new());
    // Comments do not count as code: a name that appears only in a comment is missing.
    let commented = GOOD_BUILD_SCRIPT.replace("fn main", "// DEP_HOLZWAVE_APPLE_AI_WEAK_FRAMEWORK is the name\nfn main");
    assert_eq!(weak_link_problems(&commented), Vec::<String>::new());
}

#[test]
fn weak_link_guard_reports_a_missing_variable() {
    let without = GOOD_BUILD_SCRIPT.replace("DEP_HOLZWAVE_APPLE_AI_WEAK_FRAMEWORK", "DEP_SOMETHING_ELSE");
    let problems = weak_link_problems(&without);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("DEP_HOLZWAVE_APPLE_AI_WEAK_FRAMEWORK"), "{problems:?}");
    // A name that appears only in a comment is as good as missing.
    let only_commented = "// DEP_HOLZWAVE_APPLE_AI_WEAK_FRAMEWORK\nfn main() {}\n";
    assert_eq!(weak_link_problems(only_commented).len(), 4);
}

#[test]
fn weak_link_guard_reports_a_missing_rpath() {
    let without = GOOD_BUILD_SCRIPT.replace("cargo:rustc-link-arg=-Wl,-rpath,", "cargo:warning=");
    let problems = weak_link_problems(&without);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("-Wl,-rpath,"), "{problems:?}");
    let no_variable = GOOD_BUILD_SCRIPT.replace("DEP_HOLZWAVE_APPLE_AI_SWIFT_RPATH", "DEP_SOMETHING_ELSE");
    assert_eq!(weak_link_problems(&no_variable).len(), 1);
}

#[test]
fn weak_link_guard_reports_a_strong_framework_argument() {
    let lib = format!("{GOOD_BUILD_SCRIPT}\nfn more() {{ println!(\"cargo:rustc-link-lib=framework=FoundationModels\"); }}\n");
    let problems = weak_link_problems(&lib);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("strong link"), "{problems:?}");
    let arg = format!("{GOOD_BUILD_SCRIPT}\nfn more() {{ println!(\"cargo:rustc-link-arg=-Wl,-framework,FoundationModels\"); }}\n");
    assert_eq!(weak_link_problems(&arg).len(), 1);
    // The weak argument itself is not a strong one.
    assert!(!GOOD_BUILD_SCRIPT.contains("-framework"));
}

/// The text of the string after `key` (a quoted word followed by a colon or an equals sign), if there is one.
fn quoted_value_after<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let at = text.find(key)? + key.len();
    let rest = &text[at..];
    let open = rest.find('"')? + 1;
    let close = rest[open..].find('"')?;
    Some(&rest[open..open + close])
}

/// A dotted version as numbers; `None` for anything that is not digits and dots.
fn version_numbers(text: &str) -> Option<Vec<u64>> {
    let parts: Option<Vec<u64>> = text.split('.').map(|part| part.parse().ok()).collect();
    parts.filter(|numbers| !numbers.is_empty())
}

/// What is wrong with the minimum macOS of the bundle against the floor of the Swift package. The bridge is built for a
/// deployment floor, and a bundle that declares a lower minimum would start on a Mac where the Swift code cannot run. The
/// floor is the string constant `MACOS_FLOOR` of the bridge's build script; the minimum is `minimumSystemVersion` inside the
/// `macOS` object of the Tauri configuration, which is read as text because this file has no JSON reader for it. The two must
/// be equal as version numbers (`13` and `13.0` are).
fn floor_problems(conf: &str, bridge_build_rs: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let floor = quoted_value_after(bridge_build_rs, "MACOS_FLOOR: &str =").and_then(version_numbers);
    if floor.is_none() {
        problems.push("the build script of the bridge has no MACOS_FLOOR with a version number".to_owned());
    }
    let mac = conf.find("\"macOS\"").map(|at| &conf[at..]);
    let minimum = mac.and_then(|mac| quoted_value_after(mac, "\"minimumSystemVersion\":")).and_then(version_numbers);
    if minimum.is_none() {
        problems.push(
            "tauri.conf.json has no bundle.macOS.minimumSystemVersion with a version number: the bundle would declare the \
             default of the tooling, below the floor of the Swift package"
                .to_owned(),
        );
    }
    if let (Some(floor), Some(minimum)) = (floor, minimum) {
        let width = floor.len().max(minimum.len());
        let pad = |numbers: &[u64]| -> Vec<u64> { (0..width).map(|at| numbers.get(at).copied().unwrap_or(0)).collect() };
        let (floor, minimum) = (pad(&floor), pad(&minimum));
        if minimum < floor {
            problems.push(format!(
                "the bundle's minimum macOS {minimum:?} is lower than the floor {floor:?} of the Swift package: it would \
                 start on a Mac where the bridge cannot run"
            ));
        } else if minimum > floor {
            problems.push(format!(
                "the bundle's minimum macOS {minimum:?} is higher than the floor {floor:?} of the Swift package: keep the two \
                 equal, so the floor has one source"
            ));
        }
    }
    problems
}

#[test]
fn bundle_minimum_macos_equals_the_floor_of_the_bridge() {
    for build_rs in ["plugins/apple-ai/build.rs", "plugins/local-network/build.rs"] {
        let problems = floor_problems(&read("app/src-tauri/tauri.conf.json"), &read(build_rs));
        assert!(problems.is_empty(), "the minimum macOS of the bundle against {build_rs}:\n  {}", problems.join("\n  "));
    }
}

const TOY_FLOOR: &str = "const MACOS_FLOOR: &str = \"13.0\";\n";

fn toy_conf(minimum: &str) -> String {
    format!("{{\n  \"bundle\": {{\n    \"android\": {{}},\n    \"macOS\": {{\n      \"minimumSystemVersion\": \"{minimum}\"\n    }}\n  }}\n}}\n")
}

#[test]
fn floor_guard_accepts_equal_versions() {
    assert_eq!(floor_problems(&toy_conf("13.0"), TOY_FLOOR), Vec::<String>::new());
    assert_eq!(floor_problems(&toy_conf("13"), TOY_FLOOR), Vec::<String>::new());
    assert_eq!(floor_problems(&toy_conf("13.0.0"), TOY_FLOOR), Vec::<String>::new());
}

#[test]
fn floor_guard_reports_a_lower_bundle_minimum() {
    for lower in ["12.0", "10.13", "12.6.1"] {
        let problems = floor_problems(&toy_conf(lower), TOY_FLOOR);
        assert_eq!(problems.len(), 1, "{lower}: {problems:?}");
        assert!(problems[0].contains("lower"), "{problems:?}");
    }
    // A higher one is told too: the floor has one source.
    let higher = floor_problems(&toy_conf("14.0"), TOY_FLOOR);
    assert_eq!(higher.len(), 1, "{higher:?}");
    assert!(higher[0].contains("higher"), "{higher:?}");
    // Numbers, not text: 13.10 is not lower than 13.2.
    assert_eq!(floor_problems(&toy_conf("13.10"), "const MACOS_FLOOR: &str = \"13.2\";").len(), 1);
}

#[test]
fn floor_guard_reports_a_missing_key() {
    let none = "{ \"bundle\": { \"android\": {} } }";
    let problems = floor_problems(none, TOY_FLOOR);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("minimumSystemVersion"), "{problems:?}");
    // The key must sit in the macOS object, and the value must be a version.
    assert_eq!(floor_problems("{ \"minimumSystemVersion\": \"13.0\" }", TOY_FLOOR).len(), 1);
    assert_eq!(floor_problems(&toy_conf("latest"), TOY_FLOOR).len(), 1);
    // A build script without the constant is told too.
    let problems = floor_problems(&toy_conf("13.0"), "fn main() {}");
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("MACOS_FLOOR"), "{problems:?}");
}

/// Names that must not appear in the Swift sources of the bridge, each with the reason. The Rust scan of this file reads
/// no Swift, so Swift gets its own list: the on-device model needs no network, and a network API in the bridge would
/// make "on device" untrue.
const SWIFT_FORBIDDEN: &[(&str, &str)] = &[
    ("URLSession", "a network API: the on-device model needs no network"),
    ("URLRequest", "a network API: the on-device model needs no network"),
    ("NSURLConnection", "a network API: the on-device model needs no network"),
    ("NWConnection", "a network API: the on-device model needs no network"),
    ("NWListener", "a network API: the on-device model needs no network"),
    ("CFSocket", "a network API: the on-device model needs no network"),
    ("import Network", "the Network framework: the on-device model needs no network"),
    (
        "PrivateCloudCompute",
        "the cloud model leaves the device and is not part of this bridge (a prefix match, so \
         PrivateCloudComputeLanguageModel is caught too)",
    ),
    ("print(", "a console sink: it would write prompt or reply text to a console"),
    ("NSLog", "a log sink: it would write prompt or reply text to the system log"),
    ("os_log", "a log sink: it would write prompt or reply text to the system log"),
    ("Logger(", "a log sink: it would write prompt or reply text to the system log"),
    ("dump(", "a console sink: it would write prompt or reply text to a console"),
    ("debugPrint", "a console sink: it would write prompt or reply text to a console"),
    (
        "tools:",
        "a tool declaration: the framework would run its own tool loop and skip the approval of the core",
    ),
    ("@Generable", "typed generation and tool schemas are outside a chat-only bridge"),
];

/// Names that must not appear in the Swift sources of the Local Network probe, each with the reason. The probe is allowed
/// exactly one network API: `NWBrowser`, a Bonjour browse. Everything that opens a connection, listens, publishes, loads a
/// URL or writes to a console or a log stays forbidden, so a reading of the permission can never grow into traffic.
const LOCAL_NETWORK_SWIFT_FORBIDDEN: &[(&str, &str)] = &[
    ("URLSession", "a network API: the probe browses Bonjour and loads nothing"),
    ("URLRequest", "a network API: the probe browses Bonjour and loads nothing"),
    ("NSURLConnection", "a network API: the probe browses Bonjour and loads nothing"),
    ("NWConnection", "a connection: the probe must open none, it would send data to a machine on the network"),
    ("NWListener", "a listener: it would open a port on the local network"),
    ("NWConnectionGroup", "a connection: the probe must open none"),
    ("NetService", "publishing a service would announce this computer on the local network"),
    ("NSNetService", "publishing a service would announce this computer on the local network"),
    ("CFSocket", "a socket: the probe must open none"),
    ("print(", "a console sink"),
    ("NSLog", "a log sink"),
    ("os_log", "a log sink"),
    ("Logger(", "a log sink"),
    ("dump(", "a console sink"),
    ("debugPrint", "a console sink"),
];

/// Names that must not appear in `Package.swift`, each with the reason: `swift build` runs in a build script and must
/// fetch and run nothing that `Cargo.lock` does not pin.
const PACKAGE_FORBIDDEN: [(&str, &str); 3] = [
    (".package(", "a SwiftPM dependency would be fetched by `swift build` and bypass Cargo.lock"),
    (".binaryTarget(", "a prebuilt binary that nobody compiled from source here"),
    (".plugin(", "a build plugin runs code during `swift build`"),
];

/// One sentence per hit of a token in the code of a Swift source (comments are skipped), as `label:line: token (reason)`.
/// The comment syntax of Rust, nested block comments included, is the one of Swift.
fn swift_source_problems(label: &str, source: &str, tokens: &[(&str, &str)]) -> Vec<String> {
    let code = without_comments(source, Syntax::Rust);
    let mut problems = Vec::new();
    for (index, line) in code.lines().enumerate() {
        for (token, reason) in tokens {
            if line.contains(token) {
                problems.push(format!("{label}:{}: {token} ({reason})", index + 1));
            }
        }
    }
    problems
}

/// What is wrong with the way a Swift source uses Apple's language model framework, one sentence each: a file that names
/// `SystemLanguageModel` or `LanguageModelSession` (comments skipped) must sit behind `#if canImport(FoundationModels)`
/// and contain an availability check for macOS 26 (`#available(macOS 26` or `@available(macOS 26`), so the app still
/// starts on a system or an SDK without the framework.
///
/// This is a file-level check: it cannot prove that each call site sits inside the guard. The other half of the proof is
/// the launch of the bridge on a Mac below macOS 26 (`scripts/apple-ai-launch-check.sh`).
fn swift_framework_problems(label: &str, source: &str) -> Vec<String> {
    let code = without_comments(source, Syntax::Rust);
    if !code.contains("SystemLanguageModel") && !code.contains("LanguageModelSession") {
        return Vec::new();
    }
    let mut problems = Vec::new();
    if !code.contains("#if canImport(FoundationModels)") {
        problems.push(format!(
            "{label}: names the language model framework but has no `#if canImport(FoundationModels)`: a build with an \
             SDK that lacks the framework would fail"
        ));
    }
    if !code.contains("#available(macOS 26") && !code.contains("@available(macOS 26") {
        problems.push(format!(
            "{label}: names the language model framework but has no macOS 26 availability check: the app would crash \
             on an older system"
        ));
    }
    problems
}

#[test]
fn swift_framework_use_is_guarded() {
    let mut problems = Vec::new();
    let mut files_read = 0;
    for file in files_below("plugins/apple-ai/swift/Sources", &["swift"]) {
        let relative = shown(&file);
        let source = fs::read_to_string(&file).unwrap_or_else(|e| panic!("cannot read {relative}: {e}"));
        problems.extend(swift_framework_problems(&relative, &source));
        files_read += 1;
    }
    assert!(files_read >= 3, "only {files_read} Swift files read: is the walk broken?");
    assert!(problems.is_empty(), "the Swift side uses the framework unguarded:\n  {}", problems.join("\n  "));
}

#[test]
fn framework_guard_reports_an_unguarded_symbol() {
    let no_sdk_check = "import FoundationModels\nlet model = SystemLanguageModel.default\n";
    let problems = swift_framework_problems("A.swift", no_sdk_check);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("canImport")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("macOS 26")), "{problems:?}");

    let no_os_check = "#if canImport(FoundationModels)\nimport FoundationModels\nlet s = LanguageModelSession()\n#endif\n";
    let problems = swift_framework_problems("B.swift", no_os_check);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("macOS 26"), "{problems:?}");

    // A mention in a comment does not count as a guard.
    let commented = "// #if canImport(FoundationModels)\n// #available(macOS 26.0, *)\nlet s = LanguageModelSession()\n";
    assert_eq!(swift_framework_problems("C.swift", commented).len(), 2);
}

#[test]
fn framework_guard_accepts_a_guarded_file() {
    let call = "#if canImport(FoundationModels)\nimport FoundationModels\nif #available(macOS 26.0, *) {\n    let m = SystemLanguageModel.default\n}\n#endif\n";
    assert_eq!(swift_framework_problems("A.swift", call), Vec::<String>::new());

    let attribute = "#if canImport(FoundationModels)\n@available(macOS 26.0, *)\nfunc run(_ s: LanguageModelSession) {}\n#endif\n";
    assert_eq!(swift_framework_problems("B.swift", attribute), Vec::<String>::new());
}

#[test]
fn framework_guard_ignores_a_file_that_never_names_the_framework() {
    assert_eq!(swift_framework_problems("A.swift", "import Foundation\nlet x = 1\n"), Vec::<String>::new());
    // A name inside a comment is not a use.
    assert_eq!(swift_framework_problems("B.swift", "// SystemLanguageModel is asked elsewhere\nlet x = 1\n"), Vec::<String>::new());
}

#[test]
fn swift_guard_reports_a_log_sink() {
    let source = "func f(_ prompt: String) {\n    print(prompt)\n    NSLog(\"%@\", prompt)\n    os_log(\"x\")\n    let l = Logger(subsystem: \"s\", category: \"c\")\n    dump(prompt)\n    debugPrint(prompt)\n}\n";

    let problems = swift_source_problems("A.swift", source, SWIFT_FORBIDDEN);

    for token in ["print(", "NSLog", "os_log", "Logger(", "dump(", "debugPrint"] {
        assert!(problems.iter().any(|p| p.contains(token)), "{token} not reported: {problems:?}");
    }
    // Words that merely contain a token in a comment are skipped, like for every other token.
    assert_eq!(swift_source_problems("B.swift", "// print(prompt) would leak\nlet x = 1\n", SWIFT_FORBIDDEN), Vec::<String>::new());
}

#[test]
fn swift_guard_reports_a_tool_declaration() {
    let tools = "let session = LanguageModelSession(model: m, tools: [Shell()])\n";
    let problems = swift_source_problems("A.swift", tools, SWIFT_FORBIDDEN);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("tools:"), "{problems:?}");

    let generable = "@Generable struct Answer { var text: String }\n";
    let problems = swift_source_problems("B.swift", generable, SWIFT_FORBIDDEN);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("@Generable"), "{problems:?}");
}

#[test]
fn swift_sources_use_no_network_apis_no_cloud_model_and_no_package_dependencies() {
    let package_tokens: Vec<(&str, &str)> = SWIFT_FORBIDDEN.iter().chain(PACKAGE_FORBIDDEN.iter()).copied().collect();
    let mut problems = Vec::new();
    let mut files_read = 0;

    let package = "plugins/apple-ai/swift/Package.swift";
    problems.extend(swift_source_problems(package, &read(package), &package_tokens));
    files_read += 1;

    for file in files_below("plugins/apple-ai/swift/Sources", &["swift"]) {
        let relative = shown(&file);
        let source = fs::read_to_string(&file).unwrap_or_else(|e| panic!("cannot read {relative}: {e}"));
        problems.extend(swift_source_problems(&relative, &source, &SWIFT_FORBIDDEN));
        files_read += 1;
    }

    assert!(files_read >= 3, "only {files_read} Swift files read: is the walk broken?");
    assert!(problems.is_empty(), "the Swift side of the Apple bridge broke the policy:\n  {}", problems.join("\n  "));
}

#[test]
fn swift_sources_of_the_local_network_probe_browse_only() {
    let package_tokens: Vec<(&str, &str)> =
        LOCAL_NETWORK_SWIFT_FORBIDDEN.iter().chain(PACKAGE_FORBIDDEN.iter()).copied().collect();
    let mut problems = Vec::new();
    let mut files_read = 0;

    let package = "plugins/local-network/swift/Package.swift";
    problems.extend(swift_source_problems(package, &read(package), &package_tokens));
    files_read += 1;

    for file in files_below("plugins/local-network/swift/Sources", &["swift"]) {
        let relative = shown(&file);
        let source = fs::read_to_string(&file).unwrap_or_else(|e| panic!("cannot read {relative}: {e}"));
        problems.extend(swift_source_problems(&relative, &source, LOCAL_NETWORK_SWIFT_FORBIDDEN));
        files_read += 1;
    }

    assert!(files_read >= 2, "only {files_read} Swift files read: is the walk broken?");
    assert!(problems.is_empty(), "the Swift side of the Local Network probe broke the policy:\n  {}", problems.join("\n  "));
}

#[test]
fn local_network_swift_guard_allows_a_browser_and_reports_everything_else() {
    let browse = "import Network\nlet browser = NWBrowser(for: .bonjour(type: t, domain: nil), using: NWParameters())\n";
    assert_eq!(swift_source_problems("A.swift", browse, LOCAL_NETWORK_SWIFT_FORBIDDEN), Vec::<String>::new());

    let traffic = "let c = NWConnection(host: h, port: p, using: .tcp)\nlet l = try NWListener(using: .tcp)\nlet s = NetService(domain: \"\", type: t, name: \"\", port: 1)\nprint(1)\n";
    let problems = swift_source_problems("B.swift", traffic, LOCAL_NETWORK_SWIFT_FORBIDDEN);
    for token in ["NWConnection", "NWListener", "NetService", "print("] {
        assert!(problems.iter().any(|p| p.contains(token)), "{token} not reported: {problems:?}");
    }
}

#[test]
fn swift_guard_reports_a_network_api_in_code() {
    let source = "import Foundation\nlet task = URLSession.shared.dataTask(with: url)\n";

    let problems = swift_source_problems("A.swift", source, &SWIFT_FORBIDDEN);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].starts_with("A.swift:2: URLSession ("), "{problems:?}");
}

#[test]
fn swift_guard_skips_a_token_in_a_comment() {
    let source = "// URLSession is not used here\n/* import Network\n   NWConnection */\nlet value = 1\n";

    assert_eq!(swift_source_problems("A.swift", source, &SWIFT_FORBIDDEN), Vec::<String>::new());
}

#[test]
fn swift_guard_reports_a_cloud_model_prefix() {
    let source = "let model = PrivateCloudComputeLanguageModel()\n";

    let problems = swift_source_problems("A.swift", source, &SWIFT_FORBIDDEN);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("PrivateCloudCompute"), "{problems:?}");
}

#[test]
fn swift_guard_reports_a_package_dependency() {
    let manifest = "let package = Package(\n    dependencies: [\n        .package(url: \"https://example.com/x\", from: \"1.0.0\")\n    ],\n    targets: [.binaryTarget(name: \"B\", path: \"B.xcframework\"), .plugin(name: \"P\", capability: .buildTool())]\n)\n";
    let tokens: Vec<(&str, &str)> = SWIFT_FORBIDDEN.iter().chain(PACKAGE_FORBIDDEN.iter()).copied().collect();

    let problems = swift_source_problems("Package.swift", manifest, &tokens);

    assert_eq!(problems.len(), 3, "{problems:?}");
    assert!(problems.iter().any(|p| p.contains(".package(")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains(".binaryTarget(")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains(".plugin(")), "{problems:?}");
}

#[test]
fn members_of_reads_the_workspace_array() {
    let one_line =
        "[workspace]\nresolver = \"2\"\nmembers = [\"core\", \"app/src-tauri\"]\n\n[workspace.package]\nversion = \"1\"\n";
    assert_eq!(members_of(one_line), ["core", "app/src-tauri"]);

    let several_lines = "[workspace]\nmembers = [\n    \"core\", # the shared core\n    \"ipc\",\n    \"wsh\"\n]\n\n\
                         [profile.release]\nlto = \"thin\"\n";
    assert_eq!(members_of(several_lines), ["core", "ipc", "wsh"]);

    // A `members` key in another table is not the workspace array, and a crate manifest has none.
    assert!(members_of("[package]\nname = \"x\"\nmembers = [\"nope\"]\n").is_empty());
    assert!(members_of("[workspace]\nresolver = \"2\"\n[other]\nmembers = [\"nope\"]\n").is_empty());
}

#[test]
#[should_panic(expected = "is a glob")]
fn members_of_refuses_a_glob() {
    members_of("[workspace]\nmembers = [\"core\", \"plugins/*\"]\n");
}

#[test]
fn package_name_of_reads_the_package_table_not_a_dependency() {
    let manifest = "[dependencies]\nfoo = \"1\"\n\n[dependencies.bar]\nname = \"not-this\"\n\n[package]\n\
                    description = \"d\"\n\nname = \"real\"\nversion = \"1\"\n\n[lib]\nname = \"other\"\n";
    assert_eq!(package_name_of(manifest).as_deref(), Some("real"));
    assert_eq!(package_name_of("[dependencies]\nname = \"x\"\n"), None);
    assert_eq!(package_name_of("[package]\nversion = \"1\"\n\n[lib]\nname = \"other\"\n"), None);
}

#[test]
fn workspace_members_include_wsh_and_the_holzwave_crates() {
    let members = workspace_member_names();
    for name in ["holzwave-core", "holzwave-app", "holzwave-ipc", "wsh"] {
        assert!(members.contains(name), "{name} is not a workspace member: {members:?}");
    }
}

/// A toy workspace: `app` depends on `a` and `b`.
fn toy_graph() -> Graph {
    parse_lock(&toy_lock(&[("app", &["a", "b"]), ("a", &[]), ("b", &[]), ("ghost", &[])]))
}

#[test]
fn allowlist_guard_accepts_a_matching_workspace() {
    let allowlist: &[(&str, &[(&str, &str)])] = &[("app", &[("a", "first"), ("b", "second")])];

    assert_eq!(allowlist_problems(&toy_graph(), &set(&["app"]), allowlist), Vec::<String>::new());
}

#[test]
fn allowlist_guard_reports_an_added_dependency() {
    let allowlist: &[(&str, &[(&str, &str)])] = &[("app", &[("a", "first")])];

    let problems = allowlist_problems(&toy_graph(), &set(&["app"]), allowlist);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].starts_with("app gained the direct dependency b"), "{problems:?}");
}

#[test]
fn allowlist_guard_reports_a_removed_dependency() {
    let allowlist: &[(&str, &[(&str, &str)])] = &[("app", &[("a", "first"), ("b", "second"), ("c", "third")])];

    let problems = allowlist_problems(&toy_graph(), &set(&["app"]), allowlist);

    assert_eq!(problems, ["app no longer depends on c: remove it from WORKSPACE_ALLOWLIST".to_owned()]);
}

#[test]
fn allowlist_guard_reports_an_unlisted_member() {
    let allowlist: &[(&str, &[(&str, &str)])] = &[("app", &[("a", "first"), ("b", "second")])];

    let problems = allowlist_problems(&toy_graph(), &set(&["app", "ghost"]), allowlist);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].starts_with("the workspace crate ghost has no entry in WORKSPACE_ALLOWLIST"), "{problems:?}");
}

#[test]
fn allowlist_guard_reports_an_entry_for_a_crate_that_is_no_member() {
    let allowlist: &[(&str, &[(&str, &str)])] = &[("app", &[("a", "first"), ("b", "second")]), ("ghost", &[])];

    let problems = allowlist_problems(&toy_graph(), &set(&["app"]), allowlist);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("names ghost, which is no workspace crate"), "{problems:?}");
}

#[test]
fn allowlist_guard_reports_an_empty_reason() {
    for reason in ["", "  "] {
        let allowlist: &[(&str, &[(&str, &str)])] = &[("app", &[("a", reason), ("b", "second")])];

        let problems = allowlist_problems(&toy_graph(), &set(&["app"]), allowlist);

        assert_eq!(problems, ["app lists the dependency a without a reason: say why it is needed".to_owned()]);
    }
}

fn toy_package(dev: &[(&str, &str)]) -> serde_json::Value {
    let dev: serde_json::Map<String, serde_json::Value> =
        dev.iter().map(|(name, version)| ((*name).to_owned(), serde_json::Value::String((*version).to_owned()))).collect();
    serde_json::json!({ "devDependencies": dev })
}

#[test]
fn npm_guard_accepts_exact_pins() {
    let versions = ["6.11.1", "3.0.0-alpha.4", "0.28.2", "1.0.0+build.5", "7.0.2"];
    for version in versions {
        let package = toy_package(&[("tool", version)]);
        assert_eq!(npm_dev_problems(&package, &[("tool", "builds")]), Vec::<String>::new(), "version {version}");
    }
}

#[test]
fn npm_guard_reports_an_added_package() {
    let package = toy_package(&[("tool", "1.0.0"), ("extra", "2.0.0")]);

    let problems = npm_dev_problems(&package, &[("tool", "builds")]);

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].starts_with("the dev dependency extra is not in NPM_DEV_DEPENDENCIES"), "{problems:?}");
}

#[test]
fn npm_guard_reports_a_removed_package() {
    let package = toy_package(&[("tool", "1.0.0")]);

    let problems = npm_dev_problems(&package, &[("tool", "builds"), ("gone", "tests")]);

    assert_eq!(problems, ["gone is no longer a dev dependency: remove it from NPM_DEV_DEPENDENCIES".to_owned()]);
}

#[test]
fn npm_guard_reports_a_range_version() {
    for version in ["^1.2.3", "~1.2.3", ">=1", "1.x", "*", "latest", "next", "", "file:../x", "https://example.org/x.tgz"] {
        let package = toy_package(&[("tool", version)]);

        let problems = npm_dev_problems(&package, &[("tool", "builds")]);

        assert_eq!(problems.len(), 1, "version {version:?}: {problems:?}");
        assert!(problems[0].starts_with("tool is not pinned to an exact version"), "{problems:?}");
    }
}

#[test]
fn npm_guard_reports_an_empty_reason() {
    let package = toy_package(&[("tool", "1.0.0")]);

    let problems = npm_dev_problems(&package, &[("tool", " ")]);

    assert_eq!(problems, ["the dev dependency tool has no reason in NPM_DEV_DEPENDENCIES".to_owned()]);
}

#[test]
fn shown_uses_forward_slashes() {
    assert_eq!(shown(&root().join("core").join("src").join("lib.rs")), "core/src/lib.rs");
    assert_eq!(shown(&root().join("app").join("src-tauri").join("build.rs")), "app/src-tauri/build.rs");
    // A path outside the workspace keeps its place but loses its backslashes.
    assert!(!shown(Path::new("elsewhere\\file.rs")).contains('\\'));
}

#[test]
fn test_module_skip_applies_only_to_a_declared_cfg_test_module() {
    let dir = common::scratch_dir("policy-skip");
    let write = |relative: &str, text: &str| {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().expect("a parent")).expect("directory");
        fs::write(path, text).expect("file");
    };
    // Declared by the mod.rs of its directory.
    write("declared/mod.rs", "pub fn f() {}\n\n#[cfg(test)]\nmod tests;\n");
    write("declared/tests.rs", "use std::net::TcpStream;\n");
    // Declared by the .rs file next to its directory, with Windows line ends.
    write("sibling.rs", "#[cfg(test)]\r\nmod tests;\r\n");
    write("sibling/tests.rs", "");
    // Named tests.rs, but the module declares it without the attribute: production code.
    write("plain/mod.rs", "mod tests;\n");
    write("plain/tests.rs", "use std::net::TcpStream;\n");
    // The attribute is not directly before the declaration.
    write("gap/mod.rs", "#[cfg(test)]\nfn helper() {}\nmod tests;\n");
    write("gap/tests.rs", "");
    // Declared, but this file is not called tests.rs.
    write("named/mod.rs", "#[cfg(test)]\nmod tests;\n");
    write("named/helpers.rs", "");
    // No module owns it.
    write("orphan/tests.rs", "");

    let skipped: Vec<bool> = [
        "declared/tests.rs",
        "sibling/tests.rs",
        "plain/tests.rs",
        "gap/tests.rs",
        "named/helpers.rs",
        "named/mod.rs",
        "orphan/tests.rs",
    ]
    .iter()
    .map(|relative| is_declared_test_module(&dir.join(relative)))
    .collect();
    fs::remove_dir_all(&dir).expect("remove scratch directory");

    assert_eq!(skipped, [true, true, false, false, false, false, false]);
}

#[test]
fn first_party_rust_files_include_ipc_and_wsh() {
    let files: BTreeSet<String> = first_party_rust_files().iter().map(|file| shown(file)).collect();

    let expected_files = [
        "core/src/lib.rs",
        "core/src/sync/engine/mod.rs",
        "host/src/lib.rs",
        "ipc/src/lib.rs",
        "wsh/src/main.rs",
        "app/src-tauri/build.rs",
    ];
    for expected in expected_files {
        assert!(files.contains(expected), "{expected} is not scanned: {files:?}");
    }
    assert!(!files.contains("core/src/sync/engine/tests.rs"), "the declared test module is scanned");
}

#[test]
fn the_workspace_has_the_application_logic_the_server_and_the_helper() {
    let members = members_of(&read("Cargo.toml"));
    for expected in ["host", "server", "spawn-helper"] {
        assert!(members.iter().any(|member| member == expected), "{expected} is not a workspace member: {members:?}");
    }
    let names = workspace_member_names();
    for expected in ["holzwave-host", "holzwave-server", "holzwave-spawn-helper"] {
        assert!(names.contains(expected), "{expected} is not a workspace package: {names:?}");
    }
}

#[test]
fn the_network_scan_skips_the_product_crates_and_nothing_else() {
    let scanned: BTreeSet<String> = network_scanned_rust_files().iter().map(|file| shown(file)).collect();
    let all: BTreeSet<String> = first_party_rust_files().iter().map(|file| shown(file)).collect();
    assert!(scanned.contains("host/src/lib.rs"), "host/src is not scanned: it is no network product");
    assert!(scanned.contains("core/src/lib.rs") && scanned.contains("wsh/src/main.rs"), "a desktop crate is not scanned");
    assert!(all.contains("server/src/lib.rs") && all.contains("spawn-helper/src/main.rs"), "the product crates have no source");
    assert!(!scanned.contains("server/src/lib.rs"), "server/src is scanned");
    assert!(!scanned.contains("spawn-helper/src/main.rs"), "spawn-helper/src is scanned");
    // Only files below the two directories are missing, and every one of them is.
    for file in all.difference(&scanned) {
        assert!(file.starts_with("server/src/") || file.starts_with("spawn-helper/src/"), "{file} is skipped");
    }
    assert!(all.iter().filter(|file| file.starts_with("server/src/")).all(|file| !scanned.contains(file.as_str())));
}

#[test]
fn the_list_of_network_product_crates_is_consistent_with_the_workspace() {
    let members = members_of(&read("Cargo.toml"));
    let files: Vec<String> = first_party_rust_files().iter().map(|file| shown(file)).collect();
    let problems = network_product_crate_problems(NETWORK_PRODUCT_CRATES, &members, &files);
    assert!(problems.is_empty(), "NETWORK_PRODUCT_CRATES is out of step:\n  {}", problems.join("\n  "));
}

#[test]
fn the_network_product_list_reports_an_empty_reason_a_non_member_and_an_entry_without_a_file() {
    let members = vec!["core".to_owned(), "server".to_owned(), "quiet".to_owned()];
    let files = vec!["core/src/lib.rs".to_owned(), "server/src/lib.rs".to_owned()];

    assert!(network_product_crate_problems(&[("server", "the product")], &members, &files).is_empty());

    let empty = network_product_crate_problems(&[("server", "  ")], &members, &files);
    assert_eq!(empty.len(), 1, "{empty:?}");
    assert!(empty[0].starts_with("the network product crate server has no reason"), "{empty:?}");

    let stranger = network_product_crate_problems(&[("ghost", "the product")], &members, &files);
    assert!(stranger.iter().any(|p| p.starts_with("the network product crate ghost is no workspace member")), "{stranger:?}");

    let no_file = network_product_crate_problems(&[("quiet", "the product")], &members, &files);
    assert_eq!(no_file.len(), 1, "{no_file:?}");
    assert!(no_file[0].starts_with("the network product crate quiet has no Rust file below quiet/src/"), "{no_file:?}");

    // The exemption is the src directory of the entry and nothing that only starts with the same letters.
    let entries = [("server", "the product")];
    assert!(is_network_product_source("server/src/http/ws.rs", &entries));
    assert!(!is_network_product_source("server-tools/src/lib.rs", &entries));
    assert!(!is_network_product_source("server/build.rs", &entries));
    assert!(!is_network_product_source("host/src/lib.rs", &entries));
}

#[test]
fn the_desktop_closure_holds_no_server_crate_or_server_library() {
    let problems = desktop_closure_problems(&lock_graph(), DESKTOP_ROOTS, SERVER_ONLY_CRATES);
    assert!(problems.is_empty(), "a server crate reached the desktop:\n  {}", problems.join("\n  "));
}

#[test]
fn the_desktop_closure_guard_reports_a_server_library_under_the_core_and_a_missing_root() {
    let mut graph = Graph::new();
    graph.insert("holzwave-core".to_owned(), set(&["serde", "axum"]));
    graph.insert("holzwave-app".to_owned(), set(&["holzwave-core"]));
    graph.insert("axum".to_owned(), set(&["tower"]));
    graph.insert("serde".to_owned(), BTreeSet::new());
    graph.insert("tower".to_owned(), BTreeSet::new());

    // From the core the library is one problem naming both; from the app it is reached through the core.
    let from_core = desktop_closure_problems(&graph, &["holzwave-core"], SERVER_ONLY_CRATES);
    assert_eq!(from_core.len(), 1, "{from_core:?}");
    assert!(from_core[0].contains("axum") && from_core[0].contains("holzwave-core"), "{from_core:?}");
    let from_app = desktop_closure_problems(&graph, &["holzwave-app"], SERVER_ONLY_CRATES);
    assert_eq!(from_app.len(), 1, "{from_app:?}");
    assert!(from_app[0].contains("axum") && from_app[0].contains("holzwave-app"), "{from_app:?}");

    // A clean graph is quiet, and a root the graph lacks is a problem instead of a silent pass.
    graph.insert("holzwave-core".to_owned(), set(&["serde"]));
    assert!(desktop_closure_problems(&graph, &["holzwave-core", "holzwave-app"], SERVER_ONLY_CRATES).is_empty());
    let missing = desktop_closure_problems(&graph, &["holzwave-host"], SERVER_ONLY_CRATES);
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].starts_with("holzwave-host is not in the lock"), "{missing:?}");
}

#[test]
fn permitted_hits_guard_reports_an_unpermitted_hit_a_stale_entry_and_an_empty_reason() {
    let hits = [("a.rs".to_owned(), 3, "ureq"), ("b.rs".to_owned(), 7, "http://")];
    let permitted = [("a.rs", "ureq", "the transport"), ("c.rs", "https://", "an example"), ("a.rs", "std::net", " ")];

    let problems = permitted_hit_problems(&hits, &permitted);

    assert_eq!(problems.len(), 4, "{problems:?}");
    assert!(problems.contains(&"b.rs:7: http://".to_owned()), "{problems:?}");
    assert!(problems.iter().any(|p| p.starts_with("the permitted hit https:// in c.rs matches nothing")), "{problems:?}");
    assert!(problems.iter().any(|p| p.starts_with("the permitted hit std::net in a.rs has no reason")), "{problems:?}");
    assert!(problems.iter().any(|p| p.starts_with("the permitted hit std::net in a.rs matches nothing")), "{problems:?}");
    // An exact match is quiet.
    assert!(permitted_hit_problems(&hits[..1], &permitted[..1]).is_empty());
}

/// The shape of the real policy (`tauri.conf.json`), as text.
const TOY_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; \
    img-src 'self' holzfile: http://holzfile.localhost; media-src 'self' holzfile: http://holzfile.localhost; \
    font-src 'self'; connect-src 'self' ipc: http://ipc.localhost; object-src 'none'; base-uri 'none'; form-action 'none'";

#[test]
fn csp_guard_accepts_the_real_shape() {
    assert_eq!(csp_origin_problems(TOY_CSP, REMOTE_ORIGIN_EXCEPTIONS), Vec::<String>::new());
}

#[test]
fn csp_guard_reports_the_holzfile_origin_in_script_src() {
    let csp = TOY_CSP.replace("script-src 'self'", "script-src 'self' http://holzfile.localhost");

    let problems = csp_origin_problems(&csp, REMOTE_ORIGIN_EXCEPTIONS);

    assert_eq!(problems, ["script-src lists the remote origin http://holzfile.localhost".to_owned()]);
}

#[test]
fn csp_guard_reports_a_remote_origin_in_img_src() {
    let (from, to) = ("img-src 'self' holzfile: http://holzfile.localhost", "img-src 'self' holzfile: https://example.org");
    let csp = TOY_CSP.replace(from, to);

    let problems = csp_origin_problems(&csp, REMOTE_ORIGIN_EXCEPTIONS);

    assert!(problems.contains(&"img-src lists the remote origin https://example.org".to_owned()), "{problems:?}");
}

#[test]
fn csp_guard_reports_a_stale_exception() {
    let csp = TOY_CSP.replace("media-src 'self' holzfile: http://holzfile.localhost; ", "");

    let problems = csp_origin_problems(&csp, REMOTE_ORIGIN_EXCEPTIONS);

    assert_eq!(problems.len(), 1, "{problems:?}");
    let said = "the exception for http://holzfile.localhost in media-src matches nothing";
    assert!(problems[0].starts_with(said), "{problems:?}");
}

#[test]
fn csp_guard_reports_an_empty_reason() {
    let exceptions = [
        ("connect-src", "http://ipc.localhost", " "),
        ("img-src", "http://holzfile.localhost", "r"),
        ("media-src", "http://holzfile.localhost", "r"),
    ];

    let problems = csp_origin_problems(TOY_CSP, &exceptions);

    assert_eq!(problems, ["the exception for http://ipc.localhost in connect-src has no reason".to_owned()]);
}

#[test]
fn csp_guard_reports_an_unsafe_source() {
    for (from, to, said) in [
        ("style-src 'self'", "style-src 'self' 'unsafe-inline'", "style-src lists 'unsafe-inline'"),
        ("script-src 'self'", "script-src 'self' 'unsafe-eval'", "script-src lists 'unsafe-eval'"),
        ("font-src 'self'", "font-src 'self' data:", "font-src lists data:"),
        ("object-src 'none'", "object-src blob:", "object-src lists blob:"),
        ("connect-src 'self' ipc:", "connect-src 'self' ipc: ws: wss:", "connect-src lists ws:"),
        ("form-action 'none'", "form-action *", "form-action lists *"),
    ] {
        let problems = csp_origin_problems(&TOY_CSP.replace(from, to), REMOTE_ORIGIN_EXCEPTIONS);

        assert!(problems.contains(&said.to_owned()), "{to}: {problems:?}");
    }
}

#[test]
fn csp_guard_reports_a_default_src_that_is_not_self_alone() {
    for default in ["default-src 'self' https:", "default-src *", "default-src 'none'"] {
        let problems = csp_origin_problems(&TOY_CSP.replace("default-src 'self'", default), REMOTE_ORIGIN_EXCEPTIONS);

        assert!(problems.contains(&"default-src must be 'self' alone".to_owned()), "{default}: {problems:?}");
    }
    let without = TOY_CSP.replace("default-src 'self'; ", "");
    let problems = csp_origin_problems(&without, REMOTE_ORIGIN_EXCEPTIONS);
    assert!(problems.contains(&"default-src must be 'self' alone".to_owned()), "{problems:?}");
}

// ---- docs/config.md ---------------------------------------------------------------------------------------

/// The JSON of the fenced block that follows the marker `<!-- example: NAME -->` in `docs/config.md`.
fn documented_example(name: &str) -> String {
    let doc = read("docs/config.md");
    let marker = format!("<!-- example: {name} -->");
    let after = doc.split_once(&marker).unwrap_or_else(|| panic!("docs/config.md has no example {name}")).1;
    let fence = after.trim_start().strip_prefix("```json\n").unwrap_or_else(|| panic!("no json fence after {name}"));
    fence.split_once("\n```").unwrap_or_else(|| panic!("the fence of {name} is not closed")).0.to_owned()
}

#[test]
fn the_examples_of_config_md_load_cleanly_through_the_real_loaders() {
    let (settings, status) = Settings::from_json(&documented_example("settings.json"));
    assert_eq!(status, LoadStatus::Clean, "the settings example is not clean");
    assert_eq!(settings.theme, "Schiefer");
    assert_eq!(settings.keybindings.len(), 2);
    let (_, warnings) = Keybindings::resolve(&settings.keybindings);
    assert!(warnings.is_empty(), "the key binding example is refused: {warnings:?}");

    let dir = common::scratch_dir("policy-docs");
    let themes = dir.join("themes");
    fs::create_dir(&themes).expect("themes directory");
    fs::write(themes.join("moos.json"), documented_example("themes/moos.json")).expect("theme file");
    let (registry, warnings) = ThemeRegistry::load(&dir);
    fs::remove_dir_all(&dir).expect("remove scratch directory");
    assert!(warnings.is_empty(), "the theme example is skipped: {warnings:?}");
    assert!(registry.contains("Moos"), "the theme example is not listed");

    // The contrast guidance of the document, held for the example it carries.
    let theme = registry.get("Moos");
    let (t, c) = (&theme.terminal, &theme.chrome);
    let selected = blend(t.selection, t.selection_alpha, t.background);
    assert!(contrast(t.foreground, t.background) >= 7.0);
    assert!(contrast(t.foreground, selected) >= 3.0);
    assert!(contrast(t.ansi[8], t.background) >= 3.0 && contrast(t.cursor, t.background) >= 3.0);
    for i in (1..=7).chain(9..=15) {
        assert!(contrast(t.ansi[i], t.background) >= 4.5, "ANSI {i} on the background");
        assert!(contrast(t.ansi[i], selected) >= 3.0, "ANSI {i} on the selection");
    }
    assert!(contrast(c.ink, c.ground) >= 7.0 && contrast(c.ink_3, c.ground) >= 4.5);

    let (session, status) = Session::from_json(&documented_example("session.json"));
    assert_eq!(status, LoadStatus::Clean, "the session example is not clean");
    assert_eq!(session.cwds.len(), 1);
    assert!(session.window.is_some());
    assert_eq!(session.seen_version().map(|v| v.to_string()).as_deref(), Some("0.0.2"));

    let (local_network, status) = LocalNetwork::from_json(&documented_example("local_network.json"));
    assert_eq!(status, LoadStatus::Clean, "the local_network.json example is not clean");
    assert_eq!(local_network.choice, Choice::Requested);

    let (layout, status) = Layout::from_json(&documented_example("layout.json"));
    assert_eq!(status, LoadStatus::Clean, "the layout example is not clean");
    assert_eq!(layout.all_panes().len(), 2);

    let (ai, status) = AiConfig::from_json(&documented_example("ai.json"));
    assert_eq!(status, LoadStatus::Clean, "the ai.json example is not clean");
    assert_eq!(ai.profiles().len(), 3);
    assert!(ai.profiles()[0].key_set, "the first example profile says a key was saved");
    assert!(ai.is_acknowledged("https://openrouter.ai:443"), "the router address is acknowledged");
}

#[test]
fn config_md_names_every_setting_and_every_action() {
    let doc = read("docs/config.md");
    let defaults = serde_json::to_value(Settings::default()).expect("settings serialise");
    for key in defaults.as_object().expect("settings are an object").keys() {
        assert!(doc.contains(&format!("`{key}`")), "docs/config.md does not document the setting {key}");
    }
    for os in ["macos", "windows", "linux"] {
        for action in actions_for(os) {
            // Tab and workspace selection are one row each: `tab.select_1` to `_9`.
            let numbered =
                action.id.rsplit_once('_').is_some_and(|(_, n)| matches!(n, "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"));
            if numbered {
                continue;
            }
            let id = format!("`{}`", action.id);
            assert!(doc.contains(&id), "docs/config.md does not list the action {}", action.id);
            if let Some(default) = action.default.filter(|_| !action.id.contains("select_")) {
                // The row of the action names the default of every platform, so the two are on one line.
                let default = format!("`{default}`");
                assert!(
                    doc.lines().any(|line| line.contains(&id) && line.contains(&default)),
                    "docs/config.md does not list {default} for {} on {os}",
                    action.id
                );
            }
        }
    }
}

// ---- Markdown tables --------------------------------------------------------------------------------------

/// The cells of a Markdown table row, split at every `|` that is not escaped as `\|`, with the outer bars dropped and
/// each cell trimmed. `None` for a line that is not a table row.
fn table_cells(line: &str) -> Option<Vec<String>> {
    let line = line.trim();
    let inner = line.strip_prefix('|')?;
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut previous = ' ';
    for c in inner.chars() {
        if c == '|' && previous != '\\' {
            cells.push(cell.trim().to_owned());
            cell.clear();
        } else {
            cell.push(c);
        }
        previous = c;
    }
    cells.push(cell.trim().to_owned());
    Some(cells)
}

// ---- the operator guide ------------------------------------------------------------------------------------------

/// The sentences that `docs/server.md` must hold word for word, because the design decisions of the web build rest on them: what
/// a restart does, that there is one server on one volume, that one container is one trust domain, who makes the key, and what an
/// administrator can do with a person's secrets.
const GUIDE_SENTENCES: [&str; 5] = [
    "A server restart ends every pane.",
    "One server container or pod on one volume: the store is SQLite, never run a second one.",
    "One container serves one trust domain",
    "The server never makes a key; you make it with keygen and back it up apart from the data volume.",
    "An administrator can reset a person's secrets and can never read them.",
];

/// The text with every run of white space (a line break included) reduced to one space, so that a sentence wrapped over two
/// lines of the Markdown source still matches.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The required sentences that `doc` does not hold.
fn missing_guide_sentences(doc: &str) -> Vec<&'static str> {
    let flat = one_line(doc);
    GUIDE_SENTENCES.iter().copied().filter(|sentence| !flat.contains(sentence)).collect()
}

#[test]
fn the_operator_guide_holds_the_sentences_the_decisions_require() {
    let missing = missing_guide_sentences(&read("docs/server.md"));
    assert!(missing.is_empty(), "docs/server.md does not hold: {missing:?}");
}

#[test]
fn the_guide_check_sees_a_missing_sentence_and_reads_across_a_line_break() {
    let whole = GUIDE_SENTENCES.join("\n");
    assert!(missing_guide_sentences(&whole).is_empty());
    let wrapped = GUIDE_SENTENCES.join(" ").replace("never makes", "never\nmakes");
    assert!(missing_guide_sentences(&wrapped).is_empty(), "a sentence wrapped in the source still counts");
    let without = GUIDE_SENTENCES[1..].join("\n");
    assert_eq!(missing_guide_sentences(&without), [GUIDE_SENTENCES[0]]);
    let changed = whole.replace("never run a second one", "run a second one");
    assert_eq!(missing_guide_sentences(&changed), [GUIDE_SENTENCES[1]]);
}

/// The sentence that says what was done and what was not for the web build. The README, the configuration reference, the
/// architecture and the operator guide say it in these words.
const WEB_QUALIFIER: &str = "Built and tested against a test identity provider, virtual authenticators, the container tests and a Pebble certificate authority on the author's machines; not yet run against a real cluster, a real identity provider, hardware authenticators or real networks.";

/// The documents that carry the qualifier.
const WEB_QUALIFIER_DOCUMENTS: [&str; 4] = ["README.md", "docs/config.md", "docs/architecture.md", "docs/server.md"];

#[test]
fn the_web_qualifier_is_the_same_in_every_document_that_describes_the_web_build() {
    let flat_qualifier = one_line(WEB_QUALIFIER);
    let missing: Vec<&str> =
        WEB_QUALIFIER_DOCUMENTS.iter().copied().filter(|path| !one_line(&read(path)).contains(&flat_qualifier)).collect();
    assert!(missing.is_empty(), "these documents do not carry the qualifier of the web build word for word: {missing:?}");
    // No document claims what was not run.
    for path in WEB_QUALIFIER_DOCUMENTS {
        let flat = one_line(&read(path)).to_lowercase();
        for claim in ["tested on a cluster", "works with keycloak", "works with google", "passkeys work on", "verified on a cluster"] {
            assert!(!flat.contains(claim), "{path} says {claim:?}, which no one has run");
        }
    }
}

#[test]
fn the_readme_lists_the_server_guide_and_links_it_from_the_install_paragraph() {
    let readme = read("README.md");
    assert!(readme.contains("[Server guide](docs/server.md)"), "the documentation list or the install paragraph lacks the guide");
    assert!(one_line(&readme).contains("Install (server, Docker or Kubernetes)"), "README.md has no install paragraph for the server");
    assert!(root().join("docs/server.md").is_file());
}

// ---- the distribution page ---------------------------------------------------------------------------------

/// Wording that says a channel exists for the public. The page names every channel `not submitted` or `not built` until a
/// listing exists, so none of these may appear.
const DISTRIBUTION_CLAIMS: [&str; 3] = ["available now", "now live", "published on"];

/// The channels the page has a table row for, as the text a row starts with after its first bold mark.
const DISTRIBUTION_CHANNELS: [&str; 6] = ["GitHub", "Homebrew", "Flathub", "Microsoft Store", "Obtainium", "F-Droid"];

/// The relative file targets of the Markdown links in `text`: no address with a scheme, no mail link, no bare anchor, and
/// the fragment cut off.
fn relative_link_targets(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("](") {
        rest = &rest[at + 2..];
        let Some(end) = rest.find(')') else { break };
        let target = &rest[..end];
        rest = &rest[end..];
        let target = target.split('#').next().unwrap_or("");
        if target.is_empty() || target.contains("://") || target.starts_with("mailto:") {
            continue;
        }
        out.push(target.to_owned());
    }
    out
}

#[test]
fn distribution_page_states_what_is_true() {
    // The link reader first, on strings.
    assert_eq!(relative_link_targets("see [a](a.md), [b](b.md#x), [c](https://x.y/z), [d](#top), [e](mailto:a@b.c)"), ["a.md", "b.md"]);
    assert!(relative_link_targets("no link here (and a bracket] alone)").is_empty());

    let page = read("docs/distribution.md");
    let flat = one_line(&page);
    let lowered = flat.to_lowercase();

    // Nothing is called available or published; the statuses say what has not happened.
    assert!(flat.contains("not submitted"), "the page does not say `not submitted`");
    assert!(flat.contains("not built"), "the page does not say `not built`");
    for claim in DISTRIBUTION_CLAIMS {
        assert!(!lowered.contains(claim), "docs/distribution.md says {claim:?}, which claims that a channel exists");
    }

    // The three things that would cost money, the update decision and the Store name.
    assert!(flat.contains("Authenticode") || lowered.contains("code-signing certificate"), "the Windows certificate is not named");
    assert!(lowered.contains("notarization"), "Apple notarization is not named");
    assert!(lowered.contains("developer verification"), "Google's developer verification is not named");
    assert!(lowered.contains("has no update check"), "the page does not say that the app has no update check");
    assert!(flat.contains("decided at the Store sign-up"), "the Store publisher name is not marked as open");

    // A row for each channel, each with the same cells as the header and none empty.
    let rows: Vec<&str> = page.lines().filter(|line| line.starts_with('|')).collect();
    let header = rows.iter().find(|row| row.starts_with("| Channel |")).expect("the table has a header row");
    let width = header.matches('|').count();
    assert!(width >= 9, "the table lost columns: {header}");
    for channel in DISTRIBUTION_CHANNELS {
        let row = rows.iter().find(|row| row.starts_with(&format!("| **{channel}"))).unwrap_or_else(|| panic!("no table row for {channel}"));
        assert_eq!(row.matches('|').count(), width, "the row of {channel} has another number of cells than the header");
        for cell in row.trim_matches('|').split('|') {
            assert!(!cell.trim().is_empty(), "the row of {channel} has an empty cell");
        }
    }

    // Every link to a file resolves.
    let targets = relative_link_targets(&page);
    assert!(targets.iter().any(|t| t == "signing.md"), "the page lost its link to the signing page");
    for target in targets {
        assert!(root().join("docs").join(&target).exists(), "docs/distribution.md links to docs/{target}, which does not exist");
    }
}

// ---- no plan label in the public tree -----------------------------------------------------------------------

/// The first-party directories whose text files are public: the labels of the private planning tree stay out of them.
const PLAN_LABEL_DIRS: [&str; 16] = [
    "core",
    "ipc",
    "wsh",
    "host",
    "server",
    "spawn-helper",
    "plugins",
    "app/src",
    "app/src-tauri",
    "app/tests",
    "app/scripts",
    "docs",
    "scripts",
    "packaging",
    "assets",
    "tools",
];

/// The extensions of the text files that are scanned.
const PLAN_LABEL_EXTENSIONS: [&str; 22] = [
    "rs", "ts", "mjs", "cjs", "js", "css", "html", "md", "json", "toml", "sh", "zsh", "fish", "ps1", "swift", "yml", "yaml",
    "txt", "sse", "ndjson", "desktop", "xml",
];

/// Directory names that hold build output or vendored code and are never scanned.
const PLAN_LABEL_SKIPPED_DIRS: [&str; 7] = ["target", "node_modules", ".build", "dist", "dist-bench", "gen", "vendor"];

/// A label that is allowed in a file, as `(file, label, reason)`. An entry names a true false positive; it is never a way
/// to get a leaked label past the scan.
/// The three entries are byte ranges of a Range header test. The range is written in two pieces so that this file holds no label.
const PLAN_LABEL_ALLOWED: [(&str, &str, &str); 3] = [
    ("host/src/ranges.rs", concat!("1", "2-19"), "a byte range of a Range header test, not a label"),
    ("server/tests/files.rs", concat!("1", "2-19"), "a byte range of a Range header test, not a label"),
    ("app/src-tauri/src/files_protocol.rs", concat!("1", "6-19"), "a byte range of a Range header test, not a label"),
];

/// The labels of the private planning tree in `text`, as one-based line numbers and the label text. Four shapes: a plan id
/// (the two digits of a phase, a hyphen and two digits, alone: not inside a date, a longer number, a word, a version),
/// a threat id, the name of the phase directory, and a test or function name that carries a spike label. The plan id, the
/// threat id and the directory rules run for every phase of [`plan_label_phases`]; the spike rules run once per line.
fn plan_label_hits(text: &str) -> Vec<(usize, String)> {
    let phases = plan_label_phases();
    let spike = String::from("spike") + "_s";
    let spike_word = String::from("spike") + " S";
    let mut hits = Vec::new();
    // Every label starts with `<phase>-` (a plan id, a threat id after `T-`, a directory name) or with a spike prefix, so a line
    // that holds none of these needles cannot hold a label. The slow per-character scan below runs only on the other lines; in a
    // debug build it takes minutes over the whole tree otherwise.
    let needles: Vec<String> = phases.iter().map(|(phase, _)| format!("{phase}-")).collect();
    for (index, line) in text.lines().enumerate() {
        if !needles.iter().any(|n| line.contains(n.as_str())) && !line.contains(spike.as_str()) && !line.contains(spike_word.as_str()) {
            continue;
        }
        let number = index + 1;
        let chars: Vec<char> = line.chars().collect();
        let at = |i: usize, pattern: &str| -> bool {
            let want: Vec<char> = pattern.chars().collect();
            chars.len() >= i + want.len() && chars[i..i + want.len()] == want[..]
        };
        for i in 0..chars.len() {
            for (phase, directory) in &phases {
                let threat = format!("T-{phase}-");
                // A plan id: the phase, a hyphen and two digits.
                if at(i, &format!("{phase}-")) {
                    let before_ok = i == 0 || !(chars[i - 1].is_alphanumeric() || matches!(chars[i - 1], '-' | '_' | '.'));
                    let digits = i + 3 + 1 < chars.len() && chars[i + 3].is_ascii_digit() && chars[i + 4].is_ascii_digit();
                    let after_ok = !chars.get(i + 5).is_some_and(char::is_ascii_digit);
                    if before_ok && digits && after_ok {
                        hits.push((number, chars[i..i + 5].iter().collect()));
                    }
                }
                // A threat id: T, the phase and a digit.
                if at(i, &threat) && chars.get(i + threat.chars().count()).is_some_and(char::is_ascii_digit) {
                    hits.push((number, chars[i..i + threat.chars().count() + 1].iter().collect()));
                }
                // The name of the phase directory.
                if at(i, directory) {
                    hits.push((number, directory.clone()));
                }
            }
            // A spike label in a name or in words: the prefix, a digit from 1 to 5, and no letter or digit right after.
            for prefix in [&spike, &spike_word] {
                if at(i, prefix) {
                    let n = i + prefix.chars().count();
                    if chars.get(n).is_some_and(|c| ('1'..='5').contains(c))
                        && !chars.get(n + 1).is_some_and(|c| c.is_alphanumeric())
                    {
                        hits.push((number, chars[i..=n].iter().collect()));
                    }
                }
            }
        }
    }
    hits
}

/// The phases whose labels stay out of the public tree, as the two digits of the phase and the name of its directory.
/// Built from pieces so that this file holds no label.
fn plan_label_phases() -> Vec<(String, String)> {
    vec![
        (String::from("0") + "7", String::from("0") + "7-extras"),
        (String::from("0") + "8", String::from("0") + "8-" + "native" + "-integrationen"),
        (String::from("1") + "0", String::from("1") + "0-" + "politur"),
        (String::from("1") + "1", String::from("1") + "1-" + "web"),
        (String::from("1") + "3", String::from("1") + "3-" + "verteilung"),
        (String::from("1") + "4", String::from("1") + "4-" + "eigener" + "-fensterrahmen"),
        (String::from("1") + "2", String::from("1") + "2-" + "server" + "-sync-and-remote-sessions"),
        (String::from("1") + "5", String::from("1") + "5-" + "defects" + "-before-the-release-candidate"),
        (String::from("1") + "6", String::from("1") + "6-" + "server" + "-sessions-and-sign-in-polish"),
        (String::from("2") + "0", String::from("2") + "0-" + "calmer" + "-ui"),
        (String::from("1") + "7", String::from("1") + "7-" + "planning" + "-and-document-alignment"),
        (String::from("1") + "8", String::from("1") + "8-" + "release" + "-engineering"),
        (String::from("2") + "1", String::from("2") + "1-" + "engine" + "-1-1-0"),
    ]
}

/// Every text file of the first-party directories, and `README.md`, sorted. The walk is private to this guard: it skips
/// the directories of build output and vendored code by name.
fn plan_label_files() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !PLAN_LABEL_SKIPPED_DIRS.contains(&name.as_str()) {
                    walk(&path, out);
                }
            } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| PLAN_LABEL_EXTENSIONS.contains(&e)) {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    for dir in PLAN_LABEL_DIRS {
        walk(&root().join(dir), &mut out);
    }
    out.push(root().join("README.md"));
    out.sort();
    out
}

#[test]
fn no_public_file_carries_a_plan_label() {
    let mut problems = Vec::new();
    for path in plan_label_files() {
        // A file that is not UTF-8 is not text and is not scanned.
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let file = shown(&path);
        for (line, label) in plan_label_hits(&text) {
            if PLAN_LABEL_ALLOWED.iter().any(|(f, l, _)| *f == file && *l == label) {
                continue;
            }
            problems.push(format!("{file}:{line}: {label}"));
        }
    }
    assert!(problems.is_empty(), "labels of the private planning tree in the public files:\n{}", problems.join("\n"));
}

#[test]
fn the_plan_label_scan_sees_ids_threat_ids_phase_names_and_spike_names_and_skips_dates_and_longer_numbers() {
    // Every sample is built from pieces, so that this file holds no label itself. Each row runs for every phase.
    assert_eq!(plan_label_phases().len(), 13, "the phases whose labels stay out of the public tree");
    let second_name = String::from("native") + "-integrationen";
    let last_name = String::from("eigener") + "-fensterrahmen";
    let server_name = String::from("server") + "-sync-and-remote-sessions";
    let defects_name = String::from("defects") + "-before-the-release-candidate";
    let sessions_name = String::from("server") + "-sessions-and-sign-in-polish";
    let calmer_name = String::from("calmer") + "-ui";
    let engine_name = String::from("engine") + "-1-1-0";
    for (phase, name) in [
        (String::from("0") + "7", "extras"),
        (String::from("0") + "8", second_name.as_str()),
        (String::from("1") + "0", "politur"),
        (String::from("1") + "1", "web"),
        (String::from("1") + "3", "verteilung"),
        (String::from("1") + "4", last_name.as_str()),
        (String::from("1") + "2", server_name.as_str()),
        (String::from("1") + "5", defects_name.as_str()),
        (String::from("1") + "6", sessions_name.as_str()),
        (String::from("2") + "0", calmer_name.as_str()),
        (String::from("2") + "1", engine_name.as_str()),
    ] {
        let id = format!("{phase}-{}", 12);
        let hit = |text: &str| plan_label_hits(text).into_iter().map(|(_, label)| label).collect::<Vec<_>>();
        assert_eq!(hit(&id), [id.clone()], "an id alone ({phase})");
        assert_eq!(hit(&format!("see ({id})")), [id.clone()], "an id in parentheses ({phase})");
        assert_eq!(hit(&format!("{id} starts the line")), [id.clone()], "an id at the start ({phase})");
        assert_eq!(hit(&format!("ends the line {id}")), [id.clone()], "an id at the end ({phase})");
        assert!(hit(&format!("on 2026-{id}")).is_empty(), "inside a date ({phase})");
        assert!(hit(&format!("x{id}")).is_empty(), "after a letter ({phase})");
        assert!(hit(&format!("5{id}")).is_empty(), "after a digit ({phase})");
        assert!(hit(&format!("{id}3")).is_empty(), "before a third digit ({phase})");
        assert!(hit(&format!("1.{id}")).is_empty(), "after a dot ({phase})");
        assert!(hit(&format!("a_{id}")).is_empty(), "after an underscore ({phase})");
        assert!(hit(&format!("{phase}-x")).is_empty(), "a hyphen and a letter ({phase})");
        assert!(hit(&format!("v{phase}.1")).is_empty(), "a version number ({phase})");
        let threat = format!("T-{phase}-024");
        assert_eq!(hit(&format!("a bound ({threat})")), [format!("T-{phase}-0")], "a threat id ({phase})");
        assert!(hit(&format!("T-{phase}-SC")).is_empty(), "the reserved threat name has no digit ({phase})");
        let directory = format!("{phase}-{name}");
        assert_eq!(hit(&format!("the folder {directory}/")), [directory.clone()], "the phase directory ({phase})");
        assert_eq!(plan_label_hits(&format!("one\ntwo {id}\nthree")), [(2, id)], "the line number is one-based ({phase})");
    }
    // The shapes of the first phase and the spike labels are unchanged: only these thirteen phases, nothing in between.
    let other = String::from("0") + "9";
    assert!(plan_label_hits(&format!("{other}-12 and T-{other}-1 and {other}-extras")).is_empty(), "a phase that is no label");
    let hit = |text: &str| plan_label_hits(text).into_iter().map(|(_, label)| label).collect::<Vec<_>>();
    let spike = String::from("spike") + "_s";
    assert_eq!(hit(&format!("fn {spike}1_first_delta()")), [format!("{spike}1")], "a spike name with a tail");
    assert_eq!(hit(&format!("fn round_trip_{spike}5()")), [format!("{spike}5")], "a spike name at the end");
    assert!(hit(&format!("{spike}6_x")).is_empty(), "a digit that is no spike");
    assert!(hit(&format!("{spike}10_x")).is_empty(), "a longer number");
    assert!(hit(&format!("{spike}a_x")).is_empty(), "a letter after the prefix");
    assert!(hit(&(String::from("spike") + "_report")).is_empty(), "a plain spike prefix");
    let words = String::from("spike") + " S";
    assert_eq!(hit(&format!("the {words}1 numbers")), [format!("{words}1")], "a spike label written as words");
    assert!(hit(&format!("the {words}6 numbers")).is_empty(), "a spike word with another digit");
    // A line that holds labels of both phases reports both.
    let both = format!("{}-01 and {}-02", String::from("0") + "7", String::from("0") + "8");
    assert_eq!(hit(&both).len(), 2, "two phases on one line");
    let nine = format!(
        "{both} and {}-03 and {}-04 and {}-05 and {}-06 and {}-07 and {}-08 and {}-09 and {}-10",
        String::from("1") + "1",
        String::from("1") + "0",
        String::from("1") + "3",
        String::from("1") + "4",
        String::from("1") + "2",
        String::from("1") + "5",
        String::from("1") + "6",
        String::from("2") + "0"
    );
    assert_eq!(hit(&nine).len(), 10, "ten phases on one line");
}

#[test]
fn the_plan_label_scan_knows_the_alignment_and_release_phases() {
    // Built from pieces, so that this file holds no label. The two newest phases are in the guard.
    let hit = |text: &str| plan_label_hits(text).into_iter().map(|(_, label)| label).collect::<Vec<_>>();
    for (phase, name) in [
        (String::from("1") + "7", String::from("planning") + "-and-document-alignment"),
        (String::from("1") + "8", String::from("release") + "-engineering"),
    ] {
        let id = format!("{phase}-01");
        assert_eq!(hit(&format!("see ({id})")), [id.clone()], "a plan id ({phase})");
        let threat = format!("T-{phase}-01");
        assert_eq!(hit(&format!("a bound ({threat})")), [format!("T-{phase}-0")], "a threat id ({phase})");
        let directory = format!("{phase}-{name}");
        assert_eq!(hit(&format!("the folder {directory}/")), [directory.clone()], "the phase directory ({phase})");
        assert!(hit(&format!("released on 2026-{phase}-17")).is_empty() && hit("released on 2026-12-17").is_empty(), "a date ({phase})");
        assert!(hit(&format!("{phase}-123")).is_empty(), "a longer number ({phase})");
    }
}

// ---- the planning and the local tooling stay private -----------------------------------------------------

/// The paths of a `git ls-files -z` listing (NUL separated) that belong in the private planning repository or on the
/// owner's machine: the instruction file `CLAUDE.md` at the root, and every path with a component named `.planning` or
/// `.claude`, in listing order. Empty entries are skipped; a near miss (`docs/CLAUDE.md`, `planning/x`,
/// `docs/x.planning.md`, `claude/x`) is not flagged.
fn tracked_planning_paths(listing: &str) -> Vec<String> {
    listing
        .split('\0')
        .filter(|path| !path.is_empty())
        .filter(|path| *path == "CLAUDE.md" || path.split('/').any(|part| part == ".planning" || part == ".claude"))
        .map(String::from)
        .collect()
}

#[test]
fn planning_documents_check_flags_the_planning_tree_and_the_local_tooling() {
    let listing = [
        "Cargo.toml",
        "CLAUDE.md",
        "docs/design.md",
        ".planning",
        ".planning/notes.md",
        "app/.planning/x",
        "docs/CLAUDE.md",
        "planning/x",
        "docs/x.planning.md",
        "",
        ".claude/settings.local.json",
        "claude/x",
        "app/.claude/x",
    ]
    .join("\0");
    assert_eq!(
        tracked_planning_paths(&listing),
        ["CLAUDE.md", ".planning", ".planning/notes.md", "app/.planning/x", ".claude/settings.local.json", "app/.claude/x"],
        "each case is flagged, in listing order, and no near miss is"
    );
    assert!(tracked_planning_paths("").is_empty(), "an empty listing flags nothing");
    assert!(tracked_planning_paths("Cargo.toml\0docs/design.md\0").is_empty(), "a clean listing flags nothing");
}

#[test]
fn planning_documents_are_not_tracked_in_the_public_tree() {
    let out = std::process::Command::new("git").arg("-C").arg(root()).args(["ls-files", "-z"]).output().expect("git runs");
    assert!(out.status.success(), "git ls-files failed: {}", String::from_utf8_lossy(&out.stderr));
    let listing = String::from_utf8(out.stdout).expect("file names are UTF-8");
    // A repository shell with an empty index lists nothing and must not pass: the workspace manifest is tracked.
    assert!(listing.split('\0').any(|p| p == "Cargo.toml"), "git ls-files lists no Cargo.toml: an empty index checks nothing");
    let tracked = tracked_planning_paths(&listing);
    assert!(
        tracked.is_empty(),
        "these tracked paths belong in the private planning repository or on the owner's machine, not in the public tree:\n{}",
        tracked.join("\n")
    );
}

// ---- the architecture and the golden of the protocol ----------------------------------------------------------

/// The golden of the app protocol, parsed.
fn protocol_golden() -> serde_json::Value {
    serde_json::from_str(&read("app/tests/fixtures/protocol.json")).expect("protocol.json is JSON")
}

/// The text of a Markdown section: from the line that starts with `heading_start` up to, not including, the next line that
/// starts with two hash signs and a space. Empty when no line starts with it.
fn markdown_section(doc: &str, heading_start: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in doc.lines() {
        if inside && line.starts_with("## ") {
            break;
        }
        if !inside && line.starts_with(heading_start) {
            inside = true;
        }
        if inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[test]
fn architecture_md_states_the_command_and_event_counts_of_the_golden() {
    let golden = protocol_golden();
    let commands = golden["commands"].as_object().expect("the golden has an object of commands").len();
    let events = golden["events"]["names"].as_array().expect("the golden lists the event names").len();
    let section = markdown_section(&read("docs/architecture.md"), "## 6.");
    assert!(!section.is_empty(), "docs/architecture.md has no section 6");
    let sentence = format!("set of {commands} commands and {events} events");
    assert!(
        section.contains(&sentence),
        "section 6 of docs/architecture.md must say `{sentence}` (the golden has {commands} commands and {events} events)"
    );
}

/// The text a command is written as in section 6 of the architecture: the name in backticks, with its argument names in
/// parentheses, joined by a comma and a space in the golden's order, when it has any.
fn documented_command(name: &str, arguments: &[String]) -> String {
    if arguments.is_empty() {
        format!("`{name}`")
    } else {
        format!("`{name}({})`", arguments.join(", "))
    }
}

#[test]
fn architecture_md_names_every_ai_command_and_event_as_the_golden_has_them() {
    let golden = protocol_golden();
    let section = markdown_section(&read("docs/architecture.md"), "## 6.");
    let mut missing = Vec::new();
    let commands = golden["commands"].as_object().expect("the golden has an object of commands");
    for (name, arguments) in commands {
        if !(name.starts_with("ai_") || name == "markdown_render") {
            continue;
        }
        let arguments: Vec<String> = arguments
            .as_array()
            .expect("a command lists its argument names")
            .iter()
            .map(|a| a.as_str().expect("an argument name").to_owned())
            .collect();
        let written = documented_command(name, &arguments);
        if !section.contains(&written) {
            missing.push(written);
        }
    }
    for name in golden["events"]["names"].as_array().expect("the golden lists the event names") {
        let written = format!("`{}`", name.as_str().expect("an event name"));
        if !section.contains(&written) {
            missing.push(written);
        }
    }
    assert!(missing.is_empty(), "section 6 of docs/architecture.md does not name, as the golden has them: {missing:?}");
}

// ---- the integrations: no shell, the protocol names, the wording of the design ------------------------------------

/// The words that no integration source may hold in code: a shell named to run a string, and the Windows call that
/// passes a raw command line. Compared on the lower-cased line; every one is a way for a name from a profile or a
/// cluster to be parsed by something other than the tool.
const INTEGRATION_SHELL_TOKENS: [&str; 6] = ["sh -c", "/bin/sh", "cmd /c", "cmd.exe", "powershell", "raw_arg"];

/// A spawn that names its program as a literal: the program of an integration comes from the detector, never from a
/// string in the source (a bare name would be looked up on a `PATH` that anything can put a file on).
const INTEGRATION_LITERAL_SPAWNS: [&str; 2] = ["Command::new(", "CommandBuilder::new("];

/// The label of a literal spawn in a report.
const INTEGRATION_LITERAL_LABEL: &str = "a literal program name";

/// A hit that is allowed in an integration source, as `(file, token, reason)`. It is empty: an entry needs a file, a
/// token, a reason and a real hit, and a stale entry fails the guard.
const INTEGRATION_SPAWN_ALLOWED: [(&str, &str, &str); 0] = [];

/// `(line, token)` for every spawn by a literal program name and every shell word in the code of `source`: comments and
/// the test module are not code that ships. A spawn is a literal when a quote (also `r"`, `r#"` and `b"`) follows the
/// opening parenthesis, even on the next line.
fn integration_spawn_hits(source: &str) -> Vec<(usize, &'static str)> {
    let code = without_comments(production_part(source), Syntax::Rust);
    let mut hits = Vec::new();
    for (index, line) in code.lines().enumerate() {
        let lower = line.to_lowercase();
        for token in INTEGRATION_SHELL_TOKENS {
            if contains_token(&lower, token) {
                hits.push((index + 1, token));
            }
        }
    }
    for spawn in INTEGRATION_LITERAL_SPAWNS {
        let mut from = 0;
        while let Some(found) = code[from..].find(spawn) {
            let start = from + found;
            let after = &code[start + spawn.len()..];
            let argument = after.trim_start();
            let literal = argument.starts_with('"')
                || argument.starts_with("r\"")
                || argument.starts_with("r#")
                || argument.starts_with("b\"");
            let word_start = code[..start].chars().next_back().is_none_or(|c| !(is_word(c) || c == '_'));
            if literal && word_start {
                hits.push((code[..start].matches('\n').count() + 1, INTEGRATION_LITERAL_LABEL));
            }
            from = start + spawn.len();
        }
    }
    hits.sort();
    hits
}

/// What is wrong with the integration sources, one sentence each: a hit that no entry of `allowed` names, an entry
/// without a reason, and an entry that no real hit matches (stale). `files` are `(shown path, source text)`.
fn integration_spawn_problems(files: &[(String, String)], allowed: &[(&str, &str, &str)]) -> Vec<String> {
    let mut hits: Vec<(String, usize, &str)> = Vec::new();
    for (file, source) in files {
        hits.extend(integration_spawn_hits(source).into_iter().map(|(line, token)| (file.clone(), line, token)));
    }
    let mut problems = Vec::new();
    for (file, line, token) in &hits {
        if !allowed.iter().any(|(f, t, _)| f == file && t == token) {
            problems.push(format!("{file}:{line}: {token}"));
        }
    }
    for (file, token, reason) in allowed {
        if reason.trim().is_empty() {
            problems.push(format!("the allowed hit {token} in {file} has no reason: say why it is no shell or name"));
        }
        if !hits.iter().any(|(f, _, t)| f == file && t == token) {
            problems.push(format!(
                "the allowed hit {token} in {file} matches nothing: it is stale, remove it from \
                 INTEGRATION_SPAWN_ALLOWED"
            ));
        }
    }
    problems
}

/// The Rust files of the integrations that ship: every `.rs` file below `core/src/integrate` and the shell side file,
/// minus the declared out-of-line test modules. There may be none yet.
fn integration_source_files() -> Vec<PathBuf> {
    let mut files = files_below("core/src/integrate", &["rs"]);
    for host in ["host/src/integrate_host.rs", "app/src-tauri/src/integrate_host.rs"] {
        let host = root().join(host);
        if host.is_file() {
            files.push(host);
        }
    }
    files.retain(|file| !is_declared_test_module(file));
    files.sort();
    files
}

#[test]
fn integration_sources_spawn_nothing_through_a_shell() {
    let files: Vec<(String, String)> = integration_source_files()
        .iter()
        .map(|file| {
            let relative = shown(file);
            let source = fs::read_to_string(file).unwrap_or_else(|e| panic!("cannot read {relative}: {e}"));
            (relative, source)
        })
        .collect();
    let problems = integration_spawn_problems(&files, &INTEGRATION_SPAWN_ALLOWED);
    assert!(
        problems.is_empty(),
        "an integration source starts a program through a shell or by a bare name: build the argument list from the \
         detected binary; name a hit in INTEGRATION_SPAWN_ALLOWED only with a reason:\n  {}",
        problems.join("\n  ")
    );
}

#[test]
fn the_integration_source_guard_reports_a_literal_spawn_a_shell_word_and_a_raw_argument() {
    let toy = |source: &str| vec![(String::from("core/src/integrate/toy.rs"), source.to_owned())];
    let problems = |source: &str| integration_spawn_problems(&toy(source), &[]);
    assert_eq!(
        problems("fn run() { Command::new(\"kubectl\"); }"),
        ["core/src/integrate/toy.rs:1: a literal program name"],
        "a literal program name"
    );
    assert_eq!(
        problems("fn run() {\n    let mut c = Command::new(\n        \"git\",\n    );\n}"),
        ["core/src/integrate/toy.rs:2: a literal program name"],
        "a literal on the next line is found, and the line is that of the call"
    );
    assert_eq!(problems("let c = Command::new(r#\"az\"#);").len(), 1, "a raw string literal");
    assert!(problems("let c = Command::new(program);").is_empty(), "a program from the detector is fine");
    assert!(problems("let c = MyCommand::new(\"x\");").is_empty(), "a longer name is no spawn");
    assert_eq!(problems("let args = [\"sh -c\", script];"), ["core/src/integrate/toy.rs:1: sh -c"], "a shell string");
    assert_eq!(problems("let p = \"/bin/sh\";").len(), 1, "the path of a shell");
    assert_eq!(problems("let p = \"cmd /c\";").len(), 1, "the Windows shell with its switch");
    assert_eq!(problems("let p = \"CMD.EXE\";").len(), 1, "the Windows shell, any case");
    assert_eq!(problems("let p = \"PowerShell\";").len(), 1, "the other Windows shell, any case");
    assert_eq!(problems("use std::os::windows::process::CommandExt; c.raw_arg(x);").len(), 1, "a raw command line");
    assert!(problems("let p = \"/bin/shell\"; let q = \"ssh -cipher\";").is_empty(), "a longer word is no shell");
    // A pod's own shell is separate elements of one argument list, never one string: no hit.
    assert!(problems("let tail = [\"--\", \"sh\", \"-c\", POD_SCRIPT];").is_empty(), "separate elements");
    // A comment and the test module are not code that ships.
    assert!(problems("// never Command::new(\"x\") or sh -c\n/* raw_arg */ fn f() {}").is_empty(), "comments");
    assert!(
        problems("fn f() {}\n\n#[cfg(test)]\nmod tests {\n    fn t() { Command::new(\"sh\"); }\n}").is_empty(),
        "the test module"
    );
}

#[test]
fn the_integration_source_guard_accepts_an_entry_with_a_real_hit_and_reports_a_stale_one_and_an_empty_reason() {
    let files = vec![(String::from("core/src/integrate/toy.rs"), String::from("let p = \"/bin/sh\";"))];
    let allowed = [("core/src/integrate/toy.rs", "/bin/sh", "a test rig constant, unreachable from a profile")];
    let accepted = integration_spawn_problems(&files, &allowed);
    assert!(accepted.is_empty(), "an entry with a file, a token, a reason and a hit: {accepted:?}");
    let stale = [("core/src/integrate/other.rs", "cmd.exe", "a reason")];
    let problems = integration_spawn_problems(&files, &stale);
    assert_eq!(problems.len(), 2, "the hit is unlisted and the entry is stale: {problems:?}");
    assert!(problems.iter().any(|p| p.contains("stale")), "{problems:?}");
    let bare = [("core/src/integrate/toy.rs", "/bin/sh", "  ")];
    let problems = integration_spawn_problems(&files, &bare);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("no reason"), "{problems:?}");
    assert!(INTEGRATION_SPAWN_ALLOWED.is_empty(), "the allow-list is empty until a real hit needs an entry");
}

/// The commands that start with `integration_` and the event `integration` that the golden has, as section 6 of the
/// architecture must write them (the command with its argument names, the event in backticks): the ones it does not.
fn integration_names_missing(golden: &serde_json::Value, section: &str) -> Vec<String> {
    let mut missing = Vec::new();
    if let Some(commands) = golden["commands"].as_object() {
        for (name, arguments) in commands.iter().filter(|(name, _)| name.starts_with("integration_")) {
            let arguments: Vec<String> = arguments
                .as_array()
                .expect("a command lists its argument names")
                .iter()
                .map(|a| a.as_str().expect("an argument name").to_owned())
                .collect();
            let written = documented_command(name, &arguments);
            if !section.contains(&written) {
                missing.push(written);
            }
        }
    }
    let events = golden["events"]["names"].as_array();
    let has_event = events.is_some_and(|names| names.iter().any(|n| n.as_str() == Some("integration")));
    if has_event && !section.contains("`integration`") {
        missing.push(String::from("`integration`"));
    }
    missing
}

#[test]
fn architecture_md_names_every_integration_command_and_the_integration_event_as_the_golden_has_them() {
    let section = markdown_section(&read("docs/architecture.md"), "## 6.");
    assert!(!section.is_empty(), "docs/architecture.md has no section 6");
    let missing = integration_names_missing(&protocol_golden(), &section);
    assert!(missing.is_empty(), "section 6 of docs/architecture.md does not name, as the golden has them: {missing:?}");
}

#[test]
fn the_integration_names_guard_lists_a_command_and_an_event_the_section_lacks() {
    let golden = serde_json::json!({
        "commands": { "integration_run": ["tool", "verb"], "integration_cancel": ["ticket"], "paste": ["pane"] },
        "events": { "names": ["frame", "integration"] }
    });
    let bare = "## 6. The app protocol\n\n`paste(pane)` and `frame` only.\n";
    assert_eq!(
        integration_names_missing(&golden, bare),
        ["`integration_cancel(ticket)`", "`integration_run(tool, verb)`", "`integration`"],
        "all three are listed"
    );
    let full = "`integration_run(tool, verb)`, `integration_cancel(ticket)` and the event `integration`.";
    assert!(integration_names_missing(&golden, full).is_empty(), "as the golden has them");
    let wrong = "`integration_run(verb, tool)`, `integration_cancel(ticket)` and `integration`.";
    let order = integration_names_missing(&golden, wrong);
    assert_eq!(order, ["`integration_run(tool, verb)`"], "the argument order counts");
    let none = serde_json::json!({ "commands": { "paste": ["pane"] }, "events": { "names": ["frame"] } });
    assert!(integration_names_missing(&none, bare).is_empty(), "a golden without integration names asks for none");
}

/// What is wrong with a section 9 text: it says the tools run on the active connection, or that they work on remote
/// hosts too. That was the first sketch; the integrations run on this computer only, and a document that says otherwise
/// misleads the next change. Whitespace is folded, so a line break inside a phrase does not hide it.
fn integration_wording_problems(section: &str) -> Vec<String> {
    let text = section.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut problems = Vec::new();
    if text.contains("work on remote hosts too") {
        problems.push(String::from("it says the integrations work on remote hosts too"));
    }
    let mut from = 0;
    while let Some(found) = text[from..].find("on the active") {
        let start = from + found + "on the active".len();
        let rest = text[start..].trim_start_matches([' ', '`']);
        if rest.starts_with("Connection") {
            problems.push(String::from("it says the tools run on the active connection"));
            break;
        }
        from = start;
    }
    problems
}

#[test]
fn architecture_md_section_9_does_not_say_the_tools_run_on_the_active_connection() {
    let section = markdown_section(&read("docs/architecture.md"), "## 9.");
    assert!(!section.is_empty(), "docs/architecture.md has no section 9");
    let problems = integration_wording_problems(&section);
    assert!(
        problems.is_empty(),
        "section 9 of docs/architecture.md describes the first sketch, not the design: {problems:?}"
    );
}

#[test]
fn the_integration_wording_guard_sees_the_old_sentence_and_its_key_phrases() {
    let old = "## 9. Integrations\n\nThey run the tool as a child process\non the active `Connection`, so they \
               work on\nremote hosts too, and their credentials come from `SecretStore`.\n";
    let problems = integration_wording_problems(old);
    assert_eq!(problems.len(), 2, "both key phrases, even across line breaks: {problems:?}");
    assert_eq!(integration_wording_problems("They run on the active Connection.").len(), 1, "without backticks");
    assert_eq!(integration_wording_problems("They work on remote hosts too.").len(), 1, "the second phrase alone");
    let new = "The tools run on this computer only; the active pane picks the context, and a connection is never used.";
    assert!(integration_wording_problems(new).is_empty(), "the decided design reads clean");
    assert!(integration_wording_problems("on the active pane, on the active tab").is_empty(), "another noun");
}

// ---- the integrations in the architecture, the design and the configuration guide -------------------------------------

/// What is wrong with section 9 of the architecture as a statement of what is built: it has no subsection titled
/// `Integrations (built)`, it still says planned, or it leaves out the sentence that says what the integrations were
/// tested against. Whitespace is folded, so a line break inside a phrase does not hide it.
fn integration_status_problems(section: &str) -> Vec<String> {
    let text = section.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut problems = Vec::new();
    if !text.contains("Integrations (built)") {
        problems.push(String::from("it has no subsection titled `Integrations (built)`"));
    }
    if text.contains("Integrations (planned)") {
        problems.push(String::from("it still says `Integrations (planned)`"));
    }
    if text.contains("Status: planned") || text.contains("is built yet") {
        problems.push(String::from("it still says that nothing is built"));
    }
    if !text.contains("tested against fake tools and recorded fixtures") {
        problems.push(String::from("it leaves out `tested against fake tools and recorded fixtures`"));
    }
    problems
}

#[test]
fn architecture_section_9_is_marked_built_with_the_qualifier() {
    let section = markdown_section(&read("docs/architecture.md"), "## 9.");
    assert!(!section.is_empty(), "docs/architecture.md has no section 9");
    let problems = integration_status_problems(&section);
    assert!(problems.is_empty(), "section 9 of docs/architecture.md: {problems:?}");
}

#[test]
fn the_status_guard_sees_a_planned_section_and_a_missing_qualifier() {
    let planned = "## 9. Integrations\n\n### Integrations (planned)\n\nStatus: planned. Nothing in this subsection is built yet.\n";
    assert_eq!(integration_status_problems(planned).len(), 4, "{:?}", integration_status_problems(planned));
    let bare = "## 9. Integrations\n\n### Integrations (built)\n\nThey are built.\n";
    assert_eq!(integration_status_problems(bare), ["it leaves out `tested against fake tools and recorded fixtures`"]);
    let built = "### Integrations (built)\n\nThey are built and tested against fake tools\nand recorded fixtures.\n";
    assert!(integration_status_problems(built).is_empty(), "a line break inside the phrase");
}

/// The design images of the integrations: `docs/design.md` names each, and each file is below `docs/design/`.
const INTEGRATION_DESIGN_IMAGES: [&str; 6] = [
    "integration-block.png",
    "integration-states.png",
    "integration-context.png",
    "integration-confirm.png",
    "integration-confirm-states.png",
    "integration-profiles.png",
];

/// What is wrong with the images of the integrations: one the document does not name and one that does not exist.
fn integration_image_problems(doc: &str, exists: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut problems = Vec::new();
    for name in INTEGRATION_DESIGN_IMAGES {
        if !doc.contains(&format!("design/{name}")) {
            problems.push(format!("docs/design.md does not name {name}"));
        }
        if !exists(name) {
            problems.push(format!("docs/design/{name} does not exist"));
        }
    }
    problems
}

#[test]
fn design_md_names_every_integration_image_and_the_files_exist() {
    let exists = |name: &str| root().join("docs/design").join(name).is_file();
    let problems = integration_image_problems(&read("docs/design.md"), &exists);
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn the_image_guard_reports_an_unnamed_image_and_a_missing_file() {
    let doc = "| ![](design/integration-block.png) |\n| ![](design/integration-states.png) |\n";
    let only_block = |name: &str| name == "integration-block.png";
    let problems = integration_image_problems(doc, &only_block);
    assert!(problems.contains(&"docs/design.md does not name integration-profiles.png".to_owned()), "{problems:?}");
    assert!(problems.contains(&"docs/design/integration-states.png does not exist".to_owned()), "{problems:?}");
    assert!(!problems.iter().any(|p| p.contains("integration-block.png")), "the block image is fine: {problems:?}");
    let all = INTEGRATION_DESIGN_IMAGES.map(|name| format!("![](design/{name})")).join("\n");
    assert!(integration_image_problems(&all, &|_| true).is_empty(), "everything named and present");
}

/// The words `docs/config.md` must hold about the integrations: the files, the two schemas, the two action ids in
/// backticks and the link to the schema of the profile file.
const INTEGRATION_CONFIG_WORDS: [&str; 10] = [
    "integrations.json",
    "integration_local.json",
    "pane_integrations.json",
    "pane_launches.json",
    "integrations.schema.json",
    "integration-view.schema.json",
    "`integration.context`",
    "`integration.profiles`",
    "(integrations.schema.json)",
    "(integration-view.schema.json)",
];

/// What the configuration guide leaves out about the integrations, one entry for each missing word.
fn integration_config_problems(doc: &str) -> Vec<String> {
    INTEGRATION_CONFIG_WORDS
        .iter()
        .filter(|word| !doc.contains(**word))
        .map(|word| format!("docs/config.md does not contain {word}"))
        .collect()
}

/// Loads `integrations.json` from the marked example `name` of `docs/config.md` in a scratch folder: the profiles, the
/// notes of the loader and whether the folder then holds `integrations.json.bad`.
fn load_documented_profiles(name: &str) -> (IntegrationProfiles, Vec<String>, bool) {
    let dir = common::scratch_dir("policy-integrations");
    fs::write(dir.join("integrations.json"), documented_example(name)).expect("the example file");
    let (profiles, notes) = IntegrationProfiles::load(&dir);
    let bad = dir.join("integrations.json.bad").is_file();
    fs::remove_dir_all(&dir).expect("remove scratch directory");
    (profiles, notes, bad)
}

#[test]
fn config_md_documents_the_integration_files_and_schemas() {
    let doc = read("docs/config.md");
    let problems = integration_config_problems(&doc);
    assert!(problems.is_empty(), "{problems:?}");
    for schema in ["docs/integrations.schema.json", "docs/integration-view.schema.json"] {
        assert!(root().join(schema).is_file(), "{schema} does not exist");
    }

    // The profile examples are judged by the real loader, so a rule that changes fails here.
    let (profiles, notes, bad) = load_documented_profiles("integrations/profile.json");
    assert!(notes.is_empty() && !bad, "the profile example is refused: {notes:?}");
    assert_eq!(profiles.items.len(), 1, "the profile example holds one profile");
    let (profiles, notes, bad) = load_documented_profiles("integrations/production.json");
    assert!(notes.is_empty() && !bad, "the production example is refused: {notes:?}");
    assert_eq!(profiles.items.len(), 2, "the production example holds a Kubernetes and an Azure profile");
    assert!(
        profiles.items.iter().any(|profile| profile.production) && profiles.items.iter().any(|profile| profile.isolated),
        "one profile is marked production and one is isolated"
    );
    let (profiles, notes, bad) = load_documented_profiles("integrations/refused.json");
    assert_eq!(notes.len(), 1, "the refused example gives one note: {notes:?}");
    assert!(profiles.items.is_empty(), "a refused file is not half applied");
    assert!(bad, "a refused file is kept as integrations.json.bad");
}

#[test]
fn the_config_guard_lists_what_a_document_leaves_out() {
    let problems = integration_config_problems("`integration.context` and integrations.json only");
    assert!(problems.contains(&"docs/config.md does not contain integration_local.json".to_owned()), "{problems:?}");
    assert!(problems.contains(&"docs/config.md does not contain `integration.profiles`".to_owned()), "{problems:?}");
    assert!(!problems.iter().any(|p| p.ends_with("contain `integration.context`")), "{problems:?}");
    let full = INTEGRATION_CONFIG_WORDS.join(" ");
    assert!(integration_config_problems(&full).is_empty(), "every word present");
}

// ---- the test targets the documents name ----------------------------------------------------------------------

/// The words that follow `--test ` (with the space) in `doc`: letters, digits and underscores. `--test-threads` has no
/// space after `--test` and is not read.
fn documented_test_targets(doc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = doc;
    while let Some(at) = rest.find("--test ") {
        rest = &rest[at + "--test ".len()..];
        let word: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if !word.is_empty() {
            out.push(word);
        }
    }
    out
}

/// Whether a test target of that name exists in one of the crates that have integration tests.
fn test_target_exists(name: &str) -> bool {
    [
        "core/tests",
        "ipc/tests",
        "wsh/tests",
        "host/tests",
        "server/tests",
        "spawn-helper/tests",
        "app/src-tauri/tests",
        "plugins/apple-ai/tests",
    ]
    .iter()
    .any(|dir| {
        let base = root().join(dir);
        base.join(format!("{name}.rs")).is_file() || base.join(name).join("mod.rs").is_file()
    })
}

/// The public documents that carry text for people: `docs/*.md` (not the design folder) and the readme.
fn public_documents() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(root().join("docs"))
        .expect("docs/ exists")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("md"))
        .collect();
    out.push(root().join("README.md"));
    out.sort();
    out
}

#[test]
fn documented_commands_name_only_test_targets_that_exist() {
    let mut problems = Vec::new();
    for path in public_documents() {
        let text = fs::read_to_string(&path).expect("a document is UTF-8");
        for word in documented_test_targets(&text) {
            if !test_target_exists(&word) {
                problems.push(format!("{} names the test target `{word}`, which does not exist", shown(&path)));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn the_test_target_scan_reads_the_word_after_dash_dash_test_and_ignores_test_threads() {
    let doc = "run `cargo test -p x --test project_policy -- --test-threads 1` and `--test ai_http`, then `--test` alone,\n\
               and --test  spaced and `--test budget`.";
    assert_eq!(documented_test_targets(doc), ["project_policy", "ai_http", "budget"]);
    assert!(test_target_exists("project_policy"));
    assert!(test_target_exists("live"), "a target of the Apple crate");
    assert!(!test_target_exists("no_such_target_anywhere"));
}

// ---- hidden characters in the documents ------------------------------------------------------------------------

/// Ranges of code points that no document should hold, each as `(first, last)`: the C0 controls (the line feed, the
/// carriage return and the tab are allowed and checked apart), the delete character and the C1 controls, the soft hyphen,
/// the Arabic letter mark, the zero-width and direction marks, the embedding and override controls, the word joiner and
/// the isolates, the byte order mark and the tag block.
const HIDDEN_RANGES: [(u32, u32); 10] = [
    (0x00, 0x1F),
    (0x7F, 0x7F),
    (0x80, 0x9F),
    (0xAD, 0xAD),
    (0x061C, 0x061C),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2069),
    (0xFEFF, 0xFEFF),
    (0xE0000, 0xE007F),
];

fn is_hidden_or_control(c: char) -> bool {
    if matches!(c, '\n' | '\r' | '\t') {
        return false;
    }
    let n = c as u32;
    HIDDEN_RANGES.iter().any(|(first, last)| (*first..=*last).contains(&n))
}

#[test]
fn public_documents_hold_no_hidden_or_control_character() {
    let mut problems = Vec::new();
    for path in public_documents() {
        let text = fs::read_to_string(&path).expect("a document is UTF-8");
        for (index, line) in text.lines().enumerate() {
            for c in line.chars().filter(|c| is_hidden_or_control(*c)) {
                problems.push(format!("{}:{}: U+{:04X}", shown(&path), index + 1, c as u32));
            }
        }
    }
    assert!(problems.is_empty(), "hidden or control characters in the documents:\n{}", problems.join("\n"));
}

#[test]
fn the_hidden_character_predicate_allows_whitespace_and_flags_the_invisible_ones() {
    let make = |n: u32| char::from_u32(n).expect("a scalar value");
    for fine in ['\t', '\n', '\r', ' ', 'a', 'é', '→', '✦', '✅'] {
        assert!(!is_hidden_or_control(fine), "{fine:?} is plain text");
    }
    for hidden in [0x00, 0x1B, 0x7F, 0x85, 0xAD, 0x200B, 0x200E, 0x202E, 0x2066, 0xFEFF, 0xE0041].map(make) {
        assert!(is_hidden_or_control(hidden), "U+{:04X} is hidden or a control", hidden as u32);
    }
}

// ---- signing is never promised ---------------------------------------------------------------------------------------

/// The phrases of a text that promises signing for later or says that it belongs to a phase of the work. The repository says
/// what is signed and what is not (`docs/signing.md`); it does not announce signing. Each phrase is built from two pieces so
/// that this file does not hold the text it forbids.
fn stale_signing_phrases() -> Vec<String> {
    vec![
        String::from("signing is ") + "phase",
        String::from("signing: ") + "phase",
        String::from("notarisation: ") + "phase",
        String::from("code signing ") + "yet",
        String::from("signing ") + "will",
        String::from("signing ") + "comes",
        String::from("signing is ") + "planned",
    ]
}

/// The one-based numbers of the lines of `text` that hold a stale promise of signing, in any letter case.
fn stale_signing_promises(text: &str) -> Vec<usize> {
    let phrases = stale_signing_phrases();
    text.lines()
        .enumerate()
        .filter(|(_, line)| {
            let lowered = line.to_lowercase();
            phrases.iter().any(|phrase| lowered.contains(phrase.as_str()))
        })
        .map(|(index, _)| index + 1)
        .collect()
}

/// The files that must not promise signing: `README.md`, every Markdown file below `docs/`, every file below `scripts/`
/// that is text, and the bundle test. Build output and vendored code are skipped by name.
fn signing_promise_files() -> Vec<PathBuf> {
    fn walk(dir: &Path, markdown_only: bool, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !PLAN_LABEL_SKIPPED_DIRS.contains(&name.as_str()) {
                    walk(&path, markdown_only, out);
                }
            } else if !markdown_only || path.extension().and_then(|e| e.to_str()) == Some("md") {
                out.push(path);
            }
        }
    }
    let mut out = vec![root().join("README.md"), root().join("app/src-tauri/tests/bundle.rs")];
    walk(&root().join("docs"), true, &mut out);
    walk(&root().join("scripts"), false, &mut out);
    out.sort();
    out
}

#[test]
fn signing_is_never_promised() {
    // The matcher first, on strings: every phrase is found, in any letter case and inside a longer line, and a line that
    // only says a thing is unsigned, or describes what signing is, is not.
    for phrase in stale_signing_phrases() {
        let upper = phrase.to_uppercase();
        assert_eq!(stale_signing_promises(&format!("fine\nThe note says {phrase} for later.\n")), [2], "{phrase}");
        assert_eq!(stale_signing_promises(&upper), [1], "{upper}");
    }
    assert_eq!(stale_signing_promises("The installer is unsigned.\nThe app is signed ad hoc only.\n"), Vec::<usize>::new());
    assert_eq!(stale_signing_promises("what is signed and what is not\nsigning scripts\nA signed release carries a signature."), Vec::<usize>::new());
    assert_eq!(stale_signing_promises(concat!("a\nb\nSigning Is Phase", " 99\nc\n#  code signing yet")), [3, 5]);

    // Then the tree.
    let files = signing_promise_files();
    assert!(files.iter().any(|f| shown(f) == "README.md"), "the walk reads the README");
    assert!(files.iter().any(|f| shown(f).starts_with("docs/") && shown(f).ends_with(".md")), "the walk reads docs/");
    assert!(files.iter().any(|f| shown(f) == "scripts/sign-linux.sh"), "the walk reads scripts/");
    assert!(files.iter().any(|f| shown(f) == "app/src-tauri/tests/bundle.rs"), "the walk reads the bundle test");
    let mut problems = Vec::new();
    for path in files {
        // A file that is not UTF-8 is not text and is not scanned.
        let Ok(text) = fs::read_to_string(&path) else { continue };
        for line in stale_signing_promises(&text) {
            problems.push(format!("{}:{line}: a promise or a phase label for signing", shown(&path)));
        }
    }
    assert!(problems.is_empty(), "say what is signed (docs/signing.md), do not promise it:\n{}", problems.join("\n"));
}

/// The images of hyperlinks and pictures in a pane: `docs/design.md` and `README.md` name each, and each file exists.
const LINK_AND_PICTURE_IMAGES: [&str; 3] = ["links.png", "link-ask.png", "images.png"];

fn link_and_picture_image_problems(design: &str, readme: &str, exists: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut problems = Vec::new();
    for name in LINK_AND_PICTURE_IMAGES {
        if !design.contains(&format!("](design/{name})")) {
            problems.push(format!("docs/design.md does not name {name}"));
        }
        if !readme.contains(&format!("](docs/design/{name})")) {
            problems.push(format!("README.md does not name {name}"));
        }
        if !exists(name) {
            problems.push(format!("docs/design/{name} does not exist"));
        }
    }
    problems
}

#[test]
fn design_md_and_the_readme_name_the_link_and_picture_images_and_the_files_exist() {
    let exists = |name: &str| root().join("docs/design").join(name).is_file();
    let problems = link_and_picture_image_problems(&read("docs/design.md"), &read("README.md"), &exists);
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn the_link_image_guard_reports_each_missing_name_and_file() {
    let design = "![](design/links.png) ![](design/link-ask.png)";
    let readme = "![](docs/design/links.png) ![](docs/design/images.png)";
    let problems = link_and_picture_image_problems(design, readme, &|name| name != "link-ask.png");
    assert_eq!(
        problems,
        [
            "README.md does not name link-ask.png".to_owned(),
            "docs/design/link-ask.png does not exist".to_owned(),
            "docs/design.md does not name images.png".to_owned(),
        ]
    );
}

/// The rows of the deviation table of `docs/design.md` section 7: the cells of every table row below the header
/// `| Deviation | Reason | Changed by |`, up to the first line that is not a table row.
fn design_deviation_rows(design: &str) -> Vec<Vec<String>> {
    let section = markdown_section(design, "## 7.");
    let mut lines = section.lines().skip_while(|line| !line.starts_with("| Deviation | Reason | Changed by |")).skip(2);
    let mut rows = Vec::new();
    for line in lines.by_ref() {
        match table_cells(line) {
            Some(cells) => rows.push(cells),
            None => break,
        }
    }
    rows
}

/// Words that start a deviation the platforms keep on purpose, each to be found in the first cell of exactly one row.
const DESIGN_DEVIATIONS: [&str; 22] = [
    "**Own window frame**",
    "**No Windows 11 snap layout flyout**",
    "**The own frame has never been seen on a real Windows or Linux window",
    "**Under Wayland `Auto` is the own frame",
    "**`cmd.exe` does not report its directory**",
    "**PowerShell is wrapped",
    "**Kitty keyboard flags",
    "**No middle-click paste",
    "**Under Wayland there is no tear-off",
    "**The UI text size follows the OS on Windows and GNOME only**",
    "**Fonts**",
    "**Key tables are per platform**",
    "**The clipboard shortcuts are fixed**",
    "**The Option row of the settings dialog exists only on macOS**",
    "**Reveal opens the containing folder on Linux**",
    "**The Windows installer and the macOS app are unsigned",
    "**WebKitGTK may need a graphics workaround**",
    "**The group `Host shell` exists only inside a Flatpak**",
    "**Android: no window tear-off",
    "**Android: what the phone and tablet layouts show has been run on an arm64 emulator only",
    "**Browser: no window buttons and no title-bar drag region.**",
    "**Browser: no tear-off.**",
];

fn design_deviation_problems(design: &str) -> Vec<String> {
    let rows = design_deviation_rows(design);
    let mut problems = Vec::new();
    if rows.is_empty() {
        problems.push("section 7 has no deviation table".to_owned());
    }
    for row in &rows {
        if row.len() != 3 || row.iter().any(String::is_empty) {
            let start: String = row.first().map(|c| c.chars().take(60).collect()).unwrap_or_default();
            problems.push(format!("the row `{start}` does not have three filled cells"));
        }
    }
    for deviation in DESIGN_DEVIATIONS {
        let count = rows.iter().filter(|row| row.first().is_some_and(|c| c.starts_with(deviation))).count();
        if count != 1 {
            problems.push(format!("the deviation `{deviation}` is in {count} rows"));
        }
    }
    problems
}

#[test]
fn design_md_deviation_table_keeps_every_platform_difference_with_a_reason() {
    let problems = design_deviation_problems(&read("docs/design.md"));
    assert!(problems.is_empty(), "docs/design.md section 7: {problems:?}");
}

#[test]
fn the_deviation_guard_reports_a_lost_row_and_an_empty_reason() {
    let design = "## 7. Where\n\n| Deviation | Reason | Changed by |\n|---|---|---|\n| **Fonts**: x | | none |\n\n## 8. Next\n";
    let problems = design_deviation_problems(design);
    assert!(problems.contains(&"the row `**Fonts**: x` does not have three filled cells".to_owned()), "{problems:?}");
    assert!(problems.contains(&"the deviation `**Own window frame**` is in 0 rows".to_owned()), "{problems:?}");
    assert!(!problems.iter().any(|p| p.contains("`**Fonts**` is in")), "{problems:?}");
}

/// Every public text says, in its own words, that the own window frame has never been seen on a real Windows or Linux
/// window, and that the Windows 11 snap layouts are not there.
const UNVERIFIED_FRAME_TEXTS: [(&str, &[&str]); 2] = [
    (
        "docs/design.md",
        &["The own frame has never been seen on a real Windows or Linux window", "No Windows 11 snap layout flyout"],
    ),
    ("README.md", &["never seen on a real Windows or Linux window", "the Windows 11 snap layouts are not built"]),
];

fn flat_words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_unverified_window_frame_is_stated_in_every_public_text() {
    let mut problems = Vec::new();
    for (file, facts) in UNVERIFIED_FRAME_TEXTS {
        let text = flat_words(&read(file)).replace("**", "");
        for fact in facts {
            if !text.contains(fact) {
                problems.push(format!("{file} does not say `{fact}`"));
            }
        }
    }
    assert!(problems.is_empty(), "{problems:?}");
}

/// The Zig version that `scripts/env.sh` pins, read from its `$HOME/.holzwave/zig-<version>` lookup.
fn env_sh_zig_version(env_sh: &str) -> Option<String> {
    let tail = env_sh.split("_hw_prepend \"$HOME/.holzwave/zig-").nth(1)?;
    let version = tail.split('"').next()?;
    (!version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.')).then(|| version.to_owned())
}

#[cfg(unix)]
#[test]
fn env_sh_finds_the_pinned_zig_below_the_home_and_in_holzwave_zig_dir() {
    use std::os::unix::fs::PermissionsExt;
    let env_sh = root().join("scripts/env.sh");
    let version = env_sh_zig_version(&read("scripts/env.sh")).expect("scripts/env.sh names $HOME/.holzwave/zig-<version>");
    let home = std::env::temp_dir().join(format!("holzwave-env-sh-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let fake_zig = |dir: &Path, says: &str| {
        fs::create_dir_all(dir).unwrap();
        let zig = dir.join("zig");
        fs::write(&zig, format!("#!/bin/sh\necho {says}\n")).unwrap();
        fs::set_permissions(&zig, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let below_home = home.join(format!(".holzwave/zig-{version}"));
    fake_zig(&below_home, &version);
    let other = home.join("other-zig");
    fake_zig(&other, "from-holzwave-zig-dir");
    let run = |zig_dir: Option<&Path>| {
        let mut command = std::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(r#". "$1" && command -v zig && zig version"#)
            .arg("sh")
            .arg(&env_sh)
            .env_clear()
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin");
        if let Some(dir) = zig_dir {
            command.env("HOLZWAVE_ZIG_DIR", dir);
        }
        let out = command.output().expect("/bin/sh runs");
        assert!(out.status.success(), "sourcing env.sh failed: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let plain = run(None);
    let with_dir = run(Some(&other));
    let _ = fs::remove_dir_all(&home);
    assert_eq!(plain, [below_home.join("zig").display().to_string(), version.clone()], "the lookup below HOME");
    assert_eq!(
        with_dir,
        [other.join("zig").display().to_string(), "from-holzwave-zig-dir".to_owned()],
        "HOLZWAVE_ZIG_DIR wins over the directory below HOME"
    );
}

#[test]
fn the_zig_pin_is_read_from_the_lookup_line() {
    assert_eq!(env_sh_zig_version("_hw_prepend \"$HOME/.holzwave/zig-0.17.1\"\n").as_deref(), Some("0.17.1"));
    assert_eq!(env_sh_zig_version("_hw_prepend \"$HOME/.holzwave/zig-$V\"\n"), None);
}

// ---- no planning id in the public tree ----------------------------------------------------------------------

/// The prefixes of the ids of the private planning documents (decisions, requirements, threats, review findings), each
/// written in two pieces so that this file does not match itself. An id is the prefix and two digits (a threat id: two
/// digits, a dash, two digits), with no letter, digit or dash before it and no digit or dash after it.
fn planning_id_prefixes() -> [String; 19] {
    [
        "D", "A", "T", "R", "DESK", "POL", "WR", "CR", "EXT", "IN", "REM", "SYNC", "WEB", "INT", "WSH", "DIST", "MOB", "PREV",
        "SPIKE",
    ]
    .map(|p| format!("{p}{}", '-'))
}

/// The planning ids, the name of the research notes in capitals and `Phase <digit>` in `text`, as they appear.
fn planning_ids(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let digits = |at: usize, n: usize| at + n <= bytes.len() && bytes[at..at + n].iter().all(u8::is_ascii_digit);
    let boundary_before = |at: usize| at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'-');
    let mut hits = Vec::new();
    for prefix in planning_id_prefixes() {
        for (at, _) in text.match_indices(&prefix) {
            let start = at + prefix.len();
            if !boundary_before(at) || !digits(start, 2) {
                continue;
            }
            let mut end = start + 2;
            if prefix.starts_with('T') && bytes.get(end) == Some(&b'-') && digits(end + 1, 2) {
                end += 3;
            }
            if bytes.get(end).is_some_and(|b| b.is_ascii_digit() || *b == b'-') {
                continue;
            }
            hits.push(text[at..end].to_owned());
        }
    }
    for word in [String::from("RESEA") + "RCH", String::from("Pha") + "se "] {
        for (at, _) in text.match_indices(&word) {
            let after = at + word.len();
            if word.ends_with(' ') && !digits(after, 1) {
                continue;
            }
            hits.push(text[at..after.min(text.len())].trim_end().to_owned());
        }
    }
    hits
}

#[test]
fn the_planning_id_scan_sees_ids_and_skips_near_misses() {
    let d = |n: &str| format!("{}{n}", ["D", "-"].concat());
    assert_eq!(planning_ids(&format!("a rule ({})", d("14"))), [d("14")]);
    assert_eq!(planning_ids(&format!("{}: text", ["DE", "SK-24"].concat())), [["DE", "SK-24"].concat()]);
    assert_eq!(planning_ids(&["T-0", "2-56 x"].concat()), [["T-0", "2-56"].concat()]);
    assert_eq!(planning_ids(&["Pha", "se 2"].concat()), [["Pha", "se"].concat()]);
    for prefix in ["R", "REM", "SYNC", "WEB", "INT", "WSH", "DIST", "MOB", "PREV", "SPIKE"] {
        let id = format!("{prefix}{}03", '-');
        assert_eq!(planning_ids(&format!("the record ({id})")), [id.clone()], "{prefix}");
    }
    for clean in ["UTF-8", "SHA-256", "CRC-32", "2026-12-04", "AD-14", "D-140", "D-1", "phase of the moon", "A-Z"] {
        assert!(planning_ids(clean).is_empty(), "{clean} is not a planning id");
    }
}

#[test]
fn no_tracked_text_carries_a_planning_id() {
    let out = std::process::Command::new("git").arg("-C").arg(root()).args(["ls-files", "-z"]).output().expect("git runs");
    assert!(out.status.success(), "git ls-files failed");
    let listing = String::from_utf8(out.stdout).expect("file names are UTF-8");
    let mut found = Vec::new();
    for path in listing.split('\0').filter(|p| !p.is_empty()) {
        if path == "Cargo.lock" || path == "THIRD-PARTY-NOTICES.txt" || path.starts_with("packaging/notices/") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(root().join(path)) else { continue };
        for (n, line) in text.lines().enumerate() {
            let ids = planning_ids(line);
            if !ids.is_empty() {
                found.push(format!("{path}:{}: {ids:?}", n + 1));
            }
        }
    }
    assert!(found.is_empty(), "ids of the private planning documents in the public tree:\n{}", found.join("\n"));
}

// ---- the gate script ---------------------------------------------------------------------------------------------------

/// The text of one shell function of `scripts/all-gates.sh`, from its `name() {` line to the closing brace at the margin.
fn gate_function<'a>(script: &'a str, name: &str) -> &'a str {
    let head = format!("\n{name}() {{\n");
    let start = script.find(&head).unwrap_or_else(|| panic!("scripts/all-gates.sh has no function {name}")) + head.len();
    let length = script[start..].find("\n}\n").unwrap_or_else(|| panic!("the function {name} is not closed"));
    &script[start..start + length]
}

#[test]
fn the_gate_script_runs_the_four_gates_in_the_fixed_order() {
    let script = read("scripts/all-gates.sh");
    assert!(script.starts_with("#!/bin/sh\n"), "the script is POSIX sh");
    assert!(script.contains("\nGATES=\"cargo unit browser perf\"\n"), "the gate list and its order");
    assert!(script.contains("\nfor gate in $run_list; do\n"), "the gates run one after the other, in the list's order");
    // The functions are defined in the order of the list, and each holds exactly its command.
    let order: Vec<usize> =
        ["gate_cargo", "gate_unit", "gate_browser", "gate_perf"].iter().map(|f| script.find(&format!("\n{f}() {{\n")).unwrap()).collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "the gate functions follow the order of the list: {order:?}");
    let cargo = gate_function(&script, "gate_cargo");
    let workspace = cargo.find("    node scripts/cargo-parallel.mjs -- --workspace || first=$?\n").expect("the workspace run");
    let docs = cargo.find("    cargo test --doc --workspace --locked --offline --no-fail-fast || second=$?\n").expect("the doc tests");
    let server = cargo
        .find("    node scripts/cargo-parallel.mjs -- -p holzwave-server --features in-process-workers || third=$?\n")
        .expect("the server run with its feature: without it 27 of the 29 server test files run no test");
    assert!(workspace < docs && docs < server, "the workspace run comes first, then the doc tests, then the server run");
    // A pull request check builds the core without its default features; nothing else here does, so the gate runs the same
    // command. Its arguments are read from the workflow, so the two cannot drift apart.
    let workflow = read(".github/workflows/checks.yml");
    let checked = workflow
        .lines()
        .filter_map(|line| line.trim().strip_prefix("run: cargo +"))
        .filter_map(|line| line.split_once(" test ").map(|(_, arguments)| arguments))
        .find(|arguments| arguments.contains("--no-default-features"))
        .expect("the workflow check that builds the core without its default features");
    let bare = cargo
        .find(&format!("    cargo test {checked} --offline --no-fail-fast || fourth=$?\n"))
        .unwrap_or_else(|| panic!("the gate does not run what the workflow check runs: cargo test {checked}"));
    assert!(server < bare, "the run without default features comes after the server run");
    let returns = "    [ \"$third\" -eq 0 ] || return \"$third\"\n    return \"$fourth\"";
    assert!(cargo.ends_with(returns), "the gate returns the status of the fourth run when the others passed");
    assert!(cargo.contains(". scripts/env.sh"), "cargo runs with the pinned toolchain");
    assert_eq!(gate_function(&script, "gate_unit"), "    cd app\n    npm test");
    assert_eq!(gate_function(&script, "gate_browser"), "    cd app\n    npm run test:browser");
    assert_eq!(gate_function(&script, "gate_perf"), "    sh scripts/perf-check.sh all");
    // A gate whose command exited 0 but printed no count line is a failed gate, and a failing gate does not stop the others.
    assert!(script.contains("exit status 0 but no count line"), "a gate that ran nothing does not pass");
    assert!(script.contains("( \"gate_$gate\" ) > \"$log\" 2>&1 || code=$?"), "a failed gate is recorded and the next one runs");
}

#[test]
fn the_gate_script_refuses_a_dirty_tree_and_counts_only_full_clean_runs() {
    let script = read("scripts/all-gates.sh");
    for flag in ["--list)", "--only)", "--allow-dirty)"] {
        assert!(script.contains(&format!("        {flag}")), "the flag {flag}");
    }
    let refusal = script.find("if [ \"$allow_dirty\" = no ] && [ -n \"$(git status --porcelain)\" ]; then\n").expect("the dirty-tree refusal");
    let refusal_tail = &script[refusal..];
    assert!(refusal_tail[..refusal_tail.find("\nfi\n").unwrap()].contains("    exit 2"), "a dirty tree ends with status 2");
    assert!(refusal < script.find("\nstamp=$(date").unwrap(), "the refusal comes before anything is written");
    // Exactly one place writes the series log, and only for a full run on a clean tree.
    assert_eq!(script.matches(">> \"$root/target/all-gates/series.log\"").count(), 1, "one writer of the series log");
    let guard = "if [ -z \"$only\" ] && [ \"$allow_dirty\" = no ]; then\n    printf '%s %s %s %ss gates=4\\n'";
    assert!(script.contains(guard), "the series line is written only without --only and without --allow-dirty, in the form that ends gates=4");
    // The commit that ran is the commit of the line: HEAD and the tree are checked again after the gates.
    assert!(script.contains("HEAD moved during the run"), "HEAD is read again at the end");
    assert!(script.contains("the tree changed during the run"), "the tree is read again at the end");
    assert!(script.contains("[ \"$result\" = ok ] || exit 1"), "a failed gate is exit status 1");
    // The machine is sampled while the gates run, so a failure that came with a foreign process can be told from one that did not.
    assert!(script.contains("sample_load >> \"$out/load.log\""), "the load of the machine is kept next to the logs");
    assert!(script.contains("busy_samples \"$gate_start\""), "a failed gate's section shows the busiest samples of its minutes");
}

#[cfg(unix)]
#[test]
fn the_gate_script_lists_its_gates_and_rejects_what_it_does_not_know() {
    let run = |args: &[&str]| {
        std::process::Command::new("/bin/sh").arg(root().join("scripts/all-gates.sh")).args(args).output().expect("sh runs")
    };
    let listed = run(&["--list"]);
    assert_eq!(listed.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&listed.stdout), "cargo\nunit\nbrowser\nperf\n");
    for bad in [&["--bogus"][..], &["--only"], &["--only", "nothing"]] {
        let out = run(bad);
        assert_eq!(out.status.code(), Some(2), "{bad:?} is a usage error");
        assert!(String::from_utf8_lossy(&out.stderr).contains("usage:"), "{bad:?} prints the usage");
    }
}

#[test]
fn every_start_of_a_child_with_pipes_goes_through_the_spawn_gate() {
    // A child that is being started holds a copy of every open file until its program is loaded; the gate keeps another run's
    // pipes from being created in that time. The two runners that give a child pipes, and the helper that kills a group, take it.
    let exec = read("core/src/exec.rs");
    assert!(exec.contains("pub(crate) fn spawn_gate()"), "the gate is defined once, in exec.rs");
    assert_eq!(
        exec.matches("let _gate = spawn_gate();\n").count(),
        2,
        "the command runner and the helper that kills a group start their child under the gate"
    );
    let run = read("core/src/integrate/run.rs");
    assert!(
        run.contains("let spawned = {\n                let _gate = spawn_gate();\n                command.spawn()\n            };"),
        "the integration runner starts its child under the gate"
    );
}

// ---- the measurement harness is in no shipped build --------------------------------------------------------

/// The words that turn the measurement harness of the app on: the cargo feature and its Tauri configuration overlay.
const HARNESS_WORDS: [&str; 2] = ["perf-harness", "tauri.perf.conf"];

/// What is wrong with the files that build a package, one sentence each: any of them that names the harness. The
/// measurement scripts (`scripts/perf-*.sh`) and the overlay itself are the only ones that may.
fn harness_problems(files: &[(String, String)]) -> Vec<String> {
    let may = |path: &str| {
        path == "app/src-tauri/tauri.perf.conf.json"
            || path.strip_prefix("scripts/perf-").is_some_and(|rest| rest.ends_with(".sh") && !rest.contains('/'))
    };
    files
        .iter()
        .filter(|(path, _)| !may(path))
        .flat_map(|(path, text)| {
            HARNESS_WORDS
                .iter()
                .filter(|word| text.contains(**word))
                .map(move |word| format!("{path} names {word}: no shipped build may turn the measurement harness on"))
        })
        .collect()
}

/// Every text file that takes part in building or releasing a package.
fn packaging_files() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    for dir in ["scripts", "packaging", ".github", "Casks", ".cargo"] {
        walk(&root().join(dir), &mut files);
    }
    let tauri = root().join("app/src-tauri");
    files.extend(
        fs::read_dir(&tauri)
            .expect("the app folder")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == "json")),
    );
    files.extend(["app/package.json", "Cargo.toml"].map(|file| root().join(file)));
    files.sort();
    files.iter().filter_map(|path| fs::read_to_string(path).ok().map(|text| (shown(path), text))).collect()
}

#[test]
fn the_measurement_harness_is_in_no_shipped_build() {
    let files = packaging_files();
    for must in ["scripts/release-macos.sh", "app/src-tauri/tauri.conf.json", "scripts/perf-app.sh"] {
        assert!(files.iter().any(|(path, _)| path == must), "{must} is not scanned: is the walk broken?");
    }
    let problems = harness_problems(&files);
    assert!(problems.is_empty(), "{}", problems.join("\n"));

    let manifest = read("app/src-tauri/Cargo.toml");
    assert!(manifest.contains("\nperf-harness = []\n"), "the feature is declared and turns nothing else on");
    let default = manifest.lines().find(|line| line.trim_start().starts_with("default =") || line.trim_start().starts_with("default="));
    assert!(default.is_none_or(|line| !line.contains("perf-harness")), "the harness is no default feature");
}

#[test]
fn the_harness_guard_reports_a_release_script_that_names_the_feature() {
    let files = [
        ("scripts/release-macos.sh".to_owned(), "tauri build --features perf-harness".to_owned()),
        ("scripts/perf-app.sh".to_owned(), "tauri build --features perf-harness".to_owned()),
        ("app/src-tauri/tauri.wsh.conf.json".to_owned(), "tauri.perf.conf.json".to_owned()),
    ];
    let problems = harness_problems(&files);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].starts_with("scripts/release-macos.sh"), "{problems:?}");
}
