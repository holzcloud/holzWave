// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Tests for key bindings: the canonical chord form, the default action table, and how overrides from settings.json
//! resolve into the table the matcher and the keybinding editor read.

use std::collections::{BTreeMap, HashSet};

use holzwave_core::keybindings::{ActionInfo, Chord, Keybindings, actions, actions_for};

/// The three default tables, by the OS name `std::env::consts::OS` and the app's `app_info` use.
const OSES: [&str; 3] = ["macos", "windows", "linux"];
/// The table the macOS literals of the tests below are written against; the override policy is the same on all three.
const MAC: &str = "macos";

/// `text` parsed and printed back in canonical form.
fn canon(text: &str) -> Result<String, String> {
    Chord::parse(text).map(|c| c.to_string())
}

fn overrides(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(a, c)| ((*a).to_string(), (*c).to_string())).collect()
}

fn chord(text: &str) -> Chord {
    Chord::parse(text).unwrap_or_else(|e| panic!("{text:?} should parse: {e}"))
}

// ---- the canonical form ------------------------------------------------------------------------------

#[test]
fn spellings_of_one_chord_print_the_same_canonical_form() {
    assert_eq!(canon("cmd+shift+d"), Ok("Cmd+Shift+D".to_string()));
    assert_eq!(canon("Command+Shift+D"), Ok("Cmd+Shift+D".to_string()));
    assert_eq!(canon("CMD+SHIFT+d"), Ok("Cmd+Shift+D".to_string()));
}

#[test]
fn modifiers_print_in_the_fixed_order_whatever_order_they_were_written_in() {
    assert_eq!(canon("Shift+Alt+Ctrl+Cmd+Up"), Ok("Cmd+Ctrl+Alt+Shift+Up".to_string()));
    assert_eq!(canon("alt+cmd+1"), Ok("Cmd+Alt+1".to_string()));
}

#[test]
fn option_meta_and_super_are_accepted_aliases() {
    assert_eq!(canon("Option+Shift+X"), Ok("Alt+Shift+X".to_string()));
    assert_eq!(canon("Meta+K"), Ok("Cmd+K".to_string()));
    assert_eq!(canon("Super+K"), Ok("Cmd+K".to_string()));
    assert_eq!(canon("Control+Alt+Left"), Ok("Ctrl+Alt+Left".to_string()));
}

#[test]
fn letters_print_upper_case_and_punctuation_prints_as_itself() {
    assert_eq!(canon("cmd+x"), Ok("Cmd+X".to_string()));
    assert_eq!(canon("Cmd+]"), Ok("Cmd+]".to_string()));
    assert_eq!(canon("Cmd+,"), Ok("Cmd+,".to_string()));
    assert_eq!(canon("Cmd+="), Ok("Cmd+=".to_string()));
    assert_eq!(canon("Cmd+-"), Ok("Cmd+-".to_string()));
}

#[test]
fn named_keys_are_case_insensitive_and_print_in_their_canonical_spelling() {
    assert_eq!(canon("cmd+space"), Ok("Cmd+Space".to_string()));
    assert_eq!(canon("cmd+RETURN"), Ok("Cmd+Enter".to_string()));
    assert_eq!(canon("cmd+esc"), Ok("Cmd+Escape".to_string()));
    assert_eq!(canon("cmd+pagedown"), Ok("Cmd+PageDown".to_string()));
    assert_eq!(canon("cmd+f12"), Ok("Cmd+F12".to_string()));
}

#[test]
fn parse_exposes_modifiers_and_key_as_fields() {
    let c = chord("Cmd+Alt+1");
    assert!(c.cmd && c.alt && !c.ctrl && !c.shift);
    assert_eq!(c.key, "1");
}

// ---- the default table ----------------------------------------------------------------------------------

/// The action table of `os`, after checking that it is the full set: a loop over an empty table would pass vacuously.
fn all_actions(os: &str) -> &'static [ActionInfo] {
    // 15 named defaults, nine tab and nine workspace selections, the history and sidebar actions, the three chat actions
    // that have a chord, the thirteen that are unbound until the user binds them (two of them open the integrations), the two
    // region actions that have a chord and the one that has none, the two tab steps, and the six line-editing actions.
    assert_eq!(actions_for(os).len(), 15 + 9 + 9 + 2 + 3 + 13 + 3 + 2 + 6, "the {os} table holds 62 actions");
    actions_for(os)
}

/// The default chord of `action` in the table of `os`.
fn default_of(os: &str, action: &str) -> Option<&'static str> {
    actions_for(os).iter().find(|a| a.id == action).and_then(|a| a.default)
}

#[test]
fn the_default_table_holds_every_action_of_the_decisions() {
    let expected: Vec<(String, String)> = [
        ("pane.split_right", "Cmd+D"),
        ("pane.split_down", "Cmd+Shift+D"),
        ("pane.close", "Cmd+W"),
        ("pane.focus_next", "Cmd+]"),
        ("pane.focus_prev", "Cmd+["),
        ("tab.new", "Cmd+T"),
        ("workspace.new", "Cmd+Shift+N"),
        ("palette.open", "Cmd+K"),
        ("search.open", "Cmd+F"),
        ("copy_mode.enter", "Cmd+Shift+X"),
        ("hints.open", "Cmd+Shift+Space"),
        ("ai.open", "Cmd+Shift+A"),
        ("ai.explain_error", "Cmd+Shift+Y"),
        ("ai.command_from_description", "Cmd+Shift+G"),
        ("font.increase", "Cmd+="),
        ("font.decrease", "Cmd+-"),
        ("font.reset", "Cmd+0"),
        ("settings.open", "Cmd+,"),
        ("tab.next", "Ctrl+Tab"),
        ("tab.prev", "Ctrl+Shift+Tab"),
    ]
    .iter()
    .map(|(a, c)| ((*a).to_string(), (*c).to_string()))
    .chain((1..=9).map(|n| (format!("tab.select_{n}"), format!("Cmd+{n}"))))
    .chain((1..=9).map(|n| (format!("workspace.select_{n}"), format!("Cmd+Alt+{n}"))))
    .collect();
    for (action, chord) in &expected {
        assert_eq!(default_of(MAC, action), Some(chord.as_str()), "default of {action}");
    }
}

#[test]
fn closing_a_pane_is_cmd_w_not_cmd_shift_w() {
    // Cmd+W closes the pane and "Close Window" is gone from the menu.
    assert_eq!(default_of(MAC, "pane.close"), Some("Cmd+W"));
}

#[test]
fn every_action_has_a_title() {
    for os in OSES {
        for a in all_actions(os) {
            assert!(!a.title.trim().is_empty(), "{} has no title on {os}", a.id);
        }
    }
}

#[test]
fn default_chords_are_written_in_canonical_form() {
    for os in OSES {
        for a in all_actions(os) {
            if let Some(d) = a.default {
                assert_eq!(canon(d), Ok(d.to_string()), "default of {} on {os} is not canonical", a.id);
            }
        }
    }
}

#[test]
fn defaults_resolve_without_warnings_and_match_the_table() {
    for os in OSES {
        let (kb, warnings) = Keybindings::resolve_for(os, &BTreeMap::new());
        assert!(warnings.is_empty(), "{os}: {warnings:?}");
        for a in all_actions(os) {
            let want = a.default.map(chord);
            assert_eq!(kb.chord_of(a.id), want.as_ref(), "chord of {} on {os}", a.id);
        }
        assert_eq!(Keybindings::default_for(os).table(), kb.table(), "{os}");
    }
}

#[test]
fn the_three_tables_hold_the_same_actions_with_the_same_titles_in_the_same_order() {
    let mac = all_actions("macos");
    for os in ["windows", "linux"] {
        let other = all_actions(os);
        for (m, o) in mac.iter().zip(other) {
            assert_eq!((m.id, m.title), (o.id, o.title), "{os}");
        }
    }
}

#[test]
fn a_name_that_is_neither_macos_nor_windows_is_the_linux_table() {
    for name in ["linux", "freebsd", "", "android", "MacOS"] {
        assert_eq!(actions_for(name), all_actions("linux"), "{name:?}");
    }
}

#[test]
fn the_host_functions_use_the_table_of_the_os_the_build_runs_on() {
    let host = std::env::consts::OS;
    assert_eq!(actions(), all_actions(host));
    assert_eq!(Keybindings::default().table(), Keybindings::default_for(host).table());
    let o = overrides(&[("tab.new", "Ctrl+Alt+Shift+Y"), ("nonsense", "Ctrl+Alt+Q")]);
    let (host_table, host_warnings) = Keybindings::resolve(&o);
    let (named_table, named_warnings) = Keybindings::resolve_for(host, &o);
    assert_eq!(host_table.table(), named_table.table());
    assert_eq!(host_warnings, named_warnings);
}

#[test]
fn the_unbound_actions_stay_unbound_on_every_platform() {
    for os in OSES {
        for id in [
            "ai.new_chat",
            "tab.rename",
            "pane.rename",
            "workspace.rename",
            "pane.swap_next",
            "pane.move_next_tab",
            "pane.move_prev_tab",
            "pane.move_to_new_window",
            "tab.move_to_new_window",
            "tab.close",
            "workspace.close",
        ] {
            assert_eq!(default_of(os, id), None, "{id} on {os}");
        }
    }
}

#[test]
fn the_integration_actions_exist_on_every_platform_and_are_unbound() {
    for os in OSES {
        let table = all_actions(os);
        let ids: Vec<&str> = table.iter().map(|a| a.id).collect();
        // Appended after the last action of the base table, so every action before keeps its place.
        let at = ids.iter().position(|id| *id == "ai.new_chat").expect("ai.new_chat is in the table");
        assert_eq!(&ids[at + 1..at + 3], ["integration.context", "integration.profiles"], "the order on {os}");
        let title_of = |id: &str| table.iter().find(|a| a.id == id).map(|a| a.title);
        assert_eq!(title_of("integration.context"), Some("Show the Context section"), "title on {os}");
        assert_eq!(title_of("integration.profiles"), Some("Integration profiles\u{2026}"), "title on {os}");
        // No default chord: a chord would have to be free on three platforms and the design drew none.
        assert_eq!(default_of(os, "integration.context"), None, "integration.context on {os}");
        assert_eq!(default_of(os, "integration.profiles"), None, "integration.profiles on {os}");
        // A person can still give them one; the table accepts it like any other action.
        let o = overrides(&[("integration.context", "Ctrl+Alt+Shift+I"), ("integration.profiles", "Ctrl+Alt+Shift+J")]);
        let (kb, warnings) = Keybindings::resolve_for(os, &o);
        assert!(warnings.is_empty(), "{os}: {warnings:?}");
        assert_eq!(kb.chord_of("integration.context"), Some(&chord("Ctrl+Alt+Shift+I")), "{os}");
        assert_eq!(kb.chord_of("integration.profiles"), Some(&chord("Ctrl+Alt+Shift+J")), "{os}");
    }
}

#[test]
fn windows_and_linux_use_ctrl_shift_and_the_decided_chords() {
    let mut expected: Vec<(String, String)> = [
        ("pane.split_right", "Ctrl+Shift+D"),
        ("pane.split_down", "Ctrl+Shift+O"),
        ("pane.close", "Ctrl+Shift+W"),
        ("pane.focus_next", "Ctrl+Shift+]"),
        ("pane.focus_prev", "Ctrl+Shift+["),
        ("tab.new", "Ctrl+Shift+T"),
        ("workspace.new", "Ctrl+Shift+N"),
        ("palette.open", "Ctrl+Shift+P"),
        ("search.open", "Ctrl+Shift+F"),
        ("copy_mode.enter", "Ctrl+Shift+X"),
        ("hints.open", "Ctrl+Shift+Space"),
        ("ai.open", "Ctrl+Shift+A"),
        ("ai.explain_error", "Ctrl+Shift+Y"),
        ("ai.command_from_description", "Ctrl+Shift+G"),
        ("font.increase", "Ctrl+Shift+="),
        ("font.decrease", "Ctrl+Shift+-"),
        ("font.reset", "Ctrl+Shift+0"),
        ("settings.open", "Ctrl+Shift+,"),
        ("tab.next", "Ctrl+Tab"),
        ("tab.prev", "Ctrl+Shift+Tab"),
    ]
    .iter()
    .map(|(a, c)| ((*a).to_string(), (*c).to_string()))
    .collect();
    expected.extend((1..=9).map(|n| (format!("tab.select_{n}"), format!("Alt+Shift+{n}"))));
    expected.extend((1..=9).map(|n| (format!("workspace.select_{n}"), format!("Ctrl+Shift+{n}"))));
    for os in ["windows", "linux"] {
        for (action, chord) in &expected {
            assert_eq!(default_of(os, action), Some(chord.as_str()), "default of {action} on {os}");
        }
    }
}

#[test]
fn the_inline_ai_actions_follow_ai_open_and_keep_ctrl_shift_e_free() {
    for os in OSES {
        let ids: Vec<&str> = all_actions(os).iter().map(|a| a.id).collect();
        let at = ids.iter().position(|id| *id == "sidebar.toggle").expect("sidebar.toggle is in the table");
        assert_eq!(
            &ids[at + 1..at + 5],
            ["ai.open", "ai.explain_error", "ai.command_from_description", "font.increase"],
            "the order after sidebar.toggle on {os}"
        );
        let title_of = |id: &str| all_actions(os).iter().find(|a| a.id == id).map(|a| a.title);
        assert_eq!(title_of("ai.explain_error"), Some("Explain error"), "title on {os}");
        assert_eq!(title_of("ai.command_from_description"), Some("Command from description"), "title on {os}");
        if os == "macos" {
            continue;
        }
        for a in all_actions(os) {
            assert_ne!(a.default, Some("Ctrl+Shift+E"), "{} takes the chord GNOME's input method needs on {os}", a.id);
        }
        for id in ["ai.explain_error", "ai.command_from_description"] {
            let d = default_of(os, id).expect("both inline actions have a chord");
            assert!(chord(d).is_bindable(), "{d} of {id} is refused by the policy on {os}");
        }
    }
}

#[test]
fn no_windows_or_linux_default_takes_the_super_key_or_plain_typing() {
    for os in ["windows", "linux"] {
        for a in all_actions(os) {
            let Some(d) = a.default else { continue };
            let c = chord(d);
            assert!(!c.cmd, "{d} of {} on {os} uses the Super key", a.id);
            // A single Ctrl or Alt on a printable key belongs to the shell (Ctrl+C is SIGINT). A function key types nothing,
            // and neither does Ctrl+Tab, the chord of the next tab.
            if c.modifier_count() == 1 && !is_function_key(&c.key) && d != "Ctrl+Tab" {
                assert!(NAVIGATION.contains(&c.key.as_str()), "{d} of {} on {os} is a plain Ctrl or Alt key", a.id);
            }
            // Ctrl+Alt is AltGr on Windows: a printable key with both would take typing away.
            if os == "windows" && c.ctrl && c.alt {
                assert!(!is_printable(&c.key), "{d} of {} would take AltGr typing on Windows", a.id);
            }
        }
    }
}

/// `F1` to `F24`: the keys that type no character, so a default on one of them takes no typing away.
fn is_function_key(key: &str) -> bool {
    key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n))
}

/// The keys on which a single Ctrl or Alt is allowed, as in the bindability policy.
const NAVIGATION: [&str; 8] = ["Left", "Right", "Up", "Down", "Home", "End", "Backspace", "Delete"];

fn is_printable(key: &str) -> bool {
    key.chars().count() == 1 && key != "Space"
}

#[test]
fn the_override_policy_is_the_same_on_every_table() {
    // The displaced default is that platform's own chord; the policy itself does not change.
    for (os, default_chord) in [("macos", "Cmd+K"), ("windows", "Ctrl+Shift+P"), ("linux", "Ctrl+Shift+P")] {
        let (kb, warnings) = Keybindings::resolve_for(os, &overrides(&[("tab.new", default_chord)]));
        assert_eq!(kb.action_of(&chord(default_chord)), Some("tab.new"), "{os}");
        assert_eq!(kb.chord_of("palette.open"), None, "{os}: the displaced default is unbound");
        assert_eq!(warnings.len(), 1, "{os}: {warnings:?}");
    }
    // A macOS default is just a free chord on Windows.
    let (kb, warnings) = Keybindings::resolve_for("windows", &overrides(&[("tab.new", "Cmd+K")]));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kb.chord_of("palette.open"), Some(&chord("Ctrl+Shift+P")));
}

// ---- one override travels from the settings map to the resolved table ---------------------------------

#[test]
fn an_override_changes_exactly_one_action_and_is_reported_as_not_default() {
    let (kb, warnings) = Keybindings::resolve_for(MAC, &overrides(&[("pane.split_right", "Cmd+Shift+Enter")]));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kb.chord_of("pane.split_right").map(ToString::to_string), Some("Cmd+Shift+Enter".to_string()));

    let table = kb.table();
    assert_eq!(table.len(), actions_for(MAC).len(), "one row per action, in the table order");
    for (row, info) in table.iter().zip(actions_for(MAC)) {
        assert_eq!(row.action, info.id);
        assert_eq!(row.title, info.title);
        if row.action == "pane.split_right" {
            assert_eq!(row.chord.as_deref(), Some("Cmd+Shift+Enter"));
            assert!(!row.is_default);
        } else {
            assert_eq!(row.chord.as_deref(), info.default, "{} keeps its default", row.action);
            assert!(row.is_default, "{} is still default", row.action);
        }
    }
}

#[test]
fn an_override_is_matched_by_chord_and_the_old_default_no_longer_is() {
    let (kb, _) = Keybindings::resolve_for(MAC, &overrides(&[("pane.split_right", "Cmd+Shift+Enter")]));
    assert_eq!(kb.action_of(&chord("Cmd+Shift+Enter")), Some("pane.split_right"));
    assert_eq!(kb.action_of(&chord("Cmd+D")), None, "the default chord is free after the override");
}

#[test]
fn action_of_finds_every_default_chord_and_the_ids_are_unique() {
    for os in OSES {
        let (kb, _) = Keybindings::resolve_for(os, &BTreeMap::new());
        let mut ids = HashSet::new();
        for a in all_actions(os) {
            assert!(ids.insert(a.id), "duplicate action id {} on {os}", a.id);
            if let Some(d) = a.default {
                assert_eq!(kb.action_of(&chord(d)), Some(a.id), "chord {d} on {os}");
            }
        }
    }
}

#[test]
fn an_override_spelled_loosely_is_stored_in_canonical_form() {
    let (kb, warnings) = Keybindings::resolve_for(MAC, &overrides(&[("tab.new", "command+alt+t")]));
    assert!(warnings.is_empty(), "{warnings:?}");
    let row = kb.table().into_iter().find(|r| r.action == "tab.new").expect("tab.new row");
    assert_eq!(row.chord.as_deref(), Some("Cmd+Alt+T"));
}

#[test]
fn an_override_equal_to_the_default_counts_as_default() {
    let (kb, _) = Keybindings::resolve_for(MAC, &overrides(&[("pane.split_right", "cmd+d")]));
    let row = kb.table().into_iter().find(|r| r.action == "pane.split_right").expect("row");
    assert_eq!(row.chord.as_deref(), Some("Cmd+D"));
    assert!(row.is_default);
}

// ---- the bindability policy ---------------------------------------------------------------------------

#[test]
fn a_chord_is_bindable_with_cmd_or_with_two_modifiers_including_ctrl_or_alt() {
    for text in [
        "Cmd+D",
        "Cmd+Shift+D",
        "Cmd+Alt+1",
        "Cmd+Ctrl+Space",
        "Cmd+Tab",
        "Cmd+F12",
        "Ctrl+Alt+D",
        "Ctrl+Shift+PageDown",
        "Alt+Shift+X",
        "Ctrl+Alt+Shift+Up",
    ] {
        assert!(chord(text).is_bindable(), "{text} should be bindable");
    }
}

#[test]
fn a_single_alt_or_ctrl_on_a_navigation_key_is_bindable_but_not_on_a_letter() {
    for text in ["Alt+Left", "Alt+Right", "Ctrl+Left", "Ctrl+Right", "Alt+Backspace", "Ctrl+Backspace", "Alt+Home", "Ctrl+End", "Alt+Delete"] {
        assert!(chord(text).is_bindable(), "{text} should be bindable");
    }
    // Option+7 types a bracket on a Swiss layout: a letter, digit or symbol with one Alt or Ctrl stays typing.
    for text in ["Alt+D", "Alt+7", "Ctrl+D", "Alt+[", "Alt+Space", "Alt+Enter", "Alt+Tab", "Shift+Left", "Alt+F5", "Ctrl+F5"] {
        assert!(!chord(text).is_bindable(), "{text} must stay with the terminal");
    }
}

#[test]
fn ctrl_tab_is_bindable_and_alt_tab_is_not() {
    assert!(chord("Ctrl+Tab").is_bindable(), "the default of the next tab types no character");
    for text in ["Alt+Tab", "Tab", "Shift+Tab", "Ctrl+Enter", "Ctrl+Space", "Ctrl+Escape", "Alt+PageDown", "Ctrl+PageDown"] {
        assert!(!chord(text).is_bindable(), "{text} must stay with the terminal");
    }
}

#[test]
fn the_tab_steps_follow_the_region_actions_on_every_platform() {
    for os in ["macos", "windows", "linux", "web"] {
        let table = all_actions(os);
        let at = table.iter().position(|a| a.id == "bar.focus").expect("bar.focus is in the table");
        let got: Vec<(&str, &str, Option<&str>)> = table[at + 1..at + 3].iter().map(|a| (a.id, a.title, a.default)).collect();
        let (next, prev) = if os == "web" { ("Alt+Shift+]", "Alt+Shift+[") } else { ("Ctrl+Tab", "Ctrl+Shift+Tab") };
        assert_eq!(got, [("tab.next", "Next tab", Some(next)), ("tab.prev", "Previous tab", Some(prev))], "{os}");
    }
}

#[test]
fn a_tab_step_can_be_moved_and_unbound_like_any_other() {
    for os in ["macos", "windows", "linux", "web"] {
        let map = overrides(&[("tab.next", "Ctrl+Alt+Shift+Right"), ("tab.prev", "")]);
        let (kb, warnings) = Keybindings::resolve_for(os, &map);
        assert!(warnings.is_empty(), "{os}: {warnings:?}");
        assert_eq!(kb.action_of(&chord("Ctrl+Alt+Shift+Right")), Some("tab.next"), "{os}");
        assert_eq!(kb.chord_of("tab.prev"), None, "{os}");
        assert_eq!(kb.action_of(&chord("Ctrl+Tab")), None, "{os}: the old chord is free again");
    }
}

#[test]
fn a_function_key_alone_or_with_shift_is_bindable_and_with_one_ctrl_or_alt_it_is_not() {
    // A function key types no character; the page leaves it to a program on the alternate screen (htop, mc), so the default of
    // the region actions, F6 and Shift+F6, is inside the policy.
    for text in ["F1", "F6", "Shift+F6", "F12", "Shift+F24", "Cmd+F6", "Ctrl+Shift+F6", "Alt+Shift+F6"] {
        assert!(chord(text).is_bindable(), "{text} should be bindable");
    }
    for text in ["Ctrl+F6", "Alt+F6"] {
        assert!(!chord(text).is_bindable(), "{text} must stay with the terminal");
    }
}

#[test]
fn the_region_actions_move_the_keyboard_between_the_window_regions_on_every_platform() {
    for os in OSES {
        let ids: Vec<&str> = all_actions(os).iter().map(|a| a.id).collect();
        // Appended after the integration actions, so every action before keeps its place; the line-editing actions follow.
        let at = ids.iter().position(|id| *id == "integration.profiles").expect("integration.profiles is in the table");
        assert_eq!(&ids[at + 1..at + 4], ["region.focus_next", "region.focus_prev", "bar.focus"], "the order on {os}");
        let title_of = |id: &str| all_actions(os).iter().find(|a| a.id == id).map(|a| a.title);
        assert_eq!(title_of("region.focus_next"), Some("Focus next region"), "title on {os}");
        assert_eq!(title_of("region.focus_prev"), Some("Focus previous region"), "title on {os}");
        assert_eq!(title_of("bar.focus"), Some("Focus the bar"), "title on {os}");
        // The same chord everywhere: a function key is the same key on every platform, and no platform's default uses it.
        assert_eq!(default_of(os, "region.focus_next"), Some("F6"), "F6 on {os}");
        assert_eq!(default_of(os, "region.focus_prev"), Some("Shift+F6"), "Shift+F6 on {os}");
        assert_eq!(default_of(os, "bar.focus"), None, "bar.focus has no chord on {os}: the palette is its way");
        for a in all_actions(os) {
            if !a.id.starts_with("region.") {
                assert_ne!(a.default, Some("F6"), "{} takes the chord of the region actions on {os}", a.id);
            }
        }
        // A person can move them like any other action, and the displaced default is unbound.
        let o = overrides(&[("region.focus_next", "Ctrl+Alt+F6"), ("bar.focus", "F6")]);
        let (kb, warnings) = Keybindings::resolve_for(os, &o);
        assert_eq!(kb.chord_of("region.focus_next"), Some(&chord("Ctrl+Alt+F6")), "{os}: {warnings:?}");
        assert_eq!(kb.chord_of("bar.focus"), Some(&chord("F6")), "{os}: {warnings:?}");
    }
}

#[test]
fn the_edit_actions_are_in_the_table_with_the_platform_standard_as_default() {
    let ids = [
        "edit.word_back",
        "edit.word_forward",
        "edit.line_start",
        "edit.line_end",
        "edit.delete_word_back",
        "edit.delete_to_line_start",
    ];
    for os in OSES {
        for id in ids {
            assert!(actions_for(os).iter().any(|a| a.id == id), "{id} is missing from the {os} table");
        }
    }
    assert_eq!(default_of("macos", "edit.word_back"), Some("Alt+Left"));
    assert_eq!(default_of("macos", "edit.word_forward"), Some("Alt+Right"));
    assert_eq!(default_of("macos", "edit.line_start"), Some("Cmd+Left"));
    assert_eq!(default_of("macos", "edit.line_end"), Some("Cmd+Right"));
    assert_eq!(default_of("macos", "edit.delete_word_back"), Some("Alt+Backspace"));
    assert_eq!(default_of("macos", "edit.delete_to_line_start"), Some("Cmd+Backspace"));
    // Linux: Ctrl moves and deletes by word; Home and End already work through the encoder.
    assert_eq!(default_of("linux", "edit.word_back"), Some("Ctrl+Left"));
    assert_eq!(default_of("linux", "edit.word_forward"), Some("Ctrl+Right"));
    assert_eq!(default_of("linux", "edit.delete_word_back"), Some("Ctrl+Backspace"));
    assert_eq!(default_of("linux", "edit.line_start"), None);
    assert_eq!(default_of("linux", "edit.line_end"), None);
    assert_eq!(default_of("linux", "edit.delete_to_line_start"), None);
    // Windows: PSReadLine and cmd bind Ctrl+Arrow, Home and End themselves, so none of the six has a default.
    for id in ids {
        assert_eq!(default_of("windows", id), None, "{id} on Windows");
    }
}

#[test]
fn an_edit_action_can_be_moved_and_unbound_like_any_other() {
    let (table, warnings) =
        Keybindings::resolve(&overrides(&[("edit.word_back", "Ctrl+Alt+B"), ("edit.word_forward", "")]));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(table.chord_of("edit.word_back").map(ToString::to_string), Some("Ctrl+Alt+B".to_string()));
    assert_eq!(table.chord_of("edit.word_forward"), None);
}

#[test]
fn plain_keys_and_single_ctrl_or_alt_chords_stay_with_the_terminal() {
    for text in ["D", "Shift+D", "Ctrl+D", "Alt+D", "Escape", "Enter", "Shift+Tab", "Ctrl+C", "Up", "Shift+Up", "F", "Shift+F"] {
        assert!(!chord(text).is_bindable(), "{text} must stay with the terminal");
    }
}

#[test]
fn ctrl_or_alt_with_one_more_modifier_is_bindable_even_on_a_letter() {
    // Ctrl+Shift+C is the usual terminal copy chord on other platforms; the policy leaves it to the user.
    assert!(chord("Ctrl+Shift+C").is_bindable());
    assert!(chord("Alt+Shift+C").is_bindable());
}

#[test]
fn every_default_chord_is_unique_and_bindable_under_the_policy() {
    for os in OSES {
        let mut seen = HashSet::new();
        for a in all_actions(os) {
            let Some(d) = a.default else { continue };
            let c = chord(d);
            assert!(c.is_bindable(), "default {d} of {} on {os} is refused by the policy", a.id);
            assert!(seen.insert(c), "default chord {d} is used twice on {os}");
        }
    }
}

// ---- the validation policy of resolve -----------------------------------------------------------------

#[test]
fn an_unknown_action_id_is_reported_and_ignored() {
    let (kb, warnings) = Keybindings::resolve_for(MAC, &overrides(&[("pane.explode", "Cmd+Alt+E")]));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("pane.explode"), "{warnings:?}");
    assert_eq!(kb.table(), Keybindings::default_for(MAC).table(), "the table is the default table");
    assert_eq!(kb.action_of(&chord("Cmd+Alt+E")), None);
}

#[test]
fn an_unparsable_chord_is_reported_and_the_default_stays() {
    for bad in ["Cmd++", "Hyper+X", "Cmd+Shift", "Cmd+Cmd+D", "Cmd+F25", "Cmd+F01", "Cmd+ab", "+"] {
        let (kb, warnings) = Keybindings::resolve_for(MAC, &overrides(&[("pane.close", bad)]));
        assert_eq!(warnings.len(), 1, "{bad:?}: {warnings:?}");
        assert!(warnings[0].contains("pane.close"), "{bad:?}: {warnings:?}");
        assert_eq!(kb.chord_of("pane.close"), Some(&chord("Cmd+W")), "{bad:?}");
        assert!(kb.table().iter().all(|r| r.is_default), "{bad:?} changed something");
    }
}

#[test]
fn the_empty_string_unbinds_a_known_action_without_a_warning() {
    let (kb, warnings) = Keybindings::resolve_for(MAC, &overrides(&[("pane.close", "")]));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kb.chord_of("pane.close"), None);
    assert_eq!(kb.action_of(&chord("Cmd+W")), None);
    let row = kb.table().into_iter().find(|r| r.action == "pane.close").expect("row");
    assert_eq!(row.chord, None);
    assert!(!row.is_default);
}

#[test]
fn a_chord_that_would_steal_terminal_input_is_refused_with_a_warning() {
    for refused in ["D", "Shift+D", "Ctrl+D", "Alt+D", "Escape", "shift+enter", "Alt+F5", "Ctrl+F5"] {
        let (kb, warnings) = Keybindings::resolve_for(MAC, &overrides(&[("tab.new", refused)]));
        assert_eq!(warnings.len(), 1, "{refused:?}: {warnings:?}");
        assert!(warnings[0].contains("tab.new"), "{refused:?}: {warnings:?}");
        assert_eq!(kb.chord_of("tab.new"), Some(&chord("Cmd+T")), "{refused:?} keeps the default");
        assert!(kb.table().iter().all(|r| r.is_default), "{refused:?} changed something");
    }
}

#[test]
fn an_override_beats_a_default_and_the_displaced_action_is_unbound_with_a_warning() {
    // Cmd+K is the default of palette.open.
    let (kb, warnings) = Keybindings::resolve_for(MAC, &overrides(&[("tab.new", "Cmd+K")]));
    assert_eq!(kb.chord_of("tab.new"), Some(&chord("Cmd+K")));
    assert_eq!(kb.action_of(&chord("Cmd+K")), Some("tab.new"));
    assert_eq!(kb.chord_of("palette.open"), None, "the displaced default is unbound");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("palette.open") && warnings[0].contains("tab.new"), "{warnings:?}");
    let row = kb.table().into_iter().find(|r| r.action == "palette.open").expect("row");
    assert!(!row.is_default && row.chord.is_none());
}

#[test]
fn two_overrides_on_one_chord_drop_the_alphabetically_later_action() {
    // The same chord in two spellings, so the conflict is found on the canonical form.
    let (kb, warnings) =
        Keybindings::resolve_for(MAC, &overrides(&[("tab.new", "cmd+alt+y"), ("pane.split_down", "Command+Alt+Y")]));
    assert_eq!(kb.action_of(&chord("Cmd+Alt+Y")), Some("pane.split_down"), "pane.* sorts before tab.*");
    assert_eq!(kb.chord_of("tab.new"), Some(&chord("Cmd+T")), "the dropped override leaves the default");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("tab.new") && warnings[0].contains("pane.split_down"), "{warnings:?}");
}

#[test]
fn a_dropped_override_still_loses_its_default_to_another_override() {
    // tab.new is dropped by the conflict and falls back to Cmd+T, which workspace.new then claims.
    let (kb, warnings) = Keybindings::resolve_for(MAC, &overrides(&[
        ("pane.split_down", "Cmd+Alt+Y"),
        ("tab.new", "Cmd+Alt+Y"),
        ("workspace.new", "Cmd+T"),
    ]));
    assert_eq!(kb.action_of(&chord("Cmd+T")), Some("workspace.new"));
    assert_eq!(kb.chord_of("tab.new"), None);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
}

#[test]
fn swapping_two_defaults_is_not_a_conflict() {
    let (kb, warnings) =
        Keybindings::resolve_for(MAC, &overrides(&[("pane.split_right", "Cmd+Shift+D"), ("pane.split_down", "Cmd+D")]));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kb.action_of(&chord("Cmd+D")), Some("pane.split_down"));
    assert_eq!(kb.action_of(&chord("Cmd+Shift+D")), Some("pane.split_right"));
}

#[test]
fn every_chord_in_the_resolved_table_belongs_to_at_most_one_action() {
    let (kb, _) = Keybindings::resolve_for(MAC, &overrides(&[
        ("tab.new", "Cmd+K"),
        ("search.open", "Cmd+K"),
        ("font.reset", "Cmd+W"),
        ("palette.open", "Cmd+Alt+P"),
    ]));
    let mut seen = HashSet::new();
    for row in kb.table() {
        if let Some(c) = row.chord {
            assert!(seen.insert(c.clone()), "{c} is bound twice");
            assert_eq!(kb.action_of(&chord(&c)), Some(row.action), "reverse lookup of {c}");
        }
    }
}

#[test]
fn warnings_never_carry_control_characters_from_the_file() {
    let (_, warnings) = Keybindings::resolve_for(MAC, &overrides(&[
        ("evil\u{1b}[2J", "Cmd+X"),
        ("tab.new", "Cmd+\u{7}\u{1b}]0;x"),
        ("pane.close", "Hyper+\n+X"),
    ]));
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    for w in &warnings {
        assert!(!w.chars().any(char::is_control), "control character in {w:?}");
    }
}

// ---- the grammar shared with the frontend --------------------------------------------------------------

/// The 14 chord strings the webview must produce from a `KeyboardEvent`. The frontend test copies this literal;
/// chord generation there has to yield exactly these canonical strings.
const SHARED_SAMPLES: [&str; 14] = [
    "Cmd+D",
    "Cmd+Shift+D",
    "Cmd+]",
    "Cmd+Alt+1",
    "Cmd+Ctrl+Space",
    "Ctrl+Alt+Shift+Up",
    "Cmd+,",
    "Cmd+=",
    "Cmd+-",
    "Cmd+Shift+Space",
    "Ctrl+Shift+PageDown",
    "Cmd+F12",
    "Cmd+Alt+Enter",
    "Cmd+Tab",
];

#[test]
fn the_shared_chord_samples_parse_to_themselves() {
    assert_eq!(SHARED_SAMPLES.len(), 14);
    for sample in SHARED_SAMPLES {
        assert_eq!(canon(sample), Ok(sample.to_string()), "{sample}");
        assert!(chord(sample).is_bindable(), "{sample} must be bindable");
    }
}

#[test]
fn the_shared_samples_survive_a_round_trip_through_the_settings_map() {
    // Each sample bound to font.reset comes back as the same string. A sample that is the default chord of another
    // action takes it away from that action, which is one warning; any other sample is silent.
    for sample in SHARED_SAMPLES {
        let (kb, warnings) = Keybindings::resolve_for(MAC, &overrides(&[("font.reset", sample)]));
        assert_eq!(kb.chord_of("font.reset").map(ToString::to_string).as_deref(), Some(sample));
        let taken = actions_for(MAC).iter().filter(|a| a.id != "font.reset" && a.default == Some(sample)).count();
        assert_eq!(warnings.len(), taken, "{sample}: {warnings:?}");
    }
}

#[test]
fn format_and_combining_characters_are_not_keys() {
    // Right-to-left override, zero width space, combining acute accent: the editor could not show them.
    for key in ["\u{202e}", "\u{200b}", "\u{301}", "\u{ad}"] {
        let text = format!("Cmd+{key}");
        assert!(Chord::parse(&text).is_err(), "{text:?} must not parse");
    }
}

#[test]
fn every_printable_ascii_key_parses_and_prints_back_idempotently() {
    for c in ('!'..='~').filter(|c| *c != '+') {
        let first = Chord::parse(&format!("Cmd+{c}")).unwrap_or_else(|e| panic!("{c:?} should be a key: {e}"));
        let again = Chord::parse(&first.to_string()).expect("the canonical form parses");
        assert_eq!(first, again, "{c:?}");
        assert_eq!(first.key, c.to_ascii_uppercase().to_string());
    }
}

#[test]
fn spaces_around_the_plus_signs_are_tolerated() {
    assert_eq!(canon(" cmd + shift + d "), Ok("Cmd+Shift+D".to_string()));
}

// ---- the link to settings.json --------------------------------------------------------------------------

#[test]
fn overrides_in_settings_json_flow_into_the_resolved_table() {
    use holzwave_core::settings::Settings;

    let text = r#"{"version": 1, "keybindings": {"pane.split_right": "cmd+shift+enter", "palette.open": ""}}"#;
    let (settings, _) = Settings::from_json(text);
    let (kb, warnings) = Keybindings::resolve(&settings.keybindings);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kb.action_of(&chord("Cmd+Shift+Enter")), Some("pane.split_right"));
    assert_eq!(kb.chord_of("palette.open"), None, "the empty string unbinds");
}

// ---- the browser build's table ---------------------------------------------------------------------------

/// The lines `os|id|default` of the three desktop tables in table order, with the empty text for an unbound action: the
/// form of `fixtures/keybindings-defaults.txt`.
fn pinned_lines() -> Vec<String> {
    OSES.iter()
        .flat_map(|os| actions_for(os).iter().map(move |a| format!("{os}|{}|{}", a.id, a.default.unwrap_or(""))))
        .collect()
}

#[test]
fn the_three_existing_tables_are_what_they_were() {
    // The file was written from the tables as they were before the browser table existed; the three actions that move the
    // keyboard between the regions of the window were added after the integration actions, and the two tab steps after them.
    let pinned: Vec<&str> = include_str!("fixtures/keybindings-defaults.txt").lines().collect();
    let now = pinned_lines();
    assert_eq!(pinned.len(), 3 * 62, "the pinned file holds three tables of 62 rows");
    for (index, (want, got)) in pinned.iter().zip(&now).enumerate() {
        assert_eq!(want, got, "line {} of the pinned defaults differs", index + 1);
    }
    assert_eq!(pinned.len(), now.len(), "the number of rows differs from the pinned file");
}

/// The name of the browser build's table.
const WEB: &str = "web";

#[test]
fn web_table_is_the_linux_table_with_the_same_rows_in_the_same_order() {
    let web = actions_for(WEB);
    let linux = actions_for("linux");
    assert_eq!(web.len(), linux.len());
    for (w, l) in web.iter().zip(linux) {
        assert_eq!((w.id, w.title), (l.id, l.title));
    }
}

#[test]
fn web_table_moves_five_actions_to_alt_shift() {
    assert_eq!(default_of(WEB, "pane.close"), Some("Alt+Shift+W"));
    assert_eq!(default_of(WEB, "tab.new"), Some("Alt+Shift+T"));
    assert_eq!(default_of(WEB, "workspace.new"), Some("Alt+Shift+N"));
    assert_eq!(default_of(WEB, "tab.next"), Some("Alt+Shift+]"));
    assert_eq!(default_of(WEB, "tab.prev"), Some("Alt+Shift+["));
}

#[test]
fn web_table_resolves_to_its_own_chords() {
    let kb = Keybindings::default_for(WEB);
    assert_eq!(kb.chord_of("pane.close").map(ToString::to_string), Some("Alt+Shift+W".to_string()));
    assert_eq!(kb.chord_of("palette.open").map(ToString::to_string), Some("Ctrl+Shift+P".to_string()));
}

// ---- the invariants of the browser table -------------------------------------------------------------------

/// The chords a browser keeps for itself, whatever the page says: close tab, new tab, new window, next tab, and the
/// shifted and paged relatives of the same (close window, reopen tab, private window, previous and next tab).
const BROWSER_KEEPS: [&str; 10] = [
    "Ctrl+W",
    "Ctrl+T",
    "Ctrl+N",
    "Ctrl+Tab",
    "Ctrl+Shift+Tab",
    "Ctrl+Shift+W",
    "Ctrl+Shift+T",
    "Ctrl+Shift+N",
    "Ctrl+PageUp",
    "Ctrl+PageDown",
];

/// The ids of the actions of the table of `os` whose default is one of the chords a browser keeps.
fn holders_of_browser_chords(os: &str) -> Vec<&'static str> {
    let reserved: Vec<Chord> = BROWSER_KEEPS.iter().map(|text| chord(text)).collect();
    all_actions(os)
        .iter()
        .filter(|a| a.default.is_some_and(|d| reserved.contains(&chord(d))))
        .map(|a| a.id)
        .collect()
}

#[test]
fn web_table_holds_none_of_the_chords_a_browser_keeps() {
    assert_eq!(holders_of_browser_chords(WEB), Vec::<&str>::new());
}

#[test]
fn web_table_reserved_set_check_can_fail_the_linux_table_holds_five_of_them() {
    // The reason for the browser table, and the proof that the check above is able to find something.
    let holders = holders_of_browser_chords("linux");
    println!("Reserved: the Linux table holds browser chords for {holders:?}");
    assert_eq!(holders, ["pane.close", "tab.new", "workspace.new", "tab.next", "tab.prev"]);
}

#[test]
fn web_table_defaults_are_written_in_canonical_form() {
    for a in all_actions(WEB) {
        if let Some(d) = a.default {
            assert_eq!(canon(d), Ok(d.to_string()), "default of {} is not canonical", a.id);
        }
    }
}

#[test]
fn web_table_defaults_are_bindable_and_each_belongs_to_one_action() {
    let mut seen = HashSet::new();
    for a in all_actions(WEB) {
        let Some(d) = a.default else { continue };
        let c = chord(d);
        assert!(c.is_bindable(), "default {d} of {} is refused by the policy", a.id);
        assert!(seen.insert(c), "default chord {d} is used twice");
    }
}

#[test]
fn web_table_resolves_without_a_warning_and_every_default_finds_its_action() {
    let (kb, warnings) = Keybindings::resolve_for(WEB, &BTreeMap::new());
    assert!(warnings.is_empty(), "{warnings:?}");
    for a in all_actions(WEB) {
        let want = a.default.map(chord);
        assert_eq!(kb.chord_of(a.id), want.as_ref(), "chord of {}", a.id);
        if let Some(c) = want {
            assert_eq!(kb.action_of(&c), Some(a.id));
        }
    }
    assert!(kb.table().iter().all(|row| row.is_default));
}

#[test]
fn web_table_never_takes_the_super_key_or_plain_typing() {
    for a in all_actions(WEB) {
        let Some(d) = a.default else { continue };
        let c = chord(d);
        assert!(!c.cmd, "default {d} of {} uses the Super key", a.id);
        assert!(c.modifier_count() >= 1 || is_function_key(&c.key), "default {d} of {} is plain typing", a.id);
        let letter = c.key.len() == 1 && c.key.chars().all(|ch| ch.is_ascii_alphabetic());
        let plain = c.modifier_count() == 1 && (c.ctrl || c.alt);
        assert!(!(letter && plain), "default {d} of {} is a plain Ctrl or Alt letter, which belongs to the shell", a.id);
        assert!(!(c.ctrl && c.alt), "default {d} of {} uses Ctrl+Alt, which is AltGr on Windows", a.id);
    }
}

#[test]
fn web_table_new_chords_are_alt_shift_letters_that_no_other_default_uses() {
    let alt_shift_letters: Vec<&str> = all_actions(WEB)
        .iter()
        .filter_map(|a| a.default)
        .filter(|d| {
            let c = chord(d);
            c.alt && c.shift && !c.ctrl && !c.cmd && c.key.chars().all(|ch| ch.is_ascii_alphabetic())
        })
        .collect();
    assert_eq!(alt_shift_letters, ["Alt+Shift+W", "Alt+Shift+T", "Alt+Shift+N"]);
    // The two on a symbol are the tab steps; the others on this pair of modifiers are the tab numbers.
    let alt_shift_symbols: Vec<&str> = all_actions(WEB)
        .iter()
        .filter_map(|a| a.default)
        .filter(|d| {
            let c = chord(d);
            c.alt && c.shift && !c.ctrl && !c.cmd && !c.key.chars().all(|ch| ch.is_ascii_alphanumeric())
        })
        .collect();
    assert_eq!(alt_shift_symbols, ["Alt+Shift+]", "Alt+Shift+["]);
}

#[test]
fn web_table_differs_from_the_linux_table_in_exactly_five_rows() {
    let mut different = Vec::new();
    for (w, l) in all_actions(WEB).iter().zip(all_actions("linux")) {
        assert_eq!(w.id, l.id);
        if w.default != l.default {
            different.push((w.id, w.default, l.default));
        }
    }
    assert_eq!(
        different,
        [
            ("pane.close", Some("Alt+Shift+W"), Some("Ctrl+Shift+W")),
            ("tab.new", Some("Alt+Shift+T"), Some("Ctrl+Shift+T")),
            ("workspace.new", Some("Alt+Shift+N"), Some("Ctrl+Shift+N")),
            ("tab.next", Some("Alt+Shift+]"), Some("Ctrl+Tab")),
            ("tab.prev", Some("Alt+Shift+["), Some("Ctrl+Shift+Tab")),
        ]
    );
}

#[test]
fn web_table_line_editing_actions_are_the_linux_ones() {
    assert_eq!(default_of(WEB, "edit.word_back"), Some("Ctrl+Left"));
    assert_eq!(default_of(WEB, "edit.word_forward"), Some("Ctrl+Right"));
    assert_eq!(default_of(WEB, "edit.delete_word_back"), Some("Ctrl+Backspace"));
    for id in ["edit.line_start", "edit.line_end", "edit.delete_to_line_start"] {
        assert_eq!(default_of(WEB, id), None, "{id} is unbound");
    }
}

#[test]
fn web_table_override_moves_an_action_and_is_reported_as_not_default() {
    let (kb, warnings) = Keybindings::resolve_for(WEB, &overrides(&[("pane.close", "Ctrl+Shift+Q")]));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kb.chord_of("pane.close"), Some(&chord("Ctrl+Shift+Q")));
    assert_eq!(kb.action_of(&chord("Alt+Shift+W")), None, "the default chord is free after the override");
    let row = kb.table().into_iter().find(|row| row.action == "pane.close").expect("the row exists");
    assert!(!row.is_default);
}

#[test]
fn web_table_empty_text_unbinds() {
    let (kb, warnings) = Keybindings::resolve_for(WEB, &overrides(&[("tab.new", "")]));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kb.chord_of("tab.new"), None);
    assert_eq!(kb.action_of(&chord("Alt+Shift+T")), None);
}

#[test]
fn web_table_refuses_a_chord_the_policy_refuses_and_keeps_the_default() {
    // Ctrl+W is a plain Ctrl letter: it belongs to the shell, and the policy refuses it on every table.
    let (kb, warnings) = Keybindings::resolve_for(WEB, &overrides(&[("workspace.new", "Ctrl+W")]));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("workspace.new") && warnings[0].contains("not allowed"), "{warnings:?}");
    assert_eq!(kb.chord_of("workspace.new"), Some(&chord("Alt+Shift+N")));
    assert_eq!(kb.action_of(&chord("Ctrl+W")), None);

    let (kb, warnings) = Keybindings::resolve_for(WEB, &overrides(&[("pane.close", "Hyper+W")]));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(kb.chord_of("pane.close"), Some(&chord("Alt+Shift+W")), "an unparsable text keeps the default");
}

#[test]
fn web_table_override_that_takes_a_default_unbinds_the_displaced_action_with_a_warning() {
    let (kb, warnings) = Keybindings::resolve_for(WEB, &overrides(&[("tab.select_1", "Alt+Shift+W")]));
    assert_eq!(kb.action_of(&chord("Alt+Shift+W")), Some("tab.select_1"));
    assert_eq!(kb.chord_of("pane.close"), None);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("pane.close") && warnings[0].contains("lost its default Alt+Shift+W"), "{warnings:?}");
}

#[test]
fn web_table_override_equal_to_the_default_counts_as_default() {
    let (kb, warnings) = Keybindings::resolve_for(WEB, &overrides(&[("pane.close", "alt+shift+w")]));
    assert!(warnings.is_empty(), "{warnings:?}");
    let row = kb.table().into_iter().find(|row| row.action == "pane.close").expect("the row exists");
    assert_eq!(row.chord.as_deref(), Some("Alt+Shift+W"));
    assert!(row.is_default);
}

#[test]
fn web_table_lets_a_person_bind_a_chord_a_browser_keeps_when_the_grammar_accepts_it() {
    // The choice is theirs: every chord stays changeable. The page may not receive the chord, which the person finds out.
    let (kb, warnings) = Keybindings::resolve_for(WEB, &overrides(&[("pane.close", "Ctrl+Shift+W")]));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kb.chord_of("pane.close"), Some(&chord("Ctrl+Shift+W")));
    // The Linux default of the action that used to hold the chord is free on this table, so nobody is displaced.
    assert_eq!(kb.chord_of("tab.new"), Some(&chord("Alt+Shift+T")));
}

#[test]
fn web_table_is_chosen_by_the_exact_name_only() {
    let linux = all_actions("linux");
    for name in ["Web", "WEB", " web", "web ", "linux", "freebsd", "", "android", "MacOS", "Windows"] {
        assert_eq!(actions_for(name), linux, "{name:?} selects the Linux table");
    }
    assert_ne!(actions_for(WEB), linux);
}

#[test]
fn web_table_is_built_once() {
    assert!(std::ptr::eq(actions_for(WEB), actions_for(WEB)));
    assert!(std::ptr::eq(actions_for("linux"), actions_for("freebsd")));
}
