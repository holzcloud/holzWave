// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! One refused case for every check of the engine verifier. The signed fixtures come from
//! `fixtures/make-fixtures.sh`; the pin of each case is built here from the bytes it is meant to accept, so that a
//! case fails at exactly the check it names.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use holzwave_engine_verify::{Error, Pin, verify};
use sha2::{Digest, Sha256};

const GOOD: &[u8] = include_bytes!("fixtures/good.bin");
const KEY: &str = include_str!("fixtures/test-key.base64");
const GOOD_SIGNATURE: &str = include_str!("fixtures/good.signature");
const OTHER_KEY: &str = include_str!("fixtures/other-key.signature");
const CLAIMED_KEY_ID: &str = include_str!("fixtures/claimed-key-id.signature");
const LEGACY: &str = include_str!("fixtures/legacy.signature");
const OTHER_NAME: &str = include_str!("fixtures/other-name.signature");
const PREFIX_NAME: &str = include_str!("fixtures/prefix-name.signature");

/// The text of a pin that accepts `data` under the name good.bin with the first test key.
fn pin_text(data: &[u8]) -> String {
    let sha256: String = Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "# a test pin\n\
         version=0.0.0\n\
         tag=vt-0.0.0\n\
         commit={commit}\n\
         base-url=fixtures/\n\
         source-file=good.bin\n\
         source-bytes={bytes}\n\
         source-sha256={sha256}\n\
         deps-file=deps.bin\n\
         deps-bytes=1\n\
         deps-sha256={other}\n\
         minisign-key={key}\n\
         optimize=ReleaseSafe\n\
         zig=0.0.0\n\
         binding-revision={binding}\n",
        commit = "a".repeat(40),
        binding = "b".repeat(40),
        bytes = data.len(),
        other = "0".repeat(64),
        key = KEY.trim(),
    )
}

fn pin(data: &[u8]) -> Pin {
    Pin::parse(&pin_text(data)).expect("the test pin is well formed")
}

/// Why `data` with `signature` is refused under a pin made for `pinned`.
fn refusal(pinned: &[u8], data: &[u8], signature: &str) -> Error {
    verify(&pin(pinned), "good.bin", data, signature).expect_err("the file was accepted")
}

fn flipped() -> Vec<u8> {
    let mut data = GOOD.to_vec();
    data[100] ^= 1;
    data
}

#[test]
fn a_good_file_with_its_prehashed_signature_is_accepted() {
    assert_eq!(verify(&pin(GOOD), "good.bin", GOOD, GOOD_SIGNATURE), Ok(()));
}

#[test]
fn a_flipped_byte_is_refused_and_the_sentence_names_the_sha_256() {
    let error = refusal(GOOD, &flipped(), GOOD_SIGNATURE);
    assert!(matches!(error, Error::Sha256 { .. }), "{error:?}");
    assert!(error.to_string().contains("SHA-256 of good.bin"), "{error}");
}

#[test]
fn a_flipped_byte_under_a_pin_made_for_it_is_refused_by_the_signature() {
    let data = flipped();
    let error = refusal(&data, &data, GOOD_SIGNATURE);
    assert_eq!(error, Error::SignatureMismatch);
    assert!(error.to_string().contains("signature"), "{error}");
}

#[test]
fn a_signature_by_another_key_is_refused_and_the_sentence_names_the_key() {
    let error = refusal(GOOD, GOOD, OTHER_KEY);
    assert_eq!(error, Error::WrongKey);
    assert!(error.to_string().contains("pinned minisign key"), "{error}");
}

#[test]
fn a_signature_by_another_key_that_claims_the_pinned_key_id_is_refused() {
    assert_eq!(refusal(GOOD, GOOD, CLAIMED_KEY_ID), Error::SignatureMismatch);
}

#[test]
fn a_legacy_signature_of_the_pinned_key_is_refused() {
    let error = refusal(GOOD, GOOD, LEGACY);
    assert_eq!(error, Error::SignatureKind);
    assert!(error.to_string().contains("legacy"), "{error}");
}

#[test]
fn a_trusted_comment_that_names_another_file_is_refused_and_the_sentence_names_the_file() {
    let error = refusal(GOOD, GOOD, OTHER_NAME);
    assert_eq!(error, Error::TrustedComment { name: "good.bin".into() });
    assert!(error.to_string().contains("file:good.bin"), "{error}");
}

#[test]
fn a_trusted_comment_that_names_the_file_only_as_a_prefix_is_refused() {
    assert_eq!(refusal(GOOD, GOOD, PREFIX_NAME), Error::TrustedComment { name: "good.bin".into() });
}

#[test]
fn a_trusted_comment_changed_after_signing_is_refused() {
    let edited = OTHER_NAME.replace("file:other.bin", "file:good.bin");
    assert_ne!(edited, OTHER_NAME);
    assert_eq!(refusal(GOOD, GOOD, &edited), Error::SignatureMismatch);
}

#[test]
fn a_signature_that_is_not_minisign_is_refused() {
    for text in ["", "not a signature", "untrusted comment: x\n!!!!\ntrusted comment: y\n!!!!\n"] {
        assert_eq!(refusal(GOOD, GOOD, text), Error::SignatureFormat, "{text:?}");
    }
}

#[test]
fn a_file_one_byte_longer_than_pinned_is_refused_and_the_sentence_names_the_size() {
    let mut data = GOOD.to_vec();
    data.push(b'.');
    let error = refusal(GOOD, &data, GOOD_SIGNATURE);
    assert!(matches!(error, Error::Size { .. }), "{error:?}");
    assert!(error.to_string().contains("size of good.bin"), "{error}");
}

#[test]
fn a_file_name_that_the_pin_does_not_hold_is_refused() {
    let error = verify(&pin(GOOD), "good.bin.old", GOOD, GOOD_SIGNATURE).expect_err("accepted");
    assert!(matches!(error, Error::UnknownFile { .. }), "{error:?}");
    assert!(error.to_string().contains("pinned names good.bin and deps.bin"), "{error}");
}

/// Why the test pin is refused after `from` was replaced by `to` in its text.
fn pin_refusal(from: &str, to: &str) -> Error {
    let text = pin_text(GOOD);
    let edited = text.replacen(from, to, 1);
    assert_ne!(edited, text, "{from:?} is not in the test pin");
    Pin::parse(&edited).expect_err("the pin was accepted")
}

#[test]
fn a_pin_with_an_unknown_key_is_refused() {
    let error = pin_refusal("zig=0.0.0\n", "zig=0.0.0\nmirror=elsewhere\n");
    assert!(matches!(error, Error::PinUnknownKey { .. }), "{error:?}");
    assert!(error.to_string().contains("unknown key"), "{error}");
}

#[test]
fn a_pin_that_gives_a_key_twice_is_refused() {
    let error = pin_refusal("zig=0.0.0\n", "zig=0.0.0\nzig=0.0.1\n");
    assert_eq!(error, Error::PinDuplicateKey { key: "zig" });
}

#[test]
fn a_pin_with_an_upper_case_sha_256_is_refused() {
    let zeros = format!("deps-sha256={}", "0".repeat(64));
    let upper = format!("deps-sha256={}", "A".repeat(64));
    let error = pin_refusal(&zeros, &upper);
    assert_eq!(error, Error::PinValue { key: "deps-sha256", expected: "64 lower-case hex digits" });
}

#[test]
fn a_pin_with_a_missing_key_is_refused() {
    assert_eq!(pin_refusal("zig=0.0.0\n", ""), Error::PinMissingKey { key: "zig" });
    assert_eq!(pin_refusal("zig=0.0.0", "zig="), Error::PinMissingKey { key: "zig" });
}

#[test]
fn a_pin_with_a_byte_count_that_is_no_number_or_too_large_is_refused() {
    for count in ["many", "-1", "+1", "0", "67108865", "99999999999999999999"] {
        let error = pin_refusal("deps-bytes=1\n", &format!("deps-bytes={count}\n"));
        assert!(matches!(error, Error::PinValue { key: "deps-bytes", .. }), "{count}: {error:?}");
    }
    Pin::parse(&pin_text(GOOD).replace("deps-bytes=1\n", "deps-bytes=67108864\n")).expect("64 MiB is allowed");
}

#[test]
fn a_pin_with_a_value_that_is_malformed_in_another_way_is_refused() {
    for (from, to, key) in [
        ("source-file=good.bin", "source-file=../good.bin", "source-file"),
        ("source-file=good.bin", "source-file=-good.bin", "source-file"),
        ("source-file=good.bin", "source-file=deps.bin", "deps-file"),
        ("version=0.0.0", "version=0.0.0 1", "version"),
        ("commit=a", "commit=g", "commit"),
        ("binding-revision=b", "binding-revision=B", "binding-revision"),
        ("minisign-key=", "minisign-key=A", "minisign-key"),
    ] {
        let error = pin_refusal(from, to);
        assert!(matches!(error, Error::PinValue { key: found, .. } if found == key), "{to}: {error:?}");
    }
    let error = pin_refusal("optimize=ReleaseSafe", "optimize ReleaseSafe");
    assert!(matches!(error, Error::PinLine { .. }), "{error:?}");
}

#[test]
fn the_pin_of_the_repository_is_read_and_builds_release_safe() {
    let pin = Pin::parse(include_str!("../../../packaging/engine/pin.txt")).expect("packaging/engine/pin.txt");
    assert_eq!(pin.optimize, "ReleaseSafe");
    assert_eq!(pin.tag, format!("vt-{}", pin.version));
    assert_eq!(pin.source.file_name, format!("libghostty-vt-{}.tar.gz", pin.version));
    assert_eq!(pin.deps.file_name, format!("libghostty-vt-{}-deps.tar.gz", pin.version));
}

#[test]
fn the_command_exits_with_0_1_or_2_and_reads_no_more_than_the_pinned_size() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("verify-command");
    fs::create_dir_all(&dir).expect("a scratch folder");
    let pin = dir.join("pin.txt");
    let file = dir.join("good.bin");
    let signature = dir.join("good.bin.minisig");
    fs::write(&pin, pin_text(GOOD)).expect("the pin");
    fs::write(&signature, GOOD_SIGNATURE).expect("the signature");
    let run = |arguments: &[&PathBuf]| {
        let output = Command::new(env!("CARGO_BIN_EXE_holzwave-engine-verify")).args(arguments).output().expect("run");
        (output.status.code(), String::from_utf8_lossy(&output.stderr).into_owned())
    };

    fs::write(&file, GOOD).expect("the file");
    assert_eq!(run(&[&pin, &file, &signature]).0, Some(0));
    assert_eq!(run(&[&pin, &file]).0, Some(2));

    fs::write(&file, flipped()).expect("the file");
    let (code, sentence) = run(&[&pin, &file, &signature]);
    assert_eq!(code, Some(1));
    assert!(sentence.contains("SHA-256"), "{sentence}");

    fs::write(&file, vec![0; GOOD.len() + 4096]).expect("the file");
    let (code, sentence) = run(&[&pin, &file, &signature]);
    assert_eq!(code, Some(1));
    assert!(sentence.contains(&format!("at most {} bytes", GOOD.len())), "{sentence}");

    fs::write(&file, GOOD).expect("the file");
    fs::write(&signature, "x".repeat(4097)).expect("the signature");
    let (code, sentence) = run(&[&pin, &file, &signature]);
    assert_eq!(code, Some(1));
    assert!(sentence.contains("at most 4096 bytes"), "{sentence}");
}
