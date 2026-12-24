// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Tests for `settings.json`: defaults, the on-disk document, damaged files, and the path from a setting on disk to
//! the engine palette.

mod common;

use common::scratch_dir;
use holzwave_core::engine::Color;
use holzwave_core::layout::LoadStatus;
use holzwave_core::settings::{AiLocalContext, Blink, Contrast, Motion, SETTINGS_FILE, Settings};
use holzwave_core::theme::{Rgb, ThemeKind, ThemeRegistry};
use serde_json::json;

fn rgb(text: &str) -> Color {
    let c = Rgb::parse(text).unwrap_or_else(|| panic!("{text} is a colour"));
    Color { r: c.r, g: c.g, b: c.b }
}

// ---- defaults --------------------------------------------------------------------------------------

/// What a settings file that cannot be used gives: the defaults with "local only" on.
fn unusable() -> Settings {
    Settings { ai_local_only: true, ..Settings::default() }
}

#[test]
fn defaults_match_the_decisions() {
    let s = Settings::default();
    assert_eq!(s.version, 1);
    assert_eq!(s.theme, "aubergine", "aubergine is the default");
    assert_eq!(s.font_size, 14);
    assert_eq!(s.ui_scale, 100);
    assert!(!s.option_as_alt, "Option is not Alt by default");
    assert!(s.confirm_multiline_paste, "multi-line paste is confirmed by default");
    assert!(s.copy_on_select, "a mouse selection is copied by default");
    assert_eq!(s.scrollback_lines, 10_000);
    assert_eq!(s.image_memory_mib, 64, "a pane keeps 64 MiB of pictures by default");
    assert_eq!(s.cursor_blink, Blink::System);
    assert_eq!(s.motion, Motion::System);
    assert_eq!(s.contrast, Contrast::System);
    assert!(!s.smooth_scroll, "the effects are opt-in");
    assert!(!s.cursor_trail, "the effects are opt-in");
    assert!(s.keybindings.is_empty());
    assert_eq!(s.shell, "", "empty means the platform default");
    assert_eq!(s.link_schemes, ["http", "https", "mailto", "file"], "the web schemes and the file reveal");
    assert!(!s.ai_local_only, "the AI switch that blocks every destination off this computer starts off");
    assert_eq!(s.ai_local_context, AiLocalContext::Ask, "a local model asks like a cloud one");
    assert!(!s.ai_persist_context, "terminal text is not kept in a saved chat by default");
}

// ---- the document ----------------------------------------------------------------------------------

#[test]
fn json_round_trip_is_lossless_and_clean() {
    let mut s = Settings::default();
    s.theme = "Schiefer".into();
    s.font_size = 17;
    s.option_as_alt = true;
    s.cursor_blink = Blink::Off;
    s.keybindings.insert("pane.split_right".into(), "Cmd+D".into());
    let (back, status) = Settings::from_json(&s.to_json());
    assert_eq!(back, s);
    assert_eq!(status, LoadStatus::Clean);
}

#[test]
fn the_document_is_pretty_printed_with_a_trailing_newline_and_a_stable_key_order() {
    let text = Settings::default().to_json();
    assert!(text.ends_with("}\n"), "trailing newline: {text:?}");
    assert!(text.lines().count() > 5, "one key per line, not a single line: {text:?}");
    let order = [
        "\"version\"",
        "\"theme\"",
        "\"font_size\"",
        "\"ui_scale\"",
        "\"option_as_alt\"",
        "\"cursor_blink\"",
        "\"motion\"",
        "\"contrast\"",
        "\"scrollback_lines\"",
        "\"image_memory_mib\"",
        "\"confirm_multiline_paste\"",
        "\"copy_on_select\"",
        "\"smooth_scroll\"",
        "\"cursor_trail\"",
        "\"shell\"",
        "\"link_schemes\"",
        "\"ai_local_only\"",
        "\"ai_local_context\"",
        "\"ai_persist_context\"",
        "\"keybindings\"",
    ];
    let mut at = 0;
    for key in order {
        let found = text[at..].find(key).unwrap_or_else(|| panic!("{key} missing or out of order in {text}"));
        at += found + key.len();
    }
    assert_eq!(text, Settings::default().to_json(), "serialising twice gives the same text");
}

#[test]
fn enums_are_written_in_lower_case() {
    let mut s = Settings::default();
    s.cursor_blink = Blink::On;
    s.motion = Motion::Reduce;
    s.contrast = Contrast::High;
    s.ai_local_context = AiLocalContext::Auto;
    let text = s.to_json();
    assert!(text.contains("\"cursor_blink\": \"on\""), "{text}");
    assert!(text.contains("\"motion\": \"reduce\""), "{text}");
    assert!(text.contains("\"contrast\": \"high\""), "{text}");
    assert!(text.contains("\"ai_local_context\": \"auto\""), "{text}");
}

#[test]
fn a_partial_file_keeps_what_it_has_and_defaults_the_rest() {
    let (s, status) = Settings::from_json(r#"{"theme": "aubergine", "font_size": 16}"#);
    assert_eq!(s.font_size, 16);
    assert_eq!(s.theme, "aubergine");
    assert_eq!(s.ui_scale, 100);
    assert_eq!(s.scrollback_lines, 10_000);
    assert!(s.confirm_multiline_paste);
    assert_eq!(status, LoadStatus::Clean);
}

#[test]
fn unknown_keys_are_ignored_and_reported() {
    // Not silently: the next save leaves them out, so the load says so and the file is kept as `.bad`.
    let (s, status) = Settings::from_json(r#"{"font_size": 15, "future_thing": {"a": [1, 2]}, "another": true}"#);
    assert_eq!(s.font_size, 15);
    let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired, got {status:?}") };
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("future_thing")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("another")), "{notes:?}");
}

#[test]
fn the_ai_settings_default_to_the_private_choices() {
    let s = Settings::default();
    assert!(!s.ai_local_only);
    assert_eq!(s.ai_local_context, AiLocalContext::Ask);
    assert_eq!(AiLocalContext::default(), AiLocalContext::Ask);
    assert!(!s.ai_persist_context);

    // A file from before the three keys existed has none of them and loads clean with the defaults.
    let (old, status) = Settings::from_json(r#"{"font_size": 15, "shell": ""}"#);
    assert_eq!(status, LoadStatus::Clean);
    assert_eq!(old.font_size, 15);
    assert!(!old.ai_local_only && !old.ai_persist_context);
    assert_eq!(old.ai_local_context, AiLocalContext::Ask);

    // A saved document names the three keys with the defaults, after `shell` and before `keybindings`.
    let text = s.to_json();
    assert!(text.contains("\"ai_local_only\": false"), "{text}");
    assert!(text.contains("\"ai_local_context\": \"ask\""), "{text}");
    assert!(text.contains("\"ai_persist_context\": false"), "{text}");
}

#[test]
fn a_wrong_typed_ai_setting_costs_only_that_key_and_an_old_file_loads_unchanged() {
    let (s, status) = Settings::from_json(r#"{"ai_local_context": "sometimes", "font_size": 16}"#);
    assert_eq!(s.ai_local_context, AiLocalContext::Ask, "only the AI key goes back to its default");
    assert_eq!(s.font_size, 16, "the other keys are kept");
    let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired, got {status:?}") };
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("ai_local_context"), "{notes:?}");

    let (s, status) = Settings::from_json(r#"{"ai_local_only": "yes", "ai_persist_context": true, "font_size": 18}"#);
    assert!(s.ai_local_only, "a broken switch that keeps data here is on");
    assert!(s.ai_persist_context, "the other keys are kept");
    assert_eq!(s.font_size, 18);
    let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired, got {status:?}") };
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("ai_local_only"), "{notes:?}");

    // The values written by hand are read.
    let (s, status) =
        Settings::from_json(r#"{"ai_local_only": true, "ai_local_context": "auto", "ai_persist_context": true}"#);
    assert_eq!(status, LoadStatus::Clean);
    assert!(s.ai_local_only && s.ai_persist_context);
    assert_eq!(s.ai_local_context, AiLocalContext::Auto);
}

#[test]
fn the_ai_context_choice_is_written_in_lower_case_and_refuses_other_words() {
    let mut s = Settings::default();
    s.set_value("ai_local_context", json!("auto")).unwrap();
    assert_eq!(s.ai_local_context, AiLocalContext::Auto);
    assert!(s.to_json().contains("\"ai_local_context\": \"auto\""));
    s.set_value("ai_local_context", json!("ask")).unwrap();
    assert_eq!(s.ai_local_context, AiLocalContext::Ask);
    assert!(s.to_json().contains("\"ai_local_context\": \"ask\""));

    s.ai_local_context = AiLocalContext::Auto;
    let before = s.clone();
    for value in [json!("always"), json!("Auto"), json!("ASK"), json!(true), json!(1), json!(null), json!(["ask"])] {
        assert!(s.set_value("ai_local_context", value.clone()).is_err(), "{value} must be refused");
        assert_eq!(s, before, "{value} must not change anything");
    }
}

// ---- the file --------------------------------------------------------------------------------------

#[test]
fn a_directory_without_settings_gives_defaults_and_clean() {
    let dir = scratch_dir("settings-missing");
    let (s, status) = Settings::load(&dir);
    assert_eq!(s, Settings::default());
    assert_eq!(status, LoadStatus::Clean);
    assert!(!dir.join(SETTINGS_FILE).exists(), "load never creates the file");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_that_is_not_json_gives_defaults_reset_and_a_bad_copy() {
    let dir = scratch_dir("settings-garbage");
    let path = dir.join(SETTINGS_FILE);
    std::fs::write(&path, b"{ this is not json").unwrap();
    let (s, status) = Settings::load(&dir);
    assert_eq!(s, unusable());
    assert!(matches!(&status, LoadStatus::Reset(reason) if !reason.is_empty()), "got {status:?}");
    assert_eq!(std::fs::read(dir.join("settings.json.bad")).unwrap(), b"{ this is not json");
    assert_eq!(std::fs::read(&path).unwrap(), b"{ this is not json", "load itself does not rewrite the file");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_valid_file_is_never_rewritten_by_load() {
    let dir = scratch_dir("settings-valid");
    let path = dir.join(SETTINGS_FILE);
    let text = "{\"theme\":\"aubergine\",   \"font_size\": 16}";
    std::fs::write(&path, text).unwrap();
    let (s, status) = Settings::load(&dir);
    assert_eq!((s.font_size, status), (16, LoadStatus::Clean));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "byte for byte what the user wrote");
    assert!(!dir.join("settings.json.bad").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn save_then_load_round_trips_and_leaves_one_file() {
    let dir = scratch_dir("settings-save");
    let nested = dir.join("config");
    let mut s = Settings::default();
    s.font_size = 19;
    s.theme = "Papier".into();
    s.save(&nested).unwrap();
    let (back, status) = Settings::load(&nested);
    assert_eq!(back, s);
    assert_eq!(status, LoadStatus::Clean);
    let names: Vec<String> =
        std::fs::read_dir(&nested).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["settings.json"]);
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- a setting on disk reaches the engine palette (tracer) -------------------------------------------

#[test]
fn a_theme_selected_in_settings_json_resolves_to_the_engine_palette() {
    let dir = scratch_dir("settings-tracer");
    std::fs::write(dir.join(SETTINGS_FILE), r#"{"theme": "aubergine", "font_size": 16}"#).unwrap();
    let (settings, status) = Settings::load(&dir);
    assert_eq!(status, LoadStatus::Clean);

    let registry = ThemeRegistry::builtin();
    let engine = registry.get(&settings.theme).engine_theme();
    assert_eq!(engine.bg, rgb("#14091A"));
    assert_eq!(engine.cursor, rgb("#FF8FB8"));
    assert_eq!(engine.fg, rgb("#F6EFE6"));
    assert_eq!(engine.ansi[1], rgb("#EC8272"), "ANSI red");
    assert_eq!(engine.ansi[15], rgb("#F6EFE6"), "ANSI bright white");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unknown_theme_name_resolves_to_aubergine() {
    let registry = ThemeRegistry::builtin();
    let theme = registry.get("no such theme");
    assert_eq!(theme.name, "aubergine");
    assert_eq!(theme.kind, ThemeKind::Dark);
    assert_eq!(theme.engine_theme().bg, rgb("#14091A"));
}

// ---- colours -----------------------------------------------------------------------------------------

#[test]
fn rgb_parses_either_case_and_prints_upper_case() {
    assert_eq!(Rgb::parse("#14091a"), Some(Rgb::new(0x14, 0x09, 0x1A)));
    assert_eq!(Rgb::parse("#14091A"), Some(Rgb::new(0x14, 0x09, 0x1A)));
    assert_eq!(Rgb::new(0x14, 0x09, 0x1A).to_string(), "#14091A");
    assert_eq!(Rgb::new(0, 0, 0).to_string(), "#000000");
}

#[test]
fn rgb_refuses_everything_that_is_not_exactly_hash_and_six_hex_digits() {
    for bad in [
        "", "#", "#fff", "14091A", "#14091", "#14091AB", "#14091G", "red", "rgb(1,2,3)", " #14091A", "#14091A ",
        "#14091A;", "url(x)", "#１４０９１Ａ",
    ] {
        assert_eq!(Rgb::parse(bad), None, "{bad:?} must be refused");
    }
}

// ---- validation and clamping (task 3) -----------------------------------------------------------------

mod validation {
    use super::*;
    use serde_json::json;

    #[test]
    fn sanitise_clamps_every_numeric_setting_and_notes_each_change() {
        let mut s = Settings::default();
        s.font_size = 3;
        s.ui_scale = 500;
        s.scrollback_lines = 5;
        let notes = s.sanitise();
        assert_eq!((s.font_size, s.ui_scale, s.scrollback_lines), (8, 200, 100));
        assert_eq!(notes.len(), 3, "one note per change: {notes:?}");
        assert!(notes[0].contains("font_size"), "{notes:?}");
        assert!(notes[1].contains("ui_scale"), "{notes:?}");
        assert!(notes[2].contains("scrollback_lines"), "{notes:?}");

        s.font_size = 99;
        s.ui_scale = 10;
        s.scrollback_lines = 5_000_000;
        assert_eq!(s.sanitise().len(), 3);
        assert_eq!((s.font_size, s.ui_scale, s.scrollback_lines), (40, 75, 100_000));
    }

    #[test]
    fn sanitise_keeps_values_on_the_bounds_and_says_nothing() {
        let mut s = Settings::default();
        for (font, scale, lines) in [(8, 75, 100), (40, 200, 100_000), (14, 100, 10_000)] {
            s.font_size = font;
            s.ui_scale = scale;
            s.scrollback_lines = lines;
            assert!(s.sanitise().is_empty());
            assert_eq!((s.font_size, s.ui_scale, s.scrollback_lines), (font, scale, lines));
        }
    }

    #[test]
    fn image_memory_is_a_whole_number_of_mib_from_0_to_512_and_defaults_to_64() {
        let (s, status) = Settings::from_json(r#"{"image_memory_mib": 10}"#);
        assert_eq!((s.image_memory_mib, status), (10, LoadStatus::Clean));
        for (text, kept) in [("0", 0), ("1", 1), ("64", 64), ("512", 512)] {
            let (s, status) = Settings::from_json(&format!(r#"{{"image_memory_mib": {text}}}"#));
            assert_eq!((s.image_memory_mib, status), (kept, LoadStatus::Clean), "{text}");
        }
        // A file from before the key existed has the default and is clean.
        let (old, status) = Settings::from_json(r#"{"font_size": 15}"#);
        assert_eq!((old.image_memory_mib, status), (64, LoadStatus::Clean));
        assert_eq!(Settings::default().image_memory_mib, 64);
        // The key is in the document, so a save keeps it.
        assert!(Settings::default().to_json().contains("\"image_memory_mib\": 64"));
    }

    #[test]
    fn image_memory_beyond_the_range_is_clamped_and_reported() {
        let (s, status) = Settings::from_json(r#"{"image_memory_mib": 513}"#);
        assert_eq!(s.image_memory_mib, 512);
        let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired, got {status:?}") };
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("image_memory_mib") && notes[0].contains("0..=512"), "{notes:?}");

        // A number past the field type still lands on the nearest bound; so does a negative one.
        let (s, status) = Settings::from_json(r#"{"image_memory_mib": 99999999999999}"#);
        assert_eq!(s.image_memory_mib, 512);
        assert!(matches!(status, LoadStatus::Repaired(ref n) if n.len() == 1), "{status:?}");
        let (s, status) = Settings::from_json(r#"{"image_memory_mib": -3}"#);
        assert_eq!(s.image_memory_mib, 0, "a negative number is the lower bound, which is off");
        assert!(matches!(status, LoadStatus::Repaired(ref n) if n.len() == 1), "{status:?}");

        let mut s = Settings::default();
        s.image_memory_mib = 4096;
        let notes = s.sanitise();
        assert_eq!(s.image_memory_mib, 512);
        assert!(notes.len() == 1 && notes[0].contains("image_memory_mib"), "{notes:?}");
    }

    #[test]
    fn image_memory_zero_is_kept_as_zero_and_says_nothing() {
        let mut s = Settings::default();
        s.image_memory_mib = 0;
        assert!(s.sanitise().is_empty(), "0 is a choice: no picture is stored");
        assert_eq!(s.image_memory_mib, 0);
        s.set_value("image_memory_mib", json!(0)).unwrap();
        assert_eq!(s.image_memory_mib, 0);
        s.set_value("image_memory_mib", json!(200)).unwrap();
        assert_eq!(s.image_memory_mib, 200);
        s.set_value("image_memory_mib", json!(100_000)).unwrap();
        assert_eq!(s.image_memory_mib, 512, "set_value clamps like the load");
    }

    #[test]
    fn a_wrong_typed_image_memory_costs_only_that_key() {
        for bad in [r#""big""#, "true", "1.5", "null", "[64]"] {
            let text = format!(r#"{{"image_memory_mib": {bad}, "font_size": 16}}"#);
            let (s, status) = Settings::from_json(&text);
            assert_eq!(s.image_memory_mib, 64, "the default for the broken key: {bad}");
            assert_eq!(s.font_size, 16, "the other keys are kept: {bad}");
            let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired for {bad}, got {status:?}") };
            assert_eq!(notes.len(), 1, "{bad}: {notes:?}");
            assert!(notes[0].contains("image_memory_mib"), "{notes:?}");
        }
        let mut s = Settings::default();
        assert!(s.set_value("image_memory_mib", json!("many")).is_err());
        assert_eq!(s.image_memory_mib, 64, "on error the settings are untouched");
    }

    #[test]
    fn sanitise_replaces_a_theme_name_that_cannot_be_a_theme_name() {
        for bad in ["", "../../etc/passwd", "a/b", "<script>", "x\u{0}y", &"n".repeat(65), " padded"] {
            let mut s = Settings::default();
            s.theme = bad.into();
            let notes = s.sanitise();
            assert_eq!(s.theme, "aubergine", "{bad:?}");
            assert_eq!(notes.len(), 1, "{bad:?}: {notes:?}");
        }
        let mut s = Settings::default();
        s.theme = "My Theme_2-b".into();
        assert!(s.sanitise().is_empty());
        assert_eq!(s.theme, "My Theme_2-b", "a well formed name is kept even when no theme has it");
    }

    #[test]
    fn sanitise_theme_resets_a_name_the_registry_does_not_know_and_keeps_known_ones() {
        let registry = ThemeRegistry::builtin();
        let mut s = Settings::default();
        s.theme = "Schiefer".into();
        assert_eq!(s.sanitise_theme(&registry), None);
        assert_eq!(s.theme, "Schiefer");
        s.theme = "Gone".into();
        let note = s.sanitise_theme(&registry).expect("a note");
        assert!(note.contains("Gone"), "{note}");
        assert_eq!(s.theme, "aubergine");
    }

    #[test]
    fn sanitise_bounds_the_key_binding_overrides() {
        let mut s = Settings::default();
        s.keybindings.insert("pane.close".into(), "Cmd+W".into());
        s.keybindings.insert("pane.unbound".into(), String::new());
        s.keybindings.insert("x".repeat(129), "Cmd+X".into());
        s.keybindings.insert("pane.long".into(), "y".repeat(129));
        s.keybindings.insert(String::new(), "Cmd+Z".into());
        let notes = s.sanitise();
        assert_eq!(notes.len(), 1, "one summary note: {notes:?}");
        let kept: Vec<&str> = s.keybindings.keys().map(String::as_str).collect();
        assert_eq!(kept, ["pane.close", "pane.unbound"], "an empty chord means unbound and is kept");

        let mut many = Settings::default();
        for i in 0..600 {
            many.keybindings.insert(format!("action.{i:04}"), "Cmd+K".into());
        }
        assert_eq!(many.sanitise().len(), 1);
        assert_eq!(many.keybindings.len(), 512);
        assert!(many.keybindings.contains_key("action.0000"), "the first in key order are kept");
    }

    // ---- the `shell` setting ----

    #[test]
    fn shell_is_empty_by_default_and_written_as_an_empty_string() {
        assert_eq!(Settings::default().shell, "");
        assert!(Settings::default().to_json().contains("\"shell\": \"\""));
    }

    #[test]
    fn a_document_without_shell_loads_clean_and_equals_the_default() {
        let (s, status) = Settings::from_json(r#"{"font_size": 14}"#);
        assert_eq!(status, LoadStatus::Clean);
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn a_shell_program_loads_clean() {
        for program in ["pwsh.exe", r"C:\Program Files\PowerShell\7\pwsh.exe", "/usr/bin/fish", "/opt/my shell/zsh"] {
            let text = serde_json::json!({ "shell": program }).to_string();
            let (s, status) = Settings::from_json(&text);
            assert_eq!(status, LoadStatus::Clean, "{program}");
            assert_eq!(s.shell, program);
        }
    }

    #[test]
    fn a_shell_over_4096_bytes_is_reset_with_one_note_and_costs_no_other_key() {
        let long = "p".repeat(4097);
        let text = serde_json::json!({ "shell": long, "font_size": 17, "theme": "Schiefer" }).to_string();
        let (s, status) = Settings::from_json(&text);
        assert_eq!(s.shell, "");
        assert_eq!((s.font_size, s.theme.as_str()), (17, "Schiefer"), "the other keys keep their values");
        let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired, got {status:?}") };
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("shell"), "{notes:?}");
        assert!(notes[0].len() < 300, "the note does not echo the value: {} bytes", notes[0].len());

        // The bound itself is allowed.
        let (s, status) = Settings::from_json(&serde_json::json!({ "shell": "p".repeat(4096) }).to_string());
        assert_eq!((s.shell.len(), status), (4096, LoadStatus::Clean));
    }

    #[test]
    fn a_shell_with_a_control_character_is_reset_with_one_note_and_costs_no_other_key() {
        for bad in ["pw\u{0}sh", "pwsh\n", "a\u{1b}[31mb", "x\ty", "\u{7f}"] {
            let text = serde_json::json!({ "shell": bad, "scrollback_lines": 500 }).to_string();
            let (s, status) = Settings::from_json(&text);
            assert_eq!(s.shell, "", "{bad:?}");
            assert_eq!(s.scrollback_lines, 500, "{bad:?}");
            let LoadStatus::Repaired(notes) = status else { panic!("{bad:?}: expected Repaired, got {status:?}") };
            assert_eq!(notes.len(), 1, "{bad:?}: {notes:?}");
        }
    }

    #[test]
    fn a_shell_of_only_blanks_counts_as_empty() {
        let (s, status) = Settings::from_json(r#"{"shell": "   \t "}"#);
        assert_eq!(s.shell, "");
        assert_eq!(status, LoadStatus::Clean, "blanks are the default, not a damage");
    }

    #[test]
    fn a_shell_that_is_not_a_string_is_a_wrong_typed_key_that_costs_only_itself() {
        let (s, status) = Settings::from_json(r#"{"shell": 5, "font_size": 16}"#);
        assert_eq!(s.shell, "");
        assert_eq!(s.font_size, 16);
        let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired, got {status:?}") };
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("shell"), "{notes:?}");
    }

    #[test]
    fn set_value_bounds_the_shell_like_a_load_does() {
        let mut s = Settings::default();
        s.font_size = 17;
        s.set_value("shell", json!("p".repeat(5000))).unwrap();
        assert_eq!(s.shell, "", "too long is reset, not refused");
        assert_eq!(s.font_size, 17);
        s.set_value("shell", json!("a\u{0}b")).unwrap();
        assert_eq!(s.shell, "");
        s.set_value("shell", json!("/bin/sh")).unwrap();
        s.set_value("shell", json!("  ")).unwrap();
        assert_eq!(s.shell, "", "blanks put the default back");
    }

    #[test]
    fn from_json_clamps_and_reports_repaired() {
        let (s, status) = Settings::from_json(r#"{"font_size": 99, "ui_scale": 10, "scrollback_lines": 1}"#);
        assert_eq!((s.font_size, s.ui_scale, s.scrollback_lines), (40, 75, 100));
        let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired, got {status:?}") };
        assert_eq!(notes.len(), 3, "{notes:?}");
    }

    #[test]
    fn numbers_beyond_the_field_type_are_clamped_not_rejected() {
        let (s, status) = Settings::from_json(r#"{"font_size": 100000, "ui_scale": -5, "scrollback_lines": 99999999999}"#);
        assert_eq!((s.font_size, s.ui_scale, s.scrollback_lines), (40, 75, 100_000));
        assert!(matches!(status, LoadStatus::Repaired(ref n) if n.len() == 3), "{status:?}");
    }

    #[test]
    fn one_wrong_typed_value_costs_only_that_value() {
        let (s, status) = Settings::from_json(
            r#"{"font_size": "big", "theme": "Schiefer", "option_as_alt": true, "cursor_blink": "sometimes"}"#,
        );
        assert_eq!(s.font_size, 14, "the default for the broken key");
        assert_eq!(s.theme, "Schiefer", "the other keys are kept");
        assert!(s.option_as_alt);
        assert_eq!(s.cursor_blink, Blink::System);
        let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired, got {status:?}") };
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("font_size")));
        assert!(notes.iter().any(|n| n.contains("cursor_blink")));
    }

    #[test]
    fn a_wrong_typed_effect_costs_only_that_key_and_an_old_file_loads_unchanged() {
        // A file from before the two keys existed has neither and is clean; a wrong type is one repair.
        let (old, status) = Settings::from_json(r#"{"font_size": 15, "confirm_multiline_paste": false}"#);
        assert_eq!(status, LoadStatus::Clean);
        assert!(!old.smooth_scroll && !old.cursor_trail);
        assert_eq!(old.font_size, 15);

        let (s, status) = Settings::from_json(r#"{"smooth_scroll": "yes", "cursor_trail": true, "font_size": 16}"#);
        assert!(!s.smooth_scroll, "the default for the broken key");
        assert!(s.cursor_trail, "the other keys are kept");
        assert_eq!(s.font_size, 16);
        let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired, got {status:?}") };
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("smooth_scroll"), "{notes:?}");
    }

    #[test]
    fn copy_on_select_defaults_to_on_reads_false_and_repairs_a_wrong_type() {
        let (old, status) = Settings::from_json(r#"{"font_size": 15}"#);
        assert_eq!(status, LoadStatus::Clean);
        assert!(old.copy_on_select, "a file from before the key existed copies on select");

        let (off, status) = Settings::from_json(r#"{"copy_on_select": false}"#);
        assert_eq!(status, LoadStatus::Clean);
        assert!(!off.copy_on_select);

        let (bad, status) = Settings::from_json(r#"{"copy_on_select": "no", "font_size": 16}"#);
        assert!(bad.copy_on_select, "the default for the broken key");
        assert_eq!(bad.font_size, 16, "the other keys are kept");
        let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired, got {status:?}") };
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("copy_on_select"), "{notes:?}");
    }

    #[test]
    fn a_json_document_that_is_not_an_object_is_reset() {
        for text in ["[]", "null", "42", "\"theme\"", "true"] {
            let (s, status) = Settings::from_json(text);
            assert_eq!(s, unusable(), "{text}");
            assert!(matches!(status, LoadStatus::Reset(_)), "{text}: {status:?}");
        }
    }

    #[test]
    fn a_file_with_out_of_range_values_is_repaired_kept_and_left_alone() {
        let dir = scratch_dir("settings-range");
        let text = r#"{"font_size": 99}"#;
        std::fs::write(dir.join(SETTINGS_FILE), text).unwrap();
        let (s, status) = Settings::load(&dir);
        assert_eq!(s.font_size, 40);
        assert!(matches!(status, LoadStatus::Repaired(_)), "{status:?}");
        assert_eq!(std::fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap(), text, "a load never writes the file");
        // The next save writes 40 over it: the copy is what keeps the 99.
        assert_eq!(std::fs::read_to_string(dir.join("settings.json.bad")).unwrap(), text);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_from_a_newer_build_survives_in_the_copy_when_the_next_save_drops_its_keys() {
        let dir = scratch_dir("settings-newer");
        let text = r#"{"font_size": 15, "future_thing": {"a": [1, 2]}}"#;
        std::fs::write(dir.join(SETTINGS_FILE), text).unwrap();
        let (s, status) = Settings::load(&dir);
        assert!(matches!(status, LoadStatus::Repaired(_)), "{status:?}");

        s.save(&dir).unwrap();
        let saved = std::fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        assert!(!saved.contains("future_thing"), "this build writes only what it knows");
        assert_eq!(std::fs::read_to_string(dir.join("settings.json.bad")).unwrap(), text);

        // What this build wrote is clean: loading it again leaves the copy of the original alone.
        let (_, again) = Settings::load(&dir);
        assert_eq!(again, LoadStatus::Clean);
        assert_eq!(std::fs::read_to_string(dir.join("settings.json.bad")).unwrap(), text);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_is_not_utf8_is_reset_and_kept() {
        let dir = scratch_dir("settings-utf8");
        let bytes = [0xFF, 0xFE, b'{', b'}'];
        std::fs::write(dir.join(SETTINGS_FILE), bytes).unwrap();
        let (s, status) = Settings::load(&dir);
        assert_eq!(s, unusable());
        assert!(matches!(status, LoadStatus::Reset(_)), "{status:?}");
        assert_eq!(std::fs::read(dir.join("settings.json.bad")).unwrap(), bytes);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_over_the_limit_is_reset_and_moved_aside_without_being_read() {
        let dir = scratch_dir("settings-huge");
        let big = vec![b' '; 1024 * 1024 + 1];
        std::fs::write(dir.join(SETTINGS_FILE), &big).unwrap();
        let (s, status) = Settings::load(&dir);
        assert_eq!(s, unusable());
        assert!(matches!(status, LoadStatus::Reset(_)), "{status:?}");
        assert_eq!(std::fs::metadata(dir.join("settings.json.bad")).unwrap().len(), big.len() as u64);
        assert!(!dir.join(SETTINGS_FILE).exists(), "moved, so the next save does not destroy it");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn set_value_clamps_and_succeeds() {
        let mut s = Settings::default();
        s.set_value("font_size", json!(99)).unwrap();
        assert_eq!(s.font_size, 40);
        s.set_value("ui_scale", json!(1)).unwrap();
        assert_eq!(s.ui_scale, 75);
        s.set_value("scrollback_lines", json!(12345)).unwrap();
        assert_eq!(s.scrollback_lines, 12_345);
        s.set_value("font_size", json!(100_000)).unwrap();
        assert_eq!(s.font_size, 40, "beyond the field type is clamped too");
    }

    #[test]
    fn set_value_accepts_every_key_with_the_right_type() {
        let mut s = Settings::default();
        s.set_value("theme", json!("Papier")).unwrap();
        s.set_value("option_as_alt", json!(true)).unwrap();
        s.set_value("cursor_blink", json!("off")).unwrap();
        s.set_value("motion", json!("reduce")).unwrap();
        s.set_value("contrast", json!("high")).unwrap();
        s.set_value("confirm_multiline_paste", json!(false)).unwrap();
        s.set_value("copy_on_select", json!(false)).unwrap();
        s.set_value("smooth_scroll", json!(true)).unwrap();
        s.set_value("cursor_trail", json!(true)).unwrap();
        s.set_value("ai_local_only", json!(true)).unwrap();
        s.set_value("ai_local_context", json!("auto")).unwrap();
        s.set_value("ai_persist_context", json!(true)).unwrap();
        s.set_value("shell", json!(r"C:\Program Files\PowerShell\7\pwsh.exe")).unwrap();
        s.set_value("keybindings", json!({"pane.split_right": "Cmd+D", "pane.close": ""})).unwrap();
        assert_eq!(s.theme, "Papier");
        assert!(s.option_as_alt);
        assert_eq!((s.cursor_blink, s.motion, s.contrast), (Blink::Off, Motion::Reduce, Contrast::High));
        assert!(!s.confirm_multiline_paste);
        assert!(!s.copy_on_select);
        assert!(s.smooth_scroll && s.cursor_trail);
        assert!(s.ai_local_only && s.ai_persist_context);
        assert_eq!(s.ai_local_context, AiLocalContext::Auto);
        assert_eq!(s.shell, r"C:\Program Files\PowerShell\7\pwsh.exe");
        assert_eq!(s.keybindings.len(), 2);
    }

    #[test]
    fn set_value_errors_leave_the_settings_unchanged() {
        let mut s = Settings::default();
        s.font_size = 17;
        let before = s.clone();
        let wrong = [
            ("font_size", json!("x")),
            ("font_size", json!(14.5)),
            ("font_size", json!(null)),
            ("option_as_alt", json!("yes")),
            ("smooth_scroll", json!(1)),
            ("copy_on_select", json!("yes")),
            ("cursor_trail", json!("on")),
            ("ai_local_only", json!("yes")),
            ("ai_local_only", json!(1)),
            ("ai_local_only", json!(null)),
            ("ai_persist_context", json!("yes")),
            ("ai_persist_context", json!(1)),
            ("ai_persist_context", json!(null)),
            ("ai_local_context", json!("always")),
            ("ai_local_context", json!(true)),
            ("ai_local_context", json!(1)),
            ("ai_local_context", json!(null)),
            ("shell", json!(5)),
            ("shell", json!(["pwsh"])),
            ("shell", json!(null)),
            ("cursor_blink", json!("sometimes")),
            ("keybindings", json!({"a": 5})),
            ("keybindings", json!(["a"])),
            ("theme", json!(7)),
            ("theme", json!("../../etc/passwd")),
            ("nope", json!(1)),
            ("version", json!(2)),
            ("", json!(1)),
        ];
        for (key, value) in wrong {
            let result = s.set_value(key, value.clone());
            assert!(result.is_err(), "{key} = {value} must be refused");
            assert_eq!(s, before, "{key} = {value} must not change anything");
        }
    }

    #[test]
    fn set_value_errors_name_the_key_without_echoing_a_huge_one() {
        let mut s = Settings::default();
        let err = s.set_value("nope", json!(1)).unwrap_err();
        assert!(err.contains("nope"), "{err}");
        let huge = "k".repeat(10_000);
        let err = s.set_value(&huge, json!(1)).unwrap_err();
        assert!(err.len() < 300, "the error stays short: {} bytes", err.len());
    }

    #[test]
    fn set_value_bounds_the_keybinding_table() {
        let mut s = Settings::default();
        let big: serde_json::Map<String, serde_json::Value> =
            (0..600).map(|i| (format!("action.{i:04}"), json!("Cmd+K"))).collect();
        s.set_value("keybindings", serde_json::Value::Object(big)).unwrap();
        assert_eq!(s.keybindings.len(), 512);
        assert!(s.to_json().len() < 1024 * 1024, "a saved document always stays loadable");
    }
}

// ---- the `link_schemes` setting ----

mod link_schemes {
    use super::*;
    use holzwave_core::settings::{MAX_LINK_SCHEMES, Settings};

    fn list(items: &[&str]) -> serde_json::Value {
        json!(items)
    }

    fn notes_of(text: &str) -> Vec<String> {
        match Settings::from_json(text).1 {
            LoadStatus::Repaired(notes) => notes,
            other => panic!("expected Repaired, got {other:?}"),
        }
    }

    #[test]
    fn the_default_is_the_three_web_schemes_and_the_file_reveal_and_the_document_names_it() {
        assert_eq!(Settings::default().link_schemes, ["http", "https", "mailto", "file"]);
        assert_eq!(MAX_LINK_SCHEMES, 16);
        let text = Settings::default().to_json();
        assert!(text.contains("\"link_schemes\""), "{text}");
        let (back, status) = Settings::from_json(&text);
        assert_eq!((back, status), (Settings::default(), LoadStatus::Clean));
        // A file from before the key has none and loads clean.
        let (old, status) = Settings::from_json(r#"{"font_size": 15}"#);
        assert_eq!((old.link_schemes, status), (Settings::default().link_schemes, LoadStatus::Clean));
    }

    #[test]
    fn set_value_lowers_the_case_drops_duplicates_the_denied_and_the_invalid_entries() {
        let mut s = Settings::default();
        s.set_value("link_schemes", list(&["HTTPS", "ssh", "https", "javascript", "ht_tp"])).unwrap();
        assert_eq!(s.link_schemes, ["https", "ssh"]);
    }

    #[test]
    fn each_kind_of_repair_has_one_note_and_a_clean_list_has_none() {
        let text = r#"{"link_schemes": ["HTTPS", "ssh", "https", "ssh", "javascript", "Data", "ht_tp", "1x", ""]}"#;
        let (s, status) = Settings::from_json(text);
        assert_eq!(s.link_schemes, ["https", "ssh"]);
        let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired") };
        assert_eq!(notes.len(), 3, "one note for the duplicates, one for the denied, one for the invalid: {notes:?}");
        assert!(notes.iter().all(|n| n.contains("link_schemes")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("2 duplicate")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("2 ") && n.contains("never accepted")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("3 ") && n.contains("not a scheme name")), "{notes:?}");

        // A clean list, a trimmed one and one in upper case need no note.
        for clean in [r#"["https"]"#, r#"[" Https ", "SSH"]"#, "[]", r#"["a+b.c-d1"]"#] {
            let (_, status) = Settings::from_json(&format!(r#"{{"link_schemes": {clean}}}"#));
            assert_eq!(status, LoadStatus::Clean, "{clean}");
        }
    }

    #[test]
    fn the_five_denied_schemes_cannot_be_listed_by_any_route() {
        let denied = ["javascript", "data", "vbscript", "blob", "about", "JAVASCRIPT", "Data", " vbscript "];
        let mut s = Settings::default();
        s.set_value("link_schemes", list(&denied)).unwrap();
        assert!(s.link_schemes.is_empty(), "set_value: {:?}", s.link_schemes);

        let (loaded, _) = Settings::from_json(&json!({ "link_schemes": denied }).to_string());
        assert!(loaded.link_schemes.is_empty(), "a hand-edited file: {:?}", loaded.link_schemes);

        let mut direct = Settings::default();
        direct.link_schemes = denied.iter().map(|d| (*d).to_owned()).chain(["https".to_owned()]).collect();
        let notes = direct.sanitise();
        assert_eq!(direct.link_schemes, ["https"]);
        assert_eq!(notes.len(), 1, "{notes:?}");
    }

    #[test]
    fn the_seventeenth_entry_is_dropped_with_a_note_and_sixteen_stay() {
        let names: Vec<String> = (0..17).map(|i| format!("s{i}")).collect();
        let mut s = Settings::default();
        s.set_value("link_schemes", json!(names)).unwrap();
        assert_eq!(s.link_schemes.len(), 16);
        assert_eq!(s.link_schemes[15], "s15", "the first sixteen in order are kept");

        let (loaded, status) = Settings::from_json(&json!({ "link_schemes": names }).to_string());
        assert_eq!(loaded.link_schemes.len(), 16);
        let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired") };
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("link_schemes") && notes[0].contains("16"), "{notes:?}");

        let exactly: Vec<String> = (0..16).map(|i| format!("s{i}")).collect();
        let (loaded, status) = Settings::from_json(&json!({ "link_schemes": exactly }).to_string());
        assert_eq!((loaded.link_schemes.len(), status), (16, LoadStatus::Clean));
    }

    #[test]
    fn a_scheme_of_33_characters_or_with_an_underscore_is_invalid_and_32_is_fine() {
        let ok32 = format!("a{}", "b".repeat(31));
        let bad33 = format!("a{}", "b".repeat(32));
        let mut s = Settings::default();
        s.set_value("link_schemes", json!([ok32, bad33, "ht_tp", "a b", "a:b", "a/b", "\u{e4}x", "x\u{0}y"])).unwrap();
        assert_eq!(s.link_schemes, [ok32]);
        let notes = notes_of(&json!({ "link_schemes": [bad33, "ht_tp"] }).to_string());
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].len() < 300 && !notes[0].contains("ht_tp"), "the note does not echo an entry: {notes:?}");
    }

    #[test]
    fn a_one_letter_entry_is_dropped_with_the_note_of_an_entry_that_is_no_scheme_name_and_two_letters_stay() {
        let names = ["c", "ssh", "x", "https", "ab"];
        let mut s = Settings::default();
        s.set_value("link_schemes", json!(names)).unwrap();
        assert_eq!(s.link_schemes, ["ssh", "https", "ab"], "set_value");

        let (loaded, status) = Settings::from_json(&json!({ "link_schemes": names }).to_string());
        assert_eq!(loaded.link_schemes, ["ssh", "https", "ab"], "a hand-edited file");
        let LoadStatus::Repaired(notes) = status else { panic!("expected Repaired") };
        assert_eq!(notes.len(), 1, "one note for the entries that are no scheme name: {notes:?}");
        assert!(notes[0].contains("2 entries") && notes[0].contains("not a scheme name"), "{notes:?}");
        assert!(notes[0].contains("2 to 32"), "the note names the length: {notes:?}");
        assert!(!notes[0].contains("\"c\"") && !notes[0].contains("ssh"), "the note does not echo an entry: {notes:?}");

        // Every single letter, in either case, is dropped; two characters are the least that stay.
        for letter in ('a'..='z').chain('A'..='Z') {
            let mut one = Settings::default();
            one.set_value("link_schemes", json!([letter.to_string(), "ab"])).unwrap();
            assert_eq!(one.link_schemes, ["ab"], "{letter}");
        }
        let (_, status) = Settings::from_json(r#"{"link_schemes": ["ab", "a1", "a+", "a."]}"#);
        assert_eq!(status, LoadStatus::Clean, "two characters are a scheme name");
    }

    #[test]
    fn an_empty_list_is_valid_and_means_no_link_opens() {
        let mut s = Settings::default();
        s.set_value("link_schemes", json!([])).unwrap();
        assert!(s.link_schemes.is_empty());
        let (back, status) = Settings::from_json(&s.to_json());
        assert_eq!((back.link_schemes.len(), status), (0, LoadStatus::Clean), "an empty list survives a save");
    }

    #[test]
    fn a_value_that_is_not_a_list_of_strings_is_refused_and_changes_nothing() {
        let mut s = Settings::default();
        s.set_value("link_schemes", list(&["ssh"])).unwrap();
        let before = s.clone();
        for bad in [json!("https"), json!([1, 2]), json!(["https", 2]), json!(5), json!(null), json!({"a": 1}), json!(true)] {
            assert!(s.set_value("link_schemes", bad.clone()).is_err(), "{bad}");
            assert_eq!(s, before, "{bad} must not change anything");
        }
    }

    #[test]
    fn a_file_with_a_value_that_is_not_a_list_loads_repaired_with_the_default_and_costs_no_other_key() {
        for bad in ["5", r#""https""#, "[1, 2]", r#"["https", null]"#, "null", r#"{"a": 1}"#] {
            let text = format!(r#"{{"link_schemes": {bad}, "font_size": 16}}"#);
            let (s, status) = Settings::from_json(&text);
            assert_eq!(s.link_schemes, Settings::default().link_schemes, "{bad}");
            assert_eq!(s.font_size, 16, "{bad}");
            let LoadStatus::Repaired(notes) = status else { panic!("{bad}: expected Repaired") };
            assert_eq!(notes.len(), 1, "{bad}: {notes:?}");
            assert!(notes[0].contains("link_schemes"), "{bad}: {notes:?}");
        }
    }

    #[test]
    fn a_custom_scheme_is_kept_in_order_and_survives_a_save_and_a_load() {
        let mut s = Settings::default();
        s.set_value("link_schemes", list(&["https", "x-man-page", "SSH"])).unwrap();
        assert_eq!(s.link_schemes, ["https", "x-man-page", "ssh"]);
        let (back, status) = Settings::from_json(&s.to_json());
        assert_eq!((back, status), (s, LoadStatus::Clean));
    }
}

#[test]
fn a_file_of_many_unknown_keys_loads_in_the_time_of_its_size() {
    // Each key once cost a serialisation of all settings, the key bindings read before it among them.
    let bindings: Vec<String> = (0..10_000).map(|i| format!(r#""a{i}":"Cmd+K""#)).collect();
    let unknown: Vec<String> = (0..20_000).map(|i| format!(r#""z{i}":1"#)).collect();
    let text = format!(r#"{{"keybindings":{{{}}},"font_size":15,{}}}"#, bindings.join(","), unknown.join(","));
    assert!(text.len() < 1024 * 1024, "a file that is read: {} bytes", text.len());
    let started = std::time::Instant::now();
    let (s, status) = Settings::from_json(&text);
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
    assert_eq!(s.font_size, 15);
    assert!(matches!(status, LoadStatus::Repaired(_)), "{status:?}");
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_is_kept_when_the_settings_are_saved() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch_dir("settings-unreadable");
    let file = dir.join(SETTINGS_FILE);
    std::fs::write(&file, r#"{"font_size": 22}"#).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads anything: there is nothing to show then.
    if std::fs::read(&file).is_err() {
        let (settings, status) = Settings::load(&dir);
        assert!(matches!(status, LoadStatus::Reset(_)), "{status:?}");
        settings.save(&dir).unwrap();
        let bad = dir.join(format!("{SETTINGS_FILE}.bad"));
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o600)).expect("a copy that was kept");
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), r#"{"font_size": 22}"#);
        assert_eq!(Settings::load(&dir).1, LoadStatus::Clean);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_settings_file_that_cannot_be_used_keeps_local_only_on() {
    // What cannot be read cannot say that "local only" is off, so it stays on until the file says so.
    for text in ["{ not json", "[]", r#"{"ai_local_only": "yes"}"#, r#"{"ai_local_only": null, "font_size": 15}"#] {
        let (settings, status) = Settings::from_json(text);
        assert!(settings.ai_local_only, "{text}: {status:?}");
        assert_ne!(status, LoadStatus::Clean, "{text}");
    }
    let dir = scratch_dir("settings-local-only");
    std::fs::write(dir.join(SETTINGS_FILE), [0xFF, 0xFE]).unwrap();
    assert!(Settings::load(&dir).0.ai_local_only, "not text");
    std::fs::remove_dir_all(dir).unwrap();

    // What can be read is taken as it says, and another key that is wrong does not touch the switch.
    for text in ["{}", r#"{"ai_local_only": false}"#, r#"{"copy_on_select": "x", "ai_local_only": false}"#] {
        assert!(!Settings::from_json(text).0.ai_local_only, "{text}");
    }
}
