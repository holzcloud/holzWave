<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Engine upgrade to libghostty-vt 1.1.0: performance record

Throughput and memory of the terminal engine before and after the upgrade, on one machine. A loss of more than 10 % in
throughput or in memory per pane is judged by the owner before the new engine is accepted.

The record of the old engine is [`engine-old-darwin-arm64.json`](engine-old-darwin-arm64.json).

## Machine

| | |
|---|---|
| CPU | Apple M1 Max, 10 cores (8 performance, 2 efficiency) |
| Memory | 32 GB |
| System | macOS 27.2.1 (26B131) |
| Power | mains, battery at 100 %, low power mode off |
| Date | 2026-12-13 |

A desktop session was open during the runs (applications idle, no compiler running).

Every run started only when the 1-minute load average was below 2.0 and no compiler was running. The load average read
before the runs that make up the record, and before their partners:

| Run | Load average (1, 5, 15 minutes) | Part of the record |
|---|---|---|
| core, run 9 | 1.57, 2.15, 3.60 | yes |
| core, run 4 | 1.94, 4.00, 4.96 | partner |
| server, run 1 | 1.85, 4.79, 5.14 | yes |
| server, run 2 | 1.93, 4.44, 5.05 | partner |

## Build

| | |
|---|---|
| Measured engine tree | commit `d55873e`: engine sources, pins, lock file and build scripts unchanged |
| Checkout of the runs | commit `e7f5a9c`, which adds only tests, the two search metrics and the percent comparison; the record names it |
| Binding | libghostty-rs `575ed6b8ceb79ffaf247ecf7e34333876b0d5be4` |
| Engine | Ghostty `521cf2c5d30bd48028ca61546c64e7913764073d` |
| Engine optimisation | Zig `ReleaseFast`, which the old binding chooses for a release profile |
| Toolchain | rustc 1.100.1, Zig 0.17.1 |
| Cargo profile | `release` (thin LTO, one codegen unit) |

## Method

```sh
sh scripts/perf-check.sh --measure-only core
node scripts/perf-baseline.mjs target/perf-run.json perf/engine-old-darwin-arm64.json
sh scripts/perf-check.sh --measure-only server
node scripts/perf-baseline.mjs target/perf-run.json perf/engine-old-darwin-arm64.json
```

The number of runs behind each median is the column "Runs" of the table below. `core.search_frame_100_ms` and
`core.search_frame_10000_ms` are the mean time of one new line of output plus the next frame while a search with that many
matches in 10,000 lines of history is open, at 160 by 50 cells.

A core result counts when two runs agree within 5 % on every median. Runs 4 and 9 do (largest difference 2.8 %); the
record is run 9. The two server runs agree within 2.1 %.

It took ten core runs to find such a pair, because some timings repeat much worse than the rest. This is the noise floor
of this machine, lowest and highest median over all runs:

| Metric | Runs compared | Lowest | Highest | Spread |
|---|---|---|---|---|
| `core.key_to_frame_p50_ms` | 10 | 0.128 | 0.145 | 13.2 % |
| `core.key_to_frame_p99_ms` | 10 | 0.518 | 0.983 | 89.9 % |
| `core.memory_pane_empty_mib` | 10 | 0.934 | 0.936 | 0.2 % |
| `core.memory_pane_images_mib` | 10 | 65.97 | 65.98 | 0.0 % |
| `core.memory_pane_scrollback_mib` | 10 | 13.80 | 13.80 | 0.0 % |
| `core.pane_output_mib_s` | 10 | 47.50 | 48.36 | 1.8 % |
| `core.pane_start_ms` | 10 | 8.277 | 10.92 | 31.9 % |
| `core.parse_mib_s` | 10 | 64.43 | 65.10 | 1.0 % |
| `core.search_frame_10000_ms` | 10 | 0.666 | 0.704 | 5.8 % |
| `core.search_frame_100_ms` | 10 | 0.481 | 0.511 | 6.3 % |
| `core.update_encode_ms` | 10 | 0.424 | 0.428 | 1.0 % |
| `server.key_to_frame_p50_ms` | 2 | 0.517 | 0.527 | 2.0 % |
| `server.key_to_frame_p99_ms` | 2 | 1.154 | 1.174 | 1.7 % |
| `server.memory_pane_empty_mib` | 2 | 0.430 | 0.431 | 0.2 % |
| `server.memory_pane_scrollback_mib` | 2 | 6.700 | 6.703 | 0.0 % |
| `server.reattach_ms` | 2 | 9.716 | 9.923 | 2.1 % |

Memory and throughput repeat well within the 10 % limit. A difference of more than 10 % in `core.key_to_frame_p50_ms`,
`core.key_to_frame_p99_ms` or `core.pane_start_ms` from a single run can be noise and needs repeated runs on both engines
before it is judged.

## Old engine

| Metric | Median | p95 | Unit | Runs |
|---|---|---|---|---|
| `core.key_to_frame_p50_ms` | 0.129 | 0.141 | ms | 5 |
| `core.key_to_frame_p99_ms` | 0.576 | 0.886 | ms | 5 |
| `core.memory_pane_empty_mib` | 0.934 | 0.936 | mib | 5 |
| `core.memory_pane_images_mib` | 65.98 | 65.99 | mib | 5 |
| `core.memory_pane_scrollback_mib` | 13.80 | 13.80 | mib | 5 |
| `core.pane_output_mib_s` | 48.19 | 48.34 | mib_s | 5 |
| `core.pane_start_ms` | 9.774 | 12.74 | ms | 10 |
| `core.parse_mib_s` | 64.55 | 64.63 | mib_s | 5 |
| `core.search_frame_10000_ms` | 0.667 | 0.780 | ms | 5 |
| `core.search_frame_100_ms` | 0.483 | 0.543 | ms | 5 |
| `core.update_encode_ms` | 0.426 | 0.427 | ms | 5 |
| `server.key_to_frame_p50_ms` | 0.517 | 0.573 | ms | 9 |
| `server.key_to_frame_p99_ms` | 1.154 | 1.527 | ms | 9 |
| `server.memory_pane_empty_mib` | 0.430 | 0.432 | mib | 5 |
| `server.memory_pane_scrollback_mib` | 6.700 | 6.726 | mib | 5 |
| `server.reattach_ms` | 9.716 | 10.08 | ms | 10 |

## New engine

Filled when the measurement on the new engine is done.

## Comparison

Filled when the measurement on the new engine is done, with `node scripts/perf-compare.mjs --percent 10`.

## Search frames

A frame while a search is open costs more on libghostty-vt 1.1.0 in one case and less in the other. Measured on
2026-12-17 on the machine above, **under load**: these runs did not wait for a load average below 2.0. The 1-minute
load average was between 7.1 and 8.2 during the runs of the first table and between 5.2 and 7.0 during those of the
second (5-minute: 4.5 to 4.7), with a macOS system process keeping one core busy. The owner waived the limit for this
measurement. The old engine was therefore also built and run again, alternating with the new one, so both sides saw the
same load.

The newest match current, the state right after typing a search (`core.search_frame_100_ms` and
`core.search_frame_10000_ms`, median of 5 alternating invocations of 5 runs each):

| Metric | Old engine, record | Old engine, same session | 1.1.0 | 1.1.0 against the record | against the same session |
|---|---|---|---|---|---|
| `core.search_frame_100_ms` | 0.483 ms | 0.482 ms | 0.426 ms | 11.7 % faster | 11.5 % faster |
| `core.search_frame_10000_ms` | 0.667 ms | 0.672 ms | 0.584 ms | 12.5 % faster | 13.1 % faster |

`node scripts/perf-compare.mjs --percent 10 --scope core.search_frame perf/engine-old-darwin-arm64.json <run.json>`
prints `PERF OK`.

An older match current, halfway back in the history (the same frame as above, 3 alternating invocations; a temporary
test, not part of the tree):

| Matches | Old engine | 1.1.0 | Loss |
|---|---|---|---|
| 100 | 0.488 ms | 0.561 ms | 15 % |
| 10,000 | 0.669 ms | 1.053 ms | 57 % |

This is above the 10 % limit, and the owner accepted it for 0.0.2. It applies to a frame that follows new output while a
search is open and the current match is not the newest one, which includes the moment newer output contains a further
match. A frame without new output does not pay it.

The cause: the safe binding of 1.1.0 tells which match is selected only as the result of a step, so holzWave steps to
the neighbouring match and back, and each step re-reads the live screen and walks the matches in the history. For the
newest match holzWave can keep its remembered position instead, after checking that the list of matches still starts
with it. For any other match it cannot derive the number safely without asking, because the list is not strictly in
reading order while the search covers two pages of live screen. A remembered number would then be wrong.

## Behaviour differences

What a program or a user sees differently with libghostty-vt 1.1.0. Each row is one golden of
`core/tests/engine_parity.rs` that differs from the old engine. Every one is a change made upstream
([libghostty-vt release notes](https://lib.ghostty.org/vt/release-notes.html)), and the owner accepted each on
2026-12-16. None needed a change in holzWave's adapter.

| Case (golden) | Old engine | 1.1.0 | Class | Upstream | What a user or a program sees |
|---|---|---|---|---|---|
| `reply_modifier_keys_query` | `CSI ? 4 m` got no reply | `CSI > 4;1 m`, or `4;2` when state 2 is on | upstream change | 1.1.0, XTQMODKEYS is answered | A program learns the modifyOtherKeys state |
| `reply_win32_input_mode_query` | mode 9001 reported as unknown (`0`), also after a program set it | known and off (`2`), on (`1`) once set | upstream change | 1.1.0, mode 9001 is tracked | A program may set the mode; the bytes holzWave sends for keys do not change |
| `reply_printer_status` | `CSI ? 15 n` got no reply | `CSI ? 13 n` (no printer) | upstream change | 1.1.0, status reports are answered | A program that waits no longer times out |
| `reply_user_defined_keys` | `CSI ? 25 n` got no reply | `CSI ? 21 n` (locked) | upstream change | 1.1.0, status reports are answered | As above |
| `reply_keyboard_status` | `CSI ? 26 n` got no reply | `CSI ? 27;0 n` | upstream change | 1.1.0, status reports are answered | As above |
| `reply_locator_status` | `CSI ? 55 n` and `56 n` got no reply | `CSI ? 50 n` and `CSI ? 57;0 n` | upstream change | 1.1.0, status reports are answered | As above |
| `prompt_mark_after_a_wrap` | A prompt mark at column 0 left the row above joined to the prompt row | The mark ends the soft wrap | upstream change | 1.1.0, `OSC 133;A` at column 0 ends the wrap | A copy, and a wider window, keep output and prompt on their own lines, also after zsh's padding to the line end |
| `skin_tone_after_a_text_style_emoji` | U+261D U+1F3FD took one cell | two cells | upstream change | 1.0.2, a skin tone widens a text-style emoji | In every pane (grapheme clustering is on by default) the cursor moves one column further; a program that counts one cell can misalign that line |
| `two_resizes_at_a_wrapped_command_line` | With `redraw=last`, a column resize cleared only the cursor's row of a wrapped command line | It clears every row of the line; the cursor column can differ | upstream change | 1.1.0, `redraw=last` clears the wrapped line | No stale copy of the command before the shell redraws it. holzWave's shell hooks do not send `redraw=last` |
| `erase_screen_right_after_a_command_line` | Erase display right after a command line pushed the screen into the history (3 rows in the case) | The screen is erased, nothing goes into the history | upstream change | 1.1.0, `ED 2` no longer scrolls while a command runs | With shell marks, after `tput clear` or `CSI H CSI 2J` the text that was on the screen can no longer be scrolled back to; macOS `clear` now leaves history and screen empty |

About the last row: it was measured with the three byte sequences `H 2J` (as `tput clear`), `H 2J 3J` (Linux `clear`)
and `3J H 2J` (macOS `clear`), not by running those programs. Linux `clear` left nothing on either engine, Ctrl+L at a
prompt still keeps the screen in the history, and without shell marks the old engine already behaved like 1.1.0.

Other differences that no golden of that file holds, accepted the same way:

- 1.1.0 also answers the macro space (`CSI ? 62 n`), memory checksum (`CSI ? 63 ; Pid n`, always `0000`), data
  integrity (`CSI ? 75 n`) and multiple sessions (`CSI ? 85 n`) reports and the DECRQSS form of XTQMODKEYS
  (`DCS $ q > 4 m ST`), all silent before. `core/tests/replies.rs` pins them.
- A chunked Kitty image over the storage limit is refused as soon as one chunk would pass it, not at the last chunk
  (`core/tests/kitty_hostile.rs`).
- Named in the upstream release notes and not measured here: insert and delete lines keep soft wraps (1.0.2), and a
  column resize leaves fewer stale prompts (1.0.1).

## Tests

Run on 2026-12-16 on macOS on arm64 with libghostty-vt 1.1.0.

| Suite | Passed | Failed | Ignored |
|---|---|---|---|
| `cargo test --workspace` | 5721 | 0 | 54 |
| `cargo test -p holzwave-server --features in-process-workers` | 2001 | 0 | 8 |
| `npm run build` | passes | | |
| `npm test` | 1157 | 0 | 0 |
| `npm run test:browser`, Chromium and WebKit | 588 | 0 | 0 |

No test of the old engine's tree is missing from the Rust test list, and no `#[ignore]` was added.

Known failures: none. An earlier workspace run on a heavily loaded machine had three timeouts in the picture-cap tests of
`server/tests/worker.rs`; that target passed alone right after, and in the run above.

These suites were not run on Linux, except the core suite named under "Platforms". On Windows only the check named under
"Platforms" ran, before the goldens were rewritten.

## Platforms

Filled when the measurement on the new engine is done. So far only macOS on arm64 is measured. No Linux machine ran anything
below; every Linux row ran in a Docker container (Ubuntu, Rust 1.100.1, Zig 0.17.1) on the Apple Silicon Mac of "Machine",
with a Docker VM of about 8 GiB and two cargo jobs. Nothing in this section is a measurement of speed.

**Linux aarch64, native arm64 container, 2026-12-17.** The engine was built in the container by `scripts/engine.sh` from the
two checked archives (never the Mac's build).

- `sh scripts/linux-container-test.sh core`: 139 test binaries, 3057 passed, 0 failed, 47 ignored;
  `the_linked_engine_is_the_pinned_version_and_optimize_mode` passes.
- `sh scripts/web-container-test.sh image`: the server image builds its own engine and passes its 62 runtime checks.
- `sh scripts/release-linux-arm64.sh 0.0.1`: the deb, the rpm and the AppImage were built and read back as aarch64 (583 s
  with the images already built). The application binary holds the engine's version record (library version 1.1.0, target
  aarch64-linux-gnu). The packages were not started, not on ARM Linux hardware and not in the container (it has no display).

**Linux x86_64, emulated (Rosetta) amd64 container, 2026-12-17.** Zig is not started under emulation: `scripts/engine.sh build
x86_64-unknown-linux-gnu` ran on the Mac and only that folder was mounted read-only into the container. The whole core mode
(`HOLZWAVE_LINUX_ARCH=amd64 sh scripts/linux-container-test.sh core`, no test left out) ran in two passes:

- First pass, with the default test threads: 139 test binaries, 3042 passed, **15 failed**, 47 ignored. 14 were time-bound
  tests (cancel, retry, redirect and attach tests of `ai_agent`, `ai_http`, `pane_images`, `pool_shell` and `remote_pane`) that
  missed their bounds under emulation; they pass when run one at a time (checked by a rerun of those tests with
  `--test-threads=1`). One was deterministic: `pty::lookup_tests::a_helper_that_cannot_be_started_gives_none`, because glibc's
  `posix_spawn` does not report a failed exec under Rosetta (checked with a small program in both containers: spawn of a missing
  program fails on arm64 and succeeds on amd64). That function is used by the macOS lookup only, so no product behaviour was
  affected; the test now starts the child with fork and exec. None of the 15 involves the engine.
- Second pass, after that test change and with one test thread per binary on an emulated architecture (the script does that by
  itself; the same tests run): 139 test binaries, **3057 passed, 0 failed, 47 ignored**, the same counts as the arm64
  container; `the_linked_engine_is_the_pinned_version_and_optimize_mode` passes on x86_64. About 25 minutes with a warm target
  volume.

**macOS arm64 app and Windows (GNU ABI) installer, built on the Mac, 2026-12-17.** `sh scripts/cross-check.sh all` passed:
`cargo check` of the core, the app and the host for the Linux and Windows GNU targets, each against the engine built for its own
target. The build steps of `scripts/release-macos.sh` were run by hand in the script's order (the script itself refuses a `main`
that differs from `origin/main`, so it was not run as a whole and no DMG was made): the app was signed ad hoc, `bundle-check-macos.sh`
passed, and the app binary links the static 1.1.0 library (it holds no version record, because the linker drops the function that
only the tests call). `sh scripts/release-windows-cross.sh 0.0.1` built the installer (13,648,371 bytes); its executable holds the
engine's version record (library version 1.1.0, x86_64, windows, gnu). Neither the app nor the installer was started or installed.

**Flatpak, arm64 container, 2026-12-17.** `sh scripts/build-flatpak.sh --container-build` ran flatpak-builder over the whole
manifest in a privileged container (Docker Desktop VM of about 8 GiB, the container saw four CPUs, GNOME 51 runtime and SDK
extensions already in the Docker volume): about ten and a half minutes. The `rust` module installed Rust 1.100.1 and its version
check passed, `scripts/engine.sh` verified both engine archives against the pin and the upstream signature again in the sandbox
and built the engine (ReleaseSafe, aarch64), the app was built against it, `ldd` found every library of the binary in the
runtime, and the log of the app module has no download line. The Flatpak was not started and the x86_64 archives were not used.

**Not run.** x86_64 Linux packages (they are built on a native amd64 machine only; the emulated package route was not run on the
checked engine). Any Linux machine, desktop or display. The server and app suites on Linux, the Linux perf group, a start of the
Flatpak and its x86_64 build.

**Windows x86_64 MSVC, build and test check (no measurement).** GitHub `windows-2025` runner, commit `c614053`, run
`49821213155` of `windows-engine.yml`, 2026-12-16: the engine built from the checked source release, 56 tests of
holzwave-core passed (`engine_version`, `engine_traps`, `png_hook_order`, `ghostty_engine`, `scrollback`, `search`,
`kitty_hostile`) and the installer was packed. It was not installed or run on Windows hardware. Windows arm64 was not
built.

## Untested paths

`.github/workflows/release.yml` was changed and checked with `actionlint`, `zizmor` and the policy tests only. No GitHub run
was started for it. These jobs and scripts first run on GitHub in the 0.0.2 release run:

- **`linux` job, both matrix entries (x86_64 on `ubuntu-24.04`, aarch64 on `ubuntu-24.04-arm`).** New step: the pinned Rust
  toolchain on the runner. `scripts/release-linux-container.sh` and `scripts/release-linux-arm64.sh` fetch the two engine
  archives on the host (`scripts/engine-container.sh`, `engine.sh fetch`, which builds the archive verifier with cargo) and
  build the engine inside the container. The aarch64 script ran on this Mac in a native arm64 container; the x86_64 script
  never ran with the checked engine, not even emulated (see "Platforms"). Neither ran on a GitHub runner.
- **`macos` job.** Unchanged, but it now builds the engine through `scripts/release-macos.sh`, which ran on this Mac only as
  its build steps by hand, not as the script (the script refuses a `main` that differs from `origin/main`). The Zig
  install step and the `engine.sh build` on a `macos-26` runner have not run.
- **`windows` job.** Unchanged. It builds the engine through `scripts/release-windows.ps1` and `scripts/engine.ps1`, which
  ran once on a `windows-2025` runner in `windows-engine.yml` (see "Platforms") and not in this workflow.
- **`image` job, both architectures.** Unchanged. The Dockerfile builds the engine; it built and passed its runtime checks for
  arm64 on this Mac, never for amd64.
- **`preflight`, `wsh-linux`, `notices`, `image-push`, `attest`, `release`.** Unchanged and not affected by the engine.

