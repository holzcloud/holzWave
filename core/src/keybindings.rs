// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Key bindings: the action ids, the chord grammar, the defaults per platform, and validation of user overrides.
//!
//! One chord has one canonical text form, `Cmd+Shift+D`: the modifiers in the fixed order Cmd, Ctrl, Alt, Shift and
//! then the key, letters in upper case. The webview builds that string from a `KeyboardEvent`, the keybinding
//! editor writes it to `settings.json`, and [`Chord::parse`] reads it back, so all three agree on one spelling.
//!
//! std only. There are four default tables, chosen by a name (`macos`, `windows`, `web`, anything else is Linux) in
//! [`actions_for`]; [`actions`] is the one for the OS this build runs on. The `web` table is the Linux table with
//! five chords moved: a browser keeps `Ctrl+W`, `Ctrl+T`, `Ctrl+N`, `Ctrl+Tab`, `Ctrl+PageUp` and `Ctrl+PageDown`
//! for itself, and also `Ctrl+Shift+W`, `Ctrl+Shift+T`, `Ctrl+Shift+N` (close window, reopen tab, private window)
//! and `Ctrl+Shift+Tab`, which sit under close pane, new tab, new workspace and the two tab steps on Linux. See
//! [`WEB_REBINDS`].
//!
//! Next and previous tab are `Ctrl+Tab` and `Ctrl+Shift+Tab` on every desktop platform, macOS included: the chord of
//! browsers, of Windows Terminal and of macOS Terminal. macOS keeps `Cmd` for everything else. Windows and Linux never
//! use `Cmd` (the Super key: the OS claims it) and never a plain `Ctrl+letter` or `Alt+letter` (those belong to the
//! shell: `Ctrl+C` is SIGINT, `Ctrl+D` is EOF). They use `Ctrl+Shift`, the terminal convention, with two exceptions:
//! tab numbers are `Alt+Shift+digit` because `Ctrl+Alt` is AltGr on Windows and would take typing away on a Swiss or
//! German layout, and nothing is on `Ctrl+Shift+E` because GNOME's input method (IBus) takes it for the emoji picker
//! (the two inline AI actions use `Y` and `G` on every platform for that reason). The line-editing actions follow what
//! each shell binds itself: Linux keeps `Ctrl+Left`, `Ctrl+Right` and `Ctrl+Backspace`; on Windows PSReadLine and cmd
//! bind those and Home and End already, so none of the six has a default there.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::OnceLock;

/// The named (non-character) keys of the grammar, in their canonical spelling. `F1` to `F24` are handled apart.
const NAMED_KEYS: &[&str] = &[
    "Space",
    "Enter",
    "Tab",
    "Escape",
    "Backspace",
    "Delete",
    "Insert",
    "Up",
    "Down",
    "Left",
    "Right",
    "Home",
    "End",
    "PageUp",
    "PageDown",
];

/// The keys on which a single Ctrl or Alt is bindable: they move or delete in a line editor and type no character,
/// so taking them does not take typing away (Option+7 on a Swiss layout stays with the encoder).
const NAVIGATION_KEYS: &[&str] = &["Left", "Right", "Up", "Down", "Home", "End", "Backspace", "Delete"];

/// Other spellings that are read as a named key.
const KEY_ALIASES: &[(&str, &str)] = &[("return", "Enter"), ("esc", "Escape")];

/// The highest function key of the grammar.
const MAX_FUNCTION_KEY: u8 = 24;

/// One key combination: the modifiers that are held and the key.
///
/// `key` is always in canonical form (see [`Chord::parse`]); a value built by hand with another spelling does not
/// compare equal to the parsed one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    /// The Command key (the Super or Windows key on other platforms).
    pub cmd: bool,
    pub ctrl: bool,
    /// The Alt key, called Option on macOS.
    pub alt: bool,
    pub shift: bool,
    /// A single character such as `D`, `]` or `1`, or one of the named keys `Space`, `Enter`, `Tab`, `Escape`,
    /// `Backspace`, `Delete`, `Insert`, `Up`, `Down`, `Left`, `Right`, `Home`, `End`, `PageUp`, `PageDown` and
    /// `F1` to `F24`.
    pub key: String,
}

impl Chord {
    /// Read a chord from its text form.
    ///
    /// Parts are separated by `+`; every part but the last is a modifier (`Cmd`, `Command`, `Meta`, `Super`,
    /// `Ctrl`, `Control`, `Alt`, `Option`, `Shift`, any case, each at most once) and the last is the key: one
    /// printable character, or a named key in any case. `+` itself is not a key of the grammar (it is `Shift+=`
    /// on most layouts), which keeps the separator unambiguous.
    ///
    /// The error says what is wrong in a plain sentence.
    pub fn parse(text: &str) -> Result<Chord, String> {
        if text.trim().is_empty() {
            return Err("the key combination is empty".into());
        }
        let parts: Vec<&str> = text.split('+').map(str::trim).collect();
        if parts.iter().any(|p| p.is_empty()) {
            return Err(format!("{:?} has an empty part between its plus signs", shown(text)));
        }
        let (key_part, modifier_parts) = parts.split_last().expect("split of a non-empty text has a last part");
        let mut chord = Chord { cmd: false, ctrl: false, alt: false, shift: false, key: String::new() };
        for part in modifier_parts {
            let flag = match part.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "meta" | "super" => &mut chord.cmd,
                "ctrl" | "control" => &mut chord.ctrl,
                "alt" | "option" | "opt" => &mut chord.alt,
                "shift" => &mut chord.shift,
                _ => return Err(format!("{:?} is not a modifier (Cmd, Ctrl, Alt or Shift)", shown(part))),
            };
            if *flag {
                return Err(format!("the modifier {:?} appears twice", shown(part)));
            }
            *flag = true;
        }
        chord.key = parse_key(key_part)?;
        Ok(chord)
    }

    /// Whether a user may bind this chord to an action.
    ///
    /// The terminal owns the plain keys: a binding must never swallow input that a program expects. So a chord
    /// needs Cmd, or at least two modifiers one of which is Ctrl or Alt, or a single Ctrl or Alt on a navigation key
    /// (`Alt+Left`, `Ctrl+Backspace`), or a function key alone or with Shift (`F6`, `Shift+F6`: they type no character,
    /// and the page leaves them to a program on the alternate screen). `D`, `Shift+D`, `Ctrl+D`, `Alt+D` and
    /// `Escape` stay with the encoder; `Cmd+D`, `Ctrl+Alt+D` and `Ctrl+Shift+PageDown` are free to bind.
    ///
    /// `Ctrl+Tab` is bindable as well: it types no character (the engine sends it as an escape sequence), and browsers
    /// and tabbed terminals use it for the next tab. `Alt+Tab` stays refused: it is the window switcher of Windows
    /// and Linux.
    pub fn is_bindable(&self) -> bool {
        self.cmd
            || (self.modifier_count() >= 2 && (self.ctrl || self.alt))
            || (self.modifier_count() == 1 && (self.ctrl || self.alt) && NAVIGATION_KEYS.contains(&self.key.as_str()))
            || (self.modifier_count() == 1 && self.ctrl && self.key == "Tab")
            || (!self.ctrl && !self.alt && self.is_function_key())
    }

    /// Whether the key is one of `F1` to `F24`.
    fn is_function_key(&self) -> bool {
        self.key.strip_prefix('F').is_some_and(|digits| {
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) && digits.parse::<u8>().is_ok_and(|n| (1..=MAX_FUNCTION_KEY).contains(&n))
        })
    }

    /// How many of the four modifiers are held.
    pub fn modifier_count(&self) -> usize {
        [self.cmd, self.ctrl, self.alt, self.shift].iter().filter(|m| **m).count()
    }
}

/// The canonical spelling of a key, or why the text is not a key.
fn parse_key(text: &str) -> Result<String, String> {
    let lower = text.to_ascii_lowercase();
    if let Some(name) = NAMED_KEYS.iter().find(|n| n.to_ascii_lowercase() == lower) {
        return Ok((*name).to_string());
    }
    if let Some((_, name)) = KEY_ALIASES.iter().find(|(alias, _)| *alias == lower) {
        return Ok((*name).to_string());
    }
    if let Some(digits) = lower.strip_prefix('f') {
        // `F01` is refused so that every function key has exactly one spelling.
        let plain = !digits.is_empty() && !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit());
        let number = digits.parse::<u8>().ok().filter(|n| (1..=MAX_FUNCTION_KEY).contains(n));
        if let (true, Some(n)) = (plain, number) {
            return Ok(format!("F{n}"));
        }
    }
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_control() || c.is_whitespace() => {
            Err(format!("{:?} is not a printable key; write Space, Tab or Enter by name", c.to_string()))
        }
        // Format characters, combining marks and the like: a key must be something the editor can show.
        (Some(c), None) if c.escape_debug().to_string().starts_with("\\u{") => {
            Err(format!("{:?} is not a printable key", c.to_string()))
        }
        (Some(c), None) => Ok(upper(c)),
        _ => Err(format!("{:?} is not a key (one character or a name such as Enter or F5)", shown(text))),
    }
}

/// A letter in upper case when that is a single character; anything else as it is.
fn upper(c: char) -> String {
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u.to_string(),
        _ => c.to_string(),
    }
}

/// The first part of text that came from outside, for a message.
fn shown(text: &str) -> String {
    text.chars().take(40).collect()
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [(self.cmd, "Cmd"), (self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")] {
            if held {
                write!(f, "{name}+")?;
            }
        }
        f.write_str(&self.key)
    }
}

/// One user-visible action.
#[derive(Debug, PartialEq, Eq)]
pub struct ActionInfo {
    /// The stable id used in `settings.json`, in the command palette and by the frontend: `pane.split_right`.
    pub id: &'static str,
    /// A short English label for the command palette and the editor.
    pub title: &'static str,
    /// The default chord in canonical form, or `None` for an action that is unbound until the user binds it.
    pub default: Option<&'static str>,
}

const fn action(id: &'static str, title: &'static str, default: &'static str) -> ActionInfo {
    ActionInfo { id, title, default: Some(default) }
}

const fn unbound(id: &'static str, title: &'static str) -> ActionInfo {
    ActionInfo { id, title, default: None }
}

/// The base part of the macOS default table. Order is the order of the editor, and the other tables keep it.
static BASE_MACOS: [ActionInfo; 56] = [
    action("pane.split_right", "Split pane right", "Cmd+D"),
    action("pane.split_down", "Split pane down", "Cmd+Shift+D"),
    action("pane.close", "Close pane", "Cmd+W"),
    action("pane.focus_next", "Focus next pane", "Cmd+]"),
    action("pane.focus_prev", "Focus previous pane", "Cmd+["),
    action("tab.new", "New tab", "Cmd+T"),
    action("tab.select_1", "Select tab 1", "Cmd+1"),
    action("tab.select_2", "Select tab 2", "Cmd+2"),
    action("tab.select_3", "Select tab 3", "Cmd+3"),
    action("tab.select_4", "Select tab 4", "Cmd+4"),
    action("tab.select_5", "Select tab 5", "Cmd+5"),
    action("tab.select_6", "Select tab 6", "Cmd+6"),
    action("tab.select_7", "Select tab 7", "Cmd+7"),
    action("tab.select_8", "Select tab 8", "Cmd+8"),
    action("tab.select_9", "Select tab 9", "Cmd+9"),
    action("workspace.new", "New workspace", "Cmd+Shift+N"),
    action("workspace.select_1", "Select workspace 1", "Cmd+Alt+1"),
    action("workspace.select_2", "Select workspace 2", "Cmd+Alt+2"),
    action("workspace.select_3", "Select workspace 3", "Cmd+Alt+3"),
    action("workspace.select_4", "Select workspace 4", "Cmd+Alt+4"),
    action("workspace.select_5", "Select workspace 5", "Cmd+Alt+5"),
    action("workspace.select_6", "Select workspace 6", "Cmd+Alt+6"),
    action("workspace.select_7", "Select workspace 7", "Cmd+Alt+7"),
    action("workspace.select_8", "Select workspace 8", "Cmd+Alt+8"),
    action("workspace.select_9", "Select workspace 9", "Cmd+Alt+9"),
    action("palette.open", "Open command palette", "Cmd+K"),
    action("search.open", "Search in scrollback", "Cmd+F"),
    action("copy_mode.enter", "Enter copy mode", "Cmd+Shift+X"),
    action("hints.open", "Show hints", "Cmd+Shift+Space"),
    action("history.open", "Search the history", "Cmd+Shift+H"),
    action("sidebar.toggle", "Show or hide the sidebar", "Cmd+B"),
    action("ai.open", "Open the AI chat", "Cmd+Shift+A"),
    action("ai.explain_error", "Explain error", "Cmd+Shift+Y"),
    action("ai.command_from_description", "Command from description", "Cmd+Shift+G"),
    action("font.increase", "Increase font size", "Cmd+="),
    action("font.decrease", "Decrease font size", "Cmd+-"),
    action("font.reset", "Reset font size", "Cmd+0"),
    action("settings.open", "Open settings", "Cmd+,"),
    unbound("tab.rename", "Rename tab"),
    unbound("pane.rename", "Rename pane"),
    unbound("workspace.rename", "Rename workspace"),
    unbound("pane.swap_next", "Swap with next pane"),
    unbound("pane.move_next_tab", "Move pane to next tab"),
    unbound("pane.move_prev_tab", "Move pane to previous tab"),
    unbound("pane.move_to_new_window", "Move pane to new window"),
    unbound("tab.move_to_new_window", "Move tab to new window"),
    unbound("tab.close", "Close tab"),
    unbound("workspace.close", "Close workspace"),
    unbound("ai.new_chat", "New AI chat"),
    unbound("integration.context", "Show the Context section"),
    unbound("integration.profiles", "Integration profiles…"),
    action("region.focus_next", "Focus next region", "F6"),
    action("region.focus_prev", "Focus previous region", "Shift+F6"),
    unbound("bar.focus", "Focus the bar"),
    action("tab.next", "Next tab", "Ctrl+Tab"),
    action("tab.prev", "Previous tab", "Ctrl+Shift+Tab"),
];

/// The base part for Windows and Linux: the same actions in the same order, on `Ctrl+Shift` (see the module docs).
static BASE_OTHER: [ActionInfo; 56] = [
    action("pane.split_right", "Split pane right", "Ctrl+Shift+D"),
    action("pane.split_down", "Split pane down", "Ctrl+Shift+O"),
    action("pane.close", "Close pane", "Ctrl+Shift+W"),
    action("pane.focus_next", "Focus next pane", "Ctrl+Shift+]"),
    action("pane.focus_prev", "Focus previous pane", "Ctrl+Shift+["),
    action("tab.new", "New tab", "Ctrl+Shift+T"),
    action("tab.select_1", "Select tab 1", "Alt+Shift+1"),
    action("tab.select_2", "Select tab 2", "Alt+Shift+2"),
    action("tab.select_3", "Select tab 3", "Alt+Shift+3"),
    action("tab.select_4", "Select tab 4", "Alt+Shift+4"),
    action("tab.select_5", "Select tab 5", "Alt+Shift+5"),
    action("tab.select_6", "Select tab 6", "Alt+Shift+6"),
    action("tab.select_7", "Select tab 7", "Alt+Shift+7"),
    action("tab.select_8", "Select tab 8", "Alt+Shift+8"),
    action("tab.select_9", "Select tab 9", "Alt+Shift+9"),
    action("workspace.new", "New workspace", "Ctrl+Shift+N"),
    action("workspace.select_1", "Select workspace 1", "Ctrl+Shift+1"),
    action("workspace.select_2", "Select workspace 2", "Ctrl+Shift+2"),
    action("workspace.select_3", "Select workspace 3", "Ctrl+Shift+3"),
    action("workspace.select_4", "Select workspace 4", "Ctrl+Shift+4"),
    action("workspace.select_5", "Select workspace 5", "Ctrl+Shift+5"),
    action("workspace.select_6", "Select workspace 6", "Ctrl+Shift+6"),
    action("workspace.select_7", "Select workspace 7", "Ctrl+Shift+7"),
    action("workspace.select_8", "Select workspace 8", "Ctrl+Shift+8"),
    action("workspace.select_9", "Select workspace 9", "Ctrl+Shift+9"),
    action("palette.open", "Open command palette", "Ctrl+Shift+P"),
    action("search.open", "Search in scrollback", "Ctrl+Shift+F"),
    action("copy_mode.enter", "Enter copy mode", "Ctrl+Shift+X"),
    action("hints.open", "Show hints", "Ctrl+Shift+Space"),
    action("history.open", "Search the history", "Ctrl+Shift+H"),
    action("sidebar.toggle", "Show or hide the sidebar", "Ctrl+Shift+B"),
    action("ai.open", "Open the AI chat", "Ctrl+Shift+A"),
    action("ai.explain_error", "Explain error", "Ctrl+Shift+Y"),
    action("ai.command_from_description", "Command from description", "Ctrl+Shift+G"),
    action("font.increase", "Increase font size", "Ctrl+Shift+="),
    action("font.decrease", "Decrease font size", "Ctrl+Shift+-"),
    action("font.reset", "Reset font size", "Ctrl+Shift+0"),
    action("settings.open", "Open settings", "Ctrl+Shift+,"),
    unbound("tab.rename", "Rename tab"),
    unbound("pane.rename", "Rename pane"),
    unbound("workspace.rename", "Rename workspace"),
    unbound("pane.swap_next", "Swap with next pane"),
    unbound("pane.move_next_tab", "Move pane to next tab"),
    unbound("pane.move_prev_tab", "Move pane to previous tab"),
    unbound("pane.move_to_new_window", "Move pane to new window"),
    unbound("tab.move_to_new_window", "Move tab to new window"),
    unbound("tab.close", "Close tab"),
    unbound("workspace.close", "Close workspace"),
    unbound("ai.new_chat", "New AI chat"),
    unbound("integration.context", "Show the Context section"),
    unbound("integration.profiles", "Integration profiles…"),
    action("region.focus_next", "Focus next region", "F6"),
    action("region.focus_prev", "Focus previous region", "Shift+F6"),
    unbound("bar.focus", "Focus the bar"),
    action("tab.next", "Next tab", "Ctrl+Tab"),
    action("tab.prev", "Previous tab", "Ctrl+Shift+Tab"),
];

/// The line-editing actions with the macOS standard as default: Option moves and deletes by word, Cmd by line.
static EDIT_ACTIONS_MACOS: [ActionInfo; 6] = [
    action("edit.word_back", "Move one word back", "Alt+Left"),
    action("edit.word_forward", "Move one word forward", "Alt+Right"),
    action("edit.line_start", "Move to the start of the line", "Cmd+Left"),
    action("edit.line_end", "Move to the end of the line", "Cmd+Right"),
    action("edit.delete_word_back", "Delete the word before the cursor", "Alt+Backspace"),
    action("edit.delete_to_line_start", "Delete to the start of the line", "Cmd+Backspace"),
];

/// The line-editing actions with the Linux standard as default: Ctrl moves and deletes by word, and Home and End
/// already reach the shell through the key encoder, so line start and end stay unbound.
static EDIT_ACTIONS_LINUX: [ActionInfo; 6] = [
    action("edit.word_back", "Move one word back", "Ctrl+Left"),
    action("edit.word_forward", "Move one word forward", "Ctrl+Right"),
    unbound("edit.line_start", "Move to the start of the line"),
    unbound("edit.line_end", "Move to the end of the line"),
    action("edit.delete_word_back", "Delete the word before the cursor", "Ctrl+Backspace"),
    unbound("edit.delete_to_line_start", "Delete to the start of the line"),
];

/// The line-editing actions on Windows: PSReadLine and cmd bind Ctrl+Arrow, Ctrl+Backspace, Home and End themselves,
/// so an action that sends ESC b or ESC f would only get in their way. All six are unbound until the user binds them.
static EDIT_ACTIONS_WINDOWS: [ActionInfo; 6] = [
    unbound("edit.word_back", "Move one word back"),
    unbound("edit.word_forward", "Move one word forward"),
    unbound("edit.line_start", "Move to the start of the line"),
    unbound("edit.line_end", "Move to the end of the line"),
    unbound("edit.delete_word_back", "Delete the word before the cursor"),
    unbound("edit.delete_to_line_start", "Delete to the start of the line"),
];

/// The five defaults of the Linux table that the browser build replaces, as `(action id, chord)`. A browser keeps
/// `Ctrl+Shift+W`, `Ctrl+Shift+T` and `Ctrl+Shift+N` for itself, so close pane, new tab and new workspace move to
/// `Alt+Shift` and the same letter, next to the `Alt+Shift+digit` tab numbers. It also keeps `Ctrl+Tab` and
/// `Ctrl+Shift+Tab`, so next and previous tab move to `Alt+Shift` and the two bracket keys. The page matches those by
/// the physical key, because Shift, Option and the layout change what the key types. A shell or Emacs would read the
/// two as `M-}` and `M-{`; the person can move or unbind them. Every other row is the Linux row.
const WEB_REBINDS: &[(&str, &str)] = &[
    ("pane.close", "Alt+Shift+W"),     // Linux: Ctrl+Shift+W, a browser closes its window
    ("tab.new", "Alt+Shift+T"),        // Linux: Ctrl+Shift+T, a browser reopens a closed tab
    ("workspace.new", "Alt+Shift+N"),  // Linux: Ctrl+Shift+N, a browser opens a private window
    ("tab.next", "Alt+Shift+]"),       // Linux: Ctrl+Tab, a browser shows its next tab
    ("tab.prev", "Alt+Shift+["),       // Linux: Ctrl+Shift+Tab, a browser shows its previous tab
];

/// Every action with its default chord in the table of that name: `macos`, `windows` and `web` (the browser build:
/// the Linux table with the five chords of [`WEB_REBINDS`]); any other name, `linux` included, is Linux, so the
/// spelling is exactly that of `std::env::consts::OS` and of the app's `app_info`. The one place that chooses the
/// default table: the base part of the platform, then its line-editing actions. Each table is built once.
pub fn actions_for(os: &str) -> &'static [ActionInfo] {
    static MACOS: OnceLock<Vec<ActionInfo>> = OnceLock::new();
    static WINDOWS: OnceLock<Vec<ActionInfo>> = OnceLock::new();
    static LINUX: OnceLock<Vec<ActionInfo>> = OnceLock::new();
    static WEB: OnceLock<Vec<ActionInfo>> = OnceLock::new();
    let (cell, base, edit, rebinds): (&OnceLock<Vec<ActionInfo>>, &[ActionInfo], &[ActionInfo], &[(&str, &str)]) =
        match os {
            "macos" => (&MACOS, &BASE_MACOS, &EDIT_ACTIONS_MACOS, &[]),
            "windows" => (&WINDOWS, &BASE_OTHER, &EDIT_ACTIONS_WINDOWS, &[]),
            "web" => (&WEB, &BASE_OTHER, &EDIT_ACTIONS_LINUX, WEB_REBINDS),
            _ => (&LINUX, &BASE_OTHER, &EDIT_ACTIONS_LINUX, &[]),
        };
    cell.get_or_init(|| {
        base.iter()
            .chain(edit)
            .map(|a| {
                let default = rebinds.iter().find(|(id, _)| *id == a.id).map(|(_, chord)| *chord).or(a.default);
                ActionInfo { id: a.id, title: a.title, default }
            })
            .collect()
    })
}

/// Every action of this build with its default chord: [`actions_for`] with the OS the build runs on.
pub fn actions() -> &'static [ActionInfo] {
    actions_for(std::env::consts::OS)
}

/// One row of the key binding editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingRow {
    pub action: &'static str,
    pub title: &'static str,
    /// The chord in canonical form, or `None` when the action is unbound.
    pub chord: Option<String>,
    /// Whether the action has the chord of the default table (including "no chord" for an action without one).
    pub is_default: bool,
}

#[derive(Clone, Debug)]
struct Entry {
    info: &'static ActionInfo,
    chord: Option<Chord>,
    is_default: bool,
}

/// The resolved binding table: for each action the chord that is in force, and the reverse lookup the matcher
/// uses on every key press.
#[derive(Clone, Debug)]
pub struct Keybindings {
    /// In the order of [`actions_for`] of the table's OS.
    entries: Vec<Entry>,
    by_chord: HashMap<Chord, usize>,
}

impl Default for Keybindings {
    fn default() -> Self {
        Keybindings::default_for(std::env::consts::OS)
    }
}

impl Keybindings {
    /// The default table of the OS of that name, with no override.
    pub fn default_for(os: &str) -> Keybindings {
        Keybindings::resolve_for(os, &BTreeMap::new()).0
    }

    /// [`resolve_for`](Self::resolve_for) with the OS this build runs on.
    pub fn resolve(overrides: &BTreeMap<String, String>) -> (Keybindings, Vec<String>) {
        Keybindings::resolve_for(std::env::consts::OS, overrides)
    }

    /// Apply the `overrides` of `settings.json` (action id to chord text, as `Settings::keybindings` holds them) to the
    /// default table of the OS of that name. Returns the table and one plain sentence per override that could not be
    /// used, which the editor can show next to the row. Nothing here errors: a bad entry is reported and ignored.
    ///
    /// The policy, in order:
    ///
    /// - an unknown action id is ignored;
    /// - the empty string unbinds a known action (no warning);
    /// - a chord that does not parse, or that [`Chord::is_bindable`] refuses, is ignored and the default stays;
    /// - two overrides on one chord: the alphabetically earlier action keeps it, the later one is ignored and
    ///   keeps its default;
    /// - an override beats a default: the action that had the chord by default is unbound, with a warning.
    ///
    /// Afterwards no chord belongs to two actions.
    pub fn resolve_for(os: &str, overrides: &BTreeMap<String, String>) -> (Keybindings, Vec<String>) {
        let mut warnings = Vec::new();
        let infos = actions_for(os);
        let mut chords: Vec<Option<Chord>> =
            infos.iter().map(|a| a.default.and_then(|d| Chord::parse(d).ok())).collect();
        let keeps = |index: usize| match infos[index].default {
            Some(default) => format!("the default {default} stays"),
            None => "the action stays unbound".to_string(),
        };
        // Which actions carry an accepted override, and which override holds which chord.
        let mut overridden = vec![false; infos.len()];
        let mut claimed: HashMap<Chord, usize> = HashMap::new();

        // BTreeMap order is the alphabetical order of the action ids, which is the tie-break of the policy.
        for (action, text) in overrides {
            let Some(index) = infos.iter().position(|a| a.id == action) else {
                warnings.push(format!("Unknown action {:?}; the binding is ignored.", shown(action)));
                continue;
            };
            let id = infos[index].id;
            if text.is_empty() {
                chords[index] = None;
                overridden[index] = true;
                continue;
            }
            let chord = match Chord::parse(text) {
                Ok(chord) => chord,
                Err(reason) => {
                    warnings.push(format!(
                        "The key combination {:?} for {id} cannot be used ({reason}); {}.",
                        shown(text),
                        keeps(index)
                    ));
                    continue;
                }
            };
            if !chord.is_bindable() {
                warnings.push(format!(
                    "The key combination {chord} for {id} is not allowed because it would take plain typing \
                     away from the terminal; use Cmd, a function key, or two modifiers including Ctrl or Alt; {}.",
                    keeps(index)
                ));
                continue;
            }
            if let Some(&holder) = claimed.get(&chord) {
                warnings.push(format!(
                    "{id} cannot use {chord} because {} already uses it; the binding is ignored and {}.",
                    infos[holder].id,
                    keeps(index)
                ));
                continue;
            }
            claimed.insert(chord.clone(), index);
            chords[index] = Some(chord);
            overridden[index] = true;
        }

        // An override beats a default: whoever still holds a chord by default loses it.
        for index in 0..infos.len() {
            if overridden[index] {
                continue;
            }
            let Some(holder) = chords[index].as_ref().and_then(|c| claimed.get(c)).copied() else { continue };
            warnings.push(format!(
                "{} lost its default {} to {} and is unbound.",
                infos[index].id,
                chords[index].as_ref().map(ToString::to_string).unwrap_or_default(),
                infos[holder].id
            ));
            chords[index] = None;
        }
        (Keybindings::from_chords(infos, chords), warnings)
    }

    fn from_chords(infos: &'static [ActionInfo], chords: Vec<Option<Chord>>) -> Keybindings {
        let mut entries = Vec::with_capacity(chords.len());
        let mut by_chord = HashMap::new();
        for (index, (info, chord)) in infos.iter().zip(chords).enumerate() {
            let default = info.default.and_then(|d| Chord::parse(d).ok());
            if let Some(c) = &chord {
                by_chord.insert(c.clone(), index);
            }
            entries.push(Entry { info, is_default: chord == default, chord });
        }
        Keybindings { entries, by_chord }
    }

    /// The chord in force for `action`; `None` for an unknown action and for one that is unbound.
    pub fn chord_of(&self, action: &str) -> Option<&Chord> {
        self.entries.iter().find(|e| e.info.id == action).and_then(|e| e.chord.as_ref())
    }

    /// The action a pressed `chord` triggers, if any.
    pub fn action_of(&self, chord: &Chord) -> Option<&'static str> {
        self.by_chord.get(chord).map(|&i| self.entries[i].info.id)
    }

    /// One row per action in the order of the table, for the editor.
    pub fn table(&self) -> Vec<BindingRow> {
        self.entries
            .iter()
            .map(|e| BindingRow {
                action: e.info.id,
                title: e.info.title,
                chord: e.chord.as_ref().map(ToString::to_string),
                is_default: e.is_default,
            })
            .collect()
    }
}
