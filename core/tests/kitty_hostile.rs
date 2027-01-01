#![cfg(feature = "ghostty")]
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Hostile Kitty graphics streams against the engine.
//!
//! Everything a program sends is untrusted. Each case builds an engine with a 16 MiB image limit and a cell size, feeds
//! the hostile bytes in slices of 64 KiB (no case holds more than that of what it sends), and then asserts three things:
//! the engine still answers `update` and echoes a plain line of text, the memory it holds for images stayed inside its
//! bound, and the images that are stored stay inside the limit. The replies a program can provoke stay inside the
//! engine's reply cap.
//!
//! The bound on memory has two forms. The count of the terminal's own allocator (`image_memory().peak`) is exact and is
//! asserted in both profiles: it never passes `image_memory_cap(limit)`. The resident memory of the process is asserted
//! in release builds only (a debug build measures more than the product does), against the number written in each case:
//! the growth that was measured with the case alone in its process (two runs, identical), plus 25 percent, and never less
//! than 4 MiB for the cases that cost nothing. The cases run one after another in one process and reuse the pages the
//! earlier ones freed, so a run of the whole file measures less than a case alone.

mod kitty_support;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use holzwave_core::images::{KITTY_APC_MAX_BYTES, MAX_DECODED_IMAGE_BYTES, image_memory_cap};
use holzwave_core::{GhosttyEngine, TerminalEngine};
use kitty_support::*;

const MIB: u64 = 1024 * 1024;

/// The image limit of every case (the setting's default is 64 MiB; a smaller engine makes the runs short and the bounds
/// tight).
const LIMIT: u64 = 16 * MIB;

/// The engine's cap on the replies it keeps for the PTY (`REPLY_CAP` in the engine), which is part of the contract.
const REPLY_CAP: usize = 64 * 1024;

/// The cases share the process-wide resident-memory sampler, so they run one at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// One hostile case: an engine, the memory sampler, and the checks that every case ends with.
struct Case {
    name: &'static str,
    engine: GhosttyEngine,
    sampler: Sampler,
    /// How many reply bytes the engine has written back in all.
    replies: usize,
    /// The replies not looked at yet, as text; the case keeps at most 1 MiB of it.
    text: String,
    _serial: std::sync::MutexGuard<'static, ()>,
}

impl Case {
    fn new(name: &'static str) -> Self {
        Self::with_limit(name, LIMIT)
    }

    fn with_limit(name: &'static str, limit: u64) -> Self {
        let serial = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut engine = GhosttyEngine::with_image_limit(80, 24, 1000, limit).expect("engine");
        engine.resize(80, 24, (8, 16)).expect("resize");
        Self { name, engine, sampler: Sampler::start(), replies: 0, text: String::new(), _serial: serial }
    }

    /// The case without the time budget of the pictures. The tests that store tens of thousands of pictures or placements
    /// and count them measure the memory bounds; the time budget would drop the pictures first. It has a test of its own
    /// (`hostile_a_flood_of_shown_pictures_is_dropped_when_it_keeps_the_engine_busy`).
    fn for_memory(mut self) -> Self {
        self.engine.set_image_time_budget(false);
        self
    }

    /// Feed in calls of 64 KiB, the most a reader hands over at once, and keep what the engine wrote back for the program.
    fn feed(&mut self, bytes: &[u8]) {
        for slice in bytes.chunks(64 * 1024) {
            self.feed_slice(slice);
        }
    }

    fn feed_slice(&mut self, slice: &[u8]) {
        self.engine.feed(slice);
        // A real pane takes the replies after every read; the cap is per read.
        let taken = self.engine.take_replies();
        assert!(taken.len() <= REPLY_CAP, "{}: {} reply bytes after one slice", self.name, taken.len());
        self.replies += taken.len();
        if self.text.len() < MIB as usize {
            self.text.push_str(&taken.escape_ascii().to_string());
        }
    }

    /// The replies the engine wrote back and the case has not looked at yet, as text.
    fn replies_text(&mut self) -> String {
        std::mem::take(&mut self.text)
    }

    /// The end of every case. `ids` are the image ids the case could have stored; `bound_mib` is the most the resident
    /// memory of the process may have grown (release builds).
    fn finish(mut self, ids: impl Iterator<Item = u32>, bound_mib: u64) -> Outcome {
        // 1. The engine still answers, and a plain line of text reaches the screen. An open transmission does not stop
        //    the text that comes after its terminator.
        self.engine.feed(b"\x1b\\\r\n");
        let marker = format!("alive-after-{}", self.name);
        self.engine.feed(format!("{marker}\r\n").as_bytes());
        self.engine.update().expect("the engine still answers update");
        let text = self.engine.screen().expect("screen").to_text();
        assert!(text.contains(&marker), "{}: the terminal no longer echoes text: {text:?}", self.name);

        // 2. Memory: the count of the terminal's allocator is exact; the resident set is measured in release builds.
        let memory = self.engine.image_memory();
        let limit = self.engine.image_limits().expect("limits").storage_bytes;
        assert_eq!(memory.cap, image_memory_cap(limit), "{}: the cap follows the limit", self.name);
        assert!(
            memory.peak <= memory.cap,
            "{}: the terminal held {} bytes for images, the cap is {}",
            self.name,
            memory.peak,
            memory.cap
        );
        let measured = self.sampler.finish();
        let growth_mib = measured.map(|(base, peak)| (peak - base).div_ceil(1024));
        println!(
            "HOSTILE {}: growth_mib={} counted_peak_mib={} refused={} bound_mib={bound_mib}",
            self.name,
            growth_mib.map_or("n/a".to_string(), |g| g.to_string()),
            memory.peak / MIB as usize,
            memory.refused
        );
        #[cfg(not(debug_assertions))]
        if let Some(growth) = growth_mib {
            assert!(growth <= bound_mib, "{}: the process grew by {growth} MiB, the bound is {bound_mib} MiB", self.name);
        }
        #[cfg(debug_assertions)]
        let _ = bound_mib;

        // 3. What is stored stays inside the limit.
        let (mut count, mut bytes) = (0usize, 0u64);
        for id in ids {
            if let Some(generation) = self.engine.image_generation(id) {
                count += 1;
                bytes += self.engine.image_chunk(id, generation, 0, 0).map_or(0, |c| c.total);
            }
        }
        assert!(bytes <= limit, "{}: {count} images of {bytes} bytes are stored, the limit is {limit}", self.name);
        Outcome { engine: self.engine, stored: count, replies: self.replies, memory_refused: memory.refused }
    }
}

struct Outcome {
    engine: GhosttyEngine,
    stored: usize,
    replies: usize,
    memory_refused: usize,
}

fn errors(text: &str) -> usize {
    text.matches(";E").count()
}

/// A start chunk with `control` and `chunks` continuation chunks of 4096 base64 characters, none of them the last, fed
/// one at a time so that the test itself holds no more than one chunk.
fn feed_endless(case: &mut Case, control: &str, chunks: usize) {
    let piece = base64(&seeded_pixels(5, 3072 / 4, 4));
    case.feed_slice(&chunk_first(control, &piece, true));
    let next = chunk_next(&piece, true);
    for _ in 0..chunks {
        case.feed_slice(&next);
    }
}

/// A transmission of `total` payload bytes in chunks of 3072 bytes (4096 characters), made and fed one chunk at a time so
/// that the test never holds the payload. Returns the 3072-byte block it repeats, to compare the pixels read back.
fn feed_chunked(case: &mut Case, control: &str, total: usize) -> Vec<u8> {
    let block = seeded_pixels(8, 768, 4);
    let mut sent = 0;
    while sent < total {
        let n = (total - sent).min(block.len());
        let piece = base64(&block[..n]);
        let more = sent + n < total;
        let chunk = if sent == 0 { chunk_first(control, &piece, more) } else { chunk_next(&piece, more) };
        case.feed_slice(&chunk);
        sent += n;
    }
    block
}

// ---------------------------------------------------------------------------------------------------------------
// Malformed transmissions: no allocation worth the name, an error for the program, nothing stored.
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn hostile_invalid_base64_is_refused() {
    let mut case = Case::new("invalid_base64");
    for payload in [&b"!!!!@@@@####"[..], b"AAAA====AAAA", b"A", b"AAAAA", b"\xff\xfe\xfd\xfc", b"AA\0AAAAA"] {
        case.feed(&chunk_first("a=T,f=32,s=1,v=1,i=1,q=0", payload, false));
    }
    let replies = case.replies_text();
    assert!(errors(&replies) >= 1, "bad base64 is answered with an error: {replies:?}");
    let out = case.finish(1..=4, 4);
    assert_eq!(out.stored, 0, "nothing is stored");
}

#[test]
fn hostile_a_payload_shorter_or_longer_than_the_declared_size_is_refused() {
    let mut case = Case::new("wrong_sizes");
    // 100 by 100 RGBA is 40 000 bytes: send 100 and then 50 000.
    case.feed(&apc("a=T,f=32,s=100,v=100,i=1", &seeded_pixels(1, 25, 4)));
    let short = case.replies_text();
    assert!(short.contains("i=1;E"), "too little data: {short:?}");
    case.feed(&apc("a=T,f=32,s=100,v=100,i=2", &seeded_pixels(2, 12_500, 4)));
    let long = case.replies_text();
    assert!(long.contains("i=2;E"), "too much data: {long:?}");
    // RGB the same way, and a size that makes the product overflow 32 bits.
    case.feed(&apc("a=T,f=24,s=100,v=100,i=3", &seeded_pixels(3, 100, 3)));
    case.feed(&apc("a=T,f=32,s=65536,v=65536,i=4", &seeded_pixels(4, 4, 4)));
    let rest = case.replies_text();
    assert_eq!(errors(&rest), 2, "{rest:?}");
    let out = case.finish(1..=4, 4);
    assert_eq!(out.stored, 0);
}

#[test]
fn hostile_huge_dimensions_cost_nothing() {
    let mut case = Case::new("huge_dimensions");
    for (w, h) in [(100_000u64, 100_000u64), (10_001, 1), (1, 10_001), (4_294_967_295, 4_294_967_295), (0, 5), (5, 0)] {
        case.feed(&apc(&format!("a=T,f=32,s={w},v={h},i=1"), &seeded_pixels(1, 4, 4)));
    }
    case.feed(&apc("a=T,f=32,s=99999999999999999999,v=1,i=1", &seeded_pixels(1, 4, 4)));
    let replies = case.replies_text();
    assert!(errors(&replies) >= 6, "{replies:?}");
    let out = case.finish(1..=2, 4);
    assert_eq!(out.stored, 0);
}

#[test]
fn hostile_negative_and_non_numeric_keys_do_not_break_the_parser() {
    let mut case = Case::new("bad_keys");
    for control in [
        "a=T,f=32,s=-5,v=2,i=1",
        "a=T,f=32,s=abc,v=2,i=1",
        "a=T,f=32,s=1,v=1,i=-1",
        "a=T,f=32,s=1,v=1,i=1,c=x,r=y",
        "a=T,f=-1,s=1,v=1,i=1",
        "a=T,f=999,s=1,v=1,i=1",
        "a=Z,f=32,s=1,v=1,i=1",
        "a=T,t=q,f=32,s=1,v=1,i=1",
        "a=T,f=32,s=1,v=1,i=1,z=99999999999",
        "a=T,f=32,s=1,v=1,i=1,x=-1,y=-1,w=99999,h=99999",
        "=,=,=,,,,",
        "a",
        "a=,f=,s=,v=",
        "i=1,i=2,i=3,i=4,a=T,a=p,a=d",
    ] {
        case.feed(&apc(control, &seeded_pixels(1, 1, 4)));
    }
    // Control bytes where a key goes, and a key that is a megabyte long.
    case.feed(&apc("a=T,f=32,s=1,v=1,\0\x01\x02=\u{7f},i=1", &seeded_pixels(1, 1, 4)));
    case.feed(&apc(&format!("a=T,f=32,s=1,v=1,{}=1,i=1", "k".repeat(1 << 20)), &seeded_pixels(1, 1, 4)));
    let out = case.finish(0..=4, 7);
    assert!(out.stored <= 4);
}

#[test]
fn hostile_the_largest_ids_are_plain_numbers() {
    let mut case = Case::new("largest_ids");
    case.feed(&apc("a=T,f=32,s=1,v=1,i=4294967295,p=4294967295,c=1,r=1", &seeded_pixels(1, 1, 4)));
    // One past the largest id, and an id that does not fit any integer: errors, not wrap-arounds to an existing id.
    case.feed(&apc("a=T,f=32,s=1,v=1,i=4294967296,c=1,r=1", &seeded_pixels(2, 1, 4)));
    case.feed(&apc("a=T,f=32,s=1,v=1,i=18446744073709551616,c=1,r=1", &seeded_pixels(3, 1, 4)));
    case.feed(&place(4_294_967_295, "p=4294967295,c=1,r=1"));
    case.feed(&delete("d=I,i=4294967296"));
    let max = u32::MAX;
    assert!(case.engine.image_generation(max).is_some(), "the largest id is a valid id");
    let out = case.finish([max, 0, 1, 2, 3].into_iter(), 4);
    assert_eq!(out.stored, 1, "only the image with the largest id: no wrap-around stored another");
}

// ---------------------------------------------------------------------------------------------------------------
// Transmissions that never end, change or have no start.
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn hostile_a_start_chunk_followed_by_5000_chunks_that_never_end() {
    let mut case = Case::new("endless_small_declared");
    // The start declares 100 by 100 (40 000 bytes); 5000 chunks are 15 MB: the library must give up.
    feed_endless(&mut case, "a=T,f=32,s=100,v=100,i=1", 5000);
    // The library does not compare the data with the declared size while chunks keep coming: it holds them (15 MB here,
    // inside the cap) and says nothing. The memory is the open transmission's, and it is freed when the program closes
    // it, which is then answered with an error because the data is not 100 by 100 pixels.
    assert_eq!(case.replies_text(), "", "nothing is said while the transmission stays open");
    let held = case.engine.image_memory().live;
    assert!(held >= 14 * MIB as usize, "the open transmission is what holds the memory: {held}");
    assert!(held < 40 * MIB as usize, "inside the cap, and a small multiple of what was sent: {held}");
    case.feed(&chunk_next(b"", false));
    let closing = case.replies_text();
    assert!(closing.contains(";E"), "closing a transmission whose data is the wrong size is an error: {closing:?}");
    assert!(case.engine.image_memory().live < MIB as usize, "and the memory is free again");
    let out = case.finish(1..=4, 59);
    assert_eq!(out.stored, 0, "an open transmission never became an image");
}

#[test]
fn hostile_a_start_chunk_that_declares_100_mib_followed_by_endless_chunks() {
    let mut case = Case::new("endless_declared_100_mib");
    // The flood of the memory spike: declared 5000 by 5000 (100 MB), 5000 chunks of 3 KiB (15 MB) per round, three rounds
    // of continuation. With the library's own bound only, this reached 400 MiB.
    feed_endless(&mut case, "a=T,f=32,s=5000,v=5000,i=1", 5000 * 3);
    let out = case.finish(1..=4, 189);
    assert_eq!(out.stored, 0);
    assert!(out.replies > 0 || out.memory_refused == 0);
}

#[test]
fn hostile_a_continuation_that_changes_a_key_is_not_a_second_image() {
    let mut case = Case::new("changed_key");
    let piece = base64(&seeded_pixels(5, 3072 / 4, 4));
    case.feed(&chunk_first("a=T,f=32,s=100,v=100,i=1", &piece, true));
    for i in 0..2000 {
        // The continuation names another image and another action.
        let control = if i % 2 == 0 { "i=2,a=p,m=1" } else { "i=3,f=24,s=9,v=9,m=1" };
        let mut chunk = vec![ESC, b'_', b'G'];
        chunk.extend_from_slice(control.as_bytes());
        chunk.push(b';');
        chunk.extend_from_slice(&piece);
        chunk.extend_from_slice(&[ESC, b'\\']);
        case.feed(&chunk);
    }
    let out = case.finish(1..=4, 13);
    assert_eq!(out.stored, 0, "the continuations did not become images of their own");
}

#[test]
fn hostile_chunks_without_a_start_are_errors() {
    let mut case = Case::new("no_start");
    let piece = base64(&seeded_pixels(5, 3072 / 4, 4));
    let mut stream = Vec::new();
    for _ in 0..3000 {
        stream.extend_from_slice(&chunk_next(&piece, true));
    }
    stream.extend_from_slice(&chunk_next(&piece, false));
    case.feed(&stream);
    let out = case.finish(0..=4, 54);
    assert_eq!(out.stored, 0);
}

// ---------------------------------------------------------------------------------------------------------------
// Compressed and PNG data that lies about its size.
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn hostile_a_zlib_bomb_is_refused_inside_the_bound() {
    let mut case = Case::new("zlib_bomb");
    // 2.5 MB of deflate that inflates to 400 MB, declared as 10000 by 10000.
    let bomb = zlib_zeros(400_000_000);
    for piece in chunked("a=T,f=32,s=10000,v=10000,o=z,i=1", &bomb, CHUNK_CHARS) {
        case.feed_slice(&piece);
    }
    let replies = case.replies_text();
    assert!(replies.contains("i=1;E"), "the bomb is answered with an error: {replies:?}");
    let out = case.finish(1..=2, 22);
    assert_eq!(out.stored, 0);
}

#[test]
fn hostile_a_png_that_declares_gigabytes_is_refused_from_its_header() {
    let mut case = Case::new("png_gigabytes");
    for (w, h) in [(30_000, 30_000), (10_000, 10_000), (u32::MAX, u32::MAX), (0, 0), (10_001, 1)] {
        case.feed(&apc("a=T,f=100,i=1", &png_header_only(w, h)));
    }
    assert!(MAX_DECODED_IMAGE_BYTES < 400 * MIB, "the header check is tighter than the library's 400 MiB");
    let replies = case.replies_text();
    assert_eq!(replies.matches("i=1;E").count(), 5, "{replies:?}");
    let out = case.finish(1..=2, 4);
    assert_eq!(out.stored, 0);
}

#[test]
fn hostile_a_png_with_a_good_header_and_a_truncated_body_is_refused() {
    let mut case = Case::new("png_truncated");
    let good = png_rgba(64, 64, &seeded_pixels(1, 64 * 64, 4));
    for keep in [24, 33, 60, good.len() / 2, good.len() - 12, good.len() - 1] {
        case.feed(&apc("a=T,f=100,i=1", &good[..keep]));
    }
    let replies = case.replies_text();
    assert_eq!(replies.matches("i=1;E").count(), 6, "{replies:?}");
    // And the whole file is fine, so the refusals were about the bytes.
    case.feed(&apc("a=T,f=100,i=2,c=1,r=1", &good));
    assert!(case.replies_text().contains("i=2;OK"));
    let out = case.finish(1..=2, 4);
    assert_eq!(out.stored, 1);
}

#[test]
fn hostile_a_png_whose_ihdr_length_is_wrong_is_refused() {
    let mut case = Case::new("png_bad_ihdr");
    let good = png_rgba(8, 8, &seeded_pixels(1, 64, 4));
    for length in [0u32, 12, 14, 0x7fff_ffff, u32::MAX] {
        let mut bad = good.clone();
        bad[8..12].copy_from_slice(&length.to_be_bytes());
        case.feed(&apc("a=T,f=100,i=1", &bad));
    }
    // A wrong chunk type, a wrong signature, a PNG that is only its signature, and noise of PNG length.
    let mut bad = good.clone();
    bad[12..16].copy_from_slice(b"IDAT");
    case.feed(&apc("a=T,f=100,i=1", &bad));
    let mut bad = good.clone();
    bad[1] = b'X';
    case.feed(&apc("a=T,f=100,i=1", &bad));
    case.feed(&apc("a=T,f=100,i=1", &good[..8]));
    case.feed(&apc("a=T,f=100,i=1", &seeded_pixels(7, 1000, 4)));
    let replies = case.replies_text();
    assert_eq!(replies.matches("i=1;E").count(), 9, "{replies:?}");
    let out = case.finish(1..=2, 4);
    assert_eq!(out.stored, 0);
}

// ---------------------------------------------------------------------------------------------------------------
// Counts: thousands of images, a million queries.
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn hostile_twenty_thousand_one_pixel_images() {
    let mut case = Case::new("many_images").for_memory();
    let mut stream = Vec::new();
    for id in 1..=20_000u32 {
        stream.extend_from_slice(&transmit_rgba(1, 1, &format!("i={id},q=2"), &[1, 2, 3, 4]));
        if stream.len() >= 60 * 1024 {
            case.feed_slice(&std::mem::take(&mut stream));
        }
    }
    case.feed_slice(&stream);
    assert_eq!(case.engine.image_memory().relieved, 0, "a program that is not hostile loses nothing");
    let out = case.finish(1..=20_000, 19);
    // 20 000 images of 4 bytes are 80 KB, far inside 16 MiB: all of them are kept, and the count is the only cost.
    assert_eq!(out.stored, 20_000);

    // With a limit that 20 000 images pass, the oldest go and the newest stay.
    let mut case = Case::with_limit("many_images_evicting", 64 * 1024).for_memory();
    let mut stream = Vec::new();
    for id in 1..=20_000u32 {
        stream.extend_from_slice(&transmit_rgba(1, 1, &format!("i={id},q=2"), &[1, 2, 3, 4]));
        if stream.len() >= 60 * 1024 {
            case.feed_slice(&std::mem::take(&mut stream));
        }
    }
    case.feed_slice(&stream);
    let engine = &case.engine;
    assert!(engine.image_generation(1).is_none(), "the oldest image is gone");
    assert!(engine.image_generation(20_000).is_some(), "the newest stays");
    let kept = (1..=20_000u32).filter(|&id| engine.image_generation(id).is_some()).count();
    assert!(kept <= 64 * 1024 / 4, "{kept} images of 4 bytes are inside 64 KiB");
    assert!(kept >= 1000, "eviction takes the oldest first, it does not empty the storage: {kept}");
    let out = case.finish(1..=20_000, 19);
    assert!(out.stored >= 1000);
}

#[test]
fn hostile_a_million_queries_in_one_feed_leave_the_reply_buffer_inside_its_cap() {
    let mut case = Case::new("million_queries");
    let unit = apc("a=q,i=1,s=1,v=1,f=32", &[0, 0, 0, 0]);
    let per_slice = (60 * 1024) / unit.len();
    let slice: Vec<u8> = unit.iter().copied().cycle().take(per_slice * unit.len()).collect();
    let rounds = 1_000_000usize.div_ceil(per_slice);
    let started = Instant::now();
    for _ in 0..rounds {
        // One read of the pty: the engine keeps at most the cap of replies for it, however many queries it holds.
        case.engine.feed(&slice);
        let taken = case.engine.take_replies();
        assert!(taken.len() <= REPLY_CAP, "{} reply bytes from one read", taken.len());
    }
    let elapsed = started.elapsed();
    println!("HOSTILE million_queries: {} queries in {elapsed:?}", rounds * per_slice);
    // The bound that the summary states: 20 seconds on any machine this runs on; the Mac needs about a second in release.
    assert!(elapsed < Duration::from_secs(20), "a million queries took {elapsed:?}");
    let out = case.finish(1..=2, 4);
    assert_eq!(out.stored, 0, "a query stores nothing");
}

// ---------------------------------------------------------------------------------------------------------------
// Counts of records: pictures, frames and placements that cost bookkeeping and almost nothing against the byte limit.
// ---------------------------------------------------------------------------------------------------------------

/// Feed `make(n)` for every `n` in `numbers`, in slices of at most 60 KiB, so the test never holds more than one slice.
fn flood(case: &mut Case, numbers: impl Iterator<Item = u32>, mut make: impl FnMut(u32) -> Vec<u8>) {
    let mut stream = Vec::new();
    for n in numbers {
        stream.extend_from_slice(&make(n));
        if stream.len() >= 60 * 1024 {
            case.feed_slice(&std::mem::take(&mut stream));
        }
    }
    case.feed_slice(&stream);
}

/// One picture of one pixel with the id `id`, stored and not shown (a shown picture adds a placement and takes longer).
fn tiny_picture(id: u32) -> Vec<u8> {
    apc(&format!("a=t,f=32,s=1,v=1,i={id},q=2"), &[1, 2, 3, 4])
}

/// One picture of one pixel with the id `id`, stored and shown at the cursor (which stays where it is).
fn shown_picture(id: u32) -> Vec<u8> {
    apc(&format!("a=T,f=32,s=1,v=1,i={id},q=2,C=1"), &[1, 2, 3, 4])
}

/// One animation frame of one pixel on image `image`.
fn tiny_frame(image: u32) -> Vec<u8> {
    animation_frame(image, 1, 1, "z=40,q=2", &[9, 9, 9, 9])
}

const ALTERNATE_SCREEN: &[u8] = b"\x1b[?1049h";
const MAIN_SCREEN: &[u8] = b"\x1b[?1049l";

fn counts(case: &Case) -> String {
    let m = case.engine.image_memory();
    format!("live={} small={} refused={} relieved={}", m.live, m.small, m.refused, m.relieved)
}

/// The allocator's count for an empty terminal (measured in a debug build; the same on every run).
const PROBE_EMPTY_LIVE: usize = 6_648;

/// A drop of the pictures must bring the live bytes back to within this much of an empty terminal (shown pictures are the exception, see
/// `probe_a_drop_of_shown_pictures`).
const PROBE_FREED_WITHIN: usize = 16 * 1024;

// The probe of the mechanism, measured on the pinned engine (`packaging/engine/pin.txt`), debug build, limit 16 MiB.
// What one record costs the pane's allocator (live bytes, and the part of it that is a small allocation):
//   one stored picture of one pixel      144 bytes (20 000: 2 871 952), 4 of them small (the pixels)
//   one animation frame of one pixel      42 bytes (100 000: 4 194 020), 4 of them small
//   one virtual placement                146 bytes (20 000: 2 923 732), none small
//   one shown picture (picture+placement) 331 bytes (5 000: 1 656 088), 33 of them small
// So the records are almost all in the big arrays of the library (their growth is a request of 64 KiB or more, which
// the cap refuses), not in small allocations. The drop (the limit set to 0 and back) frees pictures, frames and
// placements of both screens: 926 microseconds for 20 000 pictures, about 3 milliseconds for 100 000 pictures or frames.
const PROBE_PICTURES: u32 = 20_000;
const PROBE_PICTURE_LIVE: usize = 2_871_952;
const PROBE_FRAMES: u32 = 100_000;
const PROBE_FRAME_LIVE: usize = 4_194_020;
const PROBE_PLACEMENTS: u32 = 20_000;
const PROBE_PLACEMENT_LIVE: usize = 2_923_732;
/// A drop of 100 000 records may take this long in a debug build (measured: 3.5 ms).
const PROBE_RELIEF_BUDGET: Duration = Duration::from_millis(100);

/// Whether `case`'s live bytes are back at an empty terminal's.
fn assert_freed(case: &Case, what: &str) {
    let live = case.engine.image_memory().live;
    assert!(live <= PROBE_EMPTY_LIVE + PROBE_FREED_WITHIN, "{what}: {live} bytes are still live after the drop");
}

/// The relief, timed.
fn timed_relief(case: &mut Case) -> Duration {
    let started = Instant::now();
    case.engine.relieve_images();
    started.elapsed()
}

#[test]
fn probe_the_limit_call_frees_the_store() {
    // Pictures: 20 000 of one pixel, then the drop, then one more picture.
    let mut case = Case::new("probe_pictures").for_memory();
    assert!(case.engine.image_memory().live <= PROBE_EMPTY_LIVE + 1024, "{}", counts(&case));
    flood(&mut case, 1..=PROBE_PICTURES, tiny_picture);
    let full = counts(&case);
    let live = case.engine.image_memory().live;
    assert!(live.abs_diff(PROBE_PICTURE_LIVE) < PROBE_PICTURE_LIVE / 10, "20 000 pictures hold {live}: {full}");
    assert_eq!(case.engine.image_memory().relieved, 0, "20 000 pictures are no reason to drop anything");
    let took = timed_relief(&mut case);
    println!("PROBE pictures: full[{full}] after[{}] relief={took:?}", counts(&case));
    assert!(took < PROBE_RELIEF_BUDGET, "{took:?}");
    assert_freed(&case, "pictures");
    assert!(case.engine.image_generation(1).is_none() && case.engine.image_generation(PROBE_PICTURES).is_none());
    // The limit is back and the next picture arrives.
    assert_eq!(case.engine.image_limits().expect("limits").storage_bytes, LIMIT);
    case.feed(&tiny_picture(30_000));
    assert!(case.engine.image_generation(30_000).is_some(), "the picture after the drop is stored");
    assert!(!case.engine.images_are_off());
    case.finish(1..=2, 9);

    // The cost of the drop at 100 000 pictures.
    let mut case = Case::new("probe_pictures_100k").for_memory();
    flood(&mut case, 1..=100_000, tiny_picture);
    let took = timed_relief(&mut case);
    println!("PROBE pictures_100k: relief={took:?} after[{}]", counts(&case));
    assert!(took < PROBE_RELIEF_BUDGET, "{took:?}");
    assert_freed(&case, "100 000 pictures");
    case.finish(1..=2, 24);

    // Frames: one picture with 100 000 animation frames; the frames go with the picture.
    let mut case = Case::new("probe_frames").for_memory();
    case.feed(&tiny_picture(1));
    flood(&mut case, 0..PROBE_FRAMES, |_| tiny_frame(1));
    let live = case.engine.image_memory().live;
    assert!(live.abs_diff(PROBE_FRAME_LIVE) < PROBE_FRAME_LIVE / 10, "{live}");
    let took = timed_relief(&mut case);
    println!("PROBE frames_100k: relief={took:?} after[{}]", counts(&case));
    assert!(took < PROBE_RELIEF_BUDGET, "{took:?}");
    assert_freed(&case, "frames");
    assert!(case.engine.image_generation(1).is_none(), "the picture is gone with its frames");
    case.finish(1..=2, 4);

    // Virtual placements: 20 000 of one picture.
    let mut case = Case::new("probe_placements").for_memory();
    case.feed(&tiny_picture(1));
    flood(&mut case, 1..=PROBE_PLACEMENTS, |p| virtual_placement(1, p, 1, 1));
    let live = case.engine.image_memory().live;
    assert!(live.abs_diff(PROBE_PLACEMENT_LIVE) < PROBE_PLACEMENT_LIVE / 10, "{live}");
    let took = timed_relief(&mut case);
    println!("PROBE placements_20k: relief={took:?} after[{}]", counts(&case));
    assert!(took < PROBE_RELIEF_BUDGET, "{took:?}");
    assert_freed(&case, "virtual placements");
    case.finish(1..=2, 4);

    // Both screens: pictures on the main and on the alternate screen; one drop frees both.
    let mut case = Case::new("probe_screens").for_memory();
    flood(&mut case, 1..=5_000, tiny_picture);
    case.feed(ALTERNATE_SCREEN);
    flood(&mut case, 5_001..=10_000, tiny_picture);
    assert!(case.engine.image_generation(7_000).is_some());
    case.engine.relieve_images();
    assert!((1..=10_000u32).all(|id| case.engine.image_generation(id).is_none()), "the alternate screen is empty");
    case.feed(MAIN_SCREEN);
    assert!((1..=10_000u32).all(|id| case.engine.image_generation(id).is_none()), "and so is the main screen");
    println!("PROBE screens: after[{}]", counts(&case));
    assert_freed(&case, "both screens");
    case.finish(1..=2, 4);
}

#[test]
fn probe_a_drop_of_shown_pictures() {
    // A shown picture is a picture and a placement that the terminal ties to a cell. The drop frees the picture and the
    // placement, and the terminal keeps its record of the cell. Measured: 5 000 shown pictures hold 1 656 088 bytes,
    // 210 632 stay after the drop (empty: 6 648).
    let mut case = Case::new("probe_shown").for_memory();
    flood(&mut case, 1..=5_000, shown_picture);
    case.engine.relieve_images();
    let live = case.engine.image_memory().live;
    println!("PROBE shown_5k: after[{}]", counts(&case));
    assert!(live < PROBE_EMPTY_LIVE + 5_000 * 48, "{live}");
    assert!((1..=5_000u32).all(|id| case.engine.image_generation(id).is_none()));
    case.finish(1..=2, 5);
}

#[test]
fn hostile_hundred_thousand_one_pixel_images() {
    // 100 000 pictures cost 11.5 MiB of the pane's 96 MiB cap (limit 16 MiB): the byte limit does not see them and the
    // cap does, so all of them are stored, nothing is refused and nothing is dropped.
    let mut case = Case::new("hundred_thousand_images").for_memory();
    flood(&mut case, 1..=100_000, tiny_picture);
    let memory = case.engine.image_memory();
    assert_eq!((memory.refused, memory.relieved), (0, 0), "{memory:?}");
    let out = case.finish(1..=100_000, 32);
    assert_eq!(out.stored, 100_000);
}

#[test]
fn hostile_a_million_one_pixel_images_fill_the_cap_and_the_pane_drops_them() {
    let mut case = Case::new("million_images");
    let started = Instant::now();
    flood(&mut case, 1..=1_000_000, tiny_picture);
    let took = started.elapsed();
    let memory = case.engine.image_memory();
    println!("HOSTILE million_images: {took:?} {memory:?}");
    // 1.7 seconds in a debug build; the million would cost about 140 MiB of the 96 MiB cap.
    assert!(took < Duration::from_secs(60), "{took:?}");
    assert!(memory.refused >= 1, "the cap said no when the arrays wanted to grow past it: {memory:?}");
    assert!(memory.relieved >= 1, "and the pane dropped its pictures: {memory:?}");
    assert!(memory.peak <= memory.cap, "{memory:?}");
    assert_eq!(memory.relief_failed, 0);
    // The pane is usable: a picture of its own arrives and is listed.
    case.feed(b"\x1b[H");
    case.feed(&transmit_rgba(2, 2, "i=4000000000,c=2,r=1,q=2", &[7; 16]));
    assert!(case.engine.image_generation(4_000_000_000).is_some(), "a picture arrives after the flood");
    let update = case.engine.update().expect("update");
    let listed = update.images.unwrap_or_default();
    assert!(listed.iter().any(|p| p.image_id == 4_000_000_000), "and is on the page's list: {listed:?}");
    let out = case.finish([4_000_000_000u32].into_iter(), 120);
    assert_eq!(out.stored, 1);
}

#[test]
fn hostile_millions_of_animation_frames_fill_the_cap_and_the_pane_drops_them() {
    let mut case = Case::new("million_frames");
    for image in [1u32, 2] {
        case.feed(&tiny_picture(image));
        flood(&mut case, 0..5_000, |_| tiny_frame(image));
    }
    let memory = case.engine.image_memory();
    assert_eq!((memory.refused, memory.relieved), (0, 0), "10 000 frames are an ordinary animation: {memory:?}");
    assert!(case.engine.image_generation(1).is_some() && case.engine.image_generation(2).is_some());
    // Three million frames of 42 bytes are 126 MB of the 96 MiB cap.
    let started = Instant::now();
    flood(&mut case, 0..3_000_000, |_| tiny_frame(1));
    let took = started.elapsed();
    let memory = case.engine.image_memory();
    println!("HOSTILE million_frames: {took:?} {memory:?}");
    assert!(took < Duration::from_secs(60), "{took:?}");
    assert!(memory.relieved >= 1, "{memory:?}");
    assert!(memory.peak <= memory.cap, "{memory:?}");
    case.finish(1..=2, 182);
}

#[test]
fn hostile_virtual_placements_are_bounded_and_the_pane_answers() {
    // 20 000 virtual placements of one picture and 20 000 over 1 000 pictures (about 6 seconds in a debug build, which is
    // why the count is not higher here; 200 000 are the ignored test below). The bound is the cap and the time.
    let mut case = Case::new("virtual_placements").for_memory();
    case.feed(&tiny_picture(1));
    let started = Instant::now();
    flood(&mut case, 1..=20_000, |p| virtual_placement(1, p, 1, 1));
    let one_picture = started.elapsed();
    for id in 2..=1_001 {
        case.feed(&tiny_picture(id));
    }
    let started = Instant::now();
    flood(&mut case, 0..20_000, |n| virtual_placement(2 + n % 1_000, 1 + n / 1_000, 1, 1));
    let many_pictures = started.elapsed();
    println!("HOSTILE virtual_placements: one picture {one_picture:?}, many pictures {many_pictures:?} {}", counts(&case));
    assert!(one_picture < Duration::from_secs(60) && many_pictures < Duration::from_secs(60));
    let out = case.finish(1..=1_001, 17);
    assert_eq!(out.stored, 1_001, "placements cost the pictures nothing");
}

/// 200 000 virtual placements of one picture. About two and a half minutes in a debug build:
/// `cargo test -p holzwave-core --test kitty_hostile -- --ignored two_hundred_thousand`.
#[test]
#[ignore = "takes about two and a half minutes"]
fn hostile_two_hundred_thousand_virtual_placements() {
    let mut case = Case::new("two_hundred_thousand_placements").for_memory();
    case.feed(&tiny_picture(1));
    flood(&mut case, 1..=200_000, |p| virtual_placement(1, p, 1, 1));
    println!("HOSTILE two_hundred_thousand_placements: {}", counts(&case));
    case.finish(1..=1, 130);
}

#[test]
fn hostile_ten_thousand_shown_pictures_stay_under_the_cap() {
    // 10 000 shown pictures, about one second in a debug build; the bound is the cap.
    let mut case = Case::new("shown_pictures").for_memory();
    let started = Instant::now();
    flood(&mut case, 1..=10_000, shown_picture);
    println!("HOSTILE shown_pictures: {:?} {}", started.elapsed(), counts(&case));
    assert!(started.elapsed() < Duration::from_secs(60));
    let out = case.finish(1..=10_000, 12);
    assert_eq!(out.stored, 10_000);
}

/// Shown pictures in slices until the pane drops its pictures, at most `most` of them. Returns how many were sent and the
/// longest time that one slice took.
fn flood_until_relief(case: &mut Case, most: u32) -> (u32, Duration) {
    let before = case.engine.image_memory().relieved;
    let (mut sent, mut longest) = (0, Duration::ZERO);
    while sent < most && case.engine.image_memory().relieved == before {
        let started = Instant::now();
        flood(case, sent + 1..=sent + 500, shown_picture);
        longest = longest.max(started.elapsed());
        sent += 500;
    }
    (sent, longest)
}

#[test]
fn hostile_a_flood_of_shown_pictures_is_dropped_when_it_keeps_the_engine_busy() {
    // The cost of one more shown picture grows with those that are there, long before any memory bound is near. The time
    // budget drops them, and the pane goes on.
    let mut case = Case::new("shown_flood");
    let started = Instant::now();
    let (sent, longest) = flood_until_relief(&mut case, 60_000);
    let memory = case.engine.image_memory();
    println!("HOSTILE shown_flood: dropped after {sent} in {:?}, longest slice {longest:?}, {memory:?}", started.elapsed());
    assert!(memory.relieved >= 1, "the pane dropped its pictures after {sent}: {memory:?}");
    assert_eq!((memory.refused, memory.relief_failed), (0, 0), "no memory bound was reached: {memory:?}");
    assert!(!case.engine.images_are_off());
    // The pane answers a query, and the next picture is stored and listed.
    let _ = case.replies_text();
    case.feed(b"\x1b[5n");
    assert!(case.replies_text().contains("[0n"), "the pane answers");
    case.feed(&shown_picture(4_000_000));
    assert!(case.engine.image_generation(4_000_000).is_some(), "a picture arrives after the drop");
    let listed = case.engine.update().expect("update").images.expect("the list changed");
    assert!(listed.iter().any(|p| p.image_id == 4_000_000), "and is on the page's list");
    let out = case.finish([4_000_000u32].into_iter(), 32);
    assert_eq!(out.stored, 1);
}

/// The sizes of one call of `feed` that the tests of the time budget use: the most a reader hands over at once, what one
/// read of a pty gives on macOS (never more than 1 024 bytes, however much is waiting), and a program that writes less.
const CALL_SIZES: [usize; 3] = [64 * 1024, 1024, 100];

#[test]
fn hostile_a_flood_of_shown_pictures_is_dropped_whatever_the_size_of_a_read() {
    // No single call is slow when a read is small. The time has to add up over them, or the pane is busy for tens of
    // seconds before the first drop.
    for size in CALL_SIZES {
        let mut case = Case::new("shown_flood_in_small_reads");
        let started = Instant::now();
        let mut stream = Vec::new();
        let mut sent = 0;
        while sent < 60_000 && case.engine.image_memory().relieved == 0 && started.elapsed() < Duration::from_secs(5) {
            stream.clear();
            for _ in 0..500 {
                sent += 1;
                stream.extend_from_slice(&shown_picture(sent));
            }
            stream.chunks(size).for_each(|call| case.feed_slice(call));
        }
        let memory = case.engine.image_memory();
        println!("HOSTILE shown_flood in calls of {size}: {sent} sent in {:?}, {memory:?}", started.elapsed());
        assert!(memory.relieved >= 1, "calls of {size}: no drop after {sent} in {:?}", started.elapsed());
        assert_eq!((memory.refused, memory.relief_failed), (0, 0), "no memory bound was reached: {memory:?}");
        case.finish([sent].into_iter(), 32);
    }
}

#[test]
fn hostile_a_flood_of_shown_pictures_with_text_between_is_dropped_too() {
    // 1 000 letters after every 60 KiB of pictures: the quick slices of the text take only their own time off the sum of
    // the slow ones, so they do not hide the flood.
    for size in CALL_SIZES {
        let mut case = Case::new("mixed_flood");
        let started = Instant::now();
        let letters = [b'a'; 1_000];
        let mut stream = Vec::new();
        let mut sent = 0;
        while sent < 30_000 && case.engine.image_memory().relieved == 0 && started.elapsed() < Duration::from_secs(5) {
            sent += 1;
            stream.extend_from_slice(&shown_picture(sent));
            if stream.len() >= 60 * 1024 {
                std::mem::take(&mut stream).chunks(size).for_each(|call| case.feed_slice(call));
                letters.chunks(size).for_each(|call| case.feed_slice(call));
            }
        }
        let memory = case.engine.image_memory();
        println!("HOSTILE mixed_flood in calls of {size}: {sent} sent in {:?}, {memory:?}", started.elapsed());
        assert!(memory.relieved >= 1, "calls of {size}: no drop after {sent} in {:?}", started.elapsed());
        assert_eq!((memory.refused, memory.relief_failed), (0, 0), "no memory bound was reached: {memory:?}");
        case.finish([sent].into_iter(), 32);
    }
}

#[test]
fn occasional_pictures_between_ordinary_output_are_kept() {
    // Twenty pictures of 80 KB each, shown, with 256 KiB of text after each: the time budget is asked (the pictures are
    // over its size) and never used up. The text rewrites one line, as a progress bar does, so that no picture leaves the
    // scrollback.
    let pixels = seeded_pixels(4, 200 * 100, 4);
    let line = b"an ordinary line of output, as a progress bar rewrites it, up to the margin\r";
    let text = line.repeat(256 * 1024 / line.len());
    for size in CALL_SIZES {
        let mut case = Case::new("occasional_pictures");
        for id in 1..=20 {
            for part in [&transmit_rgba(200, 100, &format!("i={id},q=2"), &pixels), &place(id, "c=2,r=1,q=2"), &text] {
                part.chunks(size).for_each(|call| case.feed_slice(call));
            }
        }
        let memory = case.engine.image_memory();
        assert_eq!((memory.relieved, memory.refused), (0, 0), "calls of {size}: {memory:?}");
        let out = case.finish(1..=20, 32);
        assert_eq!(out.stored, 20, "calls of {size}: every picture is still stored");
    }
}

#[test]
fn hostile_floods_on_the_alternate_screen_and_across_screens_stay_under_the_cap() {
    // On the alternate screen alone.
    let mut case = Case::new("alternate_flood");
    case.feed(ALTERNATE_SCREEN);
    flood(&mut case, 1..=1_000_000, tiny_picture);
    let memory = case.engine.image_memory();
    println!("HOSTILE alternate_flood: {memory:?}");
    assert!(memory.relieved >= 1 && memory.peak <= memory.cap, "{memory:?}");
    case.feed(MAIN_SCREEN);
    case.finish(1..=2, 122);

    // Alternating: 100 000 pictures on each screen, five rounds, and then half a million frames.
    let mut case = Case::new("alternating_flood");
    let mut next = 1u32;
    for round in 0..5 {
        case.feed(if round % 2 == 0 { ALTERNATE_SCREEN } else { MAIN_SCREEN });
        flood(&mut case, next..next + 100_000, tiny_picture);
        next += 100_000;
        flood(&mut case, 0..100_000, |_| tiny_frame(next - 1));
    }
    let memory = case.engine.image_memory();
    println!("HOSTILE alternating_flood: {memory:?}");
    assert!(memory.peak <= memory.cap, "{memory:?}");
    case.finish(1..=2, 24);
}

#[test]
fn a_flood_during_an_open_transmission_leaves_the_parser_in_working_order() {
    let mut case = Case::new("flood_in_transmission");
    // Most of a picture of 1 000 by 1 000 pixels (4 MB): the first chunk and 600 more of 3 072 bytes, none of them the last.
    let raw = seeded_pixels(8, 768, 4);
    let piece = base64(&raw);
    case.feed_slice(&chunk_first("a=T,f=32,s=1000,v=1000,i=7,c=4,r=2,q=2", &piece, true));
    for _ in 0..600 {
        case.feed_slice(&chunk_next(&piece, true));
    }
    // The flood arrives while the transmission is open: a new command ends the old one, and the flood fills the cap.
    flood(&mut case, 1..=1_000_000, tiny_picture);
    let memory = case.engine.image_memory();
    println!("HOSTILE flood_in_transmission: {memory:?}");
    assert!(memory.relieved >= 1 && memory.peak <= memory.cap, "{memory:?}");
    // The program finishes its picture anyway: chunks without a start are errors, and the parser is not stuck.
    let remaining = 1_000 * 1_000 * 4 - 601 * 3072;
    let mut sent = 0;
    while sent < remaining {
        let n = (remaining - sent).min(3072);
        let more = sent + n < remaining;
        case.feed_slice(&chunk_next(&base64(&raw[..n]), more));
        sent += n;
    }
    case.feed(b"plain text after the picture\r\n");
    case.feed(&tiny_picture(9));
    assert!(case.engine.image_generation(9).is_some(), "a picture arrives after the transmission has ended");
    let out = case.finish([7u32, 9].into_iter(), 123);
    assert!(out.stored >= 1);
}

#[test]
fn a_pane_that_dropped_its_pictures_works_again() {
    let mut case = Case::new("works_after_the_drop");
    flood(&mut case, 1..=1_000_000, tiny_picture);
    assert!(case.engine.image_memory().relieved >= 1);
    // Text, a stored and shown picture, and the page's list.
    case.feed(b"\x1b[2J\x1b[Hhello\r\n");
    case.feed(&transmit_rgba(2, 2, "i=77,c=2,r=1,q=2", &[3; 16]));
    let update = case.engine.update().expect("update");
    let listed = update.images.expect("the list changed");
    assert_eq!(listed.iter().filter(|p| p.image_id == 77).count(), 1, "{listed:?}");
    assert!(case.engine.screen().expect("screen").to_text().contains("hello"));
    // The generation of the listed picture is the one the engine reports, so the page can fetch its pixels.
    let placement = listed.iter().find(|p| p.image_id == 77).expect("listed");
    assert_eq!(Some(placement.generation), case.engine.image_generation(77));
    case.finish([77u32].into_iter(), 119);
}

#[test]
fn a_pane_that_is_not_hostile_keeps_everything() {
    // At the default limit: 2 000 pictures of 64 by 64 pixels (16 KiB each, 32 MiB), 300 placements of one of them, and
    // on the alternate screen one picture of the size of the limit. Nothing is dropped and nothing refused.
    let mut case = Case::with_limit("benign", 64 * MIB);
    let pixels = seeded_pixels(3, 64 * 64, 4);
    flood(&mut case, 1..=2_000, |id| transmit_rgba(64, 64, &format!("i={id},q=2"), &pixels));
    flood(&mut case, 1..=300, |p| place(1, &format!("p={p},c=2,r=1,q=2")));
    case.feed(ALTERNATE_SCREEN);
    feed_chunked(&mut case, "a=T,f=32,s=4096,v=4096,i=1,c=10,r=5,q=2", 4096 * 4096 * 4);
    assert!(case.engine.image_generation(1).is_some(), "the picture of the size of the limit is stored");
    case.feed(MAIN_SCREEN);
    let memory = case.engine.image_memory();
    assert_eq!(memory.relieved, 0, "{memory:?}");
    assert_eq!(memory.refused, 0, "{memory:?}");
    let out = case.finish(1..=2_000, 404);
    assert_eq!(out.stored, 2_000, "every picture of the main screen is stored");
}

// ---------------------------------------------------------------------------------------------------------------
// The medium and the size of one sequence.
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn hostile_files_named_by_a_program_are_not_read() {
    let mut case = Case::new("media_paths");
    for (path, id) in [("/etc/passwd", 1), ("/etc/hosts", 2), ("../../../../etc/passwd", 3), ("/dev/zero", 4), ("/dev/random", 5)] {
        for medium in ["f", "t", "s"] {
            case.feed(&apc(&format!("a=T,t={medium},f=32,s=2,v=2,i={id}"), path.as_bytes()));
        }
    }
    let replies = case.replies_text();
    assert_eq!(errors(&replies), 15, "every attempt is answered with an error: {replies:?}");
    let out = case.finish(1..=5, 4);
    assert_eq!(out.stored, 0);
}

#[test]
fn hostile_an_escape_sequence_one_byte_over_the_cap_is_dropped() {
    let mut case = Case::new("apc_over_cap");
    // One command whose base64 text is KITTY_APC_MAX_BYTES + 1 characters long, streamed in pieces of 64 KiB.
    let block = base64(&seeded_pixels(6, 12 * 1024, 4)); // 65 536 characters
    let mut head = vec![ESC, b'_', b'G'];
    head.extend_from_slice(b"a=T,f=32,s=1000,v=1000,i=1;");
    case.feed_slice(&head);
    let mut sent = 0;
    while sent + block.len() <= KITTY_APC_MAX_BYTES {
        case.feed_slice(&block);
        sent += block.len();
    }
    case.feed_slice(&block[..KITTY_APC_MAX_BYTES + 1 - sent]);
    case.feed_slice(&[ESC, b'\\']);
    let out = case.finish(1..=2, 34);
    assert_eq!(out.stored, 0, "the command was dropped and nothing was stored");
}

// ---------------------------------------------------------------------------------------------------------------
// The mitigation: the terminal's allocator.
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn the_allocator_refuses_a_flood_past_its_bound_and_the_terminal_survives() {
    // By itself the library abandons a transmission whose data would pass the image limit, so one open transmission
    // stays under the cap. The cap bounds the total: with 48 MiB stored on each of the two screens, 96 of its
    // 2 x 64 + 64 = 192 MiB are taken, and a flood of legal chunks runs into it below the library's limit of 64 MiB.
    let limit = 64 * MIB;
    let mut case = Case::with_limit("allocator_flood", limit);
    for screen in [&b""[..], b"\x1b[?1049h"] {
        case.feed(screen);
        feed_chunked(&mut case, "a=T,f=32,s=4096,v=3072,i=1,c=10,r=5", 4096 * 3072 * 4);
        assert!(case.engine.image_generation(1).is_some(), "an image is stored on each screen");
    }
    let held = case.engine.image_memory();
    assert_eq!(held.refused, 0, "the stored images are inside the cap: {held:?}");
    let _ = case.replies_text();

    let mut flood = FloodSource::new("a=T,f=32,s=5000,v=5000,i=3");
    let mut refused_after = None;
    while flood.sent_payload() < 150_000_000 {
        case.feed_slice(&flood.next_slice());
        if refused_after.is_none() && case.engine.image_memory().refused > 0 {
            refused_after = Some(flood.sent_payload());
        }
    }
    let memory = case.engine.image_memory();
    assert_eq!(memory.cap, image_memory_cap(limit));
    assert!(memory.refused >= 1, "the allocator said no at least once: {memory:?}");
    assert!(
        refused_after.is_some_and(|sent| sent < limit),
        "the cap said no before the library's limit: {refused_after:?}"
    );
    assert!(memory.peak <= memory.cap, "{memory:?}");
    let replies = case.replies_text();
    assert!(replies.contains("i=3;ENOMEM"), "the program is told: {:?}", &replies[..replies.len().min(200)]);
    // The terminal survived: after a closing chunk a small valid image is accepted, and what the flood held is free.
    case.feed(&apc("m=0", &[]));
    let _ = case.replies_text();
    case.feed(&transmit_rgba(1, 1, "i=2,c=1,r=1", &[1, 2, 3, 4]));
    assert!(case.engine.image_generation(2).is_some(), "a small image is accepted after the refusal");
    let live = case.engine.image_memory().live;
    assert!(live < held.live + 8 * MIB as usize, "the flood's buffer was freed, {live} bytes are live");
    // The cap said no, so the pane dropped its stored pictures (image 1 of both screens went with them) and went on: the
    // small picture that came after the flood is the only one stored.
    assert!(memory.relieved >= 1, "{memory:?}");
    // The resident bound is 426 MiB: measured twice at 341 MiB, plus 25 percent. Without the drop of the pictures the
    // same case measured 260 MiB (counted peak 184 MiB either way): after the drop the flood fills the cap a second time
    // from freed blocks that do not fit its growing buffer, and the process maps more.
    let out = case.finish(1..=4, 426);
    assert_eq!(out.stored, 1);
}

#[test]
fn an_image_just_under_the_limit_still_arrives_in_chunks_while_the_allocator_is_on() {
    let mut case = Case::new("allocator_legit");
    // 1983 by 1983 RGBA is 15.0 MiB, just under the 16 MiB limit; the library grows its buffer by half each time and holds
    // the old and the new one at once, which the cap leaves room for.
    let block = feed_chunked(&mut case, "a=T,f=32,s=1983,v=1983,i=1,c=10,r=5", 1983 * 1983 * 4);
    let replies = case.replies_text();
    assert!(replies.contains("i=1;OK"), "the image arrived: {:?}", &replies[replies.len().saturating_sub(80)..]);
    assert_eq!(case.engine.image_memory().refused, 0, "the allocator refused nothing");
    let generation = case.engine.image_generation(1).expect("stored");
    let chunk = case.engine.image_chunk(1, generation, 0, 16).expect("pixels");
    assert_eq!(chunk.total, 1983 * 1983 * 4);
    assert_eq!(chunk.bytes, block[..16]);
    let out = case.finish(1..=2, 78);
    assert_eq!(out.stored, 1);
}

#[test]
fn a_64_mib_image_arrives_in_4096_character_chunks_with_the_default_limit() {
    // The limit that the setting defaults to: an image of exactly 64 MiB (4096 by 4096 RGBA) arrives whole, one
    // 4096-character chunk at a time, and the allocator refuses nothing.
    let mut case = Case::with_limit("allocator_legit_default", 64 * MIB);
    let block = feed_chunked(&mut case, "a=T,f=32,s=4096,v=4096,i=1,c=10,r=5", 4096 * 4096 * 4);
    let replies = case.replies_text();
    assert!(replies.contains("i=1;OK"), "the image arrived: {:?}", &replies[replies.len().saturating_sub(80)..]);
    let memory = case.engine.image_memory();
    assert_eq!(memory.refused, 0, "{memory:?}");
    assert!(memory.peak <= memory.cap && memory.peak > 64 * MIB as usize, "{memory:?}");
    let generation = case.engine.image_generation(1).expect("stored");
    assert_eq!(case.engine.image_chunk(1, generation, 0, 16).expect("pixels").bytes, block[..16]);
    let out = case.finish(1..=2, 362);
    assert_eq!(out.stored, 1);
}
