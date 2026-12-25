// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The measurement harness of `scripts/perf-app.sh`, only with the cargo feature `perf-harness`: it is off by default,
//! no shipped build has it (a policy test keeps it so), and it adds no command, capability or CSP source.
//!
//! The environment chooses one scenario of a closed list. With one set, the app keeps its secrets in memory, so the
//! measurement never reads or writes the operating system's keychain, and one thread puts the app into the states the
//! driver measures. It says on stdout what it did, one `HOLZPERF {json}` line each, numbered without a gap: `ready`,
//! `state`, `sample` (the driver reads the processes now), `value`, `done` and `failed` (a fixed sentence, never a path).
//! The thread does nothing but its steps and one plain sleep per measuring window, so it adds no wake-ups of its own.
//!
//! The scenarios that time what is painted add one script to the window (`perf_harness.js`); no other scenario has it.
//! The page reports over its document title, `holzperf:<seq>:<json>`, read here in order and within a size bound.
//!
//! The commands the harness types into a pane are fixed; the only variable part is the work folder of the run, which is
//! refused unless it is an absolute path without a quote or control character.

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use holzwave_core::layout::PaneId;
use holzwave_core::secrets::{MemoryStore, SecretStore};
use holzwave_core::vault::VaultStore;
use holzwave_host::local_network::Source;
use holzwave_host::seams::{FilePicker, Host, HostLimits, LinkOpener, Platform, PrivateDirs};
use holzwave_host::sessions::SessionService;
use holzwave_host::state::{AppCore, View};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, Runtime, WebviewWindow, WebviewWindowBuilder};

/// The environment variables of the measurement build.
const SCENARIO: &str = "HOLZWAVE_PERF_SCENARIO";
const DIR: &str = "HOLZWAVE_PERF_DIR";
const SETTLE: &str = "HOLZWAVE_PERF_SETTLE_SECS";
const WINDOW: &str = "HOLZWAVE_PERF_WINDOW_SECS";

/// The window of every measurement, in logical pixels.
const WIDTH: f64 = 1200.0;
const HEIGHT: f64 = 800.0;
/// The panes of the many-panes figures.
const PANES: usize = 8;
/// How long the harness stays after a `sample` or after a measuring window, so the driver reads before anything changes.
const GRACE: Duration = Duration::from_secs(3);
/// The longest wait for the panes to finish their output.
const FILL_DEADLINE: Duration = Duration::from_secs(120);
/// The lines each pane prints for the full scrollback, as the core's memory measurement does.
const FILL_LINES: usize = 30_000;
const FILL_COLUMNS: usize = 150;
/// The page's side of the measurements of what is painted.
const OBSERVER: &str = include_str!("perf_harness.js");
/// The longest title the page may report with.
const MAX_REPORT: usize = 64 * 1024;
/// The longest wait for the page: a key series and the flood take the longest.
const REPORT_DEADLINE: Duration = Duration::from_secs(150);
/// The keys of one series, those that warm up and are not counted first, and the gap between them.
const WARM_KEYS: u32 = 20;
const KEYS: u32 = 100;
const KEY_GAP_MS: u32 = 150;
/// Ctrl+C, which ends the program a pane runs.
const INTERRUPT: &str = "\u{3}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    Memory,
    Idle,
    Panes,
    Animation,
    Start,
    Latency,
    Settings,
    Pdf,
}

impl Scenario {
    fn named(name: &str) -> Option<Scenario> {
        match name {
            "memory" => Some(Scenario::Memory),
            "idle" => Some(Scenario::Idle),
            "panes" => Some(Scenario::Panes),
            "animation" => Some(Scenario::Animation),
            "start" => Some(Scenario::Start),
            "latency" => Some(Scenario::Latency),
            "settings" => Some(Scenario::Settings),
            "pdf" => Some(Scenario::Pdf),
            _ => None,
        }
    }

    /// Whether the page is observed: only where what is painted is timed, so that no other figure carries the script.
    fn observes(self) -> bool {
        matches!(self, Scenario::Start | Scenario::Latency | Scenario::Settings | Scenario::Pdf)
    }
}

/// What one launch of the measurement build is to do.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    scenario: Scenario,
    dir: PathBuf,
    settle: Duration,
    window: Duration,
}

fn seconds(value: Option<String>, unset: u64) -> Result<Duration, &'static str> {
    let secs = match value {
        None => unset,
        Some(text) => text.parse::<u64>().ok().filter(|s| (1..=600).contains(s)).ok_or("a duration outside 1 to 600")?,
    };
    Ok(Duration::from_secs(secs))
}

/// The plan of the environment: `None` when no scenario is set, then the build behaves as the normal app.
pub fn parse(env: &dyn Fn(&str) -> Option<String>) -> Result<Option<Plan>, &'static str> {
    let Some(name) = env(SCENARIO) else { return Ok(None) };
    let scenario = Scenario::named(&name).ok_or("an unknown scenario")?;
    let dir = env(DIR).ok_or("no work folder")?;
    if !Path::new(&dir).is_absolute() || dir.chars().any(|c| c == '\'' || c.is_control()) {
        return Err("the work folder is not a plain absolute path");
    }
    let settle = seconds(env(SETTLE), 10)?;
    let window = seconds(env(WINDOW), 30)?;
    Ok(Some(Plan { scenario, dir: PathBuf::from(dir), settle, window }))
}

/// The process environment, read for [`parse`].
fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The plan of this process. An unusable one ends the app at once with one `failed` line, before anything is built.
pub fn from_env() -> Option<Plan> {
    match parse(&process_env) {
        Ok(plan) => plan,
        Err(detail) => {
            Events::default().failed(detail);
            std::process::exit(2);
        }
    }
}

/// The platform host with its secrets in memory only, so a measurement never opens the keychain.
struct MemorySecrets {
    inner: Arc<dyn Host>,
    secrets: Arc<dyn SecretStore>,
}

/// `host` as the app of a measurement uses it.
pub fn with_memory_secrets(host: Arc<dyn Host>) -> Arc<dyn Host> {
    Arc::new(MemorySecrets { inner: host, secrets: Arc::new(MemoryStore::default()) })
}

impl Host for MemorySecrets {
    fn platform(&self) -> Platform {
        self.inner.platform()
    }
    fn secrets(&self) -> Arc<dyn SecretStore> {
        self.secrets.clone()
    }
    fn local_network(&self) -> Arc<dyn Source> {
        self.inner.local_network()
    }
    fn text_scale(&self) -> u32 {
        self.inner.text_scale()
    }
    fn limits(&self) -> HostLimits {
        self.inner.limits()
    }
    fn file_url(&self, token: &str) -> String {
        self.inner.file_url(token)
    }
    fn local_processes(&self) -> bool {
        self.inner.local_processes()
    }
    fn private_dirs(&self) -> Option<PrivateDirs> {
        self.inner.private_dirs()
    }
    // A vault would be a second way to the system's secret store: the measurement has none.
    fn vault(&self) -> Option<Arc<VaultStore>> {
        None
    }
    fn file_picker(&self) -> Option<Arc<dyn FilePicker>> {
        self.inner.file_picker()
    }
    fn link_opener(&self) -> Option<Arc<dyn LinkOpener>> {
        self.inner.link_opener()
    }
    fn sessions(&self) -> Option<Arc<dyn SessionService>> {
        self.inner.sessions()
    }
}

/// What the page's observer said, in the order it said it.
#[derive(Default)]
struct Reports {
    inbox: Mutex<Inbox>,
    arrived: Condvar,
}

#[derive(Default)]
struct Inbox {
    seen: u64,
    last: String,
    queue: VecDeque<serde_json::Value>,
    broken: bool,
}

impl Reports {
    /// A title of the page. One that is not a report is ignored; a report that is too long, not the next in number or
    /// not of the form ends the measurement.
    fn take(&self, title: &str) {
        let Some(rest) = title.strip_prefix("holzperf:") else { return };
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        // The system may say a title twice.
        if title == inbox.last {
            return;
        }
        let next = inbox.seen + 1;
        let report = (title.len() <= MAX_REPORT)
            .then(|| rest.split_once(':'))
            .flatten()
            .filter(|(seq, _)| seq.parse::<u64>() == Ok(next))
            .and_then(|(_, json)| serde_json::from_str::<serde_json::Value>(json).ok())
            .filter(|report| report["kind"].is_string());
        match report {
            Some(report) => {
                inbox.seen = next;
                title.clone_into(&mut inbox.last);
                inbox.queue.push_back(report);
            }
            None => inbox.broken = true,
        }
        self.arrived.notify_all();
    }

    /// The next report of `kind`; reports of other kinds before it are dropped.
    fn wait(&self, kind: &str, timeout: Duration) -> Result<serde_json::Value, &'static str> {
        let deadline = Instant::now() + timeout;
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if inbox.broken {
                return Err("the page sent an unusable report");
            }
            while let Some(report) = inbox.queue.pop_front() {
                if report["kind"] == "failed" {
                    // For the person who runs the measurement; the harness lines carry fixed sentences only.
                    eprintln!("holzwave: the observer failed: {}", report["detail"]);
                    return Err("the page could not measure");
                }
                if report["kind"] == kind {
                    return Ok(report);
                }
            }
            let left = deadline.checked_duration_since(Instant::now()).ok_or("the page did not report in time")?;
            inbox = self.arrived.wait_timeout(inbox, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// Keeps what the page will report, when the plan observes it. Before the first window is built.
pub fn prepare(plan: &Plan, app: &AppHandle) {
    if plan.scenario.observes() {
        app.manage(Arc::new(Reports::default()));
    }
}

/// The builder of a window, with the observer when the plan observes the page.
pub fn observe<'a, R: Runtime, M: Manager<R>>(
    app: &AppHandle<R>,
    builder: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    let Some(reports) = app.try_state::<Arc<Reports>>() else { return builder };
    let reports = reports.inner().clone();
    builder.initialization_script(OBSERVER).on_document_title_changed(move |_, title| reports.take(&title))
}

/// Milliseconds since 1970, the clock the page's `performance.timeOrigin` counts on too.
fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// The lines of the harness, numbered from 1.
#[derive(Default)]
struct Events {
    seq: AtomicU64,
}

impl Events {
    fn line(&self, event: &str, mut fields: serde_json::Value) -> String {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        if let Some(object) = fields.as_object_mut() {
            object.insert("seq".to_owned(), seq.into());
            object.insert("t".to_owned(), t.into());
            object.insert("event".to_owned(), event.into());
        }
        format!("HOLZPERF {fields}")
    }

    fn say(&self, event: &str, fields: serde_json::Value) {
        let line = self.line(event, fields);
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}").and_then(|()| out.flush());
    }

    fn ready(&self) {
        self.say("ready", serde_json::json!({}));
    }
    fn state(&self, state: &str) {
        self.say("state", serde_json::json!({ "state": state }));
    }
    fn sample(&self, point: &str) {
        self.say("sample", serde_json::json!({ "point": point }));
    }
    fn values(&self, name: &str, value: &serde_json::Value) {
        self.say("value", serde_json::json!({ "name": name, "value": value }));
    }
    fn value(&self, name: &str, value: f64) {
        self.say("value", serde_json::json!({ "name": name, "value": value }));
    }
    fn done(&self) {
        self.say("done", serde_json::json!({}));
    }
    fn failed(&self, detail: &str) {
        self.say("failed", serde_json::json!({ "detail": detail }));
    }
}

/// Runs the scenario of `plan` on a thread of its own, once the windows exist.
pub fn start(plan: Plan, app: AppHandle, core: Arc<AppCore>) {
    std::thread::spawn(move || {
        let run = Run { plan, app, core, events: Events::default() };
        match run.steps() {
            Ok(()) => run.events.done(),
            Err(detail) => run.events.failed(detail),
        }
    });
}

struct Run {
    plan: Plan,
    app: AppHandle,
    core: Arc<AppCore>,
    events: Events,
}

impl Run {
    fn window(&self) -> Result<WebviewWindow, &'static str> {
        self.app.get_webview_window("main").ok_or("there is no main window")
    }

    fn pause_to_settle(&self) {
        std::thread::sleep(self.plan.settle);
    }

    fn sample(&self, point: &str) {
        self.events.sample(point);
        std::thread::sleep(GRACE);
    }

    fn steps(&self) -> Result<(), &'static str> {
        let window = self.window()?;
        window.set_size(LogicalSize::new(WIDTH, HEIGHT)).map_err(|_| "the window could not be sized")?;
        let _ = window.set_focus();
        self.events.ready();
        match self.plan.scenario {
            Scenario::Memory => {
                self.pause_to_settle();
                self.sample("one");
                Ok(())
            }
            Scenario::Idle => self.idle(&window),
            Scenario::Panes => self.panes(),
            Scenario::Animation => self.animation(&window),
            Scenario::Start => {
                let at = number(&self.report("first_frame")?, "at")?;
                self.events.value("first_frame_at", at);
                Ok(())
            }
            Scenario::Latency => self.latency(&window),
            Scenario::Settings => self.settings(&window),
            Scenario::Pdf => self.pdf(&window),
        }
    }

    fn report(&self, kind: &str) -> Result<serde_json::Value, &'static str> {
        let reports = self.app.try_state::<Arc<Reports>>().ok_or("the page is not observed")?;
        reports.wait(kind, REPORT_DEADLINE)
    }

    /// Waits until the page painted its first frame and the settle time passed, then focuses the window.
    fn page_ready(&self, window: &WebviewWindow) -> Result<(), &'static str> {
        self.report("first_frame")?;
        self.pause_to_settle();
        let _ = window.set_focus();
        Ok(())
    }

    /// Calls a function of the observer; the text is made here from numbers and fixed words only.
    fn call(&self, window: &WebviewWindow, call: &str) -> Result<(), &'static str> {
        window.eval(format!("window.__holzperf.{call}")).map_err(|_| "the observer could not be called")
    }

    /// One series of keys into `pane`, which runs `cat` and is focused.
    fn keys(&self, window: &WebviewWindow, name: &str, pane: PaneId) -> Result<serde_json::Value, &'static str> {
        let id = serde_json::to_value(pane).ok().and_then(|v| v.as_u64()).ok_or("a pane without a number")?;
        self.call(window, &format!("keys('{name}',{id},{WARM_KEYS},{KEYS},{KEY_GAP_MS})"))?;
        self.report("keys")
    }

    fn focus_pane(&self, pane: PaneId) -> Result<(), &'static str> {
        let view = self.core.focus_pane_in("main", pane).map_err(|_| "a pane could not be focused")?;
        self.show(&view)?;
        std::thread::sleep(Duration::from_secs(1));
        Ok(())
    }

    fn interrupt(&self, pane: PaneId) -> Result<(), &'static str> {
        self.core.text(pane, INTERRUPT.to_owned()).map_err(|_| "the pane took no input")?;
        std::thread::sleep(Duration::from_secs(1));
        Ok(())
    }

    /// `cat` in `pane`, one series of keys, and `cat` ended again, also when the keys failed.
    fn keys_in_cat(&self, window: &WebviewWindow, name: &str, pane: PaneId) -> Result<serde_json::Value, &'static str> {
        self.type_line(pane, "cat")?;
        std::thread::sleep(Duration::from_secs(1));
        let keys = self.keys(window, name, pane);
        self.interrupt(pane)?;
        keys
    }

    /// Keys alone, the flood of the file the driver wrote, keys while another pane floods, keys with eight panes.
    fn latency(&self, window: &WebviewWindow) -> Result<(), &'static str> {
        self.page_ready(window)?;
        let dir = self.plan.dir.to_str().ok_or("the work folder is not text")?;
        let first = self.view()?.focus;

        let idle = self.keys_in_cat(window, "idle", first)?;
        self.events.values("key_idle", &idle["values"]);
        self.events.value("clock_resolution_ms", number(&idle, "resolution")?);

        let id = serde_json::to_value(first).ok().and_then(|v| v.as_u64()).ok_or("a pane without a number")?;
        self.call(window, &format!("flood({id})"))?;
        std::thread::sleep(Duration::from_millis(500));
        let typed = now_ms();
        self.type_line(first, &format!("cat '{dir}/flood.txt'; printf '\\033]0;holzperf-done\\007'"))?;
        let flood = self.report("flood");
        if flood.is_err() {
            self.interrupt(first)?;
        }
        let flood = flood?;
        self.events.value("flood_ms", number(&flood, "at")? - typed);
        self.events.value("flood_frames", number(&flood, "frames")?);

        let view = self.core.split_in("main", false).map_err(|_| "a pane could not be split")?;
        self.show(&view)?;
        std::thread::sleep(Duration::from_secs(1));
        let other = view.focus;
        self.type_line(other, "yes")?;
        let loaded = self.focus_pane(first).and_then(|()| self.keys_in_cat(window, "output", first));
        // The flood of the other pane is ended whatever happened.
        self.interrupt(other)?;
        self.events.values("key_output", &loaded?["values"]);

        let view = self.core.new_tab_in("main").map_err(|_| "no new tab")?;
        self.show(&view)?;
        std::thread::sleep(Duration::from_secs(1));
        let pane = *self.split_to_panes()?.first().ok_or("there are no panes")?;
        self.focus_pane(pane)?;
        let panes = self.keys_in_cat(window, "panes", pane)?;
        self.events.values("key_panes", &panes["values"]);
        Ok(())
    }

    fn settings(&self, window: &WebviewWindow) -> Result<(), &'static str> {
        self.page_ready(window)?;
        self.call(window, "settings()")?;
        let report = self.report("settings")?;
        self.events.value("settings_ms", number(&report, "ms")?);
        Ok(())
    }

    /// The preview of the file the driver wrote, opened with the `wsh` that is beside the app.
    fn pdf(&self, window: &WebviewWindow) -> Result<(), &'static str> {
        self.page_ready(window)?;
        let dir = self.plan.dir.to_str().ok_or("the work folder is not text")?;
        let exe = std::env::current_exe().map_err(|_| "the app does not know its own path")?;
        let wsh = exe.parent().map(|folder| folder.join("wsh")).ok_or("there is no folder of the app")?;
        let wsh = wsh.to_str().filter(|path| !path.contains('\'')).ok_or("the path of wsh is not a plain one")?;
        let first = self.view()?.focus;
        self.call(window, "pdf()")?;
        let typed = now_ms();
        self.type_line(first, &format!("'{wsh}' view '{dir}/sample.pdf'"))?;
        let report = self.report("pdf")?;
        self.events.value("pdf_ms", number(&report, "at")? - typed);
        Ok(())
    }

    /// One measuring window in `state`, which the driver samples after the settle and at the window's end. Afterwards
    /// the harness says whether the window really was in that state.
    fn measure(&self, state: &str, reached: &dyn Fn() -> bool) {
        self.events.state(state);
        std::thread::sleep(self.plan.settle + self.plan.window + GRACE);
        self.events.value("state_ok", f64::from(u8::from(reached())));
    }

    fn idle(&self, window: &WebviewWindow) -> Result<(), &'static str> {
        self.pause_to_settle();
        let focused = || window.is_focused().unwrap_or(false);
        let _ = window.set_focus();
        self.measure("focused", &focused);
        // The driver brings another program to the front when it reads this state.
        self.measure("unfocused", &|| !focused());
        self.hide_app(window)?;
        self.measure("hidden", &|| !window.is_visible().unwrap_or(true));
        self.show_app(window)?;
        window.minimize().map_err(|_| "the window could not be minimised")?;
        self.measure("minimised", &|| window.is_minimized().unwrap_or(false));
        Ok(())
    }

    fn hide_app(&self, window: &WebviewWindow) -> Result<(), &'static str> {
        #[cfg(target_os = "macos")]
        {
            let _ = window;
            self.app.hide().map_err(|_| "the app could not be hidden")
        }
        #[cfg(not(target_os = "macos"))]
        {
            window.hide().map_err(|_| "the window could not be hidden")
        }
    }

    fn show_app(&self, window: &WebviewWindow) -> Result<(), &'static str> {
        #[cfg(target_os = "macos")]
        self.app.show().map_err(|_| "the app could not be shown")?;
        window.show().map_err(|_| "the window could not be shown")?;
        let _ = window.set_focus();
        // Showing is not done when the call returns: a minimise right after it would be lost.
        std::thread::sleep(Duration::from_secs(1));
        Ok(())
    }

    /// Hands a view the harness made to the page, as the core does for a change that was not the page's own command.
    fn show(&self, view: &View) -> Result<(), &'static str> {
        let json = serde_json::to_string(view).map_err(|_| "the layout could not be written")?;
        self.app.emit_str_to("main", "layout", json).map_err(|_| "the layout could not be sent")
    }

    fn view(&self) -> Result<View, &'static str> {
        self.core.view_in("main").map_err(|_| "there is no layout")
    }

    /// Commands typed into a pane, ended with the return key.
    fn type_line(&self, pane: PaneId, line: &str) -> Result<(), &'static str> {
        self.core.text(pane, format!("{line}\r")).map_err(|_| "the pane took no input")
    }

    /// Splits until [`PANES`] panes are shown in one tab, as a grid of four columns and two rows.
    fn split_to_panes(&self) -> Result<Vec<PaneId>, &'static str> {
        let ids = |view: &View| view.panes.iter().map(|(pane, _)| *pane).collect::<Vec<_>>();
        let mut view = self.view()?;
        // Each round doubles every pane of the round before: side by side, again side by side, then one above the other.
        for column in [false, false, true] {
            for pane in ids(&view) {
                self.core.focus_pane_in("main", pane).map_err(|_| "a pane could not be focused")?;
                view = self.core.split_in("main", column).map_err(|_| "a pane could not be split")?;
                self.show(&view)?;
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        let panes = ids(&view);
        if panes.len() != PANES {
            return Err("the panes did not split");
        }
        Ok(panes)
    }

    fn panes(&self) -> Result<(), &'static str> {
        self.pause_to_settle();
        self.sample("one");
        let panes = self.split_to_panes()?;
        self.pause_to_settle();
        self.sample("eight");
        let dir = self.plan.dir.to_str().ok_or("the work folder is not text")?;
        let fill = self.plan.dir.join("fill.txt");
        std::fs::write(&fill, fill_text()).map_err(|_| "the fill file could not be written")?;
        for (i, pane) in panes.iter().enumerate() {
            let line = format!("stty size > '{dir}/size-{i}'; cat '{dir}/fill.txt'; touch '{dir}/filled-{i}'");
            self.type_line(*pane, &line)?;
        }
        let deadline = Instant::now() + FILL_DEADLINE;
        while !(0..panes.len()).all(|i| self.plan.dir.join(format!("filled-{i}")).exists()) {
            if Instant::now() > deadline {
                return Err("the panes did not finish their output in time");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        self.pause_to_settle();
        self.sample("full");
        self.events.value("panes", panes.len() as f64);
        if let Some((rows, cols)) = std::fs::read_to_string(self.plan.dir.join("size-0")).ok().and_then(|t| grid_of(&t)) {
            self.events.value("rows", f64::from(rows));
            self.events.value("cols", f64::from(cols));
        }
        Ok(())
    }

    /// A looping animation in the pane: playing in the focused window, then behind another tab, then minimised.
    fn animation(&self, window: &WebviewWindow) -> Result<(), &'static str> {
        self.pause_to_settle();
        let dir = self.plan.dir.to_str().ok_or("the work folder is not text")?;
        let first = self.view()?.focus;
        self.type_line(first, &format!("cat '{dir}/anim.kitty'"))?;
        std::thread::sleep(Duration::from_secs(1));
        let _ = window.set_focus();
        self.measure("focused_animation", &|| window.is_focused().unwrap_or(false));
        let view = self.core.new_tab_in("main").map_err(|_| "no new tab")?;
        self.show(&view)?;
        self.measure("hidden_tab_animation", &|| self.view().is_ok_and(|v| v.focus != first));
        let view = self.core.select_tab_in("main", 0).map_err(|_| "the tab could not be selected")?;
        self.show(&view)?;
        std::thread::sleep(Duration::from_secs(1));
        window.minimize().map_err(|_| "the window could not be minimised")?;
        self.measure("minimised_animation", &|| window.is_minimized().unwrap_or(false));
        Ok(())
    }
}

/// A number of a report.
fn number(report: &serde_json::Value, field: &str) -> Result<f64, &'static str> {
    report[field].as_f64().filter(|n| n.is_finite()).ok_or("the page sent a report without a number")
}

/// The lines that fill a pane's scrollback.
fn fill_text() -> Vec<u8> {
    let mut out = Vec::with_capacity(FILL_LINES * (FILL_COLUMNS + 1));
    for n in 0..FILL_LINES {
        out.extend((0..FILL_COLUMNS).map(|c| b'a' + ((n + c) % 26) as u8));
        out.push(b'\n');
    }
    out
}

/// `stty size`: rows then columns.
fn grid_of(text: &str) -> Option<(u16, u16)> {
    let mut parts = text.split_whitespace().map(|p| p.parse::<u16>().ok());
    Some((parts.next()??, parts.next()??))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use holzwave_host::seams::NeutralHost;

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        move |name| map.get(name).cloned()
    }

    const DIR_VALUE: &str = if cfg!(windows) { r"C:\work" } else { "/work" };

    #[test]
    fn without_a_scenario_nothing_of_the_harness_runs() {
        assert_eq!(parse(&env(&[(DIR, DIR_VALUE)])), Ok(None));
    }

    #[test]
    fn a_scenario_of_the_list_with_an_absolute_folder_is_a_plan() {
        let plan = parse(&env(&[(SCENARIO, "idle"), (DIR, DIR_VALUE), (SETTLE, "3"), (WINDOW, "600")]));
        let expected = Plan {
            scenario: Scenario::Idle,
            dir: PathBuf::from(DIR_VALUE),
            settle: Duration::from_secs(3),
            window: Duration::from_secs(600),
        };
        assert_eq!(plan, Ok(Some(expected)));
        for name in ["memory", "panes", "animation", "start", "latency", "settings", "pdf"] {
            assert!(matches!(parse(&env(&[(SCENARIO, name), (DIR, DIR_VALUE)])), Ok(Some(_))), "{name}");
        }
    }

    #[test]
    fn an_unknown_scenario_a_relative_folder_or_a_duration_out_of_range_is_refused() {
        let base = [(SCENARIO, "idle"), (DIR, DIR_VALUE)];
        for bad in [
            [(SCENARIO, "shell"), (DIR, DIR_VALUE)],
            [(SCENARIO, ""), (DIR, DIR_VALUE)],
            [(SCENARIO, "idle"), (DIR, "work")],
            [(SCENARIO, "idle"), (DIR, "/a'b")],
            [(SCENARIO, "idle"), (DIR, "/a\nb")],
        ] {
            assert!(parse(&env(&bad)).is_err(), "{bad:?}");
        }
        assert!(parse(&env(&[(SCENARIO, "idle")])).is_err(), "no folder");
        for (name, value) in [(SETTLE, "0"), (SETTLE, "601"), (WINDOW, "x"), (WINDOW, "-1")] {
            let mut pairs = base.to_vec();
            pairs.push((name, value));
            assert!(parse(&env(&pairs)).is_err(), "{name}={value}");
        }
    }

    #[test]
    fn a_measured_app_keeps_its_secrets_in_memory() {
        let platform: Arc<dyn Host> = Arc::new(NeutralHost::new());
        let wrapped = with_memory_secrets(platform.clone());
        wrapped.secrets().set("ssh:perf", "secret").expect("a memory store");
        assert_eq!(platform.secrets().get("ssh:perf").expect("readable"), None, "the platform's store is not touched");
        assert!(!Arc::ptr_eq(&wrapped.secrets(), &platform.secrets()));
        assert!(wrapped.vault().is_none());
    }

    #[test]
    fn the_lines_are_numbered_and_carry_the_event() {
        let events = Events::default();
        let first = events.line("ready", serde_json::json!({}));
        let second = events.line("value", serde_json::json!({ "name": "rows", "value": 3.0 }));
        let parse = |line: &str| -> serde_json::Value {
            serde_json::from_str(line.strip_prefix("HOLZPERF ").expect("the prefix")).expect("JSON")
        };
        assert_eq!(parse(&first)["seq"], 1);
        assert_eq!(parse(&second)["seq"], 2);
        assert_eq!(parse(&second)["event"], "value");
        assert_eq!(parse(&second)["name"], "rows");
    }

    #[test]
    fn only_the_scenarios_that_time_painting_observe_the_page() {
        for (name, observed) in [("memory", false), ("idle", false), ("panes", false), ("animation", false), ("start", true), ("latency", true), ("settings", true), ("pdf", true)] {
            assert_eq!(Scenario::named(name).expect("known").observes(), observed, "{name}");
        }
    }

    #[test]
    fn reports_of_the_page_are_read_in_order() {
        let reports = Reports::default();
        reports.take("a title of the page");
        reports.take("holzperf:1:{\"kind\":\"first_frame\",\"at\":5}");
        reports.take("holzperf:1:{\"kind\":\"first_frame\",\"at\":5}");
        reports.take("holzperf:2:{\"kind\":\"settings\",\"ms\":7}");
        let report = reports.wait("settings", Duration::ZERO).expect("the second report");
        assert_eq!(number(&report, "ms"), Ok(7.0));
        assert!(reports.wait("settings", Duration::ZERO).is_err(), "each report is read once");
    }

    #[test]
    fn a_report_out_of_order_of_another_form_or_too_long_is_refused() {
        let long = format!("holzperf:1:{{\"kind\":\"keys\",\"x\":\"{}\"}}", "a".repeat(MAX_REPORT));
        for bad in ["holzperf:2:{\"kind\":\"keys\"}", "holzperf:1:{}", "holzperf:1:nonsense", "holzperf:x", long.as_str()] {
            let reports = Reports::default();
            reports.take(bad);
            assert_eq!(reports.wait("keys", Duration::ZERO), Err("the page sent an unusable report"));
        }
        let failed = Reports::default();
        failed.take("holzperf:1:{\"kind\":\"failed\",\"detail\":\"no\"}");
        assert_eq!(failed.wait("keys", Duration::ZERO), Err("the page could not measure"));
    }

    #[test]
    fn the_grid_of_stty_is_rows_then_columns() {
        assert_eq!(grid_of("24 80\n"), Some((24, 80)));
        assert_eq!(grid_of("24\n"), None);
    }
}
