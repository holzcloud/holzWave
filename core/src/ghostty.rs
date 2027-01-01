// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

use std::cell::{Cell as StdCell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use libghostty_vt::alloc::{Allocator, Bytes};
use libghostty_vt::color::{Palette, PaletteIndex, Rgb as RgbColor};
use libghostty_vt::effect::{ClipboardMime, OnBell, OnPtyWrite, OnPwdChanged, OnSize, OnTitleChanged};
use libghostty_vt::fmt::{Extras, Format, Formatter};
use libghostty_vt::grid_ref::{GridRef, TrackedGridRef};
use libghostty_vt::key::{self, Action, Key, OptionAsAlt};
use libghostty_vt::kitty::graphics::ImageFormat;
use libghostty_vt::mode::Mode;
use libghostty_vt::mouse::{self, EncoderSize};
use libghostty_vt::paste::Options as PasteOptions;
use libghostty_vt::point::{Coordinate as PointCoordinate, Point, Space as PointSpace};
use libghostty_vt::render::{
    CellIterator, Colors, Dirty, ImageIteration, ImageIterator, ImageLayer as VtLayer, ImageProtocol, RowIteration,
    RowIterator, Snapshot,
};
use libghostty_vt::report::SizeReportSize;
use libghostty_vt::screen::{CellSemanticContent, CellWide, RowSemanticPrompt, Screen as VtScreen};
use libghostty_vt::search::{MatchBuffer, Scroll, Search, Status};
use libghostty_vt::selection::{Order, Selection};
use libghostty_vt::style::{StyleColor, Underline};
use libghostty_vt::terminal::{CursorStyle as VtCursorStyle, ScrollViewport};
use libghostty_vt::{Error as VtError, RenderState, Terminal};

use crate::attention::CommandMarks;
use crate::engine::{
    Cell, Color, CopyMotion, CopyOp, CopyState, Cursor, CursorStyle, EngineEvent, EngineTheme, ImageChunk, ImageLayer,
    ImagePlacement, KeyAction, KeyEvent, MAX_IMAGE_CHUNK_BYTES, MAX_PLACEMENTS, MAX_SEARCH_BYTES, MAX_SEARCH_MATCHES, MatchSpan, Modes, Mods,
    MouseAction, MouseButton, MouseEvent, PasteOutcome, RowUpdate, Screen, Scrollbar, SearchOp, SearchState, SelectMode,
    SelectOp, Span, TerminalEngine, Update, WheelEvent, WheelOutcome, Width, sanitize_program_bytes, sanitize_program_path,
};
use crate::links::{LinkSpan, MAX_URI_BYTES, SpanBuilder, clean_uri};
use crate::images::{self, BoundedAlloc, DEFAULT_IMAGE_BYTES, ImageMemory, KITTY_APC_MAX_BYTES, ProcessMember};

/// The most input one pass of [`GhosttyEngine::feed`] hands to the parser before it looks at the pane's image memory: the
/// size of one read of a pane's PTY, so a real pane is never cut and a caller that passes more is sliced. A flood of
/// tiny pictures grows the bookkeeping by at most the records one slice can declare (about two thousand), which the
/// budget leaves room for ([`images::IMAGE_BOOKKEEPING_BYTES`]).
const FEED_SLICE_BYTES: usize = 64 * 1024;
/// The size of the pieces while the process is nearly full of pictures ([`images::process_is_nearly_full`]).
const FULL_FEED_SLICE_BYTES: usize = 4 * 1024;
use crate::textread::{
    Cut, MAX_READ_BYTES, MAX_READ_ROWS, TextBuilder, TextRead, TextRegion, cell_is_hidden, rows_within_budget,
};
use crate::{Error, Result};

/// The most bytes of program-controlled replies that may wait for the PTY at once.
///
/// A program can ask for a reply with a few bytes of query; without a bound a flood of queries grows the buffer as
/// fast as the program can write. User-controlled bytes (a paste) are not subject to it.
const REPLY_CAP: usize = 64 * 1024;

/// What the history of a pane may take for each line of the setting `scrollback_lines`, on average. A row of 80 cells of
/// ordinary text takes well under 1 KiB and one of 500 cells about 4; a row of 80 cells with 64 combining marks each
/// takes about 74.
const SCROLLBACK_BYTES_PER_LINE: usize = 8 * 1024;

/// The least the history may take, so that a small number of lines still keeps its whole pages.
const SCROLLBACK_BYTES_MIN: usize = 8 * 1024 * 1024;

/// The bytes the history of a pane may take when the setting asks for `lines` lines.
fn scrollback_byte_budget(lines: usize) -> usize {
    lines.saturating_mul(SCROLLBACK_BYTES_PER_LINE).max(SCROLLBACK_BYTES_MIN)
}

/// The most events (titles, working directories) that wait for `take_events` at once. A program can change its title
/// as fast as it can write; only the latest few matter, so the oldest are dropped.
const MAX_PENDING_EVENTS: usize = 64;

/// Queue an event from a program: dropped when it repeats the previous one, the oldest dropped when the queue is full.
fn push_event(queue: &Rc<RefCell<Vec<EngineEvent>>>, event: EngineEvent) {
    let mut queue = queue.borrow_mut();
    if queue.last() == Some(&event) {
        return;
    }
    if queue.len() >= MAX_PENDING_EVENTS {
        queue.remove(0);
    }
    queue.push(event);
}

fn eng<E: std::fmt::Debug>(e: E) -> Error {
    Error::Engine(format!("{e:?}"))
}

/// The pin of the terminal engine, compiled in: `packaging/engine/pin.txt` is the one source of the release that holzWave links.
const ENGINE_PIN: &str = include_str!("../../packaging/engine/pin.txt");

/// The value of `key=` in a pin, comment lines skipped.
fn pin_value<'a>(pin: &'a str, key: &str) -> Option<&'a str> {
    pin.lines().filter(|l| !l.starts_with('#')).find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(str::trim)
}

/// Why the linked library is not the pinned one: its version or its optimize mode differs from `pin`, or one of them cannot be
/// read. `None` when it is the pinned release in the pinned mode.
fn engine_mismatch(pin: &str, version: &str, mode: &str) -> Option<String> {
    let (Some(want_version), Some(want_mode)) = (pin_value(pin, "version"), pin_value(pin, "optimize")) else {
        return Some("packaging/engine/pin.txt names no version or no optimize mode".into());
    };
    if version != want_version || mode != want_mode {
        return Some(format!(
            "the linked libghostty-vt is {version} built in {mode}, packaging/engine/pin.txt names {want_version} built in {want_mode} \
             (GHOSTTY_DIR points at another build: run `sh scripts/engine.sh build` and use the folder `sh scripts/engine.sh path` prints)"
        ));
    }
    None
}

/// Checks once per process that the linked libghostty-vt is the release and the optimize mode of the pin. The shipped engine is
/// the verified source release built in `ReleaseSafe`; `GHOSTTY_DIR` is what ties the binary to it, and a build that was started
/// from another directory, with another `GHOSTTY_DIR` or on a machine with a system library would link a different one without a
/// message. Fail closed: no engine is handed out then. Called after the PNG decoder is installed, because the binding refuses
/// that hook once any other library call has been made.
fn ensure_pinned_engine() -> Result<()> {
    static CHECKED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let mismatch = CHECKED.get_or_init(|| {
        let version = libghostty_vt::build_info::version_string().to_str().unwrap_or("<not text>");
        let mode = match libghostty_vt::build_info::optimize_mode() {
            Ok(mode) => format!("{mode:?}"),
            Err(error) => format!("<unreadable: {error:?}>"),
        };
        engine_mismatch(ENGINE_PIN, version, &mode)
    });
    match mismatch {
        Some(why) => Err(Error::Engine(why.clone())),
        None => Ok(()),
    }
}

/// The value of a frame decoration, or what stands in for it when it cannot be read.
///
/// A decoration (match boxes, the copy cursor) is not worth the frame: an error is written to stderr, so it leaves a
/// trace, and the frame goes out without it. `fallback` runs only for an error.
fn degraded<T>(what: &str, result: Result<T>, fallback: impl FnOnce() -> T) -> T {
    match result {
        Ok(value) => value,
        Err(e) => {
            eprintln!("holzwave: {what}: {e}");
            fallback()
        }
    }
}

/// The last `max_bytes` bytes of `text`, moved forward to the next character boundary.
///
/// The result is valid UTF-8 and may be a few bytes shorter than the bound. The tail is kept on purpose: the end of a
/// command's output holds the error or the result a reader needs most.
fn cap_tail(text: String, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len() - max_bytes;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

/// The most code points of one cell's cluster that a read takes. A cell with more (a program can pile combining marks
/// onto one cell without end) reads as its primary code point, so one hostile cell costs a few bytes, not kilobytes.
const MAX_CLUSTER_CHARS: usize = 32;

/// The code point of the Kitty graphics protocol's Unicode placeholders. A cell that starts with it is part of an image.
const PLACEHOLDER: char = '\u{10EEEE}';

/// The most entries of the library's image list one update reads before it stops. The list is bounded by what is on the
/// viewport, but a program can put many placements on the same cells; the sorted list is cut to
/// [`MAX_PLACEMENTS`] afterwards, so this only bounds the time of the walk.
const MAX_PLACEMENT_WALK: usize = 4096;

/// `text` with every cluster that starts with the placeholder code point (the character and the marks that name its row
/// and column) replaced by one space, so that a copy holds what the screen shows: a blank per cell. A line that ends
/// in such blanks loses them again, and the spaces before them, the way the library trims the end of a row.
fn blank_placeholders(text: String) -> String {
    if !text.contains(PLACEHOLDER) {
        return text;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    // How many spaces at the end of `out` stand for placeholder cells.
    let mut blanks = 0;
    let mut at = 0;
    while at < chars.len() {
        let (consumed, _) = libghostty_vt::unicode::grapheme_width(&chars[at..]);
        let consumed = consumed.clamp(1, chars.len() - at);
        let c = chars[at];
        if c == PLACEHOLDER {
            out.push(' ');
            blanks += 1;
        } else {
            if c == '\n' {
                trim_blank_tail(&mut out, blanks);
            }
            blanks = 0;
            out.extend(&chars[at..at + consumed]);
        }
        at += consumed;
    }
    trim_blank_tail(&mut out, blanks);
    out
}

/// Drop the last `blanks` bytes of `out` (spaces that stood for placeholder cells) and the spaces before them, which
/// are now at the end of the line: the library's own trim would have taken them, so a copy agrees with it.
fn trim_blank_tail(out: &mut String, blanks: usize) {
    if blanks > 0 {
        out.truncate(out.len() - blanks);
        out.truncate(out.trim_end_matches(' ').len());
    }
}

/// The most rows [`GhosttyEngine::last_output_row`] looks at before it gives up.
const MAX_MARK_SCAN: u32 = 8192;

/// What one cell contributes to a read.
enum CellText {
    /// The spacer half of a wide character: its head cell has the text.
    Skip,
    /// Nothing to show.
    Blank,
    /// The text of the cell, and whether the cell has a style (a cell without one is drawn in the default colours).
    Text { text: String, styled: bool },
}

/// The text of the cell at `at`.
///
/// A cluster that does not fit [`MAX_CLUSTER_CHARS`], or whose size the library does not tell, falls back to the
/// cell's primary code point.
fn cell_text(at: &GridRef<'_>) -> Result<CellText> {
    let cell = at.cell().map_err(eng)?;
    if matches!(cell.wide().map_err(eng)?, CellWide::SpacerTail | CellWide::SpacerHead) {
        return Ok(CellText::Skip);
    }
    if !cell.has_text().map_err(eng)? {
        return Ok(CellText::Blank);
    }
    let mut small = ['\0'; 16];
    let text: String = match at.graphemes(&mut small) {
        Ok(n) => small[..n.min(small.len())].iter().collect(),
        Err(VtError::OutOfSpace { required }) if (1..=MAX_CLUSTER_CHARS).contains(&required) => {
            let mut big = vec!['\0'; required];
            match at.graphemes(&mut big) {
                Ok(n) => big[..n.min(big.len())].iter().collect(),
                Err(VtError::OutOfSpace { .. }) => primary_char(&cell)?,
                Err(e) => return Err(eng(e)),
            }
        }
        Err(VtError::OutOfSpace { .. }) => primary_char(&cell)?,
        Err(e) => return Err(eng(e)),
    };
    // A placeholder cell is the picture of an image, not text (see `read_row`).
    if text.is_empty() || text.starts_with(PLACEHOLDER) {
        return Ok(CellText::Blank);
    }
    Ok(CellText::Text { text, styled: cell.has_styling().map_err(eng)? })
}

/// The colours a read judges a cell by: the live palette and the effective default colours, read once per read so
/// that an override a program set (OSC 4, 10, 11) counts.
struct Visibility {
    palette: Palette,
    fg: Option<Color>,
    bg: Option<Color>,
    /// Whether a cell without a style is hidden: a program can set the two default colours to the same one.
    plain_hidden: bool,
}

impl Visibility {
    fn new(terminal: &Terminal<'_>) -> Result<Self> {
        let fg = terminal.fg_color().map_err(eng)?.map(color);
        let bg = terminal.bg_color().map_err(eng)?.map(color);
        Ok(Self { palette: terminal.color_palette().map_err(eng)?, fg, bg, plain_hidden: cell_is_hidden(false, fg, bg) })
    }

    fn resolve(&self, c: StyleColor, default: Option<Color>) -> Option<Color> {
        match c {
            StyleColor::None => default,
            StyleColor::Palette(i) => Some(color(self.palette.get(i))),
            StyleColor::Rgb(rgb) => Some(color(rgb)),
        }
    }

    /// Whether the (styled) cell at `at` was drawn so that a person could not read it. Inverse video needs no case of
    /// its own: swapping the two colours does not change their contrast.
    fn hides(&self, at: &GridRef<'_>) -> Result<bool> {
        let style = at.style().map_err(eng)?;
        Ok(cell_is_hidden(
            style.invisible,
            self.resolve(style.fg_color, self.fg),
            self.resolve(style.bg_color, self.bg),
        ))
    }
}

/// The primary code point of a cell as text.
fn primary_char(cell: &libghostty_vt::screen::Cell) -> Result<String> {
    Ok(String::from(cell.codepoint().map_err(eng)?))
}

fn color(c: RgbColor) -> Color {
    Color { r: c.r, g: c.g, b: c.b }
}

/// The libghostty key for a W3C `KeyboardEvent.code`.
///
/// The variant names of `key::Key` are the W3C code names, except that the letters are `A` to `Z` for `KeyA` to
/// `KeyZ`. The library does not expose its own parser, so the table is written out here and a unit test walks the
/// whole enum to prove it complete. A code the table does not know (including any oversized or hostile string) is an
/// unidentified key, which the encoder still encodes from the event's text.
fn key_from_code(code: &str) -> Key {
    match code {
        "Backquote" => Key::Backquote,
        "Backslash" => Key::Backslash,
        "BracketLeft" => Key::BracketLeft,
        "BracketRight" => Key::BracketRight,
        "Comma" => Key::Comma,
        "Digit0" => Key::Digit0,
        "Digit1" => Key::Digit1,
        "Digit2" => Key::Digit2,
        "Digit3" => Key::Digit3,
        "Digit4" => Key::Digit4,
        "Digit5" => Key::Digit5,
        "Digit6" => Key::Digit6,
        "Digit7" => Key::Digit7,
        "Digit8" => Key::Digit8,
        "Digit9" => Key::Digit9,
        "Equal" => Key::Equal,
        "IntlBackslash" => Key::IntlBackslash,
        "IntlRo" => Key::IntlRo,
        "IntlYen" => Key::IntlYen,
        "Minus" => Key::Minus,
        "Period" => Key::Period,
        "Quote" => Key::Quote,
        "Semicolon" => Key::Semicolon,
        "Slash" => Key::Slash,
        "AltLeft" => Key::AltLeft,
        "AltRight" => Key::AltRight,
        "Backspace" => Key::Backspace,
        "CapsLock" => Key::CapsLock,
        "ContextMenu" => Key::ContextMenu,
        "ControlLeft" => Key::ControlLeft,
        "ControlRight" => Key::ControlRight,
        "Enter" => Key::Enter,
        "MetaLeft" => Key::MetaLeft,
        "MetaRight" => Key::MetaRight,
        "ShiftLeft" => Key::ShiftLeft,
        "ShiftRight" => Key::ShiftRight,
        "Space" => Key::Space,
        "Tab" => Key::Tab,
        "Convert" => Key::Convert,
        "KanaMode" => Key::KanaMode,
        "NonConvert" => Key::NonConvert,
        "Delete" => Key::Delete,
        "End" => Key::End,
        "Help" => Key::Help,
        "Home" => Key::Home,
        "Insert" => Key::Insert,
        "PageDown" => Key::PageDown,
        "PageUp" => Key::PageUp,
        "ArrowDown" => Key::ArrowDown,
        "ArrowLeft" => Key::ArrowLeft,
        "ArrowRight" => Key::ArrowRight,
        "ArrowUp" => Key::ArrowUp,
        "NumLock" => Key::NumLock,
        "Numpad0" => Key::Numpad0,
        "Numpad1" => Key::Numpad1,
        "Numpad2" => Key::Numpad2,
        "Numpad3" => Key::Numpad3,
        "Numpad4" => Key::Numpad4,
        "Numpad5" => Key::Numpad5,
        "Numpad6" => Key::Numpad6,
        "Numpad7" => Key::Numpad7,
        "Numpad8" => Key::Numpad8,
        "Numpad9" => Key::Numpad9,
        "NumpadAdd" => Key::NumpadAdd,
        "NumpadBackspace" => Key::NumpadBackspace,
        "NumpadClear" => Key::NumpadClear,
        "NumpadClearEntry" => Key::NumpadClearEntry,
        "NumpadComma" => Key::NumpadComma,
        "NumpadDecimal" => Key::NumpadDecimal,
        "NumpadDivide" => Key::NumpadDivide,
        "NumpadEnter" => Key::NumpadEnter,
        "NumpadEqual" => Key::NumpadEqual,
        "NumpadMemoryAdd" => Key::NumpadMemoryAdd,
        "NumpadMemoryClear" => Key::NumpadMemoryClear,
        "NumpadMemoryRecall" => Key::NumpadMemoryRecall,
        "NumpadMemoryStore" => Key::NumpadMemoryStore,
        "NumpadMemorySubtract" => Key::NumpadMemorySubtract,
        "NumpadMultiply" => Key::NumpadMultiply,
        "NumpadParenLeft" => Key::NumpadParenLeft,
        "NumpadParenRight" => Key::NumpadParenRight,
        "NumpadSubtract" => Key::NumpadSubtract,
        "NumpadSeparator" => Key::NumpadSeparator,
        "NumpadUp" => Key::NumpadUp,
        "NumpadDown" => Key::NumpadDown,
        "NumpadRight" => Key::NumpadRight,
        "NumpadLeft" => Key::NumpadLeft,
        "NumpadBegin" => Key::NumpadBegin,
        "NumpadHome" => Key::NumpadHome,
        "NumpadEnd" => Key::NumpadEnd,
        "NumpadInsert" => Key::NumpadInsert,
        "NumpadDelete" => Key::NumpadDelete,
        "NumpadPageUp" => Key::NumpadPageUp,
        "NumpadPageDown" => Key::NumpadPageDown,
        "Escape" => Key::Escape,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        "F13" => Key::F13,
        "F14" => Key::F14,
        "F15" => Key::F15,
        "F16" => Key::F16,
        "F17" => Key::F17,
        "F18" => Key::F18,
        "F19" => Key::F19,
        "F20" => Key::F20,
        "F21" => Key::F21,
        "F22" => Key::F22,
        "F23" => Key::F23,
        "F24" => Key::F24,
        "F25" => Key::F25,
        "Fn" => Key::Fn,
        "FnLock" => Key::FnLock,
        "PrintScreen" => Key::PrintScreen,
        "ScrollLock" => Key::ScrollLock,
        "Pause" => Key::Pause,
        "BrowserBack" => Key::BrowserBack,
        "BrowserFavorites" => Key::BrowserFavorites,
        "BrowserForward" => Key::BrowserForward,
        "BrowserHome" => Key::BrowserHome,
        "BrowserRefresh" => Key::BrowserRefresh,
        "BrowserSearch" => Key::BrowserSearch,
        "BrowserStop" => Key::BrowserStop,
        "Eject" => Key::Eject,
        "LaunchApp1" => Key::LaunchApp1,
        "LaunchApp2" => Key::LaunchApp2,
        "LaunchMail" => Key::LaunchMail,
        "MediaPlayPause" => Key::MediaPlayPause,
        "MediaSelect" => Key::MediaSelect,
        "MediaStop" => Key::MediaStop,
        "MediaTrackNext" => Key::MediaTrackNext,
        "MediaTrackPrevious" => Key::MediaTrackPrevious,
        "Power" => Key::Power,
        "Sleep" => Key::Sleep,
        "AudioVolumeDown" => Key::AudioVolumeDown,
        "AudioVolumeMute" => Key::AudioVolumeMute,
        "AudioVolumeUp" => Key::AudioVolumeUp,
        "WakeUp" => Key::WakeUp,
        "Copy" => Key::Copy,
        "Cut" => Key::Cut,
        "Paste" => Key::Paste,
        "KeyA" => Key::A,
        "KeyB" => Key::B,
        "KeyC" => Key::C,
        "KeyD" => Key::D,
        "KeyE" => Key::E,
        "KeyF" => Key::F,
        "KeyG" => Key::G,
        "KeyH" => Key::H,
        "KeyI" => Key::I,
        "KeyJ" => Key::J,
        "KeyK" => Key::K,
        "KeyL" => Key::L,
        "KeyM" => Key::M,
        "KeyN" => Key::N,
        "KeyO" => Key::O,
        "KeyP" => Key::P,
        "KeyQ" => Key::Q,
        "KeyR" => Key::R,
        "KeyS" => Key::S,
        "KeyT" => Key::T,
        "KeyU" => Key::U,
        "KeyV" => Key::V,
        "KeyW" => Key::W,
        "KeyX" => Key::X,
        "KeyY" => Key::Y,
        "KeyZ" => Key::Z,
        _ => Key::Unidentified,
    }
}

fn key_mods(m: Mods) -> key::Mods {
    let mut out = key::Mods::empty();
    if m.contains(Mods::SHIFT) {
        out |= key::Mods::SHIFT;
    }
    if m.contains(Mods::ALT) {
        out |= key::Mods::ALT;
    }
    if m.contains(Mods::CTRL) {
        out |= key::Mods::CTRL;
    }
    if m.contains(Mods::SUPER) {
        out |= key::Mods::SUPER;
    }
    out
}

/// The most wheel reports or arrow-key sequences one wheel event produces. A flood of rows from a fast
/// trackpad becomes a bounded burst; the page sends the rest as further events.
const MAX_WHEEL_REPORTS: u32 = 10;

/// Bits of [`GhosttyEngine::buttons`].
const BUTTON_LEFT: u8 = 1;
const BUTTON_MIDDLE: u8 = 2;
const BUTTON_RIGHT: u8 = 4;

/// A pointer coordinate in device pixels brought into `0..extent`: a value that is not finite or negative becomes 0
/// and one past the end becomes the last pixel, so the encoder only ever sees a position on the grid.
fn clamp_px(value: f32, extent: u32) -> f32 {
    if !value.is_finite() || value < 0.0 {
        return 0.0;
    }
    value.min(extent.max(1).saturating_sub(1) as f32)
}

/// The cursor of a snapshot in viewport terms; `None` when it is outside the viewport.
fn read_cursor(snapshot: &Snapshot<'static, '_>) -> Result<Option<Cursor>> {
    let c = snapshot.cursor().map_err(eng)?;
    Ok(c.viewport.map(|v| Cursor {
        x: v.x,
        y: v.y,
        visible: c.visible,
        style: match c.visual_style {
            VtCursorStyle::Bar => CursorStyle::Bar,
            VtCursorStyle::Underline => CursorStyle::Underline,
            VtCursorStyle::BlockHollow => CursorStyle::Hollow,
            _ => CursorStyle::Block,
        },
        blinking: c.blinking,
    }))
}

/// The image list of a render-state snapshot as plain placements: only the Kitty protocol, in drawing order (layer,
/// then z, the order the library gives is kept among equals) and cut to [`MAX_PLACEMENTS`].
fn read_placements(iter: &mut ImageIterator<'static>, snapshot: &Snapshot<'static, '_>) -> Result<Vec<ImagePlacement>> {
    let mut list = Vec::new();
    let mut walk = iter.update(snapshot).map_err(eng)?;
    let mut seen = 0usize;
    while let Some(p) = walk.next() {
        seen += 1;
        if seen > MAX_PLACEMENT_WALK {
            break;
        }
        // A protocol this build does not know gives an error: skipped, like every protocol but Kitty.
        if !matches!(p.protocol(), Ok(ImageProtocol::Kitty)) {
            continue;
        }
        list.push(placement_of(p)?);
    }
    list.sort_by_key(|p| (p.layer, p.z));
    list.truncate(MAX_PLACEMENTS);
    Ok(list)
}

/// A number the program influences, brought to at most `i32::MAX` so that a consumer can hold it signed.
fn small(value: u32) -> u32 {
    value.min(i32::MAX as u32)
}

/// One entry of the library's image list.
fn placement_of(p: &ImageIteration<'static, '_>) -> Result<ImagePlacement> {
    Ok(ImagePlacement {
        image_id: p.image_id().map_err(eng)?,
        generation: p.image_generation().map_err(eng)?,
        layer: match p.layer().map_err(eng)? {
            VtLayer::BelowBackground => ImageLayer::BelowBg,
            VtLayer::BelowText => ImageLayer::BelowText,
            VtLayer::AboveText => ImageLayer::AboveText,
        },
        z: p.z().map_err(eng)?,
        col: p.viewport_col().map_err(eng)?,
        row: p.viewport_row().map_err(eng)?,
        cols: small(p.grid_cols().map_err(eng)?),
        rows: small(p.grid_rows().map_err(eng)?),
        offset_x: small(p.cell_offset_x().map_err(eng)?),
        offset_y: small(p.cell_offset_y().map_err(eng)?),
        width: small(p.pixel_width().map_err(eng)?),
        height: small(p.pixel_height().map_err(eng)?),
        src_x: small(p.source_x().map_err(eng)?),
        src_y: small(p.source_y().map_err(eng)?),
        src_w: small(p.source_width().map_err(eng)?),
        src_h: small(p.source_height().map_err(eng)?),
    })
}

/// A window of an image as straight 8-bit RGBA: `(total bytes, offset, bytes)`.
///
/// `data` is what the library stores, in `format` (an RGB image is stored as three bytes per pixel, gray as one or two,
/// and only RGBA is copied as it is); the window is converted a piece at a time, so the whole image is never copied
/// or widened. `None` when the format is not a pixel format or when `data` is not exactly `width * height` pixels, so a
/// library that disagreed with itself would give an error and not a slice out of range. `offset` is brought to the
/// size of the image and the window to `max` and [`MAX_IMAGE_CHUNK_BYTES`].
fn rgba_window(
    format: ImageFormat,
    width: u32,
    height: u32,
    data: &[u8],
    offset: usize,
    max: usize,
) -> Option<(u64, usize, Vec<u8>)> {
    let bytes_per_pixel = match format {
        ImageFormat::Rgba => 4,
        ImageFormat::Rgb => 3,
        ImageFormat::GrayAlpha => 2,
        ImageFormat::Gray => 1,
        _ => return None,
    };
    let pixels = (width as usize).checked_mul(height as usize)?;
    if data.len() != pixels.checked_mul(bytes_per_pixel)? {
        return None;
    }
    let total = pixels.checked_mul(4)?;
    let offset = offset.min(total);
    let len = max.min(MAX_IMAGE_CHUNK_BYTES).min(total - offset);
    let end = offset + len;
    if format == ImageFormat::Rgba {
        return Some((total as u64, offset, data[offset..end].to_vec()));
    }
    let mut out = Vec::with_capacity(len);
    for k in offset..end {
        // Byte `k` of the RGBA form is channel `k % 4` of pixel `k / 4`; `base + channel` is inside `data` because the
        // pixel is inside the image and `data` holds exactly `pixels * bytes_per_pixel` bytes.
        let base = (k / 4) * bytes_per_pixel;
        let channel = k % 4;
        out.push(match (format, channel) {
            (ImageFormat::Rgb, 0..=2) => data[base + channel],
            (ImageFormat::Gray | ImageFormat::GrayAlpha, 0..=2) => data[base],
            (ImageFormat::GrayAlpha, _) => data[base + 1],
            _ => 255,
        });
    }
    Some((total as u64, offset, out))
}

/// Read every cell of the row the iteration stands on, resolving colours against the snapshot's defaults.
///
/// The one place where a libghostty cell becomes a neutral [`Cell`]: `screen` and `update` share it, so the two can
/// never disagree about what a cell is.
fn read_row(
    cells_iter: &mut CellIterator<'static>,
    row: &RowIteration<'static, '_>,
    colors: &Colors,
    out: &mut Vec<Cell>,
    links: Option<(&Terminal<'static>, u16)>,
) -> Result<Vec<LinkSpan>> {
    // A cell of a Kitty Unicode-placeholder image holds U+10EEEE and the combining marks that name its row and column;
    // its colour carries the image id. It is drawn as the picture and never reaches the consumer as text, so the cell
    // reads as blank and keeps its colours. The row flag keeps the check off every other row.
    let raw_row = row.raw_row().map_err(eng)?;
    let has_placeholders = raw_row.has_kitty_virtual_placeholder().map_err(eng)?;
    // Hyperlinks: the row flag may have false positives, never false negatives (measured), so a row without it is not
    // looked at again, and a failed read of the flag is no link. Only a caller that wants links gets a builder.
    let mut spans = match links {
        Some(_) if raw_row.has_hyperlink().unwrap_or(false) => Some(SpanBuilder::new()),
        _ => None,
    };
    // One stack buffer per row that may hold links, one byte more than the longest address that is accepted.
    let mut buf = spans.is_some().then_some([0u8; MAX_URI_BYTES + 1]);
    let mut cell_iter = cells_iter.update(row).map_err(eng)?;
    let mut x: u16 = 0;
    while let Some(cell) = cell_iter.next() {
        let mut text = String::new();
        cell.graphemes_utf8(&mut text).map_err(eng)?;
        if has_placeholders && text.starts_with(PLACEHOLDER) {
            text.clear();
        }
        let style = cell.style().map_err(eng)?;
        let raw = cell.raw_cell().map_err(eng)?;
        let width = match raw.wide().map_err(eng)? {
            CellWide::Narrow => Width::Narrow,
            CellWide::Wide => Width::Wide,
            CellWide::SpacerTail | CellWide::SpacerHead => Width::Spacer,
        };
        if let (Some(builder), Some(buf), Some((term, y))) = (spans.as_mut(), buf.as_mut(), links)
            && !builder.is_done()
        {
            if raw.has_hyperlink().unwrap_or(false) {
                read_link(term, x, y, buf, builder);
            } else if width == Width::Spacer {
                // The second half of a wide character belongs to the link of the first half.
                builder.cover(x);
            }
        }
        out.push(Cell {
            text,
            width,
            fg: color(cell.fg_color().map_err(eng)?.unwrap_or(colors.foreground)),
            bg: color(cell.bg_color().map_err(eng)?.unwrap_or(colors.background)),
            bold: style.bold,
            italic: style.italic,
            underline: style.underline != Underline::None,
            inverse: style.inverse,
        });
        x = x.saturating_add(1);
    }
    Ok(spans.map(SpanBuilder::finish).unwrap_or_default())
}

/// Reads the address of the cell at viewport column `x`, row `y` and offers it to `builder`.
///
/// Every address goes through [`clean_uri`] before it can be a span. A library error, an address that does not fit the
/// buffer (one byte more than [`MAX_URI_BYTES`] is an over-long address), an empty one and one that fails the cleaning
/// are all "no link", and none of them carries text: nothing the program sent is repeated in an error.
fn read_link(term: &Terminal<'static>, x: u16, y: u16, buf: &mut [u8; MAX_URI_BYTES + 1], builder: &mut SpanBuilder) {
    #[cfg(test)]
    ADDRESS_READS.with(|n| n.set(n.get() + 1));
    let Ok(at) = term.grid_ref(Point::Viewport(PointCoordinate { x, y: u32::from(y) })) else { return };
    let Ok(n) = at.hyperlink_uri(buf) else { return };
    let raw = &buf[..n.min(buf.len())];
    if raw.is_empty() || builder.extend_if_same(x, raw) {
        return;
    }
    if let Some(uri) = clean_uri(raw) {
        builder.add(x, uri);
    }
}

#[cfg(test)]
thread_local! {
    /// How many addresses `read_link` asked the library for on this thread; the proof that a screen without links
    /// pays for no address.
    static ADDRESS_READS: StdCell<usize> = const { StdCell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// How many times [`step`] moved a search on this thread; the proof that an unchanged frame does not step.
    static SEARCH_STEPS: StdCell<usize> = const { StdCell::new(0) };
    /// Makes every frame on this thread step the search, as the engine did before it kept the selected match: what the
    /// kept match is compared with.
    static ALWAYS_STEP: StdCell<bool> = const { StdCell::new(false) };
}

/// Where a cell is in relation to the viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    /// Scrolled out of sight above the first row.
    Above,
    /// On the viewport at this column and row.
    In(u16, u16),
    /// Scrolled out of sight below the last row.
    Below,
}

/// The spans, as `(y, x0, x1)` with both ends inclusive, that a match covers on the viewport rows.
///
/// A start above the viewport is clipped to the top left cell and an end below it to the bottom right one; a match
/// that lies wholly outside gives nothing. The first row runs from `start.x` to the last column, the rows between are
/// whole, and the last row runs to `end.x`, so a match that wraps is one span per row. Everything is clamped into the
/// grid, whatever the library reports.
fn match_spans(start: Edge, end: Edge, cols: u16, rows: u16) -> Vec<(u16, u16, u16)> {
    let last_col = cols.saturating_sub(1);
    let last_row = rows.saturating_sub(1);
    let (mut x0, mut y0) = match start {
        Edge::Above => (0, 0),
        Edge::In(x, y) => (x.min(last_col), y.min(last_row)),
        Edge::Below => return Vec::new(),
    };
    let (mut x1, mut y1) = match end {
        Edge::Below => (last_col, last_row),
        Edge::In(x, y) => (x.min(last_col), y.min(last_row)),
        Edge::Above => return Vec::new(),
    };
    if (y0, x0) > (y1, x1) {
        // Endpoints keep their direction; a span runs from the earlier cell to the later one. Clipped ends are never
        // reversed, so this is only about two cells on the viewport.
        if !matches!((start, end), (Edge::In(..), Edge::In(..))) {
            return Vec::new();
        }
        (x0, y0, x1, y1) = (x1, y1, x0, y0);
    }
    if y0 == y1 {
        return vec![(y0, x0, x1)];
    }
    let mut spans = Vec::with_capacity(usize::from(y1 - y0) + 1);
    spans.push((y0, x0, last_col));
    spans.extend((y0 + 1..y1).map(|y| (y, 0, last_col)));
    spans.push((y1, 0, x1));
    spans
}

/// Where a grid reference is in relation to a viewport of `rows` rows.
///
/// The library answers `None` for a cell above the viewport and a row number past the last one for a cell below it.
fn viewport_edge(term: &Terminal<'_>, at: GridRef<'_>, rows: u16) -> Result<Edge> {
    Ok(match term.point_from_grid_ref(at, PointSpace::Viewport).map_err(eng)? {
        None => Edge::Above,
        Some(p) if p.y < u32::from(rows) => Edge::In(p.x, p.y as u16),
        Some(_) => Edge::Below,
    })
}

/// The most `select_next` and `select_prev` steps spent putting a lost selection back (see [`restore_selection`]).
const MAX_RESTORE_STEPS: usize = 4096;

/// The most matches all those steps together may walk: a step walks every match the search holds, so in a long list only
/// a few steps fit. About 0.3 s on the machine it was measured on.
const MAX_RESTORE_WORK: usize = 4_000_000;

/// The active search and what the engine knows about its selected match.
///
/// The library has no call that only reads the selected match: it comes with the step that selects it. So the engine
/// keeps track of whether the library holds one, because the same steps from no selection would select something else.
struct ActiveSearch {
    search: Search<'static>,
    /// The place in reading order (0 the oldest) of the current match as last seen, and the number of matches then, so
    /// that it can be put back when the library drops its selection (a resize does).
    memo: Option<(usize, usize)>,
    /// Per screen (main, alternate): the grid size at which the library was last seen holding a selected match there,
    /// `None` while it holds none. The library drops the match when the size it searched at changes.
    held: [Option<(u16, u16)>; 2],
    /// The selected match as the last step read it, so that a frame it still holds for makes no step.
    anchor: Option<Anchor>,
    /// How many matches the search held when it was last started: what output adds on top is measured from here.
    started_with: usize,
}

/// The selected match as a step last read it.
///
/// Reading it again takes two steps, and each step reads the screen and walks every match in the history. So the two
/// cells are kept and used again while the steps are known to give them: until output reaches the terminal, and after
/// output only for the match the library lists first (see [`Anchor::is_still_first`]). One match and a fixed number of
/// values, whatever the size of the history.
struct Anchor {
    screen: usize,
    size: (u16, u16),
    /// Follows the first cell of the match, so that it shows rows that moved under it (pruned or cleared above).
    first: TrackedGridRef<'static>,
    start: ScreenCell,
    end: ScreenCell,
    /// It is the match the library lists first, where every new search starts.
    listed_first: bool,
    /// Output has reached the terminal since that step.
    fed: bool,
}

impl Anchor {
    /// Whether the match is still where it was read, on the same screen at the same size.
    fn is_in_place(&self, screen: usize, size: (u16, u16)) -> Result<bool> {
        #[cfg(test)]
        if ALWAYS_STEP.with(StdCell::get) {
            return Ok(false);
        }
        if self.screen != screen || self.size != size {
            return Ok(false);
        }
        Ok(self.first.point(PointSpace::Screen).map_err(eng)?.map(|p| (p.x, p.y)) == Some(self.start))
    }

    /// Whether the library still has this match selected after output.
    ///
    /// Only asked for the match it listed first: whatever output does to the selection leaves it on the first entry
    /// of the list, or moves it away from these cells. No such rule holds further down the list. The library moves a
    /// selection near the screen to the first entry when output reaches a later page, and its list is not strictly in
    /// reading order there, so a match that did not move can change its number.
    fn is_still_first(
        &self,
        search: &Search<'static>,
        terminal: &Terminal<'static>,
        buf: &mut MatchBuffer,
    ) -> Result<bool> {
        if !self.listed_first {
            return Ok(false);
        }
        let Some(first) = search.matches(terminal, buf).map_err(eng)?.next() else { return Ok(false) };
        Ok(match_cells(terminal, &first)? == Some((self.start, self.end)))
    }
}

/// The first and last cell of a match in screen coordinates, `None` when the library cannot place them.
fn match_cells(terminal: &Terminal<'_>, found: &Selection<'_>) -> Result<Option<(ScreenCell, ScreenCell)>> {
    let cell = |at| -> Result<Option<ScreenCell>> {
        Ok(terminal.point_from_grid_ref(at, PointSpace::Screen).map_err(eng)?.map(|p| (p.x, p.y)))
    };
    Ok(cell(found.start())?.zip(cell(found.end())?))
}

/// The screen that is showing, as an index into [`ActiveSearch::held`].
fn screen_index(terminal: &Terminal<'_>) -> Result<usize> {
    Ok(usize::from(terminal.active_screen().map_err(eng)? == VtScreen::Alternate))
}

/// Put the selected match back after the library dropped it, and say whether one is selected now.
///
/// A resize clears the library's selected match although the matches themselves survive, and a find bar that shows
/// "- of 10" while the window is dragged is not what a search should do. `memo` is the place in reading order the
/// engine last saw and the number of matches then. A list at [`MAX_SEARCH_MATCHES`] has no fixed oldest end, so there
/// the place is counted from the newest match instead. The match is re-selected by stepping from whichever end of the list is nearer (`select_prev` from no
/// selection lands on the oldest match, `select_next` on the newest). A match list so long that this would take more
/// than [`MAX_RESTORE_STEPS`] steps, or walk more than [`MAX_RESTORE_WORK`] matches, is left alone: the current match
/// stays unset until the user moves.
///
/// Only called while the library holds no selection.
fn restore_selection(
    search: &mut Search<'static>,
    terminal: &Terminal<'static>,
    memo: Option<(usize, usize)>,
) -> Result<bool> {
    let Some((place, then)) = memo else { return Ok(false) };
    let total = search.total_matches().map_err(eng)?;
    if total == 0 {
        return Ok(false);
    }
    let place = if total.max(then) < MAX_SEARCH_MATCHES {
        place.min(total - 1)
    } else {
        // `None` when the match is older than every match the search holds now.
        match total.checked_sub(then.saturating_sub(place)) {
            Some(place) => place.min(total - 1),
            None => return Ok(false),
        }
    };
    let (from_oldest, from_newest) = (place + 1, total - place);
    let steps = from_oldest.min(from_newest);
    if steps > MAX_RESTORE_STEPS || steps.saturating_mul(total) > MAX_RESTORE_WORK {
        return Ok(false);
    }
    if from_oldest <= from_newest {
        for _ in 0..from_oldest {
            search.select_prev(terminal).map_err(eng)?;
        }
    } else {
        for _ in 0..from_newest {
            search.select_next(terminal).map_err(eng)?;
        }
    }
    Ok(true)
}

/// Catch `search` up with the terminal, as the library's `run` does, but read no further into the history once it
/// holds [`MAX_SEARCH_MATCHES`]. The first feed always happens: it brings the screen and the new output in.
fn catch_up(search: &mut Search<'static>, terminal: &Terminal<'static>) -> Result<()> {
    search.feed(terminal).map_err(eng)?;
    while search.total_matches().map_err(eng)? < MAX_SEARCH_MATCHES {
        match search.tick().map_err(eng)? {
            Status::Complete => break,
            Status::FeedRequired => search.feed(terminal).map_err(eng)?,
            _ => {}
        }
    }
    Ok(())
}

/// Make one step of the search and give the match it selected: its place in reading order (the library counts from the
/// newest match) and its cells. `None` when there is no match to select.
fn step<'t>(
    search: &mut Search<'static>,
    terminal: &'t Terminal<'static>,
    newer: bool,
) -> Result<Option<(usize, Selection<'t>)>> {
    #[cfg(test)]
    SEARCH_STEPS.with(|n| n.set(n.get() + 1));
    let total = search.total_matches().map_err(eng)?;
    let moved = if newer { search.select_prev(terminal) } else { search.select_next(terminal) }.map_err(eng)?;
    let Some(found) = moved else { return Ok(None) };
    let newest_first = found.index().map_err(eng)?;
    let Some(place) = total.checked_sub(newest_first + 1) else { return Ok(None) };
    Ok(Some((place, found.selection().map_err(eng)?)))
}

impl ActiveSearch {
    /// Catch up with the terminal, and start over once output has added [`MAX_SEARCH_MATCHES`] to the list: the library
    /// keeps every match it was fed, so this is what bounds the list while a program goes on writing.
    fn catch_up(&mut self, terminal: &mut Terminal<'static>) -> Result<()> {
        catch_up(&mut self.search, terminal)?;
        let total = self.search.total_matches().map_err(eng)?;
        if total <= self.started_with.max(MAX_SEARCH_MATCHES) + MAX_SEARCH_MATCHES {
            return Ok(());
        }
        let needle = self.search.needle().map_err(eng)?.unwrap_or_default().to_vec();
        // An equal needle keeps the results: the empty one in between is what drops them.
        self.search.set_needle(terminal, b"").map_err(eng)?;
        self.search.set_needle(terminal, &needle).map_err(eng)?;
        catch_up(&mut self.search, terminal)?;
        self.started_with = self.search.total_matches().map_err(eng)?;
        // The selection went with the results; `recover` puts it back, counted from the newest match as of now.
        self.memo = self.memo.map(|(place, _)| (place, total));
        self.held = [None; 2];
        self.anchor = None;
        Ok(())
    }

    /// Put a dropped selection back before it is read or stepped from.
    fn recover(&mut self, terminal: &Terminal<'static>, screen: usize, size: (u16, u16)) -> Result<()> {
        if self.held[screen] != Some(size) {
            self.held[screen] = None;
            if restore_selection(&mut self.search, terminal, self.memo)? {
                self.held[screen] = Some(size);
            }
        }
        Ok(())
    }

    /// Step the selection (see [`step`]) and remember what it landed on. The caller anchors the match it keeps.
    fn select<'t>(
        &mut self,
        terminal: &'t Terminal<'static>,
        screen: usize,
        size: (u16, u16),
        newer: bool,
    ) -> Result<Option<(usize, Selection<'t>)>> {
        self.anchor = None;
        let found = step(&mut self.search, terminal, newer)?;
        if let Some((place, _)) = &found {
            self.memo = Some((*place, self.search.total_matches().map_err(eng)?));
        }
        self.held[screen] = found.is_some().then_some(size);
        Ok(found)
    }

    /// Keep what a step just selected for the frames to come. Best effort: without it the next frame steps again.
    fn anchor(
        &mut self,
        terminal: &Terminal<'static>,
        screen: usize,
        size: (u16, u16),
        place: usize,
        selected: &Selection<'_>,
    ) -> Result<()> {
        let Some((start, end)) = match_cells(terminal, selected)? else { return Ok(()) };
        // The library takes the memory for a tracked cell from the terminal's bounded allocator, which images may have
        // filled: that costs the steps of the next frame, not the frame.
        let at = Point::Screen(PointCoordinate { x: start.0, y: start.1 });
        let Ok(first) = terminal.track_grid_ref(at) else { return Ok(()) };
        let listed_first = place + 1 == self.search.total_matches().map_err(eng)?;
        self.anchor = Some(Anchor { screen, size, first, start, end, listed_first, fed: false });
        Ok(())
    }

    /// The first and last cell of the selected match, `None` without one. Taken from the anchor while that holds; else
    /// one match older and back again, which ends where it started (the engine sets `Scroll::None`, so the viewport
    /// does not move).
    fn selected_cells(
        &mut self,
        terminal: &Terminal<'static>,
        screen: usize,
        size: (u16, u16),
        buf: &mut MatchBuffer,
    ) -> Result<Option<(ScreenCell, ScreenCell)>> {
        if let Some(anchor) = &mut self.anchor
            && anchor.is_in_place(screen, size)?
        {
            if !anchor.fed {
                return Ok(Some((anchor.start, anchor.end)));
            }
            if anchor.is_still_first(&self.search, terminal, buf)? {
                // The first entry is the newest in reading order: matches listed after it raise its place.
                let total = self.search.total_matches().map_err(eng)?;
                self.memo = total.checked_sub(1).map(|newest| (newest, total));
                anchor.fed = false;
                return Ok(Some((anchor.start, anchor.end)));
            }
        }
        self.recover(terminal, screen, size)?;
        if self.held[screen].is_none() || self.select(terminal, screen, size, false)?.is_none() {
            return Ok(None);
        }
        let Some((place, found)) = self.select(terminal, screen, size, true)? else { return Ok(None) };
        self.anchor(terminal, screen, size, place, &found)?;
        match_cells(terminal, &found)
    }
}

/// The first row of the viewport that shows `selected` centred, `None` when its first row is already on the viewport.
fn reveal_top(terminal: &Terminal<'_>, selected: &Selection<'_>) -> Result<Option<usize>> {
    let rows_u16 = terminal.rows().map_err(eng)?;
    let rows = usize::from(rows_u16);
    let start = selected.start();
    if matches!(viewport_edge(terminal, start, rows_u16)?, Edge::In(..)) {
        return Ok(None);
    }
    let Some(at) = terminal.point_from_grid_ref(start, PointSpace::Screen).map_err(eng)? else { return Ok(None) };
    // A match near the end must not be centred past the last page.
    let last_top = terminal.total_rows().map_err(eng)?.saturating_sub(rows);
    Ok(Some((at.y as usize).saturating_sub(rows / 2).min(last_top)))
}

/// The plain text of `selection` as a person copies it: soft wraps joined, trailing blanks trimmed, no styles, links or
/// other state. Every option is set here, because the library's defaults are not these.
fn plain_text(terminal: &Terminal<'static>, selection: Selection<'_>) -> Result<Bytes<'static>> {
    let mut formatter = Formatter::new(terminal).map_err(eng)?;
    formatter
        .set_format(Format::Plain)
        .map_err(eng)?
        .set_selection(Some(selection))
        .map_err(eng)?
        .set_unwrap(true)
        .map_err(eng)?
        .set_trim(true)
        .map_err(eng)?
        .set_extras(Extras::NONE)
        .map_err(eng)?;
    formatter.format_alloc(None).map_err(eng)
}

/// What the terminal calls while it parses program output, resizes or pastes.
///
/// The callbacks run synchronously inside those calls, and a panic inside one aborts the process: only plain pushes
/// here, no unwrap, and a failed borrow cannot happen because the engine is single-threaded and the buffers are not
/// borrowed across a library call. Deliberately not registered: the clipboard callbacks (OSC 52 stays inert, and the
/// read callback would turn on Kitty paste events). Title reports stay disabled (a program could put text into its own
/// input with them).
struct EngineEffects {
    /// Bytes the terminal wants written to the PTY.
    replies: Rc<RefCell<Vec<u8>>>,
    /// See [`GhosttyEngine::reply_cap`].
    reply_cap: Rc<StdCell<Option<usize>>>,
    events: Rc<RefCell<Vec<EngineEvent>>>,
}

impl OnPtyWrite for EngineEffects {
    fn on_pty_write<'t>(&mut self, _terminal: &'t Terminal<'_>, data: &'t [u8]) {
        // The engine refuses the Kitty clipboard protocol (OSC 5522) by itself, and the refusal repeats the request's
        // `id` key: about 500 characters of the program's own text would come back as input. The clipboard is inert (see
        // above), so the program gets no answer, exactly as for an OSC 52 read.
        if data.starts_with(b"\x1b]5522;") {
            return;
        }
        let mut buf = self.replies.borrow_mut();
        match self.reply_cap.get() {
            // Whole replies only: a truncated sequence would corrupt what the program reads next.
            Some(limit) if buf.len() + data.len() > limit => {}
            _ => buf.extend_from_slice(data),
        }
    }
}

/// XTWINOPS 14, 16 and 18 t: answered from the terminal's own geometry. Without this callback the library stays silent.
impl OnSize for EngineEffects {
    fn on_size(&mut self, t: &Terminal<'_>) -> Option<SizeReportSize> {
        let (cols, rows) = (t.cols().ok()?, t.rows().ok()?);
        let (w, h) = (t.width_px().ok()?, t.height_px().ok()?);
        Some(SizeReportSize {
            rows,
            columns: cols,
            cell_width: if cols > 0 { w / u32::from(cols) } else { 0 },
            cell_height: if rows > 0 { h / u32::from(rows) } else { 0 },
        })
    }
}

/// Title (OSC 0 and 2): a program-controlled string, sanitised here at the boundary (length cap, nothing that hides or
/// reorders text) before anything else sees it.
impl OnTitleChanged for EngineEffects {
    fn on_title_changed(&mut self, t: &Terminal<'_>) {
        if let Ok(title) = t.title() {
            push_event(&self.events, EngineEvent::Title(sanitize_program_bytes(title)));
        }
    }
}

/// Working directory (OSC 7): a path, so only control characters are removed, with the same length cap as the title.
impl OnPwdChanged for EngineEffects {
    fn on_pwd_changed(&mut self, t: &Terminal<'_>) {
        if let Ok(pwd) = t.pwd() {
            push_event(&self.events, EngineEvent::Pwd(sanitize_program_path(pwd)));
        }
    }
}

/// The bell (BEL) is an event too: a plain push, folded when it repeats; the pane gates it
/// ([`crate::attention::Gate`]) and the window shows it as a mark on the tab (docs/design.md 6.23).
impl OnBell for EngineEffects {
    fn on_bell(&mut self, _terminal: &Terminal<'_>) {
        push_event(&self.events, EngineEvent::Bell);
    }
}

/// The most cells a word motion looks at before it gives up and leaves the cursor where it is.
const MAX_COPY_SCAN: usize = 1 << 16;

/// A cell in screen coordinates: the column and the row counted from the top of the scrollback.
type ScreenCell = (u16, u32);

/// The cell after `at` in reading order, `None` at the very last cell.
fn next_cell(at: ScreenCell, cols: u16, last_row: u32) -> Option<ScreenCell> {
    let (x, y) = at;
    if x.saturating_add(1) < cols {
        Some((x + 1, y))
    } else if y < last_row {
        Some((0, y + 1))
    } else {
        None
    }
}

/// The cell before `at` in reading order, `None` at the very first cell.
fn prev_cell(at: ScreenCell, cols: u16) -> Option<ScreenCell> {
    let (x, y) = at;
    if x > 0 {
        Some((x - 1, y))
    } else if y > 0 {
        Some((cols.saturating_sub(1), y - 1))
    } else {
        None
    }
}

/// Copy mode: the keyboard cursor is the end of the terminal's own selection, which the library keeps attached to
/// the text, so output and scrolling never move it off what it points at.
#[derive(Clone, Copy, Debug)]
struct CopyModeState {
    /// Motions extend the selection from the anchor; otherwise the selection is the one cell under the cursor.
    selecting: bool,
}

/// [`TerminalEngine`] backed by `libghostty-vt`.
pub struct GhosttyEngine {
    terminal: Terminal<'static>,
    /// The active search, from a non-empty needle until `Clear`. It borrows nothing: the terminal is passed to every
    /// call that needs it, and either may be dropped first.
    search: Option<ActiveSearch>,
    /// Storage for the matches of one update, reused so a frame does not allocate.
    match_buf: MatchBuffer,
    /// `Some` while copy mode is active.
    copy: Option<CopyModeState>,
    render: RenderState<'static>,
    rows_iter: RowIterator<'static>,
    cells_iter: CellIterator<'static>,
    /// Bytes the terminal wants written to the PTY: query replies and paste output.
    replies: Rc<RefCell<Vec<u8>>>,
    /// While `Some`, the reply buffer refuses whole replies that would grow it past the limit. Set around
    /// `vt_write` only, so what `paste` writes is never cut.
    reply_cap: Rc<StdCell<Option<usize>>>,
    encoder: key::Encoder<'static>,
    key_event: key::Event<'static>,
    mouse_encoder: mouse::Encoder<'static>,
    mouse_event: mouse::Event<'static>,
    /// The cell size in device pixels as the last `resize` told it, `(0, 0)` while unknown.
    cell_px: (u32, u32),
    /// The buttons held down, as `BUTTON_*` bits. Kept here so that button-event tracking and the any-button state
    /// of the encoder are right without the caller supplying them, and so that a lost release cannot outlive the
    /// program's own interest in the mouse.
    buttons: u8,
    /// The cell of the last mouse report, for dropping a motion that stays inside one cell. Kept here and not in the
    /// library's encoder: that one forgets it whenever the options are set from the terminal, which has to happen
    /// for every event because the program may change its modes between any two of them.
    last_cell: Option<(u32, u32)>,
    option_as_alt: bool,
    /// The next `update` reports every row and tells the consumer to start over: true at the start and after
    /// `request_full`.
    force_full: bool,
    /// The grid size at the previous `update`, so that a size change resets the consumer even when libghostty
    /// reports nothing.
    last_size: Option<(u16, u16)>,
    /// The selected column range `(x0, x1)` of every viewport row, as libghostty last reported it for that row.
    ///
    /// A partial pass visits only dirty rows, so the cache is what makes `Update.selection` complete: a row that did
    /// not change keeps its range. Setting or clearing a selection, scrolling and resizing are full passes that
    /// refresh every row.
    sel_cache: Vec<Option<(u16, u16)>>,
    /// Titles and working directories the program set since the last `take_events`, already sanitised.
    events: Rc<RefCell<Vec<EngineEvent>>>,
    /// Reads the `D` marks of OSC 133 with their status from the program's bytes: the library reports no status.
    command_marks: CommandMarks,
    /// Reads the image list of the render state.
    image_iter: ImageIterator<'static>,
    /// The image-list generation and the cell size at the last time the list was read: the list is read again only when
    /// one of them differs, so a frame without image changes costs one integer compare.
    last_images: Option<(u64, (u32, u32))>,
    /// The allocator of `terminal`: its live bytes and its bound.
    image_alloc: &'static BoundedAlloc,
    /// Keeps the call of [`TerminalEngine::watch_image_pressure`] alive as long as the engine.
    pressure_nudge: Option<std::sync::Arc<images::Nudge>>,
    /// The image limit this engine was made with, which a drop of the stored pictures puts back.
    image_bytes: u64,
    /// How many refusals the allocator had counted at the last drop of the stored pictures (or at the start).
    refused_seen: usize,
    /// How long the slow slices of input took while pictures were stored, less the quick time since.
    image_time: images::ImageTime,
    /// Whether `image_time` is asked at all; only tests turn it off.
    image_time_on: bool,
    /// When the last call of `feed` ended, for the quiet time that `image_time` is told about.
    fed_at: Option<Instant>,
    /// A drop of the stored pictures could not put the limit back (or could not lower it): the pane keeps pictures off
    /// by holding the limit at 0, and never leaves it at the default.
    images_off: bool,
    /// Whether [`TerminalEngine::tick_images`] moves animations on; the page turns it off for people who asked for less
    /// motion.
    animation: bool,
    /// How many refusals the process cap had counted when `feed` last looked (or at the start).
    process_refused_seen: usize,
    /// The engine's place in the process count of picture memory. The last field, so that the terminal has given its
    /// memory back before the engine stops being counted.
    _member: ProcessMember,
}

/// What the engine lets a program's images use, as the terminal reports it back. The three media are how a program can
/// name data outside the stream: a file, a temporary file and shared memory. All three are refused by every engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageLimits {
    /// The most bytes of decoded pixels one screen keeps; 0 means the protocol is off.
    pub storage_bytes: u64,
    /// A program may name a file (`t=f`).
    pub from_file: bool,
    /// A program may name a temporary file (`t=t`).
    pub from_temp_file: bool,
    /// A program may name shared memory (`t=s`).
    pub from_shared_memory: bool,
}

impl GhosttyEngine {
    /// An engine with the default image memory of 64 MiB ([`DEFAULT_IMAGE_BYTES`]).
    pub fn new(cols: u16, rows: u16, max_scrollback: usize) -> Result<Self> {
        Self::with_image_limit(cols, rows, max_scrollback, DEFAULT_IMAGE_BYTES)
    }

    /// An engine whose Kitty graphics memory is `image_bytes` of decoded pixels per screen (the main and the alternate
    /// screen each hold that much). 0 turns the protocol off: nothing is stored and the terminal does not answer, which
    /// is how a program learns that there is no graphics support. When the limit is reached the library evicts the
    /// oldest images that are not shown first; an image bigger than the limit is refused with an error reply.
    ///
    /// All engines of the process together are bounded too, see [`images::image_process_cap`].
    ///
    /// Whatever the limit, a program cannot make the engine read a file, a temporary file or shared memory (direct
    /// transmission only), one escape sequence is bounded at [`KITTY_APC_MAX_BYTES`], and a PNG is decoded by the
    /// bounded decoder of [`images`].
    ///
    /// Memory: every engine leaks its allocator (the byte counter and the library's handle to it, about 64 bytes), because
    /// the terminal borrows it for `'static`. A process that makes an engine for every pane it ever opens therefore grows
    /// by that much per pane for its whole life; engines are made once per pane, never per frame.
    pub fn with_image_limit(cols: u16, rows: u16, max_scrollback: usize, image_bytes: u64) -> Result<Self> {
        // Before the first terminal of the process exists (the decoder hook is process-global).
        if !images::ensure_png_decoder() {
            return Err(Error::Engine("the PNG decoder could not be installed".into()));
        }
        ensure_pinned_engine()?;
        // Before the terminal allocates: the process cap follows this limit, and a failure below leaves the count again.
        let member = ProcessMember::join(image_bytes);
        // The terminal's allocator counts what the library holds for images and refuses a request that would take it past
        // the bound (see [`BoundedAlloc`]). It must live as long as the terminal, and the terminal borrows it for
        // `'static`, so it is leaked: about 64 bytes per engine for the life of the process (said in the doc of
        // `with_image_limit`). Freeing it would need a self-referential struct or `unsafe` that the borrow checker cannot
        // check, for a few bytes per pane.
        let image_alloc: &'static BoundedAlloc =
            Box::leak(Box::new(BoundedAlloc::new(images::image_memory_cap(image_bytes))));
        let vt_alloc: &'static Allocator<'static> = Box::leak(Box::new(Allocator::from(image_alloc)));
        let mut terminal = Terminal::new_in(vt_alloc, cols, rows).map_err(eng)?;
        // Kitty graphics: the limits are set before the first byte arrives and none of the results is ignored. The
        // three media that name data outside the stream are refused (the library's defaults, said out loud so that a
        // library bump cannot widen them), and the result is read back below.
        terminal.set_kitty_image_storage_limit(Some(image_bytes)).map_err(eng)?;
        terminal.set_kitty_image_from_file_allowed(false).map_err(eng)?;
        terminal.set_kitty_image_temp_file_dir(None).map_err(eng)?;
        terminal.set_kitty_image_from_shared_mem_allowed(false).map_err(eng)?;
        terminal.set_apc_max_bytes_kitty(Some(KITTY_APC_MAX_BYTES)).map_err(eng)?;
        // libghostty-vt has two scrollback limits, lines and bytes, and the first one reached wins. A fresh terminal has
        // a byte limit of only 10 000 bytes (about 1 000 rows at 80 columns), which cut every pane to that whatever
        // `max_scrollback` said. The line limit is the promise to the person and what bounds ordinary text. The byte
        // limit is the bound for rows that a program packs with combining marks, styles and links: such a row takes many
        // times the memory of a plain one, and the lines alone do not see it. `None` is not "no limit": it restores the
        // 10 000-byte default.
        terminal.set_scrollback_max_bytes(Some(scrollback_byte_budget(max_scrollback))).map_err(eng)?;
        terminal.set_scrollback_max_lines(Some(max_scrollback)).map_err(eng)?;
        // Grapheme clustering (mode 2027) is off in a fresh libghostty terminal: every code point of a ZWJ family or a
        // flag gets a cell of its own, so the layout disagrees with Unicode. It is on from the start here, as the
        // default that a reset (RIS) returns to; a program can still switch it off and DECRQM reports the truth
        //.
        terminal.set_default_mode(Mode::GRAPHEME_CLUSTER, true).map_err(eng)?;
        let replies: Rc<RefCell<Vec<u8>>> = Rc::default();
        let reply_cap: Rc<StdCell<Option<usize>>> = Rc::default();
        let events: Rc<RefCell<Vec<EngineEvent>>> = Rc::default();
        terminal
            .register_effects(EngineEffects {
                replies: replies.clone(),
                reply_cap: reply_cap.clone(),
                events: events.clone(),
            })
            .map_err(eng)?
            .with_on_pty_write()
            .map_err(eng)?
            .with_on_size()
            .map_err(eng)?
            .with_on_title_changed()
            .map_err(eng)?
            .with_on_pwd_changed()
            .map_err(eng)?
            .with_on_bell()
            .map_err(eng)?;
        let engine = Self {
            terminal,
            render: RenderState::new().map_err(eng)?,
            rows_iter: RowIterator::new().map_err(eng)?,
            cells_iter: CellIterator::new().map_err(eng)?,
            replies,
            reply_cap,
            encoder: key::Encoder::new().map_err(eng)?,
            key_event: key::Event::new().map_err(eng)?,
            mouse_encoder: mouse::Encoder::new().map_err(eng)?,
            mouse_event: mouse::Event::new().map_err(eng)?,
            cell_px: (0, 0),
            buttons: 0,
            last_cell: None,
            option_as_alt: false,
            force_full: true,
            last_size: None,
            sel_cache: Vec::new(),
            events,
            command_marks: CommandMarks::new(),
            search: None,
            match_buf: MatchBuffer::new(),
            copy: None,
            image_iter: ImageIterator::new().map_err(eng)?,
            last_images: None,
            image_alloc,
            pressure_nudge: None,
            image_bytes,
            refused_seen: 0,
            image_time: images::ImageTime::default(),
            image_time_on: true,
            fed_at: None,
            images_off: false,
            animation: true,
            process_refused_seen: images::process_image_memory().refused,
            _member: member,
        };
        // Fail closed: an engine whose terminal still allows a medium is not handed out.
        let limits = engine.image_limits()?;
        if limits.from_file || limits.from_temp_file || limits.from_shared_memory || limits.storage_bytes != image_bytes {
            return Err(Error::Engine(format!("the terminal did not take the image limits: {limits:?}")));
        }
        Ok(engine)
    }

    /// The image limits the terminal reports back (what is in force, not what was asked for).
    pub fn image_limits(&self) -> Result<ImageLimits> {
        Ok(ImageLimits {
            storage_bytes: self.terminal.kitty_image_storage_limit().map_err(eng)?,
            from_file: self.terminal.is_kitty_image_from_file_allowed().map_err(eng)?,
            from_temp_file: self.terminal.kitty_image_temp_file_dir().map_err(eng)?.is_some(),
            from_shared_memory: self.terminal.is_kitty_image_from_shared_mem_allowed().map_err(eng)?,
        })
    }

    /// What the terminal's allocator holds for images right now, its peak, its bound and the number of requests it has
    /// refused. The bound is the most a program can make this engine hold for images; see [`images::image_memory_cap`].
    pub fn image_memory(&self) -> ImageMemory {
        self.image_alloc.memory()
    }

    /// Drop every stored picture, animation frame and placement of both screens, and let the program go on: the limit is
    /// lowered to 0, which the library answers by deleting what it holds for pictures, and put back at once.
    ///
    /// The engine does this by itself between two slices of `feed` when the pane's allocator has refused a request since
    /// the last drop (a flood of tiny pictures, frames or placements, which the byte limit does not see, has filled the
    /// pane's cap), when the small allocations pass [`images::image_small_budget`], when the process is full and the pane
    /// holds more than its share ([`images::needs_process_relief`]), or when slices that arrive while pictures are stored
    /// keep the engine busy for too long ([`images::ImageTime`]); it is public so that tests can measure it. Nothing is
    /// written into the stream, so it cannot corrupt a sequence that is half fed: a transmission that is still open stays
    /// open. It never panics. When the limit cannot be lowered or put back the pane keeps pictures off
    /// (the limit stays at 0 and every later transmission is refused), and [`ImageMemory::relief_failed`] says so.
    pub fn relieve_images(&mut self) {
        let lowered = self.terminal.set_kitty_image_storage_limit(Some(0)).is_ok();
        let restored = lowered && self.terminal.set_kitty_image_storage_limit(Some(self.image_bytes)).is_ok();
        if !restored {
            self.images_off = true;
            // Never leave the default in force after a failure; the next feed tries again.
            let _ = self.terminal.set_kitty_image_storage_limit(Some(0));
        }
        self.image_alloc.note_relief(!restored);
        self.refused_seen = self.image_alloc.memory().refused;
    }

    /// Turn the time budget of the pictures ([`images::ImageTime`]) off or on again. It is public for the tests of the memory
    /// bounds: they store tens of thousands of pictures, which reaches the time budget first. Nothing else calls it.
    pub fn set_image_time_budget(&mut self, on: bool) {
        self.image_time_on = on;
        self.image_time = images::ImageTime::default();
    }

    /// Whether a failed drop of the pictures has turned the pane's pictures off (see [`GhosttyEngine::relieve_images`]).
    pub fn images_are_off(&self) -> bool {
        self.images_off
    }

    /// The generation of the stored image `id` on the screen that is showing, `None` when there is no such image or
    /// its pixels are still on the way.
    pub fn image_generation(&self, id: u32) -> Option<u64> {
        let graphics = self.terminal.kitty_graphics().ok()?;
        let image = graphics.image(id)?;
        image.data().ok()??;
        image.generation().ok()
    }

    /// The selection the engine's command marks make of the command output that contains `screen_row`, as a snapshot
    /// that is not installed as the terminal's selection. `None` for a row past the end and for a row that is not part
    /// of any command's output (text without marks included).
    fn output_selection(&self, screen_row: u32) -> Result<Option<Selection<'_>>> {
        let total = self.terminal.total_rows().map_err(eng)?;
        if screen_row as usize >= total {
            return Ok(None);
        }
        let at = self.screen_ref((0, screen_row))?;
        self.terminal.select_output(at).map_err(eng)
    }

    /// The output of the command at `screen_row`, as plain text, at most `max_bytes` bytes (the tail is kept, cut on
    /// a character boundary).
    ///
    /// `screen_row` counts from the top of the scrollback and the column is always 0, so the answer does not depend
    /// on how far the user has scrolled. The region is whatever the program's OSC 133 marks declare: the text is
    /// untrusted program output and may be forged or hidden by the program. Nothing is sanitised or redacted here;
    /// that belongs to the context gate of the caller. Soft-wrapped lines are joined and trailing blanks trimmed.
    /// `None` when `max_bytes` is 0, the row is past the end, or the row is not part of any command's output. The
    /// user's selection is neither read nor changed. The call belongs to the engine's own thread (the engine is not
    /// `Send`); the library allocation is bounded by the scrollback limit and the returned string by `max_bytes`.
    pub fn output_at(&self, screen_row: u32, max_bytes: usize) -> Result<Option<String>> {
        if max_bytes == 0 {
            return Ok(None);
        }
        // A snapshot: it is not installed as the terminal's selection.
        let Some(sel) = self.output_selection(screen_row)? else {
            return Ok(None);
        };
        let bytes = plain_text(&self.terminal, sel)?;
        let text = String::from_utf8_lossy(bytes.as_ref());
        let text = text.trim_end_matches('\n');
        if text.is_empty() {
            return Ok(None);
        }
        Ok(Some(cap_tail(text.to_owned(), max_bytes)))
    }
}

/// A writer for the formatter that holds at most `max` bytes: the byte that would pass the bound is refused, so the
/// formatter stops and memory never grows with the size of a terminal that holds a hostile amount of text.
struct BoundedSink {
    bytes: Vec<u8>,
    max: usize,
    over: bool,
}

impl std::io::Write for BoundedSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.bytes.len() + buf.len() > self.max {
            self.over = true;
            return Err(std::io::Error::other("snapshot over its bound"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl GhosttyEngine {
    /// The VT bytes of the last `tail_rows` scrolled-off rows and the screen, see [`TerminalEngine::snapshot_vt`].
    ///
    /// The library's formatter takes a selection and writes exactly its cells with their styles and links, so the range is
    /// one selection from the first wanted scrollback row to the last cell of the screen; nothing is walked or rebuilt by
    /// hand, and if a library bump changes what such a selection carries the equality tests of the byte bridge fail first.
    /// Two things are set on top of what the formatter does by itself:
    ///
    /// - Soft-wrapped lines are written unwrapped. Otherwise every wrapped row would end in a line feed, the client would
    ///   see hard line ends where the program wrote one long line, and text read back from it (a copy, a search) would break
    ///   where the pane's own does not. A client of the same width wraps the line again at the same cell and marks it wrapped.
    /// - The cursor shape (DECSCUSR) is appended: the formatter carries the position, the blinking and the visibility but
    ///   not the shape. A block, which is what a fresh terminal has, is left unsaid.
    ///
    /// The palette is not carried: the colours of a theme belong to the engine that draws them, and a cell that names a
    /// palette entry keeps naming it. The range is clamped to the rows that exist, and the active screen is the one that is
    /// written: while a full-screen program runs on the alternate screen, that is the screen that is carried (it has no
    /// scrollback) and the main screen behind it is not.
    fn snapshot_vt_range(&mut self, tail_rows: usize, max_bytes: usize) -> Result<Vec<u8>> {
        let (cols, rows) = (self.terminal.cols().map_err(eng)?, self.terminal.rows().map_err(eng)?);
        if cols == 0 || rows == 0 {
            return Err(Error::Engine("the terminal has no cells".into()));
        }
        // The shape of the cursor is known to the render state only. Updating it marks nothing as shown: the frame
        // that the next `update` builds is the one it would have been (`screen` does the same).
        let (shape, blinking) = {
            let snapshot = self.render.update(&self.terminal).map_err(eng)?;
            let cursor = snapshot.cursor().map_err(eng)?;
            (cursor.visual_style, cursor.blinking)
        };
        // Clamped to the rows that exist; the active screen starts at `scrollback` in screen coordinates.
        let scrollback = self.terminal.scrollback_rows().map_err(eng)?;
        let first = u32::try_from(scrollback - tail_rows.min(scrollback)).map_err(|_| Error::Engine("too many rows".into()))?;
        let start = self.screen_ref((0, first))?;
        let end = self
            .terminal
            .grid_ref(Point::Active(PointCoordinate { x: cols - 1, y: u32::from(rows) - 1 }))
            .map_err(eng)?;
        let range = Selection::new(&self.terminal, start, end, false);
        // Every option is set: the library's defaults trim the rows and carry the palette.
        let carried = Extras::MODES
            | Extras::SCROLLING_REGION
            | Extras::TABSTOPS
            | Extras::PWD
            | Extras::KEYBOARD
            | Extras::CURSOR
            | Extras::STYLE;
        let mut formatter = Formatter::new(&self.terminal).map_err(eng)?;
        formatter
            .set_format(Format::Vt)
            .map_err(eng)?
            .set_selection(Some(range))
            .map_err(eng)?
            .set_unwrap(true)
            .map_err(eng)?
            .set_trim(false)
            .map_err(eng)?
            .set_extras(carried)
            .map_err(eng)?;
        let mut sink = BoundedSink { bytes: Vec::new(), max: max_bytes, over: false };
        // SAFETY: the sink only appends to its own buffer; it never reaches the formatter or the terminal.
        let written = unsafe { formatter.format_write(&mut sink) };
        if sink.over {
            return Err(Error::Engine(format!("the snapshot is larger than {max_bytes} bytes")));
        }
        written.map_err(eng)?;
        let mut bytes = sink.bytes;
        let base = match shape {
            VtCursorStyle::Underline => Some(3),
            VtCursorStyle::Bar => Some(5),
            _ => None,
        };
        if let Some(base) = base {
            // Odd is blinking, even steady.
            let command = format!("\x1b[{} q", base + u8::from(!blinking));
            if bytes.len() + command.len() > max_bytes {
                return Err(Error::Engine(format!("the snapshot is larger than {max_bytes} bytes")));
            }
            bytes.extend_from_slice(command.as_bytes());
        }
        Ok(bytes)
    }
}

impl GhosttyEngine {
    /// The viewport point of a cell, with both coordinates clamped into the grid.
    ///
    /// Coordinates come from the webview and are never trusted; libghostty is only called with points inside the
    /// grid.
    fn clamped_point(&self, x: u16, y: u16) -> Result<Point> {
        let cols = self.terminal.cols().map_err(eng)?;
        let rows = self.terminal.rows().map_err(eng)?;
        Ok(Point::Viewport(PointCoordinate {
            x: x.min(cols.saturating_sub(1)),
            y: u32::from(y.min(rows.saturating_sub(1))),
        }))
    }

    /// The copy cursor on the viewport; `None` outside copy mode and when the cursor is scrolled out of sight.
    fn copy_cursor_in_viewport(&self) -> Result<Option<(u16, u16)>> {
        if self.copy.is_none() {
            return Ok(None);
        }
        let Some(selection) = self.terminal.selection().map_err(eng)? else { return Ok(None) };
        let rows = self.terminal.rows().map_err(eng)?;
        Ok(match viewport_edge(&self.terminal, selection.end(), rows)? {
            Edge::In(x, y) => Some((x, y)),
            Edge::Above | Edge::Below => None,
        })
    }

    /// The state of the active search, `None` without one, as the library and the engine last saw it: callers that
    /// need it current have run the search first.
    fn search_state(&self) -> Result<Option<SearchState>> {
        let Some(active) = &self.search else { return Ok(None) };
        let total = active.search.total_matches().map_err(eng)?;
        let size = self.size()?;
        let held = active.held[screen_index(&self.terminal)?] == Some(size);
        let current = active.memo.map(|(place, _)| place).filter(|place| held && *place < total);
        Ok(Some(SearchState { total, current }))
    }

    /// Catch the search up with the terminal and read the matches that are on the viewport.
    ///
    /// Done before the render state is read, so the terminal borrows never overlap. The library lists matches page
    /// by page, so the list can reach past the viewport; every match is converted to viewport rows and clipped.
    fn search_view(&mut self) -> Result<(Vec<MatchSpan>, Option<SearchState>)> {
        let size = self.size()?;
        let (cols, rows) = size;
        let screen = screen_index(&self.terminal)?;
        let Some(active) = self.search.as_mut() else { return Ok((Vec::new(), None)) };
        // Output, resizes and screen switches reach the search only through a feed; this feeds and ticks until the
        // search has caught up with the terminal or holds as many matches as it keeps.
        active.catch_up(&mut self.terminal)?;
        let selected = match active.selected_cells(&self.terminal, screen, size, &mut self.match_buf)? {
            Some((start, end)) => {
                let edge = |(x, y): ScreenCell| {
                    let at = self.terminal.grid_ref(Point::Screen(PointCoordinate { x, y })).map_err(eng)?;
                    viewport_edge(&self.terminal, at, rows)
                };
                Some((edge(start)?, edge(end)?))
            }
            None => None,
        };
        let mut spans = Vec::new();
        for found in active.search.viewport_matches(&self.terminal, &mut self.match_buf).map_err(eng)? {
            let edges = (
                viewport_edge(&self.terminal, found.start(), rows)?,
                viewport_edge(&self.terminal, found.end(), rows)?,
            );
            let is_current = selected == Some(edges);
            spans.extend(
                match_spans(edges.0, edges.1, cols, rows)
                    .into_iter()
                    .map(|(y, x0, x1)| MatchSpan { y, x0, x1, current: is_current }),
            );
        }
        spans.sort_by_key(|m| (m.y, m.x0));
        Ok((spans, self.search_state()?))
    }

    /// The grid reference of a screen cell.
    fn screen_ref(&self, at: ScreenCell) -> Result<GridRef<'_>> {
        self.terminal.grid_ref(Point::Screen(PointCoordinate { x: at.0, y: at.1 })).map_err(eng)
    }

    /// A reference converted to screen coordinates; `None` when the library cannot place it.
    fn screen_point(&self, at: GridRef<'_>) -> Result<Option<ScreenCell>> {
        let point = self.terminal.point_from_grid_ref(at, PointSpace::Screen).map_err(eng)?;
        Ok(point.map(|p| (p.x, p.y)))
    }

    /// The last row of the screen, counting the scrollback.
    fn last_screen_row(&self) -> Result<u32> {
        let total = self.terminal.total_rows().map_err(eng)?;
        Ok(u32::try_from(total.saturating_sub(1)).unwrap_or(u32::MAX))
    }

    /// Whether a cell shows nothing: never written, or a blank. A spacer half of a wide character counts as blank,
    /// its head cell is the one with text.
    fn cell_is_blank(&self, at: ScreenCell) -> Result<bool> {
        let cell = self.screen_ref(at)?.cell().map_err(eng)?;
        if !cell.has_text().map_err(eng)? {
            return Ok(true);
        }
        Ok(cell.codepoint().map_err(eng)?.is_whitespace())
    }

    /// The text of the screen cells from `from` to `to` as a bounded read.
    ///
    /// A linear read runs from `from` to `to` in reading order, a rectangle takes the columns between the two corners
    /// on every row. Only `grid_ref` reads are used: the selection, the scroll position and the render state are not
    /// touched, so the next frame is what it would have been without the read. Rows past the row and cell budget are
    /// left out (the tail of the range is kept for [`Cut::KeepTail`], the head for [`Cut::KeepHead`]) and the result
    /// says so.
    fn read_cells(
        &self,
        from: ScreenCell,
        to: ScreenCell,
        rectangle: bool,
        cut: Cut,
        max_bytes: usize,
    ) -> Result<Option<TextRead>> {
        let cols = self.terminal.cols().map_err(eng)?;
        let to = (to.0, to.1.min(self.last_screen_row()?));
        if cols == 0 || from.1 > to.1 {
            return Ok(None);
        }
        let last_col = cols - 1;
        let (mut first_row, mut last_row) = (from.1, to.1);
        let (mut first_col, mut end_col) = (from.0.min(last_col), to.0.min(last_col));
        let (rect_left, rect_right) = (first_col.min(end_col), first_col.max(end_col));
        let wanted = to.1 - from.1 + 1;
        let allowed = rows_within_budget(cols, wanted);
        let mut builder = TextBuilder::new(cut);
        let visibility = Visibility::new(&self.terminal)?;
        if allowed < wanted {
            builder.mark_truncated();
            match cut {
                Cut::KeepTail => {
                    first_row = to.1 + 1 - allowed;
                    first_col = 0;
                }
                Cut::KeepHead => {
                    last_row = from.1 + allowed - 1;
                    end_col = last_col;
                }
            }
        }
        for y in first_row..=last_row {
            let (x0, x1) = if rectangle {
                (rect_left, rect_right)
            } else {
                (if y == first_row { first_col } else { 0 }, if y == last_row { end_col } else { last_col })
            };
            for x in x0..=x1 {
                let at = self.screen_ref((x, y))?;
                match cell_text(&at)? {
                    CellText::Skip => {}
                    CellText::Blank => builder.blank(),
                    CellText::Text { text, styled } => {
                        let hidden = if styled { visibility.hides(&at)? } else { visibility.plain_hidden };
                        builder.cell(&text, hidden);
                    }
                }
            }
            // The last row ends the text; a rectangle never joins rows.
            let wrapped = !rectangle && y != last_row && self.screen_ref((0, y))?.row().map_err(eng)?.is_wrapped().map_err(eng)?;
            builder.end_row(wrapped);
        }
        Ok(builder.finish(max_bytes))
    }

    /// The semantic content of the first cell with text on a row; `None` for a blank row.
    fn first_text_content(&self, y: u32) -> Result<Option<CellSemanticContent>> {
        for x in 0..self.terminal.cols().map_err(eng)? {
            if !self.cell_is_blank((x, y))? {
                return Ok(Some(self.screen_ref((x, y))?.cell().map_err(eng)?.semantic_content().map_err(eng)?));
            }
        }
        Ok(None)
    }

    /// A row inside the output of the last command: the bottom-most row that is not blank and not part of a prompt
    /// or of the input line. A prompt of several lines may mark only its first line at row level, so a row whose
    /// first text is marked as prompt or input does not count either. At most [`MAX_MARK_SCAN`] rows are looked at.
    fn last_output_row(&self) -> Result<Option<u32>> {
        let last = self.last_screen_row()?;
        for y in (last.saturating_sub(MAX_MARK_SCAN)..=last).rev() {
            let row = self.screen_ref((0, y))?.row().map_err(eng)?;
            if matches!(row.semantic_prompt().map_err(eng)?, RowSemanticPrompt::Prompt | RowSemanticPrompt::Continuation) {
                continue;
            }
            match self.first_text_content(y)? {
                None | Some(CellSemanticContent::Prompt | CellSemanticContent::Input) => {}
                Some(CellSemanticContent::Output) => return Ok(Some(y)),
            }
        }
        Ok(None)
    }

    /// The last row at or above `from` that shows text, looking at most one screenful up; `None` when they are all
    /// blank.
    fn last_text_row(&self, from: u32) -> Result<Option<u32>> {
        let cols = self.terminal.cols().map_err(eng)?;
        let rows = u32::from(self.terminal.rows().map_err(eng)?);
        for y in (from.saturating_sub(rows.saturating_sub(1))..=from).rev() {
            for x in 0..cols {
                if !self.cell_is_blank((x, y))? {
                    return Ok(Some(y));
                }
            }
        }
        Ok(None)
    }

    /// The region as text. `max_bytes` is already clamped by the caller.
    fn read_region(&self, region: TextRegion, max_bytes: usize) -> Result<Option<TextRead>> {
        match region {
            TextRegion::Screen => {
                let bar = self.terminal.scrollbar().map_err(eng)?;
                if bar.len == 0 {
                    return Ok(None);
                }
                let top = u32::try_from(bar.offset).unwrap_or(u32::MAX);
                let bottom = u32::try_from(bar.offset + bar.len - 1).unwrap_or(u32::MAX);
                let last_col = self.terminal.cols().map_err(eng)?.saturating_sub(1);
                self.read_cells((0, top), (last_col, bottom), false, Cut::KeepTail, max_bytes)
            }
            TextRegion::Selection => {
                let Some(selection) = self.terminal.selection().map_err(eng)? else { return Ok(None) };
                // Only looked at, never replaced: the ordered copy is a snapshot.
                let ordered = selection.to_ordered(Order::Forward).map_err(eng)?;
                let (Some(from), Some(to)) =
                    (self.screen_point(ordered.start())?, self.screen_point(ordered.end())?)
                else {
                    return Ok(None);
                };
                self.read_cells(from, to, ordered.rectangle(), Cut::KeepHead, max_bytes)
            }
            TextRegion::LastRows(n) => {
                let n = u32::from(n.min(MAX_READ_ROWS));
                if n == 0 {
                    return Ok(None);
                }
                let cols = self.terminal.cols().map_err(eng)?;
                let last = self.last_screen_row()?;
                // The last row that has text, looked for upward over at most one screenful.
                let Some(end) = self.last_text_row(last)? else { return Ok(None) };
                let start = (end + 1).saturating_sub(n);
                self.read_cells((0, start), (cols.saturating_sub(1), end), false, Cut::KeepTail, max_bytes)
            }
            TextRegion::LastOutput => {
                let Some(row) = self.last_output_row()? else { return Ok(None) };
                let Some(selection) = self.output_selection(row)? else { return Ok(None) };
                let ordered = selection.to_ordered(Order::Forward).map_err(eng)?;
                let (Some(from), Some(to)) =
                    (self.screen_point(ordered.start())?, self.screen_point(ordered.end())?)
                else {
                    return Ok(None);
                };
                self.read_cells(from, to, false, Cut::KeepTail, max_bytes)
            }
        }
    }

    /// The copy cursor in screen coordinates: the end of the terminal's selection.
    fn copy_cursor_cell(&self) -> Result<Option<ScreenCell>> {
        let Some(selection) = self.terminal.selection().map_err(eng)? else { return Ok(None) };
        self.screen_point(selection.end())
    }

    /// Install the copy selection from `anchor` to `cursor` (both on the screen). The cursor is the end that moves.
    fn install_copy_selection(&self, anchor: ScreenCell, cursor: ScreenCell) -> Result<()> {
        let selection = Selection::new(&self.terminal, self.screen_ref(anchor)?, self.screen_ref(cursor)?, false);
        self.terminal.set_selection(Some(selection)).map_err(eng)?;
        Ok(())
    }

    /// Scroll the viewport the least that puts screen row `y` on it; nothing when it already is.
    fn reveal_row(&mut self, y: u32) -> Result<()> {
        let bar = self.terminal.scrollbar().map_err(eng)?;
        let y = u64::from(y);
        let top = if y < bar.offset {
            y
        } else if y >= bar.offset + bar.len {
            y + 1 - bar.len
        } else {
            return Ok(());
        };
        self.terminal.scroll_viewport(ScrollViewport::Row(usize::try_from(top).unwrap_or(usize::MAX))).map_err(eng)?;
        Ok(())
    }

    /// Start copy mode (or start it again after the library dropped the selection): a one-cell selection on the
    /// terminal's cursor, or on the first column of the last row when the cursor is hidden.
    fn copy_enter(&mut self) -> Result<()> {
        let rows = self.terminal.rows().map_err(eng)?;
        let at = if self.terminal.is_cursor_visible().map_err(eng)? {
            PointCoordinate {
                x: self.terminal.cursor_x().map_err(eng)?,
                y: u32::from(self.terminal.cursor_y().map_err(eng)?),
            }
        } else {
            PointCoordinate { x: 0, y: u32::from(rows.saturating_sub(1)) }
        };
        let start = self.terminal.grid_ref(Point::Active(at)).map_err(eng)?;
        let Some(cell) = self.screen_point(start)? else {
            return Err(Error::Engine("the cursor is not on the screen".into()));
        };
        self.install_copy_selection(cell, cell)?;
        self.copy = Some(CopyModeState { selecting: false });
        self.reveal_row(cell.1)
    }

    /// The word under `at`, as its first and last cell (the library's own notion of a word, which also covers soft
    /// wraps). A run of blanks or of separators is a "word" of its own; a cell that was never written has none.
    fn word_at(&self, at: ScreenCell) -> Result<Option<(ScreenCell, ScreenCell)>> {
        let Some(word) = self.terminal.select_word(self.screen_ref(at)?).finish().map_err(eng)? else {
            return Ok(None);
        };
        Ok(self.screen_point(word.start())?.zip(self.screen_point(word.end())?))
    }

    /// The first (`last` false) or last non-blank cell of a row.
    fn row_edge(&self, y: u32, last: bool, cols: u16) -> Result<Option<u16>> {
        let mut found = None;
        for x in 0..cols {
            if !self.cell_is_blank((x, y))? {
                found = Some(x);
                if !last {
                    break;
                }
            }
        }
        Ok(found)
    }

    /// Where a motion takes the cursor from `from`. Always a cell inside the screen.
    fn copy_target(&self, from: ScreenCell, motion: CopyMotion) -> Result<ScreenCell> {
        let cols = self.terminal.cols().map_err(eng)?;
        let rows = u32::from(self.terminal.rows().map_err(eng)?);
        let last_row = self.last_screen_row()?;
        let last_col = cols.saturating_sub(1);
        // A column or row from before a resize is brought back into the grid first.
        let (x, y) = (from.0.min(last_col), from.1.min(last_row));
        Ok(match motion {
            CopyMotion::Left => (x.saturating_sub(1), y),
            CopyMotion::Right => (x.saturating_add(1).min(last_col), y),
            CopyMotion::Up => (x, y.saturating_sub(1)),
            CopyMotion::Down => (x, y.saturating_add(1).min(last_row)),
            CopyMotion::LineStart => (self.row_edge(y, false, cols)?.unwrap_or(0), y),
            CopyMotion::LineEnd => (self.row_edge(y, true, cols)?.unwrap_or(0), y),
            CopyMotion::Top => (0, 0),
            CopyMotion::Bottom => (0, last_row),
            CopyMotion::PageUp => (x, y.saturating_sub(rows)),
            CopyMotion::PageDown => (x, y.saturating_add(rows).min(last_row)),
            CopyMotion::WordForward => {
                // Past the end of the word under the cursor, then past blanks (and over line ends) to the first
                // non-blank cell. Nothing after it: the cursor stays.
                let mut at = self.word_at((x, y))?.map_or((x, y), |(_, end)| end);
                let mut found = None;
                for _ in 0..MAX_COPY_SCAN {
                    let Some(next) = next_cell(at, cols, last_row) else { break };
                    at = next;
                    if !self.cell_is_blank(at)? {
                        found = Some(at);
                        break;
                    }
                }
                found.unwrap_or((x, y))
            }
            CopyMotion::WordBack => {
                // Back over blanks to the last cell of the previous word, then to that word's first cell. From the
                // middle of a word the cell before is in the same word, so that is this word's start.
                let Some(mut at) = prev_cell((x, y), cols) else { return Ok((x, y)) };
                let mut steps = 0;
                while self.cell_is_blank(at)? {
                    match prev_cell(at, cols) {
                        Some(before) => at = before,
                        None => return Ok((0, 0)),
                    }
                    steps += 1;
                    if steps > MAX_COPY_SCAN {
                        return Ok((x, y));
                    }
                }
                self.word_at(at)?.map_or(at, |(start, _)| start)
            }
        })
    }

    /// Fill the reusable key event and run the encoder against the terminal's current modes.
    #[allow(clippy::too_many_arguments)]
    fn encode_event(
        &mut self,
        action: Action,
        key: Key,
        mods: key::Mods,
        consumed: key::Mods,
        composing: bool,
        unshifted: Option<char>,
        text: Option<&str>,
    ) -> Result<Vec<u8>> {
        self.key_event
            .set_action(action)
            .set_key(key)
            .set_mods(mods)
            .set_consumed_mods(consumed)
            .set_composing(composing)
            .set_unshifted_codepoint(unshifted.unwrap_or('\0'))
            .set_utf8(text);

        // The terminal's live modes (DECCKM, keypad, Kitty flags, modifyOtherKeys) are read at encode time.
        // `set_options_from_terminal` resets option-as-alt to false, so the setting goes in afterwards.
        let option_as_alt = if self.option_as_alt { OptionAsAlt::True } else { OptionAsAlt::False };
        // The buffer holds the whole answer at once: the encoder's own retry when the buffer is too small asks for too little
        // (`reserve(required - capacity)`), so committed text of more than 16 bytes failed and was dropped. The most it
        // writes per character is the Kitty form `ESC [ 0 ; ; <code point> u` with the associated text, well under 32 bytes.
        let mut out = Vec::with_capacity(32 + text.map_or(0, |t| t.len().saturating_mul(8)));
        self.encoder
            .set_options_from_terminal(&self.terminal)
            .set_macos_option_as_alt(option_as_alt)
            .encode_to_vec(&self.key_event, &mut out)
            .map_err(eng)?;
        Ok(out)
    }

    /// Move the viewport for a wheel event. No cap: a viewport move costs the same for any distance.
    fn scroll_locally(&mut self, rows: i32) -> Result<WheelOutcome> {
        self.terminal.scroll_viewport(ScrollViewport::Delta(rows as isize)).map_err(eng)?;
        Ok(WheelOutcome::Scrolled)
    }

    /// Encode one pointer event against the terminal's live mouse modes.
    ///
    /// The position is clamped onto the grid first. An unknown cell size is a documented case, not an error: the
    /// encoder insists on a non-zero cell, so it gets a 1 x 1 pixel cell and the position is cell (0, 0).
    ///
    /// Nothing is held while the program does not track the mouse: a press that arrives then is not remembered, and
    /// whatever was remembered is dropped, so a program that turns tracking on later never sees a phantom drag.
    fn encode_pointer(&mut self, event: &MouseEvent) -> Result<Vec<u8>> {
        if !self.terminal.is_mouse_tracking().map_err(eng)? {
            self.release_buttons();
            return Ok(Vec::new());
        }
        let bit = match event.button {
            MouseButton::None => 0,
            MouseButton::Left => BUTTON_LEFT,
            MouseButton::Middle => BUTTON_MIDDLE,
            MouseButton::Right => BUTTON_RIGHT,
        };
        match event.action {
            MouseAction::Press => self.buttons |= bit,
            MouseAction::Release => self.buttons &= !bit,
            MouseAction::Motion => {}
        }
        // A motion says which button is held, or says nothing: then it is the one the engine saw pressed.
        let held = match event.button {
            MouseButton::None => match self.buttons {
                b if b & BUTTON_LEFT != 0 => Some(mouse::Button::Left),
                b if b & BUTTON_MIDDLE != 0 => Some(mouse::Button::Middle),
                b if b & BUTTON_RIGHT != 0 => Some(mouse::Button::Right),
                _ => None,
            },
            MouseButton::Left => Some(mouse::Button::Left),
            MouseButton::Middle => Some(mouse::Button::Middle),
            MouseButton::Right => Some(mouse::Button::Right),
        };
        let action = match event.action {
            MouseAction::Press => mouse::Action::Press,
            MouseAction::Release => mouse::Action::Release,
            MouseAction::Motion => mouse::Action::Motion,
        };
        self.encode_pointer_at(action, held, event.mods, event.x, event.y)
    }

    /// Forget every held button and the last reported cell.
    fn release_buttons(&mut self) {
        self.buttons = 0;
        self.last_cell = None;
    }

    /// Run the mouse encoder for one pointer event: clamp the position, describe the grid, encode.
    fn encode_pointer_at(
        &mut self,
        action: mouse::Action,
        button: Option<mouse::Button>,
        mods: Mods,
        x: f32,
        y: f32,
    ) -> Result<Vec<u8>> {
        let cols = u32::from(self.terminal.cols().map_err(eng)?);
        let rows = u32::from(self.terminal.rows().map_err(eng)?);
        let known = self.cell_px.0 > 0 && self.cell_px.1 > 0;
        let (cell_width, cell_height) = if known { self.cell_px } else { (1, 1) };
        let size = EncoderSize {
            screen_width: cols.saturating_mul(cell_width),
            screen_height: rows.saturating_mul(cell_height),
            cell_width,
            cell_height,
            padding_top: 0,
            padding_bottom: 0,
            padding_right: 0,
            padding_left: 0,
        };
        let (px, py) =
            if known { (clamp_px(x, size.screen_width), clamp_px(y, size.screen_height)) } else { (0.0, 0.0) };

        // A motion inside the cell of the previous report is not news, except in SGR-Pixels, which reports pixels.
        let cell = ((px as u32) / cell_width, (py as u32) / cell_height);
        if action == mouse::Action::Motion
            && self.last_cell == Some(cell)
            && !self.terminal.mode(Mode::SGR_PIXELS_MOUSE).map_err(eng)?
        {
            return Ok(Vec::new());
        }

        self.mouse_event
            .set_action(action)
            .set_button(button)
            .set_mods(key_mods(mods))
            .set_position(mouse::Position { x: px, y: py });
        let mut out = Vec::with_capacity(32);
        // The options of the terminal first: they reset what the calls after them set.
        self.mouse_encoder
            .set_options_from_terminal(&self.terminal)
            .set_size(size)
            .map_err(eng)?
            .set_any_button_pressed(self.buttons != 0)
            .encode_to_vec(&self.mouse_event, &mut out)
            .map_err(eng)?;
        if !out.is_empty() {
            self.last_cell = Some(cell);
        }
        Ok(out)
    }
}

impl TerminalEngine for GhosttyEngine {
    fn watch_image_pressure(&mut self, nudge: std::sync::Arc<images::Nudge>) {
        images::watch_pressure(self.image_alloc, &nudge);
        self.pressure_nudge = Some(nudge);
    }

    fn relieve_if_pressed(&mut self) -> bool {
        let own = self.image_alloc.memory();
        let process = images::process_image_memory();
        let refused_since = process.refused != self.process_refused_seen;
        self.process_refused_seen = process.refused;
        if self.images_off || !images::needs_process_relief(own.live, &process, images::largest_pane_bound(), refused_since) {
            return false;
        }
        self.relieve_images();
        true
    }

    fn feed(&mut self, bytes: &[u8]) {
        // The end of a command with its status, read from the same bytes (the library reports no status).
        let queue = &self.events;
        self.command_marks.feed(bytes, |exit| push_event(queue, EngineEvent::CommandEnd { exit }));
        // Everything the terminal writes back while it parses program output is program-controlled: bound it.
        self.reply_cap.set(Some(REPLY_CAP));
        let budget = images::image_small_budget(self.image_bytes);
        if self.images_off {
            // A drop of the pictures failed earlier: hold the limit at 0 until it can be set (never the default).
            let _ = self.terminal.set_kitty_image_storage_limit(Some(0));
        }
        if let Some(end) = self.fed_at {
            self.image_time.pause(end.elapsed());
        }
        let mut rest = bytes;
        while !rest.is_empty() {
            let size = if images::process_is_nearly_full() { FULL_FEED_SLICE_BYTES } else { FEED_SLICE_BYTES };
            let (slice, tail) = rest.split_at(size.min(rest.len()));
            rest = tail;
            let started = Instant::now();
            self.terminal.vt_write(slice);
            let took = started.elapsed();
            // The byte limit does not see the records of tiny pictures, frames and placements. They fill the pane's cap
            // (the allocator refuses what would pass it) or, if they are small allocations, pass the budget for those;
            // either way the pane drops its pictures, between slices and never inside one. A pane that holds more than
            // its share does the same when the panes of the process together have filled the process cap. And a pane whose
            // pictures keep making the input slow does it long before any of these bounds: the placements that
            // are stored are what makes the next one expensive. That time is added up over the calls of this function.
            if !self.images_off {
                let own = self.image_alloc.memory();
                let process = images::process_image_memory();
                let refused_since = process.refused != self.process_refused_seen;
                self.process_refused_seen = process.refused;
                let too_slow = self.image_time_on && self.image_time.input(slice.len(), took, own.live >= images::REFUSE_FROM_BYTES);
                if too_slow
                    || images::needs_relief(&own, budget, self.refused_seen)
                    || images::needs_process_relief(own.live, &process, images::largest_pane_bound(), refused_since)
                {
                    self.relieve_images();
                }
            }
        }
        self.reply_cap.set(None);
        self.fed_at = Some(Instant::now());
        // What other panes hold may be what filled the process: the idle ones among them are told.
        images::announce_pressure();
        if let Some(anchor) = self.search.as_mut().and_then(|active| active.anchor.as_mut()) {
            anchor.fed = true;
        }
    }

    fn resize(&mut self, cols: u16, rows: u16, cell_px: (u32, u32)) -> Result<()> {
        // The libghostty commit pinned before engine 1.1.0 tripped its PageList integrity assertion (an abort of the
        // whole process in a debug build, an inconsistent viewport otherwise) when the row count grew while the
        // viewport was scrolled into history and the grown screen needed more rows than exist. Measured there: it
        // needs rows to grow, the view to be scrolled back and too little content. Growing from the live screen is
        // safe, so a grow while scrolled back first returns to the live screen.
        //
        // Measured again on 1.1.0 (the release source built in Debug, where the PageList integrity checks are on; they are
        // compiled out of ReleaseSafe, so only such a build can show the fault): the guard is still needed. In 420
        // combinations of content, scroll distance and new size, a 20x5 screen holding two 38-character lines, scrolled up
        // one row and grown to 6, 8, 12 or 20 rows at 45 or 80 columns, aborted without the guard in `PageList.resizeCols`
        // ("PageList integrity check failed", ViewportPinInsufficientRows) and did not with it. A shrink to 4 rows at the
        // same widths aborts with or without it: the guard covers only a grow. Remove it only after repeating that run
        // against a newer engine.
        if rows > self.terminal.rows().map_err(eng)? {
            let sb = self.terminal.scrollbar().map_err(eng)?;
            if sb.offset + sb.len < sb.total {
                self.terminal.scroll_viewport(ScrollViewport::Bottom).map_err(eng)?;
            }
        }
        // Reflow moves every match, also when the size is back to this one before the next frame.
        if let Some(active) = self.search.as_mut() {
            active.anchor = None;
        }
        self.terminal.resize(cols, rows, cell_px.0, cell_px.1).map_err(eng)?;
        self.cell_px = cell_px;
        // The cells moved under the pointer: the last reported cell means nothing now, and a drag that was in
        // progress is over as far as the program is concerned.
        self.release_buttons();
        Ok(())
    }

    fn size(&self) -> Result<(u16, u16)> {
        Ok((self.terminal.cols().map_err(eng)?, self.terminal.rows().map_err(eng)?))
    }

    fn scroll(&mut self, rows: isize) {
        degraded("scroll", self.terminal.scroll_viewport(ScrollViewport::Delta(rows)).map_err(eng), || ());
    }

    fn scroll_to_bottom(&mut self) {
        degraded("scroll", self.terminal.scroll_viewport(ScrollViewport::Bottom).map_err(eng), || ());
    }

    fn screen(&mut self) -> Result<Screen> {
        let sb = self.terminal.scrollbar().map_err(eng)?;
        let snapshot = self.render.update(&self.terminal).map_err(eng)?;
        let colors = snapshot.colors().map_err(eng)?;
        let (cols, rows) = (snapshot.cols().map_err(eng)?, snapshot.rows().map_err(eng)?);

        let cursor = read_cursor(&snapshot)?;

        let mut cells = Vec::with_capacity(cols as usize * rows as usize);
        let mut row_iter = self.rows_iter.update(&snapshot).map_err(eng)?;
        while let Some(row) = row_iter.next() {
            read_row(&mut self.cells_iter, row, &colors, &mut cells, None)?;
        }

        Ok(Screen {
            cols,
            rows,
            cursor,
            scrollbar: Scrollbar { total: sb.total, offset: sb.offset, len: sb.len },
            default_fg: color(colors.foreground),
            default_bg: color(colors.background),
            cells,
        })
    }

    fn set_option_as_alt(&mut self, on: bool) {
        self.option_as_alt = on;
    }

    fn encode_key(&mut self, event: &KeyEvent) -> Result<Vec<u8>> {
        let action = match event.action {
            KeyAction::Press => Action::Press,
            KeyAction::Repeat => Action::Repeat,
            KeyAction::Release => Action::Release,
        };
        self.encode_event(
            action,
            key_from_code(&event.code),
            key_mods(event.mods),
            key_mods(event.consumed),
            event.composing,
            event.unshifted,
            event.text.as_deref(),
        )
    }

    fn encode_text(&mut self, text: &str) -> Result<Vec<u8>> {
        if text.is_empty() {
            return Ok(Vec::new());
        }
        // Committed text is an unidentified key whose text is the commit, so that the Kitty "associated text"
        // report works. It is input, not a paste: nothing is bracketed.
        self.encode_event(
            Action::Press,
            Key::Unidentified,
            key::Mods::empty(),
            key::Mods::empty(),
            false,
            None,
            Some(text),
        )
    }

    fn mouse(&mut self, event: &MouseEvent) -> Result<Vec<u8>> {
        self.encode_pointer(event)
    }

    fn wheel(&mut self, event: &WheelEvent) -> Result<WheelOutcome> {
        if event.rows == 0 {
            return Ok(WheelOutcome::Nothing);
        }
        // `unsigned_abs`: the most negative i32 has no positive twin.
        let count = event.rows.unsigned_abs().min(MAX_WHEEL_REPORTS);
        let up = event.rows < 0;

        // Shift is the escape hatch of every terminal: the wheel moves this terminal's own scrollback, whatever the
        // program asked for.
        if event.mods.contains(Mods::SHIFT) {
            return self.scroll_locally(event.rows);
        }

        if self.terminal.is_mouse_tracking().map_err(eng)? {
            // Wheel up is button four, wheel down button five, one press per row. A wheel report is not a click: it
            // holds no button and does not count as the last reported cell for motion.
            let button = if up { mouse::Button::Four } else { mouse::Button::Five };
            let last_cell = self.last_cell;
            let mut bytes = Vec::new();
            let mut result = Ok(());
            for _ in 0..count {
                match self.encode_pointer_at(mouse::Action::Press, Some(button), event.mods, event.x, event.y) {
                    Ok(report) => bytes.extend_from_slice(&report),
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
            }
            self.last_cell = last_cell;
            result?;
            // A tracking mode with no wheel in it (X10): the program decided, nothing is scrolled behind its back.
            return Ok(if bytes.is_empty() { WheelOutcome::Nothing } else { WheelOutcome::Bytes(bytes) });
        }

        let alternate = self.terminal.active_screen().map_err(eng)? == VtScreen::Alternate;
        if alternate && self.terminal.mode(Mode::ALT_SCROLL).map_err(eng)? {
            // The program has no scrollback to offer, so the wheel is the arrow keys, which also work in programs
            // that never heard of the mouse. They are encoded like typed ones: application cursor mode applies.
            let key = if up { Key::ArrowUp } else { Key::ArrowDown };
            let mut bytes = Vec::new();
            for _ in 0..count {
                let arrow = self.encode_event(
                    Action::Press,
                    key,
                    key_mods(event.mods),
                    key::Mods::empty(),
                    false,
                    None,
                    None,
                )?;
                bytes.extend_from_slice(&arrow);
            }
            return Ok(WheelOutcome::Bytes(bytes));
        }

        self.scroll_locally(event.rows)
    }

    fn paste(&mut self, text: &str, allow_unsafe: bool) -> Result<PasteOutcome> {
        // The library decides: bracketed or not by mode 2004, control bytes replaced, and text that could inject
        // commands refused unless `allow_unsafe`. Nothing is written for an error. The output goes through the
        // same reply buffer as query replies and is not capped.
        let mimes = [ClipboardMime::new(b"text/plain")];
        let options = PasteOptions::new().with_allow_unsafe(allow_unsafe);
        match self.terminal.paste(options, &mimes, |_mime, out| out.write_all(text.as_bytes())) {
            Ok(true) => Ok(PasteOutcome::Written),
            Ok(false) => Ok(PasteOutcome::Empty),
            Err(VtError::Rejected) => Ok(PasteOutcome::Rejected),
            Err(e) => Err(eng(e)),
        }
    }

    fn paste_cue(&mut self) -> Result<PasteOutcome> {
        // Only a program that asked for bracketed paste can read the cue; any other would see stray escape bytes. The
        // two sequences go through the reply buffer like the output of `paste`, so the pane takes them the same way.
        if !self.terminal.mode(Mode::BRACKETED_PASTE).map_err(eng)? {
            return Ok(PasteOutcome::Empty);
        }
        self.replies.borrow_mut().extend_from_slice(b"\x1b[200~\x1b[201~");
        Ok(PasteOutcome::Written)
    }

    fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut *self.replies.borrow_mut())
    }

    fn update(&mut self) -> Result<Update> {
        // The search is caught up first: it needs the terminal exclusively, which the render state below borrows.
        // Match boxes and the copy cursor are decorations of the frame: when one cannot be read the frame still
        // goes out without it, instead of the whole pane going without frames for as long as the state is bad.
        let search_view = self.search_view();
        // Without the view the counts are still read when the library lets them be, so the bar keeps its numbers.
        let (matches, search) =
            degraded("search view", search_view, || (Vec::new(), self.search_state().unwrap_or(None)));
        let copy_cursor = degraded("copy cursor", self.copy_cursor_in_viewport(), || None);
        // The scrollbar is read at the same moment as the render-state update (render.rs docs).
        let sb = self.terminal.scrollbar().map_err(eng)?;
        let modes = Modes {
            alt_screen: self.terminal.active_screen().map_err(eng)? == VtScreen::Alternate,
            bracketed_paste: self.terminal.mode(Mode::BRACKETED_PASTE).map_err(eng)?,
            mouse_tracking: self.terminal.is_mouse_tracking().map_err(eng)?,
            kitty_keyboard: !self.terminal.kitty_keyboard_flags().map_err(eng)?.is_empty(),
        };
        let snapshot = self.render.update(&self.terminal).map_err(eng)?;
        let colors = snapshot.colors().map_err(eng)?;
        let (cols, rows) = (snapshot.cols().map_err(eng)?, snapshot.rows().map_err(eng)?);
        let reset = self.force_full || self.last_size != Some((cols, rows));
        let full = reset || snapshot.dirty().map_err(eng)? == Dirty::Full;
        let cursor = read_cursor(&snapshot)?;

        // The cache has one entry per viewport row. A size change is always a full pass, which refreshes every
        // entry, so starting from blanks loses nothing.
        if self.sel_cache.len() != usize::from(rows) {
            self.sel_cache.clear();
            self.sel_cache.resize(usize::from(rows), None);
        }

        let mut changed = Vec::new();
        {
            let mut row_iter = self.rows_iter.update(&snapshot).map_err(eng)?;
            if full {
                // A full pass: libghostty's per-row flags are conservative, every row is read.
                let mut y: u16 = 0;
                while let Some(row) = row_iter.next() {
                    let mut cells = Vec::with_capacity(cols as usize);
                    let links = read_row(&mut self.cells_iter, row, &colors, &mut cells, Some((&self.terminal, y)))?;
                    if let Some(slot) = self.sel_cache.get_mut(usize::from(y)) {
                        *slot = row.selection().map_err(eng)?.map(|s| (s.start_x, s.end_x));
                    }
                    changed.push(RowUpdate { y, cells, links });
                    y = y.saturating_add(1);
                }
            } else {
                while let Some((y, row)) = row_iter.next_dirty() {
                    let mut cells = Vec::with_capacity(cols as usize);
                    let links = read_row(&mut self.cells_iter, row, &colors, &mut cells, Some((&self.terminal, y)))?;
                    if let Some(slot) = self.sel_cache.get_mut(usize::from(y)) {
                        *slot = row.selection().map_err(eng)?.map(|s| (s.start_x, s.end_x));
                    }
                    changed.push(RowUpdate { y, cells, links });
                }
            }
        }
        // The complete list in viewport order, whatever part of it was visited: unvisited rows keep their range.
        let selection: Vec<Span> = self
            .sel_cache
            .iter()
            .enumerate()
            .filter_map(|(y, range)| {
                let (x0, x1) = (*range)?;
                Some(Span { y: y as u16, x0: x0.min(x1), x1: x1.min(cols.saturating_sub(1)) })
            })
            .collect();
        // The image list is read again only when the library says it changed (or the cell size, which the pixel
        // sizes depend on, or the consumer starts over). Without a known cell size nothing can be placed.
        let image_state = (snapshot.image_placements_generation().map_err(eng)?, self.cell_px);
        let images = if reset || self.last_images != Some(image_state) {
            self.last_images = Some(image_state);
            let known = self.cell_px.0 > 0 && self.cell_px.1 > 0;
            Some(if known {
                degraded("images", read_placements(&mut self.image_iter, &snapshot), Vec::new)
            } else {
                Vec::new()
            })
        } else {
            None
        };
        // Only after the rows were consumed: clean() clears the global and the per-row flags.
        snapshot.clean().map_err(eng)?;
        self.force_full = false;
        self.last_size = Some((cols, rows));

        Ok(Update {
            full,
            reset,
            cols,
            rows,
            cursor,
            scrollbar: Scrollbar { total: sb.total, offset: sb.offset, len: sb.len },
            default_fg: color(colors.foreground),
            default_bg: color(colors.background),
            modes,
            changed,
            selection,
            matches,
            search,
            copy_cursor,
            images,
        })
    }

    fn request_full(&mut self) {
        self.force_full = true;
    }

    fn set_theme(&mut self, theme: &EngineTheme) -> Result<()> {
        let rgb = |c: Color| RgbColor { r: c.r, g: c.g, b: c.b };
        // The sixteen colours of the theme go into a default palette, and the 6x6x6 cube and the grey ramp are
        // derived from background and foreground (interpolated, entries 0 to 15 are kept).
        let mut base = Palette::default();
        for (i, c) in theme.ansi.iter().enumerate() {
            base.set(PaletteIndex(i as u8), rgb(*c));
        }
        let palette = Palette::generate(Some(&base), None, rgb(theme.bg), rgb(theme.fg), true);
        self.terminal
            .set_default_fg_color(Some(rgb(theme.fg)))
            .map_err(eng)?
            .set_default_bg_color(Some(rgb(theme.bg)))
            .map_err(eng)?
            .set_default_cursor_color(Some(rgb(theme.cursor)))
            .map_err(eng)?
            .set_default_color_palette(Some(palette))
            .map_err(eng)?;
        // Everything is dirty after this; the consumer replaces its mirror.
        self.force_full = true;
        Ok(())
    }

    fn take_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    fn select(&mut self, op: SelectOp) -> Result<()> {
        match op {
            SelectOp::Begin { x, y, mode } => {
                let point = self.clamped_point(x, y)?;
                let at = self.terminal.grid_ref(point).map_err(eng)?;
                // The derived selection of a word or a line; a point on nothing selectable (blank cells for a
                // word) falls back to the one cell under the pointer, so a drag that follows still has an anchor.
                let derived = match mode {
                    SelectMode::Cell => None,
                    SelectMode::Word => self.terminal.select_word(at).finish().map_err(eng)?,
                    SelectMode::Line => self.terminal.select_line(at).finish().map_err(eng)?,
                };
                let selection = derived.unwrap_or_else(|| Selection::new(&self.terminal, at, at, false));
                self.terminal.set_selection(Some(selection)).map_err(eng)?;
            }
            SelectOp::Extend { x, y } => {
                // The terminal's own tracked anchor is the start of its current selection; nothing is cached here.
                // Without a selection there is nothing to extend, which is not an error.
                let Some(current) = self.terminal.selection().map_err(eng)? else { return Ok(()) };
                let to = self.terminal.grid_ref(self.clamped_point(x, y)?).map_err(eng)?;
                let extended = Selection::new(&self.terminal, current.start(), to, current.rectangle());
                self.terminal.set_selection(Some(extended)).map_err(eng)?;
            }
            SelectOp::All => {
                let all = self.terminal.select_all().map_err(eng)?;
                self.terminal.set_selection(all).map_err(eng)?;
            }
            SelectOp::Clear => {
                self.terminal.set_selection(None).map_err(eng)?;
            }
        }
        Ok(())
    }

    fn search(&mut self, op: SearchOp) -> Result<SearchState> {
        match &op {
            SearchOp::Set(needle) => {
                if needle.len() > MAX_SEARCH_BYTES {
                    // Before anything is touched: the earlier search stays as it was.
                    return Err(Error::Engine(format!(
                        "search needle is {} bytes, the limit is {MAX_SEARCH_BYTES}",
                        needle.len()
                    )));
                }
                if needle.is_empty() {
                    self.search = None;
                    return Ok(SearchState::default());
                }
                // A fresh search every time: results of an equal needle would be kept by the library, but the
                // contract is that `Set` starts over on the newest match. The old search is replaced only when the
                // new one is ready, so a failure leaves it alone.
                let size = self.size()?;
                let screen = screen_index(&self.terminal)?;
                let mut search = Search::new(&self.terminal).map_err(eng)?;
                // The engine scrolls itself (centred); the library would put the match on the nearest edge.
                search.set_scroll(Scroll::None).map_err(eng)?;
                search.set_needle(&mut self.terminal, needle.as_bytes()).map_err(eng)?;
                catch_up(&mut search, &self.terminal)?;
                let started_with = search.total_matches().map_err(eng)?;
                let mut fresh = ActiveSearch { search, memo: None, held: [None; 2], anchor: None, started_with };
                // The first step goes to the newest match, the one nearest the prompt.
                let top = match fresh.select(&self.terminal, screen, size, false)? {
                    Some((place, found)) => {
                        fresh.anchor(&self.terminal, screen, size, place, &found)?;
                        reveal_top(&self.terminal, &found)?
                    }
                    None => None,
                };
                self.search = Some(fresh);
                if let Some(top) = top {
                    self.terminal.scroll_viewport(ScrollViewport::Row(top)).map_err(eng)?;
                }
            }
            SearchOp::Next | SearchOp::Prev => {
                let size = self.size()?;
                let screen = screen_index(&self.terminal)?;
                let Some(active) = self.search.as_mut() else { return Ok(SearchState::default()) };
                // The selection may have been dropped by a resize since the last update; the step must count from
                // where the user was.
                active.catch_up(&mut self.terminal)?;
                active.recover(&self.terminal, screen, size)?;
                // The library orders from the newest match: its "next" is older, which is the engine's `Prev`.
                let top = match active.select(&self.terminal, screen, size, op == SearchOp::Next)? {
                    Some((place, found)) => {
                        active.anchor(&self.terminal, screen, size, place, &found)?;
                        reveal_top(&self.terminal, &found)?
                    }
                    None => None,
                };
                if let Some(top) = top {
                    self.terminal.scroll_viewport(ScrollViewport::Row(top)).map_err(eng)?;
                }
            }
            SearchOp::Clear => {
                // Dropping the search releases the library's tracked state. The viewport stays where it is.
                self.search = None;
                return Ok(SearchState::default());
            }
        }
        Ok(self.search_state()?.unwrap_or_default())
    }

    fn copy_mode(&mut self, op: CopyOp) -> Result<CopyState> {
        let mut yanked = None;
        match op {
            CopyOp::Enter => {
                // Entering again keeps the cursor where it is, unless the library dropped the selection meanwhile.
                if self.copy.is_none() || self.copy_cursor_cell()?.is_none() {
                    self.copy_enter()?;
                }
            }
            CopyOp::Exit => {
                // Only a selection copy mode made is cleared: outside copy mode the selection is the pointer's.
                if self.copy.take().is_some() {
                    self.terminal.set_selection(None).map_err(eng)?;
                }
            }
            CopyOp::Yank => {
                if self.copy.take().is_some() {
                    yanked = self.selection_text()?;
                    self.terminal.set_selection(None).map_err(eng)?;
                }
            }
            CopyOp::ToggleSelection => {
                if let Some(state) = self.copy {
                    // Turning it on anchors at the cursor, which is already the one selected cell; turning it off
                    // collapses to the cursor cell.
                    let selecting = !state.selecting;
                    match self.copy_cursor_cell()? {
                        Some(cursor) => {
                            if !selecting {
                                self.install_copy_selection(cursor, cursor)?;
                            }
                            self.copy = Some(CopyModeState { selecting });
                        }
                        None => self.copy_enter()?,
                    }
                }
            }
            CopyOp::Move(motion) => {
                if let Some(state) = self.copy {
                    match self.copy_cursor_cell()? {
                        // The selection is gone (the other screen was shown, or the program cleared it): start again
                        // at the terminal's cursor instead of guessing.
                        None => self.copy_enter()?,
                        Some(from) => {
                            let to = self.copy_target(from, motion)?;
                            let anchor = if state.selecting {
                                let selection = self.terminal.selection().map_err(eng)?;
                                match selection {
                                    Some(selection) => self.screen_point(selection.start())?.unwrap_or(to),
                                    None => to,
                                }
                            } else {
                                to
                            };
                            self.install_copy_selection(anchor, to)?;
                            self.reveal_row(to.1)?;
                        }
                    }
                }
            }
        }
        Ok(CopyState {
            active: self.copy.is_some(),
            selecting: self.copy.is_some_and(|state| state.selecting),
            yanked,
        })
    }

    fn read_text(&mut self, region: TextRegion, max_bytes: usize) -> Result<Option<TextRead>> {
        if max_bytes == 0 {
            return Ok(None);
        }
        self.read_region(region, max_bytes.min(MAX_READ_BYTES))
    }

    fn selection_text(&mut self) -> Result<Option<String>> {
        // Asked first: a formatter without a selection writes the whole screen.
        let Some(selection) = self.terminal.selection().map_err(eng)? else { return Ok(None) };
        let bytes = plain_text(&self.terminal, selection)?;
        // A selection of nothing but blanks has no text to copy: that is no text, like no selection.
        // The cells of a placeholder image show as blanks on the screen, so a copy holds blanks too, not U+10EEEE.
        let text = blank_placeholders(String::from_utf8_lossy(bytes.as_ref()).into_owned());
        Ok(Some(text).filter(|text| !text.is_empty()))
    }

    fn image_chunk(&mut self, id: u32, generation: u64, offset: usize, max: usize) -> Option<ImageChunk> {
        let graphics = self.terminal.kitty_graphics().ok()?;
        let image = graphics.image(id)?;
        // A generation is never reused: a mismatch means the pixels the caller knows about are gone.
        if image.generation().ok()? != generation {
            return None;
        }
        let (width, height) = (image.width().ok()?, image.height().ok()?);
        // `None` while the pixels are still on the way.
        let data = image.data().ok()??;
        let (total, offset, bytes) = rgba_window(image.format().ok()?, width, height, data, offset, max)?;
        Some(ImageChunk { width, height, generation, total, offset: offset as u64, bytes })
    }

    fn tick_images(&mut self, now_ms: u64) -> Option<u64> {
        if !self.animation {
            return None;
        }
        let next = self.terminal.kitty_graphics().and_then(|mut graphics| graphics.tick_animation(now_ms));
        degraded("animation tick", next.map_err(eng), || None)
    }

    fn snapshot_vt(&mut self, tail_rows: usize, max_bytes: usize) -> Result<Vec<u8>> {
        self.snapshot_vt_range(tail_rows, max_bytes)
    }

    fn scrollback_rows(&mut self) -> usize {
        self.terminal.scrollback_rows().unwrap_or(0)
    }

    fn set_image_animation(&mut self, enabled: bool) {
        self.animation = enabled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reads() -> usize {
        ADDRESS_READS.with(StdCell::get)
    }

    fn steps() -> usize {
        SEARCH_STEPS.with(StdCell::get)
    }

    #[test]
    fn the_byte_budget_of_the_scrollback_follows_the_lines_and_cannot_overflow() {
        const MIB: usize = 1024 * 1024;
        assert_eq!(scrollback_byte_budget(0), 8 * MIB);
        assert_eq!(scrollback_byte_budget(100), 8 * MIB, "never under 8 MiB");
        assert_eq!(scrollback_byte_budget(1_024), 8 * MIB);
        assert_eq!(scrollback_byte_budget(10_000), 10_000 * 8 * 1024);
        assert_eq!(scrollback_byte_budget(100_000), 100_000 * 8 * 1024);
        assert_eq!(scrollback_byte_budget(usize::MAX), usize::MAX);
    }

    fn searching(cols: u16, rows: u16, output: &[u8]) -> GhosttyEngine {
        let mut engine = GhosttyEngine::new(cols, rows, 100_000).expect("engine");
        engine.feed(output);
        engine.search(SearchOp::Set("hit".to_string())).expect("search");
        engine
    }

    fn steps_of_a_frame(engine: &mut GhosttyEngine) -> (usize, Option<SearchState>) {
        let before = steps();
        let search = engine.update().expect("update").search;
        (steps() - before, search)
    }

    #[test]
    fn frames_without_new_output_do_not_step_the_search() {
        let mut engine = searching(20, 5, b"hit A\r\nhit B\r\nhit C");
        engine.search(SearchOp::Prev).expect("prev");
        let before = steps();
        for n in 0..10 {
            engine.scroll(if n % 2 == 0 { -1 } else { 1 });
            engine.request_full();
            let search = engine.update().expect("update").search;
            assert_eq!(search, Some(SearchState { total: 3, current: Some(1) }));
        }
        assert!(steps() - before <= 1, "ten frames stepped {} times", steps() - before);
    }

    #[test]
    fn output_after_the_newest_match_in_the_history_does_not_step_the_search() {
        let mut engine = searching(20, 5, b"hit A\r\nhit B\r\n");
        for n in 0..10 {
            engine.feed(format!("line {n}\r\n").as_bytes());
        }
        engine.update().expect("update");
        for n in 0..1000 {
            engine.feed(format!("more {n}\r\n").as_bytes());
            let frame = steps_of_a_frame(&mut engine);
            assert_eq!(frame, (0, Some(SearchState { total: 2, current: Some(1) })), "line {n}");
        }
        // A new match: it may be the current one now or not, so the search is asked.
        engine.feed(b"hit C\r\n");
        let (stepped, search) = steps_of_a_frame(&mut engine);
        assert!(stepped > 0);
        assert_eq!(search.map(|s| s.total), Some(3));
    }

    #[test]
    fn output_after_any_other_match_steps_the_search_again() {
        let mut engine = searching(20, 5, b"hit A\r\nhit B\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n");
        engine.search(SearchOp::Prev).expect("prev");
        assert_eq!(steps_of_a_frame(&mut engine).0, 0);
        engine.feed(b"7\r\n");
        let (stepped, search) = steps_of_a_frame(&mut engine);
        assert_eq!((stepped, search.and_then(|s| s.current)), (2, Some(0)));
    }

    /// One event of a random session: program output, or something a person does.
    enum Event {
        Output(Vec<u8>),
        Resize(u16, u16),
        Scroll(isize),
        Search(SearchOp),
    }

    /// Events from `random`, weighted towards plain output; `needle` sets how often a line holds a match.
    fn event(random: &mut impl FnMut(u64) -> u64, n: usize) -> Event {
        let line = |random: &mut dyn FnMut(u64) -> u64, n: usize| {
            let word = if random(8) == 0 { "hit" } else { "pebble" };
            // Now and then long enough to wrap, so that a match can lie over two rows.
            let pad = if random(5) == 0 { random(40) as usize } else { 0 };
            format!("{n} {:-<pad$}{word}\r\n", "")
        };
        Event::Output(match random(24) {
            0 => return Event::Resize(12 + random(30) as u16, 3 + random(8) as u16),
            1 => return Event::Scroll(random(400) as isize - 200),
            2 => return Event::Search(SearchOp::Prev),
            3 => return Event::Search(SearchOp::Next),
            // A burst long enough to start new pages and, with a short history, to prune old ones.
            4 => (0..random(2000)).flat_map(|i| line(random, n + i as usize).into_bytes()).collect(),
            5 => format!("\x1b[{};1H\x1b[2Khit {n}\x1b[999;1H", 1 + random(8)).into_bytes(),
            6 => format!("\x1b[{};1H\x1b[2K... {n}\x1b[999;1H", 1 + random(8)).into_bytes(),
            7 => b"\x1b[2J".to_vec(),
            8 => b"\x1b[3J".to_vec(),
            9 if random(4) == 0 => b"\x1bc".to_vec(),
            10 => b"\x1b[?1049h\x1b[Hhit hit".to_vec(),
            11 => b"\x1b[?1049l".to_vec(),
            _ => (0..1 + random(5)).flat_map(|i| line(random, n + i as usize).into_bytes()).collect(),
        })
    }

    #[test]
    fn the_kept_match_is_the_one_a_step_on_every_frame_gives() {
        let (mut kept, mut frames) = (0, 0);
        for seed in 1..=48u64 {
            let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut random = move |bound: u64| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state % bound
            };
            let limit = [100, 3000, 100_000][seed as usize % 3];
            let engine = || GhosttyEngine::new(20, 5, limit).expect("engine");
            // The same events go to both; `always` steps the search on every frame.
            let (mut memo, mut always) = (engine(), engine());
            for e in [&mut memo, &mut always] {
                e.feed(b"hit 0\r\nhit 1\r\nhit 2\r\n");
                e.search(SearchOp::Set("hit".to_string())).expect("search");
            }
            for n in 0..400 {
                let what = event(&mut random, n);
                let apply = |e: &mut GhosttyEngine| match &what {
                    Event::Output(bytes) => e.feed(bytes),
                    Event::Resize(cols, rows) => e.resize(*cols, *rows, (0, 0)).expect("resize"),
                    Event::Scroll(rows) => e.scroll(*rows),
                    Event::Search(op) => drop(e.search(op.clone()).expect("search")),
                };
                apply(&mut memo);
                ALWAYS_STEP.with(|a| a.set(true));
                apply(&mut always);
                let expected = always.update().expect("update");
                ALWAYS_STEP.with(|a| a.set(false));
                let before = steps();
                let got = memo.update().expect("update");
                frames += 1;
                kept += usize::from(steps() == before && got.search.is_some_and(|s| s.current.is_some()));
                assert_eq!((got.search, &got.matches), (expected.search, &expected.matches), "seed {seed}, event {n}");
            }
        }
        // The comparison means nothing unless a fair share of the frames made no step.
        assert!(kept * 10 > frames, "{kept} of {frames} frames kept the match");
    }

    #[test]
    fn the_row_flag_keeps_the_address_reads_off_rows_without_links() {
        let mut engine = GhosttyEngine::new(40, 40, 100).expect("engine");
        engine.feed(b"plain\r\n");
        for i in 0..38 {
            engine.feed(format!("line {i} of text without any link\r\n").as_bytes());
        }
        let before = reads();
        let update = engine.update().expect("update");
        assert!(update.full && update.changed.len() == 40);
        assert_eq!(reads() - before, 0, "40 rows without links ask for no address");
        assert!(update.changed.iter().all(|r| r.links.is_empty()));

        // One linked row among them: the reads are for its linked cells only (four), not for its other 36 cells and
        // not for the 39 rows without a link.
        engine.request_full();
        engine.feed(b"\x1b[20;1Hxx\x1b]8;;https://example.org/a\x1b\\link\x1b]8;;\x1b\\ yy");
        let before = reads();
        let update = engine.update().expect("update");
        assert!(update.full && update.changed.len() == 40);
        assert_eq!(reads() - before, 4);
        let linked: Vec<_> = update.changed.iter().filter(|r| !r.links.is_empty()).collect();
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].y, 19);
        assert_eq!(linked[0].links, vec![LinkSpan { x0: 2, x1: 5, uri: "https://example.org/a".to_string() }]);
    }

    #[test]
    fn a_dirty_only_update_reads_addresses_only_for_the_dirty_linked_row() {
        let mut engine = GhosttyEngine::new(40, 10, 100).expect("engine");
        // The cursor leaves the linked row before the first update, so that only the text of the second feed is dirty.
        engine.feed(b"\x1b]8;;https://example.org/a\x1b\\link\x1b]8;;\x1b\\\x1b[5;1H");
        engine.update().expect("first");
        // A change on another row: the linked row is not dirty, so nothing is read.
        engine.feed(b"other");
        let before = reads();
        let update = engine.update().expect("update");
        assert!(!update.full);
        assert!(update.changed.iter().all(|r| r.y != 0), "{:?}", update.changed.iter().map(|r| r.y).collect::<Vec<_>>());
        assert_eq!(reads() - before, 0);
    }

    #[test]
    fn an_address_that_fails_the_cleaning_is_no_link_and_the_text_stays() {
        let mut engine = GhosttyEngine::new(40, 3, 100).expect("engine");
        engine.feed(b"\x1b]8;;javascript:alert(1)\x1b\\bad\x1b]8;;\x1b\\ ok");
        let update = engine.update().expect("update");
        assert!(update.changed[0].links.is_empty());
        assert!(engine.screen().expect("screen").to_text().starts_with("bad ok"));
    }

    #[test]
    fn a_rectangle_selection_reads_only_its_columns() {
        let mut engine = GhosttyEngine::new(20, 5, 100).expect("engine");
        engine.feed(b"abcdef\r\nghijkl\r\nmnopqr");
        let selection = Selection::new(
            &engine.terminal,
            engine.screen_ref((1, 0)).expect("start"),
            engine.screen_ref((3, 2)).expect("end"),
            true,
        );
        engine.terminal.set_selection(Some(selection)).expect("select");
        let read = engine.read_text(TextRegion::Selection, 4096).expect("read").expect("text");
        assert_eq!(read.text, "bcd\nhij\nnop", "three columns of three rows, the last row not run to the end");
        assert!(read.hidden.is_empty() && !read.truncated);
        // Dragged the other way round, the same cells.
        let reversed = Selection::new(
            &engine.terminal,
            engine.screen_ref((3, 2)).expect("start"),
            engine.screen_ref((1, 0)).expect("end"),
            true,
        );
        engine.terminal.set_selection(Some(reversed)).expect("select");
        let read = engine.read_text(TextRegion::Selection, 4096).expect("read").expect("text");
        assert_eq!(read.text, "bcd\nhij\nnop");
    }

    #[test]
    fn placeholder_clusters_become_one_blank_each_and_trailing_blanks_go() {
        let cell = |row: char, col: char| format!("\u{10EEEE}{row}{col}");
        let (r0, c0, c1) = ('\u{0305}', '\u{0305}', '\u{030D}');
        // Text around a run keeps its place: one blank for each cell of the run, marks and all.
        let text = format!("ab{}{}cd", cell(r0, c0), cell(r0, c1));
        assert_eq!(blank_placeholders(text), "ab  cd");
        // A run at the end of a line or of the text leaves nothing behind, as the blank cells of a row do.
        let text = format!("ab{}{}\n  {}\n{}", cell(r0, c0), cell(r0, c1), cell(r0, c0), cell(r0, c1));
        assert_eq!(blank_placeholders(text), "ab\n\n");
        // Text without a placeholder is returned as it was, combining marks included.
        assert_eq!(blank_placeholders("e\u{0301} x \n y".to_owned()), "e\u{0301} x \n y");
        assert_eq!(blank_placeholders(String::new()), "");
        // A placeholder with no marks at all, and two in a row, are one blank each.
        assert_eq!(blank_placeholders("a\u{10EEEE}\u{10EEEE}b".to_owned()), "a  b");
        // Spaces the program typed before the run stay.
        assert_eq!(blank_placeholders(format!("a {}", cell(r0, c0))), "a");
    }

    #[test]
    fn cap_tail_keeps_the_tail_on_a_character_boundary() {
        assert_eq!(cap_tail("abc".into(), 10), "abc");
        assert_eq!(cap_tail("abc".into(), 3), "abc");
        assert_eq!(cap_tail("abcdef".into(), 2), "ef");
        // Bytes of "aéb": a, 0xC3, 0xA9, b. A bound of 2 starts inside the é and drops it whole.
        assert_eq!(cap_tail("aéb".into(), 2), "b");
        assert_eq!(cap_tail("aéb".into(), 3), "éb");
        assert_eq!(cap_tail("abc".into(), 0), "");
    }

    /// The W3C code of a libghostty key: its variant name, with the single letters `A` to `Z` standing for
    /// `KeyA` to `KeyZ`.
    fn w3c_code(key: Key) -> String {
        let name = format!("{key:?}");
        if name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase() { format!("Key{name}") } else { name }
    }

    #[test]
    fn every_libghostty_key_has_its_w3c_code_mapped() {
        // Walk the enum by number until the library stops knowing values. The count pins the revision: a newer
        // libghostty with more keys fails here until the table in key_from_code is extended.
        let mut seen = 0;
        for i in 0.. {
            let Ok(key) = Key::try_from(i) else { break };
            let code = w3c_code(key);
            assert_eq!(key_from_code(&code), key, "code {code} (variant {i}) is not mapped");
            seen += 1;
        }
        assert_eq!(seen, 176, "the pinned libghostty revision has 176 key variants");
    }

    #[test]
    fn a_library_that_is_not_the_pinned_release_in_the_pinned_mode_is_refused() {
        let pin = "# a comment: version=9.9.9\nversion=1.1.0\ntag=vt-1.1.0\noptimize=ReleaseSafe\n";
        assert_eq!(engine_mismatch(pin, "1.1.0", "ReleaseSafe"), None);
        let other_version = engine_mismatch(pin, "1.2.0", "ReleaseSafe").expect("another version is refused");
        assert!(other_version.contains("1.2.0") && other_version.contains("1.1.0"), "{other_version}");
        let other_mode = engine_mismatch(pin, "1.1.0", "ReleaseFast").expect("another mode is refused");
        assert!(other_mode.contains("ReleaseFast") && other_mode.contains("ReleaseSafe"), "{other_mode}");
        assert!(engine_mismatch(pin, "1.1.0", "<unreadable: Unsupported>").is_some(), "an unreadable mode is refused");
        assert!(engine_mismatch("version=1.1.0\n", "1.1.0", "ReleaseSafe").is_some(), "a pin without a mode refuses everything");
        assert!(engine_mismatch("", "1.1.0", "ReleaseSafe").is_some(), "an empty pin refuses everything");
        // The pin that is compiled in names both values and the linked library is it (the one engine of every build).
        assert!(pin_value(ENGINE_PIN, "version").is_some() && pin_value(ENGINE_PIN, "optimize").is_some());
        assert!(images::ensure_png_decoder());
        ensure_pinned_engine().expect("the linked library is the pinned one");
    }

    #[test]
    fn the_pinned_library_has_alternate_scroll_on_by_default() {
        // The wheel policy relies on it: less and vim get arrow keys from the wheel without any setup by the program
        //. A library bump that changes the default fails here instead of silently breaking the wheel.
        // The PNG hook is process-global and is set before the first terminal of the process: this test makes a raw one.
        assert!(images::ensure_png_decoder());
        let mut term = Terminal::new(10, 3).expect("terminal");
        assert!(term.mode(Mode::ALT_SCROLL).expect("mode"), "alternate scroll is off in a new terminal");
        term.vt_write(b"\x1b[?1007l");
        assert!(!term.mode(Mode::ALT_SCROLL).expect("mode"));
        // A reset (RIS) returns to the default.
        term.vt_write(b"\x1bc");
        assert!(term.mode(Mode::ALT_SCROLL).expect("mode"), "RIS must restore the default");
    }

    #[test]
    fn unknown_and_hostile_codes_are_unidentified() {
        for code in ["", "Bogus", "keya", "KeyAA", "Key", "Digit10", "F26", " ArrowUp"] {
            assert_eq!(key_from_code(code), Key::Unidentified, "{code:?}");
        }
        assert_eq!(key_from_code(&"K".repeat(1 << 20)), Key::Unidentified);
    }

    /// The columns the cursor advances for `text`, summed over its grapheme clusters as the library measures them.
    fn library_width(text: &str) -> usize {
        let chars: Vec<char> = text.chars().collect();
        let mut rest = chars.as_slice();
        let mut total = 0;
        while !rest.is_empty() {
            let (consumed, width) = libghostty_vt::unicode::grapheme_width(rest);
            assert!(consumed > 0, "the library consumes at least one character of {text:?}");
            total += usize::from(width);
            rest = &rest[consumed..];
        }
        total
    }

    #[test]
    fn the_cursor_advances_by_the_librarys_grapheme_width() {
        // The terminal's own layout and the function a UI can call must agree. Each text is fed at the
        // start of an empty row.
        let cases = [
            "e\u{0301}",
            "\u{65E5}\u{672C}",
            "\u{1F600}",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
            "\u{1F1E8}\u{1F1ED}",
            "\u{2764}\u{FE0F}",
            "\u{1F44D}\u{1F3FD}",
            "\u{1112}\u{1161}\u{11AB}",
            "\u{65E5}\u{0301}",
            "abc",
            "a\u{65E5}b\u{1F600}c",
        ];
        for text in cases {
            let mut engine = GhosttyEngine::new(40, 3, 100).expect("engine");
            engine.feed(text.as_bytes());
            let advance = engine.update().expect("update").cursor.expect("cursor").x;
            assert_eq!(usize::from(advance), library_width(text), "{text:?}");
        }
    }

    #[test]
    fn a_single_cluster_is_consumed_whole() {
        // Any library call closes the process-global decoder hook, so a test that makes one without an engine sets the
        // hook first.
        assert!(images::ensure_png_decoder());
        for text in ["\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", "\u{1F1E8}\u{1F1ED}", "e\u{0301}"] {
            let chars: Vec<char> = text.chars().collect();
            let (consumed, _) = libghostty_vt::unicode::grapheme_width(&chars);
            assert_eq!(consumed, chars.len(), "{text:?} is one cluster");
        }
    }

    #[test]
    fn a_decoration_that_cannot_be_read_degrades_to_its_stand_in_instead_of_failing_the_frame() {
        // An error in the search view or the copy cursor must cost the match boxes or the cursor, never the frame
        //: the stand-in is used, and only for an error.
        let spans: Result<Vec<u16>> = Err(Error::Engine("search broke".into()));
        assert_eq!(degraded("search view", spans, || vec![9]), vec![9]);

        let mut stand_in_runs = 0;
        let read: Result<Option<(u16, u16)>> = Ok(Some((3, 4)));
        let got = degraded("copy cursor", read, || {
            stand_in_runs += 1;
            None
        });
        assert_eq!(got, Some((3, 4)), "a value that was read is used as it is");
        assert_eq!(stand_in_runs, 0, "the stand-in is not built when nothing failed");
    }
}
