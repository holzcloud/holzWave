#![cfg(feature = "ghostty")]
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The bound on the picture memory of the whole process: many panes at once, fairness, and counters that come back.
//!
//! The process counter and the largest image limit are shared by every engine of this test program, so the tests run one
//! at a time behind [`serial`] and compare with what they read under that lock. No engine here has a limit above 16 MiB,
//! so the process cap is [`CAP`] in every test (ordinary use at the default limit and a raised setting are in
//! `kitty_process_cap_sizes.rs`, a program of its own, because the largest limit never goes down).
//!
//! Every engine is made inside the thread that uses it, as a pane's actor does: an engine is not `Send`.

mod kitty_support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, MutexGuard};

use holzwave_core::images::{ImageMemory, ProcessImageMemory, process_image_memory, reset_process_image_peak};
use holzwave_core::{GhosttyEngine, TerminalEngine};
use kitty_support::*;

const MIB: usize = 1024 * 1024;

/// The largest image limit of any engine in this program.
const LIMIT: u64 = 16 * MIB as u64;

/// The process cap that follows it, written out so that a change of the constants in the product fails here:
/// five times 16 MiB plus 64 MiB.
const CAP: usize = 144 * MIB;

/// How far the peak of a flood may pass the cap. A request of 64 KiB or more is refused at the cap; smaller ones are
/// always granted, so panes pass it by what they add before their next check, and a pane under its share may go on
/// adding small pictures. Measured in a debug build on an Apple Silicon Mac: the flood of large pictures of 8 panes
/// stayed under the cap, the flood of small and large pictures of 256 panes passed it by at most 3.3 MiB.
const ALLOWANCE: usize = 16 * MIB;

/// The most the panes can keep whatever they are sent and in whatever order: the cap, the bound of one more pane of the
/// largest limit (twice 16 MiB plus 64 MiB) and the allowance. Only floods of small pictures can get between the cap and
/// this.
const HARD_BOUND: usize = CAP + 96 * MIB + ALLOWANCE;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// The lock of this program, with the process cap at [`CAP`] (one engine of the largest limit has been made) and no
/// engine left alive.
fn serial() -> MutexGuard<'static, ()> {
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    drop(engine(LIMIT));
    let start = process_image_memory();
    assert_eq!((start.live, start.engines, start.cap), (0, 0, CAP), "the test before left something behind");
    reset_process_image_peak();
    guard
}

fn engine(limit: u64) -> GhosttyEngine {
    let mut engine = GhosttyEngine::with_image_limit(80, 24, 1000, limit).expect("engine");
    engine.resize(80, 24, (8, 16)).expect("resize");
    engine
}

/// One picture of `width` by `height` pixels as a stored (not shown) transmission in chunks.
fn picture(id: u32, width: u32, height: u32) -> Vec<u8> {
    let rgba = vec![id as u8; width as usize * height as usize * 4];
    chunked(&format!("a=t,f=32,s={width},v={height},i={id}"), &rgba, CHUNK_CHARS).concat()
}

/// Feed as a pty delivers, in slices of 64 KiB; returns how many error replies came back.
fn feed(engine: &mut GhosttyEngine, bytes: &[u8]) -> usize {
    let mut errors = 0;
    for slice in bytes.chunks(64 * 1024) {
        engine.feed(slice);
        errors += engine.take_replies().windows(2).filter(|w| w == b";E").count();
    }
    errors
}

fn echoes(engine: &mut GhosttyEngine, marker: &str) -> bool {
    engine.feed(format!("\x1b\\\r\n{marker}\r\n").as_bytes());
    engine.update().is_ok() && engine.screen().is_ok_and(|screen| screen.to_text().contains(marker))
}

/// What one pane of a flood reports while every pane is still alive.
struct Pane {
    memory: ImageMemory,
    echoed: bool,
    errors: usize,
}

/// `panes` threads, each with its own engine of `limit`, all alive at once, all feeding `stream` on the main screen and
/// then on the alternate screen. Returns what each pane saw and the process counts while all of them still held what
/// they hold.
fn flood(panes: usize, limit: u64, stream: Arc<Vec<u8>>) -> (Vec<Pane>, ProcessImageMemory) {
    let start = Arc::new(Barrier::new(panes));
    let fed = Arc::new(Barrier::new(panes + 1));
    let read = Arc::new(Barrier::new(panes + 1));
    let threads: Vec<_> = (0..panes)
        .map(|n| {
            let (start, fed, read, stream) = (start.clone(), fed.clone(), read.clone(), stream.clone());
            std::thread::spawn(move || {
                let mut engine = engine(limit);
                start.wait();
                let mut errors = feed(&mut engine, &stream);
                engine.feed(b"\x1b[?1049h");
                errors += feed(&mut engine, &stream);
                let echoed = echoes(&mut engine, &format!("alive-{n}"));
                let pane = Pane { memory: engine.image_memory(), echoed, errors };
                fed.wait();
                read.wait();
                pane
            })
        })
        .collect();
    fed.wait();
    let process = process_image_memory();
    read.wait();
    let panes = threads.into_iter().map(|t| t.join().expect("no pane panics")).collect();
    (panes, process)
}

/// The checks every flood ends with.
fn check_flood(name: &str, panes: &[Pane], process: ProcessImageMemory, refused_before: usize, seconds: f32, bound: usize) {
    let relieved: usize = panes.iter().map(|p| p.memory.relieved).sum();
    let refused_panes: usize = panes.iter().map(|p| p.memory.refused).sum();
    let errors: usize = panes.iter().map(|p| p.errors).sum();
    println!(
        "FLOOD {name}: panes={} peak={} (cap {}, over by {}) live_at_end={} refused_process={} refused_panes={refused_panes} \
         relieved={relieved} error_replies={errors} seconds={seconds:.1}",
        panes.len(),
        process.peak,
        process.cap,
        process.peak.saturating_sub(process.cap),
        process.live,
        process.refused - refused_before,
    );
    assert!(process.peak <= bound, "{name}: the process held {} bytes, the bound is {bound}, the cap {CAP}", process.peak);
    assert!(panes.iter().all(|p| p.echoed), "{name}: a pane stopped echoing");
    assert!(panes.iter().all(|p| p.memory.relief_failed == 0), "{name}: a drop of pictures failed");
    let after = process_image_memory();
    assert_eq!((after.live, after.engines), (0, 0), "{name}: the counts did not come back");
}

fn run_flood(name: &str, panes: usize, limit: u64, stream: Vec<u8>, bound: usize) -> (Vec<Pane>, usize) {
    let before = process_image_memory();
    let started = std::time::Instant::now();
    let (seen, process) = flood(panes, limit, Arc::new(stream));
    check_flood(name, &seen, process, before.refused, started.elapsed().as_secs_f32(), bound);
    (seen, process.refused - before.refused)
}

#[test]
fn measure_the_empty_engine() {
    let _serial = serial();
    // Measured: a fresh engine holds 6 648 bytes through the counted allocator, 64 engines 425 472, 256 engines
    // 1 701 888, and a line of echoed text adds nothing. That is far under 64 KiB, so no baseline is taken off what an
    // engine adds to the process count: 256 empty panes use 1.7 MiB of the cap.
    for n in [1usize, 64, 256] {
        let mut engines: Vec<_> = (0..n).map(|_| engine(LIMIT)).collect();
        let fresh = process_image_memory().live;
        for e in &mut engines {
            e.feed(b"a line of text\r\n");
        }
        let echoed = process_image_memory().live;
        println!("{n} engines: fresh {fresh}, after a line {echoed}");
        assert_eq!(fresh, engines.iter().map(|e| e.image_memory().live).sum::<usize>());
        assert!(echoed <= n * 64 * 1024, "an empty engine holds more than 64 KiB");
    }
}

/// Eight panes, 40 pictures of 3 MiB each on each of the two screens (120 MiB per screen).
#[test]
fn eight_panes_that_flood_at_once_stay_inside_one_cap() {
    let _serial = serial();
    let stream: Vec<u8> = (1..=40).flat_map(|id| picture(id, 1024, 768)).collect();
    let (panes, refused) = run_flood("8 panes of 3 MiB pictures", 8, LIMIT, stream, CAP + ALLOWANCE);
    assert!(refused > 0, "eight panes of 16 MiB on two screens do not fit 144 MiB");
    assert!(panes.iter().map(|p| p.errors).sum::<usize>() > 0, "the program is told that a picture was refused");
}

/// Small and large pictures together: 4 MiB per screen and pane is enough to fill the cap from 32 panes up.
fn mixed_stream() -> Vec<u8> {
    let mut stream = Vec::new();
    for round in 0..4u32 {
        stream.extend(picture(1 + round, 512, 512));
        for small in 0..8 {
            stream.extend(picture(100 + round * 8 + small, 128, 64));
        }
    }
    stream
}

#[test]
fn thirty_two_panes_stay_inside_one_cap() {
    let _serial = serial();
    let (_, refused) = run_flood("32 panes, small and big", 32, 4 * MIB as u64, mixed_stream(), CAP + ALLOWANCE);
    assert!(refused > 0);
}

#[test]
fn two_hundred_and_fifty_six_panes_stay_inside_one_cap() {
    let _serial = serial();
    let (panes, refused) = run_flood("256 panes, small and big", 256, 4 * MIB as u64, mixed_stream(), CAP + ALLOWANCE);
    assert!(refused > 0);
    assert!(panes.iter().any(|p| p.memory.relieved > 0), "a pane over its share gave up its pictures");
}

/// Pictures of 32 KiB, 700 of them: 22 MiB per screen of a 16 MiB limit, so every screen is full. They are small
/// allocations, which are never refused: the panes themselves have to give them up.
fn small_stream() -> Vec<u8> {
    (1..=700).flat_map(|id| picture(id, 128, 64)).collect()
}

#[test]
fn a_flood_of_small_pictures_is_given_up_by_the_panes_over_their_share() {
    let _serial = serial();
    let (panes, _) = run_flood("8 panes of small pictures", 8, LIMIT, small_stream(), HARD_BOUND);
    assert!(panes.iter().any(|p| p.memory.relieved > 0), "nothing was given up");
}

/// Panes filled one after the other, each left idle afterwards: the pane that pushes the process past its cap gives up
/// what it holds over its share.
#[test]
fn the_pane_that_passes_the_cap_with_small_pictures_gives_them_up() {
    let _serial = serial();
    let stream = small_stream();
    let mut panes: Vec<_> = (0..7).map(|_| engine(LIMIT)).collect();
    for pane in &mut panes[..5] {
        feed(pane, &stream);
        pane.feed(b"\x1b[?1049h");
        feed(pane, &stream);
    }
    let (fifth, process) = (panes[4].image_memory(), process_image_memory());
    assert!(fifth.relieved > 0, "the pane that passed the cap kept everything: {process:?}");
    assert_eq!(fifth.refused, 0);
    assert!(panes[..4].iter().all(|p| p.image_memory().relieved == 0), "an idle pane was touched");
    assert!(process.live <= CAP + CAP / 7 + MIB, "{process:?}");
}

/// 200 pictures of 100 by 100 pixels, 40 000 bytes each: 8 MiB per screen. The buffer a picture arrives in grows by half
/// and stays under 64 KiB, and the records of 200 pictures do too, so no request of this stream is ever refused.
fn never_refused_stream() -> Vec<u8> {
    (1..=200).flat_map(|id| picture(id, 100, 100)).collect()
}

/// The share shrinks with every new pane, so the panes filled earlier keep more than a later one may: the fair share
/// alone would let the total creep up with every pane. Past the cap and the bound of one more pane, every pane that
/// gets output gives up its pictures, the quiet one too; below that a pane under its share keeps them.
#[test]
fn panes_filled_one_after_another_cannot_creep_past_the_cap() {
    let _serial = serial();
    let stream = never_refused_stream();
    let mut quiet = engine(LIMIT);
    for id in 1..=3 {
        feed(&mut quiet, &picture(id, 128, 128));
    }
    let mut panes = Vec::new();
    let refused = process_image_memory().refused;
    for n in 1..=64 {
        let mut pane = engine(LIMIT);
        feed(&mut pane, &stream);
        pane.feed(b"\x1b[?1049h");
        feed(&mut pane, &stream);
        panes.push(pane);
        let live = process_image_memory().live;
        assert!(live <= HARD_BOUND, "after pane {n} the process holds {live} bytes");
        if n == 16 {
            // Past the cap, short of the hard level: the quiet pane prints and keeps its pictures.
            assert!(live > CAP && live < CAP + 96 * MIB, "after pane {n}: {live}");
            assert!(echoes(&mut quiet, "quiet"));
            assert!((1..=3).all(|id| quiet.image_generation(id).is_some()), "the quiet pane lost a picture");
        }
    }
    let process = process_image_memory();
    println!("CREEP: 64 panes, process live {}, peak {}, hard bound {HARD_BOUND}", process.live, process.peak);
    assert_eq!(process.refused, refused, "the stream was to be one that is never refused");
}

const HOG_SCREEN: [u32; 3] = [1, 2, 3];

/// Three pictures of 4 MiB on each screen: 24 MiB, well inside a pane's own bound of 96 MiB.
fn fill_both_screens(engine: &mut GhosttyEngine) -> usize {
    let stream: Vec<u8> = HOG_SCREEN.iter().flat_map(|&id| picture(id, 1024, 1024)).collect();
    let mut errors = feed(engine, &stream);
    engine.feed(b"\x1b[?1049h");
    errors += feed(engine, &stream);
    engine.feed(b"\x1b[?1049l");
    errors
}

#[test]
fn a_pane_over_its_share_is_relieved_and_the_quiet_pane_beside_it_keeps_everything() {
    let _serial = serial();
    let mut quiet = engine(LIMIT);
    for id in 1..=3 {
        feed(&mut quiet, &picture(id, 128, 128));
    }
    let mut hog = engine(LIMIT);
    assert_eq!(fill_both_screens(&mut hog), 0);
    // Seven engines in all, so a share is a little over 20 MiB: the hog holds 24, the quiet pane under 1.
    let mut others: Vec<_> = (0..5).map(|_| engine(LIMIT)).collect();
    let refused_before = process_image_memory().refused;
    for other in &mut others {
        fill_both_screens(other);
        if process_image_memory().refused > refused_before {
            break;
        }
    }
    assert!(process_image_memory().refused > refused_before, "the process was never full");
    assert_eq!(hog.image_memory().relieved, 0, "an idle pane is not touched by another thread");

    // Both print a line: the relief looks at a pane only when its own output arrives.
    assert!(echoes(&mut quiet, "quiet") && echoes(&mut hog, "hog"));
    let (hog_memory, quiet_memory) = (hog.image_memory(), quiet.image_memory());
    assert_eq!((hog_memory.relieved, hog_memory.refused), (1, 0), "the process relieved it, not its own cap");
    assert!(HOG_SCREEN.iter().all(|&id| hog.image_generation(id).is_none()), "the hog kept a picture");
    assert_eq!(quiet_memory.relieved, 0);
    assert!((1..=3).all(|id| quiet.image_generation(id).is_some()), "the quiet pane lost a picture");

    // The room is back: a new picture is stored.
    assert_eq!(feed(&mut hog, &picture(9, 512, 512)), 0);
    assert!(hog.image_generation(9).is_some());
    drop((quiet, hog, others));
    let after = process_image_memory();
    assert_eq!((after.live, after.engines), (0, 0));
}

#[test]
fn dropped_engines_give_their_memory_back_also_when_a_thread_panics() {
    let _serial = serial();
    let mut engines: Vec<_> = (0..4).map(|_| engine(LIMIT)).collect();
    for e in &mut engines {
        feed(e, &picture(1, 1024, 768));
    }
    let held = process_image_memory();
    assert_eq!(held.engines, 4);
    assert!(held.live >= 4 * 3 * MIB);
    drop(engines);
    assert_eq!((process_image_memory().live, process_image_memory().engines), (0, 0));

    let panicked = std::thread::spawn(|| {
        let mut engine = engine(LIMIT);
        feed(&mut engine, &picture(1, 1024, 768));
        assert_eq!(process_image_memory().engines, 1);
        panic!("a pane's thread dies with its engine (expected by this test)");
    })
    .join();
    assert!(panicked.is_err());
    let after = process_image_memory();
    assert_eq!((after.live, after.engines), (0, 0), "the unwind did not give the memory back");
}

/// 64 threads that each make, fill and drop 20 engines, while four panes flood.
#[test]
fn engines_that_come_and_go_beside_a_flood_leave_the_counts_as_they_were() {
    let _serial = serial();
    let stop = Arc::new(AtomicBool::new(false));
    let big: Arc<Vec<u8>> = Arc::new((1..=4).flat_map(|id| picture(id, 1024, 1024)).collect());
    let flooding: Vec<_> = (0..4)
        .map(|_| {
            let (stop, big) = (stop.clone(), big.clone());
            std::thread::spawn(move || {
                let mut engine = engine(LIMIT);
                while !stop.load(Ordering::Relaxed) {
                    feed(&mut engine, &big);
                }
                echoes(&mut engine, "flood")
            })
        })
        .collect();
    let small: Arc<Vec<u8>> = Arc::new(picture(1, 256, 256));
    let churn: Vec<_> = (0..64)
        .map(|_| {
            let small = small.clone();
            std::thread::spawn(move || {
                for _ in 0..20 {
                    let mut engine = engine(LIMIT);
                    feed(&mut engine, &small);
                }
            })
        })
        .collect();
    for t in churn {
        t.join().expect("no churn thread panics");
    }
    stop.store(true, Ordering::Relaxed);
    for t in flooding {
        assert!(t.join().expect("no flooding thread panics"), "a flooding pane stopped echoing");
    }
    let after = process_image_memory();
    assert_eq!((after.live, after.engines), (0, 0));
    assert!(after.peak <= CAP + ALLOWANCE, "peak {}", after.peak);
}

/// A compressed picture of zero bytes, shown (`a=T`) without moving the cursor and without a reply.
fn zeros(id: u32, width: u32, height: u32) -> Vec<u8> {
    let data = zlib_zeros(u64::from(width) * u64::from(height) * 4);
    chunked(&format!("a=T,f=32,o=z,s={width},v={height},i={id},q=2,C=1"), &data, CHUNK_CHARS).concat()
}

#[test]
fn a_pane_is_told_once_when_the_process_fills_up_and_never_below_the_cap() {
    let _serial = serial();
    let told = Arc::new(AtomicUsize::new(0));
    let mut first = engine(LIMIT);
    let counter = told.clone();
    first.watch_image_pressure(Arc::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    assert_eq!(fill_both_screens(&mut first), 0);

    let refused_before = process_image_memory().refused;
    let mut others: Vec<_> = (0..8).map(|_| engine(LIMIT)).collect();
    for other in &mut others {
        assert_eq!(told.load(Ordering::Relaxed), 0, "nothing is said while there is room");
        fill_both_screens(other);
        if process_image_memory().refused > refused_before {
            break;
        }
    }
    assert!(process_image_memory().refused > refused_before, "the process was never full");
    assert_eq!(told.load(Ordering::Relaxed), 1);
    for other in &mut others {
        fill_both_screens(other);
    }
    assert_eq!(told.load(Ordering::Relaxed), 1, "once for each time the process fills up");
}

/// One read of a pane can hold a great many compressed pictures. While the process is full they are read in small pieces,
/// so that the pane is asked to give up its pictures before the total has run far past the cap.
#[test]
fn one_read_of_small_compressed_pictures_hardly_passes_a_full_process() {
    let _serial = serial();
    // Ten empty panes and those below make a share a little over 8 MiB.
    let _empty: Vec<_> = (0..10).map(|_| engine(LIMIT)).collect();
    let mut reader = engine(LIMIT);
    for id in 1..=2 {
        feed(&mut reader, &zeros(id, 1024, 1024));
    }
    let mut holders: Vec<_> = (0..5).map(|_| engine(LIMIT)).collect();
    for holder in &mut holders {
        for id in 1..=3 {
            feed(holder, &zeros(id, 1024, 1024));
        }
        holder.feed(b"\x1b[?1049h");
        for id in 1..=3 {
            feed(holder, &zeros(id, 1024, 1024));
        }
    }
    let mut filler = engine(LIMIT);
    for id in 1..=3 {
        feed(&mut filler, &zeros(id, 1024, 1024));
    }
    // Small pictures are never refused: they take the process to just under the cap.
    filler.feed(b"\x1b[?1049h");
    let mut id = 100;
    while process_image_memory().live < CAP - MIB {
        feed(&mut filler, &zeros(id, 100, 100));
        id += 1;
    }
    let before = process_image_memory();
    assert!(before.live < CAP, "{before:?}");
    assert_eq!(reader.image_memory().relieved, 0);
    reset_process_image_peak();

    let mut read = Vec::new();
    for id in 1000.. {
        let next = zeros(id, 100, 100);
        if read.len() + next.len() > 64 * 1024 {
            break;
        }
        read.extend(next);
    }
    reader.feed(&read);
    let after = process_image_memory();
    println!("ONE READ: {} bytes, live before {}, peak {} (cap {CAP})", read.len(), before.live, after.peak);
    assert!(after.peak <= CAP + MIB, "the read passed the cap by {} bytes", after.peak.saturating_sub(CAP));
    assert_eq!(reader.image_memory().relieved, 1);
}

/// What a real pane sends to its page, as far as pictures go.
#[cfg(unix)]
mod idle_panes {
    use std::time::{Duration, Instant};

    use holzwave_core::pane::{PaneEvent, PaneHandle, PaneSpec};

    use super::*;

    const WAIT: Duration = Duration::from_secs(60);

    #[derive(Clone, Default)]
    struct Probe {
        /// The number of placements of the newest list a frame carried.
        placements: Arc<Mutex<usize>>,
        text: Arc<Mutex<String>>,
    }

    impl Probe {
        fn spawn(&self, id: u64, script: &str) -> PaneHandle {
            let mut spec = PaneSpec::new("/bin/sh", 40, 10).args(["-c", script]);
            spec.cell_px = (8, 16);
            spec.image_bytes = LIMIT;
            let (placements, text) = (self.placements.clone(), self.text.clone());
            PaneHandle::spawn_ghostty(id, spec, move |event| {
                if let PaneEvent::Frame(frame) = event {
                    if let Some(list) = &frame.images {
                        *placements.lock().unwrap() = list.len();
                    }
                    let mut text = text.lock().unwrap();
                    for run in frame.changed.iter().flat_map(|row| row.runs.iter()) {
                        text.push_str(&run.0);
                    }
                }
            })
            .expect("the pane starts")
        }

        fn placements(&self) -> usize {
            *self.placements.lock().unwrap()
        }

        fn has_text(&self, needle: &str) -> bool {
            self.text.lock().unwrap().contains(needle)
        }
    }

    fn wait_until(mut done: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + WAIT;
        while !done() {
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// Four panes fill the store and then print nothing. A fifth is refused its picture, the idle ones give up theirs,
    /// and the fifth's next try is stored.
    #[test]
    fn idle_panes_give_up_their_pictures_when_another_pane_is_refused_for_them() {
        let _serial = serial();
        let dir = std::env::temp_dir().join(format!("holzwave-idle-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let four: Vec<u8> = (1..=4).flat_map(|id| zeros(id, 1024, 1024)).collect();
        std::fs::write(dir.join("held"), &four).expect("the held pictures");
        // 12 MiB sent as they are: the buffer it arrives in peaks at more than twice that.
        let big = vec![0u8; 2048 * 1536 * 4];
        let big = chunked("a=T,f=32,s=2048,v=1536,i=9,q=2,C=1", &big, CHUNK_CHARS).concat();
        std::fs::write(dir.join("big"), big).expect("the big picture");
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();

        let holding = format!(
            "cat '{held}'; printf '\\033[?1049h'; cat '{held}'; printf 'held'; sleep 120",
            held = path("held")
        );
        let holders: Vec<(Probe, PaneHandle)> = (1..=4)
            .map(|id| {
                let probe = Probe::default();
                let pane = probe.spawn(id, &holding);
                assert!(wait_until(|| probe.has_text("held")), "pane {id} did not print its pictures");
                (probe, pane)
            })
            .collect();
        assert!(holders.iter().all(|(probe, _)| probe.placements() == 4), "every holder shows its pictures");
        let held = process_image_memory();
        assert!(held.live > 120 * MIB, "{held:?}");

        let asking = Probe::default();
        let script = format!("cat '{big}'; printf 'first'; read line; cat '{big}'; printf 'second'; sleep 120", big = path("big"));
        let fifth = asking.spawn(5, &script);
        assert!(wait_until(|| asking.has_text("first")), "the fifth pane printed");
        assert_eq!(asking.placements(), 0, "its picture was refused");
        assert!(process_image_memory().refused > held.refused);

        let emptied = || holders.iter().filter(|(probe, _)| probe.placements() == 0).count();
        assert!(wait_until(|| emptied() >= 2), "idle panes kept their pictures: {:?}", process_image_memory());

        fifth.text("\r".into()).expect("the pane takes input");
        assert!(wait_until(|| asking.placements() == 1), "the picture was not stored: {:?}", process_image_memory());

        fifth.close();
        for (_, pane) in holders {
            pane.close();
        }
        assert!(wait_until(|| process_image_memory().engines == 0), "the panes did not end");
        std::fs::remove_dir_all(&dir).expect("removed");
    }
}
