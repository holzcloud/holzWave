// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The limits of the Kitty graphics protocol and the one PNG decoder the engine installs.
//!
//! Everything a program sends through the protocol is untrusted: sizes it declares, base64 it encodes, zlib it
//! compresses and PNG bytes it sends. The parser, the chunking, the zlib inflate and the eviction are the library's
//! (libghostty-vt); this module holds the numbers that bound them and the decoder that is put in front of the library's
//! own PNG decoder, so that a header which claims gigabytes is refused before anything is allocated.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use std::alloc::{AllocError, Allocator as RustAllocator, Global, Layout};

use libghostty_vt::alloc::Allocator;
use libghostty_vt::sys::{DecodePng, DecodedImage, PNG_DECODER, RustPngDecoder};

pub use crate::engine::MAX_PLACEMENTS;
/// What a pane hands in to be told that the process became full of pictures ([`watch_pressure`]).
pub use crate::engine::PressureNudge as Nudge;

/// The image memory of one engine when the caller names no limit: 64 MiB of decoded pixels per screen.
pub const DEFAULT_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// The most bytes a decoded PNG may take (`width * height * 4`). A PNG that declares more is refused from its header.
pub const MAX_DECODED_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

/// The most pixels a PNG may have in either direction. The library caps a raw image at the same number.
pub const MAX_IMAGE_DIMENSION: u32 = 10_000;

/// The most bytes of one Kitty escape sequence the terminal buffers. The protocol cuts a transmission into pieces of
/// 4096 characters, so 8 MiB is two thousand times that, and a single hostile sequence costs at most this much (the
/// library's own default is 65 MiB).
pub const KITTY_APC_MAX_BYTES: usize = 8 * 1024 * 1024;

/// The smallest request that [`BoundedAlloc`] may refuse. Everything smaller is always granted, so a refusal only ever
/// hits the big buffers of a hostile stream (the data of an open transmission, an inflate, a PNG's pixels), never the
/// small bookkeeping of the terminal, whose failure paths are not the ones that were written for an image that does
/// not fit.
pub const REFUSE_FROM_BYTES: usize = 64 * 1024;

/// What one terminal may hold in live allocations while images arrive, as a function of its image limit: two screens
/// of stored images (the main and the alternate screen each keep the limit), plus 64 MiB of room for the image that is
/// being received. The room is what the library's growth needs: it grows the buffer of a transmission by half each
/// time and holds the old and the new buffer at once, so an image of the limit's size peaks at about 2.4 times its
/// size (measured: 140 MiB for a 58 MiB image), which the cap lets through.
pub fn image_memory_cap(image_bytes: u64) -> usize {
    let cap = image_bytes.saturating_mul(2).saturating_add(64 * 1024 * 1024);
    usize::try_from(cap).unwrap_or(usize::MAX)
}

/// Room, on top of two screens of stored pixels, for the records that are small allocations before the pane drops its
/// stored pictures (see [`image_small_budget`]).
///
/// The library keeps a record for every picture, for every animation frame and for every placement, and the byte limit
/// does not see them: a picture of one pixel counts 4 bytes against it. What the allocator counts for them was measured
/// on the pinned engine (`kitty_hostile.rs`, `probe_the_limit_call_frees_the_store`, debug build): one stored picture of
/// one pixel 144 bytes, one animation frame 42, one virtual placement 146, one shown picture 331, and of these only the
/// pixels (4 bytes of a picture or frame, 29 more for a shown picture) are small allocations. The records live in the
/// big arrays of the library, whose growth is a request of [`REFUSE_FROM_BYTES`] or more, so the allocator's cap
/// refuses it and the pane drops its pictures then (a million pictures reach the cap at about 800 000). The small
/// allocations are the part the cap cannot refuse; at 4 bytes a record the budget below is not reached by any flood
/// that was measured, which is why it is a backstop: a library whose records were small allocations would be bounded
/// by it. 32 MiB are 8 million pixels of records beyond what two full screens hold, and leave the 32 MiB between this
/// budget and the cap of [`image_memory_cap`] (which adds 64 MiB to two screens) for the overshoot of one slice of
/// 64 KiB of input (a few MiB) and for a transmission that is open while the flood arrives.
pub const IMAGE_BOOKKEEPING_BYTES: usize = 32 * 1024 * 1024;

/// What the small allocations of one pane may total before the pane drops its stored pictures: two screens of stored
/// pixels (pictures under 64 KiB are small allocations and count against the byte limit as well), plus
/// [`IMAGE_BOOKKEEPING_BYTES`]. Always below [`image_memory_cap`] of the same limit, by 32 MiB.
pub fn image_small_budget(image_bytes: u64) -> usize {
    let budget = image_bytes.saturating_mul(2).saturating_add(IMAGE_BOOKKEEPING_BYTES as u64);
    usize::try_from(budget).unwrap_or(usize::MAX)
}

/// Whether a pane has to drop its stored pictures: the small allocations passed `small_budget` (see
/// [`image_small_budget`]), or the allocator refused a request since the last drop (`refused_seen` is the number of
/// refusals it had counted then), which means the records and pictures of the pane have filled its cap.
pub fn needs_relief(memory: &ImageMemory, small_budget: usize, refused_seen: usize) -> bool {
    memory.small > small_budget || memory.refused > refused_seen
}

/// How much input the time budget ([`ImageTime`]) judges at once. What the engine is handed in one call says nothing about
/// it: a read of a pty gives at most 1 024 bytes on macOS, and 64 KiB of a flood are then 64 calls that are quick alone.
pub const TIMED_SLICE_BYTES: usize = 64 * 1024;

/// A slice of input that took longer than this to read is slow and counts against the time budget ([`ImageTime`]).
///
/// The library looks through the placements that are stored for every new one, so a slice of a flood gets slower with each
/// slice before it. Measured on the pinned engine in a release build: 5 000 shown pictures take 0.2 s in all, 20 000 take
/// 2 s and 100 000 take 98 s, at a size (331 bytes each) that no memory bound sees. 64 KiB of ordinary text take about a
/// millisecond there.
pub const SLOW_SLICE: Duration = Duration::from_millis(50);

/// What the slow slices may add up to before the pane drops its stored pictures.
pub const SLOW_SLICES_BUDGET: Duration = Duration::from_millis(400);

/// A time without input this long comes off the sum of [`ImageTime`] as a fast slice does: a program that is quiet does
/// not keep the engine busy. Shorter gaps are those between two reads of a flood.
pub const QUIET_PAUSE: Duration = Duration::from_secs(1);

/// How long a program may keep the engine busy while it stores pictures: the slow slices are added up, a fast slice takes
/// its own time off the sum, and the pane drops its pictures when two or more slow slices reach [`SLOW_SLICES_BUDGET`].
/// So a little text between the pictures of a flood does not hide it. A single slow slice never counts alone (that is one
/// large picture being decoded). A time without input of [`QUIET_PAUSE`] or more comes off the sum too, so pictures that a
/// person looks at now and then never add up.
///
/// A slice is [`TIMED_SLICE_BYTES`] of input, added up over the calls of `feed` ([`Self::input`]). It ends before that when
/// it is slow already, so that a few bytes that cost much are not waited out. This belongs to the engine for that reason.
#[derive(Clone, Copy, Debug, Default)]
pub struct ImageTime {
    /// The bytes of the slice that is not full yet.
    open_bytes: usize,
    /// What they took.
    open_took: Duration,
    /// What the slow slices took, less the fast ones and the quiet times since.
    busy: Duration,
    /// How many slow slices the sum holds.
    slices: u32,
}

impl ImageTime {
    /// Note `bytes` of input, of any size, that took `took`. `stored` says whether the pane holds pictures worth dropping.
    /// Returns whether it has to drop them now; the sum then starts again.
    pub fn input(&mut self, bytes: usize, took: Duration, stored: bool) -> bool {
        if !stored {
            *self = Self::default();
            return false;
        }
        self.open_bytes = self.open_bytes.saturating_add(bytes);
        self.open_took = self.open_took.saturating_add(took);
        if self.open_bytes < TIMED_SLICE_BYTES && self.open_took <= SLOW_SLICE {
            return false;
        }
        self.open_bytes = 0;
        let took = std::mem::take(&mut self.open_took);
        self.slice(took)
    }

    /// Judge a whole slice that took `took`.
    fn slice(&mut self, took: Duration) -> bool {
        if took <= SLOW_SLICE {
            self.take_off(took);
            return false;
        }
        self.busy = self.busy.saturating_add(took);
        self.slices = self.slices.saturating_add(1);
        let over = self.slices >= 2 && self.busy >= SLOW_SLICES_BUDGET;
        if over {
            *self = Self::default();
        }
        over
    }

    /// Note that no input arrived for `idle` before the next slice.
    pub fn pause(&mut self, idle: Duration) {
        if idle >= QUIET_PAUSE {
            // The open slice is the newest time, so it goes first.
            let left = idle.saturating_sub(self.open_took);
            self.open_took = self.open_took.saturating_sub(idle);
            self.take_off(left);
        }
    }

    /// Take time in which the engine was not slow off the sum. Nothing left means no slow slice is held.
    fn take_off(&mut self, time: Duration) {
        self.busy = self.busy.saturating_sub(time);
        if self.busy.is_zero() {
            self.slices = 0;
        }
    }
}

/// The process cap (see [`image_process_cap`]) as a multiple of the largest image limit of the process: the pictures of
/// three panes that each hold one of the full limit, and the whole bound of a fourth pane while its picture arrives (two
/// screens, [`image_memory_cap`]).
///
/// Measured on the pinned engine (`kitty_process_cap_sizes.rs`, debug build, limit 64 MiB): a picture of the limit's size
/// keeps 67 116 216 bytes and holds 151 005 304 while it arrives. Four panes with one such picture each therefore need
/// 352 353 952 bytes (336 MiB) while the fourth arrives, so four times the limit plus the room (320 MiB) would refuse
/// ordinary use. Five times the limit plus [`PROCESS_IMAGE_ROOM`] is 384 MiB at the default, and it holds at every
/// setting because it uses the pane's own bound for the picture that is arriving. A fifth picture of the full limit does
/// not fit. The page keeps the decoded pictures of all panes within four times the setting.
pub const PROCESS_IMAGE_SCREENS: u64 = 5;

/// The part of the process cap that does not follow the setting: the same room that [`image_memory_cap`] gives one pane
/// for a picture that is arriving.
pub const PROCESS_IMAGE_ROOM: u64 = 64 * 1024 * 1024;

/// Live bytes of all allocators of the process.
static PROCESS_LIVE: AtomicUsize = AtomicUsize::new(0);
/// The most [`PROCESS_LIVE`] has been.
static PROCESS_PEAK: AtomicUsize = AtomicUsize::new(0);
/// Requests the process cap has refused.
static PROCESS_REFUSED: AtomicUsize = AtomicUsize::new(0);
/// Engines alive.
static PROCESS_ENGINES: AtomicUsize = AtomicUsize::new(0);
/// The largest image limit any engine of the process was made with; it never goes down.
static PROCESS_LARGEST_LIMIT: AtomicU64 = AtomicU64::new(0);

fn process_cap_for(largest_limit: u64) -> usize {
    let cap = largest_limit.saturating_mul(PROCESS_IMAGE_SCREENS).saturating_add(PROCESS_IMAGE_ROOM);
    usize::try_from(cap).unwrap_or(usize::MAX)
}

/// What all engines of the process may hold for images together: a request of [`REFUSE_FROM_BYTES`] or more that would
/// take their live bytes past it is refused. It follows the largest image limit any engine of the process was made with,
/// so a person who raises the setting is not held back by it (see [`PROCESS_IMAGE_SCREENS`]).
pub fn image_process_cap() -> usize {
    process_cap_for(PROCESS_LARGEST_LIMIT.load(Ordering::Relaxed))
}

/// The room under the process cap in which input is read in small pieces: one piece of 64 KiB of compressed pictures can
/// create about 7 MiB of them, which would take the process that far past its cap before a pane is asked to drop.
const NEARLY_FULL_ROOM: usize = 8 * 1024 * 1024;

/// Whether the process is within [`NEARLY_FULL_ROOM`] of its cap, or past it.
pub(crate) fn process_is_nearly_full() -> bool {
    PROCESS_LIVE.load(Ordering::Relaxed) > image_process_cap().saturating_sub(NEARLY_FULL_ROOM)
}

/// The bound of one pane with the largest image limit of the process ([`image_memory_cap`]): the room the process has to
/// keep free for one pane's picture to arrive.
pub fn largest_pane_bound() -> usize {
    image_memory_cap(PROCESS_LARGEST_LIMIT.load(Ordering::Relaxed))
}

/// What the allocators of all engines of the process have seen, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessImageMemory {
    /// Live allocations of all engines right now.
    pub live: usize,
    /// The most live allocations since the process started or since [`reset_process_image_peak`].
    pub peak: usize,
    /// The bound, [`image_process_cap`].
    pub cap: usize,
    /// How many requests the process cap has refused (those an engine's own cap refuses are not counted here).
    pub refused: usize,
    /// Engines alive.
    pub engines: usize,
}

/// The counts of the whole process so far.
pub fn process_image_memory() -> ProcessImageMemory {
    ProcessImageMemory {
        live: PROCESS_LIVE.load(Ordering::Relaxed),
        peak: PROCESS_PEAK.load(Ordering::Relaxed),
        cap: image_process_cap(),
        refused: PROCESS_REFUSED.load(Ordering::Relaxed),
        engines: PROCESS_ENGINES.load(Ordering::Relaxed),
    }
}

/// Start the process peak again from what is live now, so that a measurement sees only its own peak.
pub fn reset_process_image_peak() {
    PROCESS_PEAK.store(PROCESS_LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// Whether the process is full and the panes were told; cleared when there is room for a pane again, so they are told
/// once each time it fills up.
static PRESSED: AtomicBool = AtomicBool::new(false);
/// The process filled up and nobody was told yet ([`announce_pressure`]).
static PRESSURE_NEW: AtomicBool = AtomicBool::new(false);
/// The allocator of every watched engine and how its pane is reached.
static WATCHERS: Mutex<Vec<(&'static BoundedAlloc, Weak<Nudge>)>> = Mutex::new(Vec::new());

/// Note that the process is full. Called from inside an allocation, so it only sets two flags.
fn note_pressure() {
    if !PRESSED.swap(true, Ordering::Relaxed) {
        PRESSURE_NEW.store(true, Ordering::Relaxed);
    }
}

/// Ask for `nudge` to be called when the process becomes full while `alloc` holds pictures. A pane that prints nothing
/// is not looked at otherwise, and could keep what it holds for good. It is held weakly: the engine keeps it alive.
pub(crate) fn watch_pressure(alloc: &'static BoundedAlloc, nudge: &Arc<Nudge>) {
    let mut watchers = WATCHERS.lock().unwrap_or_else(PoisonError::into_inner);
    watchers.retain(|(_, nudge)| nudge.strong_count() > 0);
    watchers.push((alloc, Arc::downgrade(nudge)));
}

/// Tell the panes that hold pictures that the process filled up, if it did since the last time. Not called from inside
/// an allocation: the calls go to other panes' queues.
pub(crate) fn announce_pressure() {
    if !PRESSURE_NEW.swap(false, Ordering::Relaxed) {
        return;
    }
    let holding: Vec<Arc<Nudge>> = {
        let watchers = WATCHERS.lock().unwrap_or_else(PoisonError::into_inner);
        watchers
            .iter()
            .filter(|(alloc, _)| alloc.memory().live >= REFUSE_FROM_BYTES)
            .filter_map(|(_, nudge)| nudge.upgrade())
            .collect()
    };
    for nudge in holding {
        nudge();
    }
}

/// Take `size` bytes into the process count, or say no when a big request would pass the process cap.
fn reserve_process(size: usize) -> bool {
    let mut live = PROCESS_LIVE.load(Ordering::Relaxed);
    loop {
        let after = live.saturating_add(size);
        if size >= REFUSE_FROM_BYTES && after > image_process_cap() {
            PROCESS_REFUSED.fetch_add(1, Ordering::Relaxed);
            note_pressure();
            return false;
        }
        match PROCESS_LIVE.compare_exchange_weak(live, after, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => {
                PROCESS_PEAK.fetch_max(after, Ordering::Relaxed);
                if after > image_process_cap() {
                    note_pressure();
                }
                return true;
            }
            Err(seen) => live = seen,
        }
    }
}

/// One engine's membership in the process count: it raises the largest limit the process cap follows and counts the
/// engine until it is dropped, also when a panic unwinds.
#[derive(Debug)]
pub(crate) struct ProcessMember;

impl ProcessMember {
    pub(crate) fn join(image_bytes: u64) -> Self {
        PROCESS_LARGEST_LIMIT.fetch_max(image_bytes, Ordering::Relaxed);
        PROCESS_ENGINES.fetch_add(1, Ordering::Relaxed);
        // A new engine makes every share smaller: the panes are told again when the process is next full.
        PRESSED.store(false, Ordering::Relaxed);
        Self
    }
}

impl Drop for ProcessMember {
    fn drop(&mut self) {
        PROCESS_ENGINES.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Whether a pane that holds `own_live` bytes has to drop its stored pictures because the process is full.
///
/// A pane over its fair share (the process cap divided by the engines alive) is asked first: a pane under it keeps its
/// pictures. The process is full when its live bytes are past the cap (small allocations are never refused), or when the
/// process cap has refused a request since the pane last looked (`refused_since`) and there is no longer room for the
/// whole bound of one pane, `pane_bound` ([`largest_pane_bound`]). The second form is the one that happens with big
/// pictures: a refused request keeps the count under the cap.
///
/// The share shrinks with every new pane, and a pane that is idle is not looked at, so small pictures (never refused) in
/// panes filled one after another could still creep past the cap. So once the live bytes are past the cap and the bound
/// of one more pane, every pane that holds anything worth dropping does when its own output arrives, whatever its share.
/// That is the one case in which a pane under its share loses pictures, and it takes a flood in many panes to get there.
pub fn needs_process_relief(own_live: usize, process: &ProcessImageMemory, pane_bound: usize, refused_since: bool) -> bool {
    if process.live > process.cap.saturating_add(pane_bound) {
        return own_live >= REFUSE_FROM_BYTES;
    }
    if own_live <= process.cap / process.engines.max(1) {
        return false;
    }
    process.live > process.cap || (refused_since && process.live > process.cap.saturating_sub(pane_bound))
}

/// The eight bytes every PNG file starts with.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// The width and height a PNG declares in its header, `None` when the bytes are not the start of an acceptable PNG:
/// the signature, then an IHDR chunk of length 13, then a size that is not zero, at most [`MAX_IMAGE_DIMENSION`] in
/// either direction, and whose decoded size stays within [`MAX_DECODED_IMAGE_BYTES`]. Reads 24 bytes and allocates
/// nothing, so it can run on any input.
pub fn check_png_header(data: &[u8]) -> Option<(u32, u32)> {
    let head = data.get(..24)?;
    if head[..8] != PNG_SIGNATURE || head[8..12] != 13u32.to_be_bytes() || &head[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(head[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(head[20..24].try_into().ok()?);
    if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return None;
    }
    let decoded = u64::from(width).checked_mul(u64::from(height))?.checked_mul(4)?;
    (decoded <= MAX_DECODED_IMAGE_BYTES).then_some((width, height))
}

/// The PNG decoder of the engine: the header check in front of the library's own decoder (the `png` crate).
///
/// It never panics and returns `None` for anything it does not like: a panic inside the library's callback would abort
/// the whole process, and a refusal is only an error reply to the program.
#[derive(Clone, Copy, Debug, Default)]
pub struct BoundedPng;

impl DecodePng for BoundedPng {
    fn decode_png<'alloc>(&self, alloc: &'alloc Allocator<'_>, data: &[u8]) -> Option<DecodedImage<'alloc>> {
        check_png_header(data)?;
        // The library's decoder allocates its output through `alloc`, which the library bounds, and only after it has
        // read the header again. The unwind guard is a second line: nothing in it should panic, and a panic here must
        // not become an abort of the process.
        catch_unwind(AssertUnwindSafe(|| RustPngDecoder::new().decode_png(alloc, data))).ok().flatten()
    }
}

/// Install [`BoundedPng`] as the library's PNG decoder, once per process. Every engine calls it before it makes its
/// first terminal; a second call, from any thread, waits for the first and then does nothing.
///
/// Without a decoder the library answers every PNG transmission with an error; with the library's plain decoder a
/// header could claim gigabytes. Returns whether the decoder is installed.
pub fn ensure_png_decoder() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    // The hook is process-global and the binding refuses to set it once any library call has been made, so this is the
    // first thing every engine does; a `false` here makes `GhosttyEngine::new` fail.
    *INSTALLED.get_or_init(|| PNG_DECODER.install(&BoundedPng).is_ok())
}

/// What a terminal's allocator has seen, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageMemory {
    /// Live allocations of the terminal right now.
    pub live: usize,
    /// The most live allocations at any time since the terminal was made.
    pub peak: usize,
    /// The bound: a request of [`REFUSE_FROM_BYTES`] or more that would take `live` past it is refused.
    pub cap: usize,
    /// How many requests of this pane have been refused, by its own cap or by the process cap.
    pub refused: usize,
    /// Live bytes in allocations under [`REFUSE_FROM_BYTES`]: the records of pictures, frames and placements, and the
    /// pixels of small pictures. These are never refused, so their total is what [`image_small_budget`] watches.
    pub small: usize,
    /// How many times the pane dropped its stored pictures, for whatever reason.
    pub relieved: usize,
    /// How many times a drop or the restore of the limit afterwards failed, which leaves the pane with pictures off.
    pub relief_failed: usize,
}

/// The allocator of one terminal: Rust's global allocator behind libghostty's allocator interface, with a count of the
/// live bytes, a bound on them, and a second count and bound shared by every terminal of the process
/// ([`image_process_cap`]).
///
/// The library holds the data of a Kitty transmission that is still arriving in one growing buffer, and its zlib
/// inflate and PNG decode write to buffers sized from what the program declares. Since 1.1.0 the library itself bounds
/// each chunk of a transmission against the image limit; this allocator still bounds the total of what one terminal
/// holds, whatever the library's own accounting says. A refused request makes the library answer the program with an
/// error; the terminal stays usable (tested with floods and a zlib bomb). A transmission whose piece was refused stays
/// open with what has arrived, which is why a refusal makes the pane drop its pictures (that frees it).
///
/// Every engine has its own, so the bound of one pane does not depend on the others. The process bound is the sum of
/// all of them and refuses like the pane's own. The count is exact for what the library allocates through it (the images
/// and their loading buffers; the scrollback of the terminal is not allocated here, the library maps that memory
/// itself).
#[derive(Debug)]
pub struct BoundedAlloc {
    live: AtomicUsize,
    peak: AtomicUsize,
    cap: usize,
    refused: AtomicUsize,
    small: AtomicUsize,
    relieved: AtomicUsize,
    relief_failed: AtomicUsize,
}

impl BoundedAlloc {
    /// An allocator that refuses a request of [`REFUSE_FROM_BYTES`] or more that would take its live bytes past `cap`,
    /// or those of the process past [`image_process_cap`].
    pub fn new(cap: usize) -> Self {
        Self {
            live: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            cap,
            refused: AtomicUsize::new(0),
            small: AtomicUsize::new(0),
            relieved: AtomicUsize::new(0),
            relief_failed: AtomicUsize::new(0),
        }
    }

    /// The counts so far.
    pub fn memory(&self) -> ImageMemory {
        ImageMemory {
            live: self.live.load(Ordering::Relaxed),
            peak: self.peak.load(Ordering::Relaxed),
            cap: self.cap,
            refused: self.refused.load(Ordering::Relaxed),
            small: self.small.load(Ordering::Relaxed),
            relieved: self.relieved.load(Ordering::Relaxed),
            relief_failed: self.relief_failed.load(Ordering::Relaxed),
        }
    }

    /// Count one drop of the stored pictures; `failed` when the drop or the restore of the limit did not work.
    pub fn note_relief(&self, failed: bool) {
        self.relieved.fetch_add(1, Ordering::Relaxed);
        if failed {
            self.relief_failed.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Take a freed or failed request out of the count again.
    fn give_back(&self, size: usize) {
        let live = PROCESS_LIVE.fetch_sub(size, Ordering::Relaxed).saturating_sub(size);
        if PRESSED.load(Ordering::Relaxed) && live <= image_process_cap().saturating_sub(largest_pane_bound()) {
            PRESSED.store(false, Ordering::Relaxed);
        }
        self.live.fetch_sub(size, Ordering::Relaxed);
        if size < REFUSE_FROM_BYTES {
            self.small.fetch_sub(size, Ordering::Relaxed);
        }
    }

    /// Take `size` bytes into the counts, or say no when a big request would pass the pane's cap or the process cap. The
    /// pane's own cap is asked first, so what it refuses is never charged to the process; what the process refuses is
    /// taken out of the pane's count again. Either refusal is one of the pane's: the library keeps a transmission open
    /// after one of its pieces is refused, with what has arrived of it, and only the drop of the pane's pictures that a
    /// refusal leads to frees it. Only a pane that is sending a picture makes a request this large, so a quiet pane is
    /// not refused for what other panes hold.
    fn reserve(&self, size: usize) -> bool {
        let mut live = self.live.load(Ordering::Relaxed);
        loop {
            let after = live.saturating_add(size);
            if size >= REFUSE_FROM_BYTES && after > self.cap {
                self.refused.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            match self.live.compare_exchange_weak(live, after, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => {
                    if !reserve_process(size) {
                        self.live.fetch_sub(size, Ordering::Relaxed);
                        self.refused.fetch_add(1, Ordering::Relaxed);
                        return false;
                    }
                    if size < REFUSE_FROM_BYTES {
                        self.small.fetch_add(size, Ordering::Relaxed);
                    }
                    self.peak.fetch_max(after, Ordering::Relaxed);
                    return true;
                }
                Err(seen) => live = seen,
            }
        }
    }
}

// SAFETY: every method forwards to `Global`, Rust's own allocator, with the layout it was given, so the memory is valid,
// unique and sized as the trait requires. The count only observes: `deallocate` is called by the library with the
// pointer and layout of an earlier `allocate`, and that is what is subtracted. `grow` and `shrink` are the trait's
// provided methods (allocate a new block, copy, free the old one), so they go through the two methods below and the
// count stays exact. Nothing here panics: a refused request is an `Err`, and the library turns that into an error reply.
unsafe impl RustAllocator for BoundedAlloc {
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        if !self.reserve(layout.size()) {
            return Err(AllocError);
        }
        Global.allocate(layout).inspect_err(|_| self.give_back(layout.size()))
    }

    unsafe fn deallocate(&self, ptr: NonNull<u8>, layout: Layout) {
        self.give_back(layout.size());
        // SAFETY: the caller upholds the trait's contract, and the block came from `Global.allocate` above.
        unsafe { Global.deallocate(ptr, layout) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG header with the given declared size: signature, IHDR length, `IHDR`, width, height. The CRC and the rest
    /// are not needed by the check.
    fn header(width: u32, height: u32) -> Vec<u8> {
        let mut out = PNG_SIGNATURE.to_vec();
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out
    }

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn two_slow_slices_in_a_row_that_reach_the_budget_drop_the_pictures() {
        let mut time = ImageTime::default();
        assert!(!time.slice(ms(200)));
        assert!(time.slice(ms(200)), "400 ms in two slices");
        // The sum starts again after a drop.
        assert!(!time.slice(ms(399)));
        assert!(time.slice(ms(51)));
        // Many slow slices add up as well: seven of 51 ms are 357 ms, the eighth makes 408.
        let mut time = ImageTime::default();
        assert!((0..7).all(|_| !time.slice(ms(51))));
        assert!(time.slice(ms(51)));
    }

    #[test]
    fn less_than_the_budget_and_fast_slices_drop_nothing() {
        let mut time = ImageTime::default();
        assert!(!time.slice(ms(399)), "one slice of 399 ms");
        let mut time = ImageTime::default();
        assert!(!time.slice(ms(200)) && !time.slice(ms(199)), "two slices of 399 ms together");
        let mut time = ImageTime::default();
        assert!((0..10_000).all(|_| !time.slice(SLOW_SLICE)), "50 ms is not slow");
    }

    #[test]
    fn one_slow_slice_alone_never_drops_anything() {
        let mut time = ImageTime::default();
        assert!(!time.slice(ms(10_000)));
        assert!(!ImageTime::default().slice(Duration::MAX));
        let mut time = ImageTime::default();
        assert!(!time.slice(Duration::MAX) && time.slice(Duration::MAX), "the sum cannot overflow");
    }

    #[test]
    fn a_fast_slice_takes_only_its_own_time_off_the_sum() {
        // A flood with a little text between its slices: 300 ms stay, less 1 ms, and 100 ms more reach the budget.
        let mut time = ImageTime::default();
        assert!(!time.slice(ms(300)));
        assert!(!time.slice(ms(1)));
        assert!(time.slice(ms(101)));
        // As much fast time as was slow clears the sum, and the count of slow slices with it.
        let mut time = ImageTime::default();
        assert!(!time.slice(ms(300)));
        assert!((0..300).all(|_| !time.slice(ms(1))));
        assert!(!time.slice(ms(399)), "one slow slice again, not two");
    }

    #[test]
    fn pictures_now_and_then_between_ordinary_output_never_add_up() {
        // Each picture takes one slow slice to decode; the output after it takes longer than that.
        let mut time = ImageTime::default();
        for _ in 0..100 {
            assert!(!time.slice(ms(200)));
            assert!((0..250).all(|_| !time.slice(ms(1))));
        }
    }

    #[test]
    fn a_quiet_time_of_a_second_takes_its_own_time_off_too() {
        // A person looks at one large picture after the other, with hardly any output between them.
        let mut time = ImageTime::default();
        for _ in 0..100 {
            assert!(!time.slice(ms(300)));
            time.pause(QUIET_PAUSE);
        }
        // A shorter gap is the one between two reads of a flood and changes nothing.
        let mut time = ImageTime::default();
        assert!(!time.slice(ms(200)));
        time.pause(QUIET_PAUSE - ms(1));
        assert!(time.slice(ms(200)));
        // A pause shorter than the slow time leaves the rest of it: a flood that waits between its slices is stopped.
        let mut time = ImageTime::default();
        assert!(!time.slice(ms(3_000)));
        time.pause(QUIET_PAUSE);
        assert!(time.slice(ms(51)));
    }

    #[test]
    fn a_pane_without_pictures_is_never_asked_to_drop_them() {
        let mut time = ImageTime::default();
        assert!((0..100).all(|_| !time.input(TIMED_SLICE_BYTES, ms(10_000), false)));
        // And that time is not held against the pictures that come later, nor is the slice that was open.
        assert!(!time.input(1, ms(50), true));
        assert!(!time.input(1, ms(50), false));
        assert!(!time.input(TIMED_SLICE_BYTES, ms(10_000), true));
        assert!(!time.input(TIMED_SLICE_BYTES, ms(50), true), "one slow slice, not two");
    }

    #[test]
    fn small_reads_are_judged_together_as_one_slice() {
        // 64 KiB that take 64 ms are slow, whether they come in one call or in 64: seven slices are 448 ms.
        let drops_after = |bytes: usize, took: Duration| {
            let mut time = ImageTime::default();
            (1..=100_000).find(|_| time.input(bytes, took, true)).map(|calls| calls * bytes)
        };
        let whole = drops_after(TIMED_SLICE_BYTES, ms(64)).expect("a drop");
        for (bytes, took) in [(4096, ms(4)), (1024, ms(1)), (128, Duration::from_micros(125))] {
            let small = drops_after(bytes, took).expect("a drop");
            assert!(small <= whole + TIMED_SLICE_BYTES, "calls of {bytes}: {small} bytes, whole slices {whole}");
        }
        // Half of that speed is under the limit of a slice at every size.
        assert_eq!(drops_after(TIMED_SLICE_BYTES, ms(32)), None);
        assert_eq!(drops_after(1024, Duration::from_micros(500)), None);
    }

    #[test]
    fn a_few_bytes_that_cost_much_end_the_slice_early() {
        // Commands of 32 bytes that take 10 ms each: 64 KiB of them would be 20 s.
        let mut time = ImageTime::default();
        let calls = (1..=2048).find(|_| time.input(32, ms(10), true));
        assert_eq!(calls, Some(42), "seven slices of 60 ms");
    }

    #[test]
    fn a_pause_takes_its_time_off_the_open_slice_first() {
        // Pictures that take 40 ms each, looked at one by one: no slice is ever full, and none gets slow.
        let mut time = ImageTime::default();
        for _ in 0..1_000 {
            assert!(!time.input(1024, ms(40), true));
            time.pause(QUIET_PAUSE);
        }
        assert_eq!((time.busy, time.slices), (Duration::ZERO, 0));
    }

    #[test]
    fn a_plain_header_is_accepted_and_its_size_read() {
        assert_eq!(check_png_header(&header(4, 3)), Some((4, 3)));
        assert_eq!(check_png_header(&header(1, 1)), Some((1, 1)));
        assert_eq!(check_png_header(&header(10_000, 3_000)), Some((10_000, 3_000)), "120 MB decoded is inside 128 MiB");
    }

    #[test]
    fn a_header_that_declares_too_much_is_refused() {
        assert_eq!(check_png_header(&header(0, 5)), None);
        assert_eq!(check_png_header(&header(5, 0)), None);
        assert_eq!(check_png_header(&header(10_001, 1)), None, "one pixel over the dimension limit");
        assert_eq!(check_png_header(&header(1, 10_001)), None);
        assert_eq!(check_png_header(&header(30_000, 30_000)), None, "3.6 GB decoded");
        assert_eq!(check_png_header(&header(u32::MAX, u32::MAX)), None);
        assert_eq!(check_png_header(&header(10_000, 10_000)), None, "400 MB decoded is over 128 MiB");
        // The product is checked: no wrap-around lets a huge size look small.
        assert_eq!(check_png_header(&header(1 << 31, 1 << 31)), None);
    }

    #[test]
    fn bytes_that_are_not_the_start_of_a_png_are_refused() {
        let good = header(2, 2);
        assert!(check_png_header(&good).is_some());
        assert_eq!(check_png_header(&[]), None);
        assert_eq!(check_png_header(&good[..23]), None, "one byte short of the size fields");
        let mut bad = good.clone();
        bad[0] = 0x88;
        assert_eq!(check_png_header(&bad), None, "wrong signature");
        let mut bad = good.clone();
        bad[11] = 12;
        assert_eq!(check_png_header(&bad), None, "an IHDR of length 12");
        let mut bad = good.clone();
        bad[12..16].copy_from_slice(b"IDAT");
        assert_eq!(check_png_header(&bad), None, "the first chunk is not IHDR");
        assert_eq!(check_png_header(&vec![0xff; 4096]), None);
    }

    #[test]
    fn the_decoder_refuses_without_touching_the_library_when_the_header_is_bad() {
        let decoder = BoundedPng;
        let alloc = Allocator::GLOBAL;
        assert!(decoder.decode_png(&alloc, &header(30_000, 30_000)).is_none());
        assert!(decoder.decode_png(&alloc, b"not a png at all, but long enough to have 24 bytes").is_none());
        assert!(decoder.decode_png(&alloc, &[]).is_none());
        // A good header with no body: the library's decoder is reached and says no, without a panic.
        assert!(decoder.decode_png(&alloc, &header(4, 4)).is_none());
    }

    fn layout(size: usize) -> Layout {
        Layout::from_size_align(size, 8).expect("a layout")
    }

    #[test]
    fn a_big_request_past_the_cap_is_refused_and_a_small_one_never_is() {
        let alloc = BoundedAlloc::new(1 << 20);
        let first = alloc.allocate(layout(600 * 1024)).expect("inside the cap");
        // 600 KiB live; another 600 KiB would pass 1 MiB.
        assert!(alloc.allocate(layout(600 * 1024)).is_err());
        assert_eq!(alloc.memory().refused, 1);
        assert_eq!(alloc.memory().live, 600 * 1024, "a refused request is not counted");
        // A small request is granted even when the live bytes are at the cap.
        let small = alloc.allocate(layout(4096)).expect("small requests are always granted");
        let more: Vec<_> = (0..200).map(|_| alloc.allocate(layout(4096)).expect("granted")).collect();
        assert!(alloc.memory().live > 1 << 20, "small requests may take the count past the cap");
        // Freeing brings the count down and the room back.
        for p in more {
            unsafe { alloc.deallocate(p.cast(), layout(4096)) };
        }
        unsafe { alloc.deallocate(small.cast(), layout(4096)) };
        unsafe { alloc.deallocate(first.cast(), layout(600 * 1024)) };
        let again = alloc.allocate(layout(900 * 1024)).expect("room again after the free");
        unsafe { alloc.deallocate(again.cast(), layout(900 * 1024)) };
        let memory = alloc.memory();
        assert_eq!((memory.live, memory.cap, memory.refused), (0, 1 << 20, 1));
        assert!(memory.peak >= 900 * 1024);
    }

    #[test]
    fn growing_goes_through_the_count_and_a_refused_grow_leaves_the_block_alone() {
        let alloc = BoundedAlloc::new(1 << 20);
        let block = alloc.allocate(layout(400 * 1024)).expect("block");
        unsafe { block.cast::<u8>().as_ptr().write_bytes(0xAB, 400 * 1024) };
        // The old and the new block are live together while a grow copies: 400 + 700 KiB is over the cap.
        let refused = unsafe { alloc.grow(block.cast(), layout(400 * 1024), layout(700 * 1024)) };
        assert!(refused.is_err());
        assert_eq!(alloc.memory().live, 400 * 1024, "the old block is still counted and still there");
        assert_eq!(unsafe { *block.cast::<u8>().as_ptr().add(1000) }, 0xAB);
        // A grow that fits keeps the contents and moves the count to the new size.
        let grown = unsafe { alloc.grow(block.cast(), layout(400 * 1024), layout(500 * 1024)) };
        // 400 + 500 KiB is inside 1 MiB.
        let grown = grown.expect("a grow inside the cap");
        assert_eq!(alloc.memory().live, 500 * 1024);
        assert_eq!(unsafe { *grown.cast::<u8>().as_ptr().add(399 * 1024) }, 0xAB);
        unsafe { alloc.deallocate(grown.cast(), layout(500 * 1024)) };
        assert_eq!(alloc.memory().live, 0);
    }

    #[test]
    fn the_cap_follows_the_image_limit_and_cannot_overflow() {
        const MIB: u64 = 1024 * 1024;
        assert_eq!(image_memory_cap(64 * MIB), (2 * 64 + 64) as usize * MIB as usize);
        assert_eq!(image_memory_cap(0), 64 * MIB as usize, "even with the protocol off the terminal keeps its room");
        assert_eq!(image_memory_cap(u64::MAX), usize::MAX);
    }

    #[test]
    fn the_small_count_follows_requests_under_the_refusal_size() {
        let alloc = BoundedAlloc::new(1 << 20);
        let small = alloc.allocate(layout(4096)).expect("small");
        let big = alloc.allocate(layout(REFUSE_FROM_BYTES)).expect("a request at the refusal size is big");
        let memory = alloc.memory();
        assert_eq!((memory.live, memory.small), (4096 + REFUSE_FROM_BYTES, 4096), "only the small request is small");
        unsafe { alloc.deallocate(big.cast(), layout(REFUSE_FROM_BYTES)) };
        assert_eq!(alloc.memory().small, 4096, "a big free leaves the small count alone");
        unsafe { alloc.deallocate(small.cast(), layout(4096)) };
        let memory = alloc.memory();
        assert_eq!((memory.live, memory.small), (0, 0));
        // A grow moves a small block to a big one (and the other way) through the same two methods.
        let block = alloc.allocate(layout(60 * 1024)).expect("block");
        assert_eq!(alloc.memory().small, 60 * 1024);
        let grown = unsafe { alloc.grow(block.cast(), layout(60 * 1024), layout(100 * 1024)) }.expect("grown");
        assert_eq!((alloc.memory().live, alloc.memory().small), (100 * 1024, 0), "the grown block is big");
        unsafe { alloc.deallocate(grown.cast(), layout(100 * 1024)) };
        assert_eq!((alloc.memory().live, alloc.memory().small), (0, 0));
    }

    #[test]
    fn the_small_budget_stays_under_the_cap_for_every_limit() {
        const MIB: u64 = 1024 * 1024;
        for limit in [0, 1, MIB, 16 * MIB, DEFAULT_IMAGE_BYTES, u64::MAX / 4] {
            assert!(image_small_budget(limit) < image_memory_cap(limit), "limit {limit}");
        }
        assert_eq!(image_small_budget(DEFAULT_IMAGE_BYTES), (2 * 64 + 32) * MIB as usize, "160 MiB at the default");
        assert_eq!(image_small_budget(u64::MAX), usize::MAX, "saturates instead of wrapping");
    }

    #[test]
    fn a_pane_drops_its_pictures_for_the_small_budget_or_a_new_refusal() {
        let memory = |small, refused| ImageMemory { live: 0, peak: 0, cap: 100, refused, small, relieved: 0, relief_failed: 0 };
        assert!(!needs_relief(&memory(10, 0), 10, 0), "at the budget is not past it");
        assert!(needs_relief(&memory(11, 0), 10, 0), "past the budget");
        assert!(needs_relief(&memory(0, 3), 10, 2), "a refusal since the last drop");
        assert!(!needs_relief(&memory(0, 3), 10, 3), "a refusal the last drop already answered");
    }

    #[test]
    fn the_process_cap_follows_the_largest_limit_and_cannot_overflow() {
        const MIB: u64 = 1024 * 1024;
        assert_eq!(process_cap_for(DEFAULT_IMAGE_BYTES), 384 * MIB as usize);
        assert_eq!(process_cap_for(0), 64 * MIB as usize);
        assert_eq!(process_cap_for(u64::MAX), usize::MAX);
        for limit in [0, MIB, DEFAULT_IMAGE_BYTES, 512 * MIB] {
            assert!(image_memory_cap(limit) <= process_cap_for(limit), "one pane alone never meets the process cap");
        }
    }

    #[test]
    fn only_a_pane_over_its_share_gives_up_its_pictures_and_only_when_the_process_is_full() {
        let process = |live| ProcessImageMemory { live, peak: live, cap: 100, refused: 0, engines: 4 };
        // Share 25, one pane's bound 40, so there is no room for one more pane above 60.
        assert!(!needs_process_relief(25, &process(200), 40, true), "at its share");
        assert!(needs_process_relief(26, &process(101), 40, false), "past the cap");
        assert!(!needs_process_relief(26, &process(100), 40, false), "nothing was refused");
        assert!(needs_process_relief(26, &process(61), 40, true), "a refusal and no room left");
        assert!(!needs_process_relief(26, &process(60), 40, true), "the room is back");
        // Past the cap and one more pane's bound, the share no longer protects a pane that holds something.
        let far = ProcessImageMemory { cap: 1 << 20, ..process((1 << 20) + 41) };
        assert!(needs_process_relief(REFUSE_FROM_BYTES, &far, 40, false));
        assert!(!needs_process_relief(REFUSE_FROM_BYTES - 1, &far, 40, false), "nothing worth dropping");
        let none = ProcessImageMemory { engines: 0, ..process(101) };
        assert!(!needs_process_relief(100, &none, 40, false), "no engine counted: the share is the whole cap");
    }

    #[test]
    fn installing_the_decoder_twice_is_one_install() {
        assert!(ensure_png_decoder());
        assert!(ensure_png_decoder());
    }
}
