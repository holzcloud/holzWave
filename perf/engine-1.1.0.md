<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Engine upgrade to libghostty-vt 1.1.0: performance record

Throughput and memory of the terminal engine before and after the upgrade, on one machine. A loss of more than 10 % in
throughput or in memory per pane is judged by the owner before the new engine is accepted.

The record of the old engine is [`engine-old-darwin-arm64.json`](engine-old-darwin-arm64.json).
The record of the new engine is [`engine-1.1.0-darwin-arm64.json`](engine-1.1.0-darwin-arm64.json); "New engine" says how it
was taken, which is not the way of the old one.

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

Measured on 2026-12-17 on the machine of "Machine" (mains power, battery 100 %, low power mode off), **under load**, which is
not the condition of the old record. The owner chose to measure under load instead of freeing the machine, so the limit of a
1-minute load average below 2.0 was not kept. Other projects were compiling on the machine and a macOS system process kept
a core busy; nothing was stopped. The load average read at the start and the end of every run (1, 5 and 15 minutes) is in
this table; the whole list is the run order of the pairs below.

| Group | Runs | Load average, 1 minute | 5 minutes | 15 minutes |
|---|---|---|---|---|
| core, the new engine and the old one alternating | 10 pairs, 20 runs | 4.9 to 8.2 | 5.9 to 7.4 | 6.5 to 7.1 |
| server, the same | 4 pairs, 8 runs | 5.2 to 21.8 | 6.3 to 19.8 | 6.6 to 15.2 |

The server group ran while the old engine's server test binary was being built for the partner runs and while another
project compiled, which is why its load went up to 21.8.

| | |
|---|---|
| Measured tree | commit `1480c7a` (the record names it) |
| Binding | libghostty-rs `0d92d01ea5da465961d82f33a3eacbdb40b38a56` |
| Engine | libghostty-vt 1.1.0, Ghostty `58deb5fb92503433c9da25047f9e7932b0ef1a2c`, built by `scripts/engine.sh` |
| Engine optimisation | Zig `ReleaseSafe` (the pin; nothing can override it) |
| Toolchain | rustc 1.100.1, Zig 0.17.1 |
| Cargo profile | `release` (thin LTO, one codegen unit) |

Commands, as in "Method" (`perf-check.sh` builds the engine and the page when they are missing and measures nothing else):

```sh
sh scripts/perf-check.sh --measure-only core
sh scripts/perf-check.sh --measure-only server
```

Each invocation gives one run file (five runs per metric, ten for `pane_start_ms` and `reattach_ms`). Two things differ from
the old record's method, both because of the load:

- **A partner of the old engine ran after each new run.** The old engine (engine of `d55873e`, perf tests of `e7f5a9c`, whose
  `core/tests/perf.rs` and `server/tests/perf.rs` are the files of this tree byte for byte) was built in a scratch folder and
  measured with the same command, alternating with the new one, so both saw the same load. For the server group the old
  tree's own page was built for it. The comparison against the old record is made as well (below), but a record taken at a
  load average below 2.0 is not a fair partner for a run taken at 5 to 8.
- **No two runs agreed within 5 % on every median**, which is the old record's condition for a result. In ten core runs the
  closest pair differs by 6.4 % (`pane_start_ms`; no other metric of it by more), and `key_to_frame_*` and `pane_start_ms`
  move by factors between runs (table below). The record in `perf/engine-1.1.0-darwin-arm64.json` is therefore not one run:
  every metric is the **median of the run medians** (ten for core, four for server), `p95` the median of the run p95 values and
  `runs` the sum of the runs behind them. The old record is one run. The same aggregate of the old engine's partner runs is
  the "same session" column.

The noise floor of this session, lowest and highest run median of the new engine (and of the old one, in the same
alternation):

| Metric | Runs | New: lowest | New: highest | New: spread | Old: lowest | Old: highest | Old: spread |
|---|---|---|---|---|---|---|---|
| `core.key_to_frame_p50_ms` | 10 | 0.0395 | 0.218 | 452 % | 0.0378 | 0.208 | 449 % |
| `core.key_to_frame_p99_ms` | 10 | 0.0852 | 3.26 | 3722 % | 0.0795 | 3.08 | 3773 % |
| `core.memory_pane_empty_mib` | 10 | 2.258 | 2.262 | 0.2 % | 0.9297 | 0.9355 | 0.6 % |
| `core.memory_pane_images_mib` | 10 | 68.79 | 72.92 | 6.0 % | 67.85 | 73.94 | 9.0 % |
| `core.memory_pane_scrollback_mib` | 10 | 12.32 | 12.32 | 0.0 % | 13.80 | 13.80 | 0.0 % |
| `core.pane_output_mib_s` | 10 | 39.60 | 49.39 | 24.7 % | 39.51 | 47.94 | 21.3 % |
| `core.pane_start_ms` | 10 | 3.230 | 9.975 | 209 % | 3.059 | 8.215 | 169 % |
| `core.parse_mib_s` | 10 | 60.54 | 70.00 | 15.6 % | 55.22 | 64.22 | 16.3 % |
| `core.search_frame_10000_ms` | 10 | 0.5846 | 0.7038 | 20.4 % | 0.6661 | 0.7120 | 6.9 % |
| `core.search_frame_100_ms` | 10 | 0.4242 | 0.5098 | 20.2 % | 0.4834 | 0.5684 | 17.6 % |
| `core.update_encode_ms` | 10 | 0.4774 | 0.5674 | 18.9 % | 0.4270 | 0.4456 | 4.4 % |
| `server.key_to_frame_p50_ms` | 4 | 0.5925 | 1.266 | 114 % | 0.2211 | 0.9562 | 333 % |
| `server.key_to_frame_p99_ms` | 4 | 2.538 | 4.383 | 73 % | 0.3754 | 3.731 | 894 % |
| `server.memory_pane_empty_mib` | 4 | 2.805 | 2.828 | 0.8 % | 0.4297 | 0.4326 | 0.7 % |
| `server.memory_pane_scrollback_mib` | 4 | 5.248 | 5.259 | 0.2 % | 6.711 | 6.728 | 0.2 % |
| `server.reattach_ms` | 4 | 4.884 | 8.664 | 77 % | 5.163 | 9.717 | 88 % |

`key_to_frame_p50_ms`, `key_to_frame_p99_ms` and `pane_start_ms` fall into two groups in both engines: runs at about 0.04 ms
(p50) and 3.3 ms (start), and runs at about 0.2 ms and 9.5 ms (runs 3 to 6 of the new engine against runs 1 and 7 to 10). In
this session the group of a run was not tied to the engine; it follows the minute, probably the scheduler's choice of core and
clock under load (a reading of the numbers, not proven). The old record, taken on a nearly idle machine, has 0.129 ms and
9.8 ms. Memory repeats to within 1 %, and the lowest `update_encode_ms` of the new engine lies above the highest of the old
one.

## Comparison

`node scripts/perf-compare.mjs --percent 10 perf/engine-old-darwin-arm64.json perf/engine-1.1.0-darwin-arm64.json` prints the
**record** columns; the same command on the aggregate of the old engine's partner runs gives the **same session** columns.
A change is in percent of the old value, positive meaning worse (slower, or more memory; for the MiB/s metrics lower
throughput). Everything here is **measured under load**, the load averages are above.

| Metric | Old record | 1.1.0 | Change against the record | Old, same session | Change against the same session | Verdict |
|---|---|---|---|---|---|---|
| `core.memory_pane_empty_mib` | 0.934 | 2.260 | +142.1 % | 0.933 | +142.3 % | **loss over 10 %** (all 10 pairs, spread 0.2 %) |
| `server.memory_pane_empty_mib` | 0.430 | 2.805 | +552.8 % | 0.432 | +549.2 % | **loss over 10 %** (all 4 pairs, spread 0.8 %) |
| `core.update_encode_ms` | 0.426 | 0.502 | +17.9 % | 0.438 | +14.6 % | **loss over 10 %** (all 10 pairs, +10 % to +27 %; lowest new run 0.477 ms is above highest old run 0.446 ms) |
| `core.key_to_frame_p50_ms` | 0.129 | 0.142 | +10.3 % | 0.083 | +71.3 % | blurred by the load: runs fall into two groups (0.04 and 0.2 ms) for both engines; pairs run from 44 % faster to 141 % slower, 2 of 10 above 10 %, geometric mean of the pairs +13.4 % |
| `core.key_to_frame_p99_ms` | 0.576 | 1.111 | +92.8 % | 0.682 | +62.9 % | blurred by the load: 0.085 to 3.26 ms between runs; geometric mean of the pairs +2.2 % |
| `core.pane_start_ms` | 9.774 | 6.421 | -34.3 % | 4.468 | +43.7 % | blurred by the load: 3.2 to 10.0 ms between runs; 7 of 10 pairs above 10 %, geometric mean of the pairs +27.0 %, so a loss is possible |
| `server.key_to_frame_p50_ms` | 0.517 | 1.017 | +96.9 % | 0.670 | +51.8 % | blurred by the load (up to 21.8): the new engine was higher in all 4 pairs (+3 % to +168 %), but the old one itself ran from 0.22 to 0.96 ms |
| `server.key_to_frame_p99_ms` | 1.154 | 3.304 | +186.3 % | 2.910 | +13.5 % | blurred by the load: old 0.38 to 3.73 ms, new 2.5 to 4.4 ms |
| `core.pane_output_mib_s` | 48.19 | 40.81 | +15.3 % (slower) | 42.71 | +4.5 % (slower) | no loss: in pairs 1 to 5 both engines ran at 39.5 to 40.8 MiB/s and in pairs 7 to 10 at 45 to 49 (pair 6: old 45.3, new 40.5); against the idle record both are lower; geometric mean of the pairs +0.7 % (faster) |
| `core.parse_mib_s` | 64.55 | 68.78 | -6.6 % | 63.09 | -9.0 % (faster) | no loss; the new engine was faster in all 10 pairs (8 % to 17 %) |
| `core.memory_pane_images_mib` | 65.98 | 69.68 | +5.6 % | 69.46 | +0.3 % | within 10 %; the difference against the record is the old engine's own change between sessions (67.9 to 73.9 MiB) |
| `core.memory_pane_scrollback_mib` | 13.80 | 12.32 | -10.7 % | 13.80 | -10.7 % | less memory (a gain) |
| `server.memory_pane_scrollback_mib` | 6.700 | 5.258 | -21.5 % | 6.724 | -21.8 % | less memory (a gain) |
| `core.search_frame_100_ms` | 0.483 | 0.442 | -8.5 % | 0.497 | -11.2 % | faster, the newest match current (see "Search frames" for the other case) |
| `core.search_frame_10000_ms` | 0.667 | 0.606 | -9.1 % | 0.685 | -11.5 % | faster, as above |
| `server.reattach_ms` | 9.716 | 6.184 | -36.4 % | 9.090 | -32.0 % | faster; both engines varied from 4.9 to 9.7 ms between runs |

Both commands print `PERF WORSE` (exit status 1): the status of the 10 % rule when a metric is over it, including the ones
the load blurs. The perf comparison script does not know the noise; the verdict column is the reading of this record.

### Losses over 10 % for the owner

Judged clearly, in the same direction against the record and against the same session, with no overlap of the runs:

1. **Memory of an empty pane**: `core.memory_pane_empty_mib` 0.934 to 2.260 MiB (+142 %) and `server.memory_pane_empty_mib`
   0.430 to 2.805 MiB (+553 %). About 1.3 MiB more for every pane (core) and 2.4 MiB (server) at the first frame. Cause: see
   "Cause".
2. **Frame encoding**: `core.update_encode_ms` 0.426 to 0.502 ms (+18 % against the record, +15 % against the same session).
   Cause: see "Cause".

Not judged because the load blurs them, to be repeated on an idle machine before the owner relies on them: `core.key_to_frame_p50_ms`,
`core.key_to_frame_p99_ms`, `core.pane_start_ms`, `server.key_to_frame_p50_ms`, `server.key_to_frame_p99_ms`. In every one of
them the new engine's median is above the old one's; the size is not known. `core.pane_start_ms` is the most likely to be a
real loss.

Gains: scrollback memory (-10.7 % core, -21.8 % server), parse throughput (+9 %), search frames of the newest match (about -11 %)
and reattach.

## Cause

Two of the losses over 10 % ("Comparison") were looked into: the memory of an empty pane and the cost of a frame. The shipped
engine stays `ReleaseSafe`. For comparison only, the same two verified source archives were built once more by hand with the
build command of `scripts/engine.sh` and `-Doptimize=ReleaseFast`, into a folder made by `mktemp -d` outside the repository
(each archive checked against the pin and the upstream signature again by `holzwave-engine-verify`; Zig 0.17.1, target
`aarch64-macos.13.0`, about two minutes). It was linked by one cargo call each with `GHOSTTY_DIR` set to that folder and a
`CARGO_TARGET_DIR` of its own, so nothing else was built against it, and the folder is deleted. Nothing in `scripts/` or
`packaging/engine/` names that mode, and no script, test or release links it. The version test refuses it:

```text
the linked libghostty-vt was built in ReleaseFast, packaging/engine/pin.txt names ReleaseSafe
  left: "ReleaseFast"
 right: "ReleaseSafe"
test result: FAILED. 0 passed; 1 failed (the_linked_engine_is_the_pinned_version_and_optimize_mode)
```

Everything below was measured **under load** (the 1-minute load average was 5.4 to 9.7 for these runs; 5-minute 7.5 to 9.3), on
the machine of "Machine".

### The three engines side by side

The core metrics of the memory and the frames (`core/tests/perf.rs`, the same tests and command as above, selected by name),
seven rounds, each round running the shipped `ReleaseSafe` engine, the comparison `ReleaseFast` build and the old engine one
after the other. Median of the seven run medians, lowest and highest run median in brackets:

| Metric | 1.1.0 `ReleaseSafe` (shipped) | 1.1.0 `ReleaseFast` (comparison) | Old engine (`ReleaseFast`) |
|---|---|---|---|
| `core.memory_pane_empty_mib` | **2.258** [2.26 to 2.26] | 0.764 [0.762 to 0.770] | 0.930 [0.930 to 0.932] |
| `core.memory_pane_scrollback_mib` | 12.32 [12.3 to 12.3] | 13.80 [13.8 to 13.8] | 13.80 [13.8 to 13.8] |
| `core.update_encode_ms` | **0.549** [0.491 to 0.554] | 0.606 [0.548 to 0.619] | 0.485 [0.427 to 0.490] |
| `core.key_to_frame_p50_ms` | 0.0395 [0.0378 to 0.0645] | 0.0421 [0.0387 to 0.228] | 0.0393 [0.0337 to 0.229] |
| `core.key_to_frame_p99_ms` | 0.104 [0.098 to 3.89] | 0.103 [0.098 to 2.13] | 0.111 [0.095 to 2.11] |
| `core.pane_start_ms` | 3.38 [3.22 to 8.38] | 3.16 [3.00 to 8.98] | 3.07 [2.98 to 3.80] |
| `core.search_frame_100_ms` | 0.490 [0.437 to 0.506] | 0.508 [0.444 to 0.515] | 0.551 [0.482 to 0.612] |
| `core.search_frame_10000_ms` | 0.679 [0.597 to 0.705] | 0.664 [0.569 to 0.673] | 0.772 [0.677 to 0.782] |

Memory of an empty pane: `ReleaseSafe` is 143 % above the old engine and `ReleaseFast` of 1.1.0 is 18 % below it. Frame:
`ReleaseSafe` is 13 % above the old engine and `ReleaseFast` of 1.1.0 is 25 % above it, 10 % above `ReleaseSafe`. The latency
rows move between the two groups of "New engine" and say nothing here.

### Memory: resident against dirty, and where it is

A test process holding eight empty engines (160 by 50 cells, default scrollback, after the first frame was read), looked at with
`footprint`, `vmmap` and a scan of its own resident pages (a temporary test, not in the tree). Three runs per build agree
within 1 %; the figures are per engine, from the run that is listed:

| | `ReleaseSafe` | `ReleaseFast` | Old engine |
|---|---|---|---|
| Dirty memory added by the engines (`footprint`) | 2,224 KiB | 712 KiB | 888 KiB |
| Resident memory added (`ps`), difference to `ReleaseSafe` | 0 | 1,514 KiB less | 1,344 KiB less |
| Dirty memory, difference to `ReleaseSafe` | 0 | 1,512 KiB less | 1,336 KiB less |
| Swapped or compressed (`vmmap`) | 0 | 0 | 0 |
| The library's own page memory (`vmmap`, tag 1): regions of 400 KiB | 32 (4 per engine) | 8 (1 per engine) | 8 (1 per engine) |
| the same, virtual / resident / dirty | 12,800 / 12,800 / 12,800 KiB | 3,200 / 640 / 640 KiB | 3,200 / 640 / 640 KiB |
| Bytes of `0xAA` in the resident pages of the process | 1,629 KiB per engine | 0 | 0 |

Resident and dirty memory are the same pages here: the added memory is dirty anonymous memory, nothing is clean, shared,
swapped or compressed, so counting dirty instead of resident changes no verdict. The figures of `footprint` (2,224, 712 and
888 KiB) agree with the perf metric (2.258, 0.764 and 0.930 MiB) to within 40 KiB per engine.

What the scan shows: in `ReleaseSafe` all four 400 KiB regions of an engine are fully resident; three of them hold nothing but
the byte `0xAA` (1,200 KiB per engine; the fourth is the active page, zero-filled), and the rest of the `0xAA` bytes (about
430 KiB) sit in ordinary heap blocks. In `ReleaseFast`, and in the old engine, the same regions exist but only the first one
is touched (640 KiB resident for all eight engines, 80 KiB each).

What the library's source says (Ghostty 1.1.0, `src/terminal/PageList.zig`): the page pool is preheated with
`page_preheat = 4` pages and "pages are demand-paged ... so this only costs us address space"; and, where the first page
is made, "in runtime safety modes we have to memset because the Zig allocator interface will always memset to 0xAA for
undefined". So the allocator interface of Zig writes `0xAA` over every fresh allocation in a safety build, which touches
the three preheated pages that nothing uses yet, and an explicit `memset` zero-fills the active one. In `ReleaseFast` neither
happens and those pages cost address space only.

Reading: the extra memory is real resident memory, but it is the **fill of memory by Zig's safety mode** on pages that nothing
uses yet, not more live data. The library's page memory alone accounts for 1,520 KiB per engine of the 1,512 KiB the two builds
differ by: 1,200 KiB of `0xAA` in the three preheated pages that nothing uses, and the 400 KiB of the first page, written
with zeros, where the other build touches 80 KiB. It is paid at the first
frame and paid back later: the pages the scrollback would take are already there. The two figures together, an empty pane and
the same pane after 30,000 lines, give 2.258 + 12.324 = 14.58 MiB on 1.1.0 and 0.934 + 13.80 = 14.73 MiB on the old engine
(the record's medians), so a pane that fills its history does not cost more in the end; only a pane that stays near-empty
carries the 1.3 MiB. This confirms the assumption of the research (Zig fills undefined memory in safe modes) and shows
that the preheat of four pages is what multiplies it.

### Frame cost: the engine's update, not the safety mode

The metric `core.update_encode_ms` is the engine update plus the wire encode. Timed apart (a temporary test, four rounds per
build, median of five means of 200 forced full frames of 160 by 50 coloured cells):

| | Old engine | 1.1.0 `ReleaseSafe` | 1.1.0 `ReleaseFast` |
|---|---|---|---|
| Engine update, ms | 0.290 (0.290 to 0.291) | 0.337 (0.334 to 0.344) | 0.399 (0.391 to 0.407) |
| Wire encode, ms | 0.141 (0.139 to 0.142) | 0.139 (0.139 to 0.139) | 0.139 (0.138 to 0.139) |

The encode is holzWave's own code and did not change (0.139 ms on all three). The whole difference is in `update()`:
16 % above the old engine in `ReleaseSafe`, 38 % in `ReleaseFast`. So the safety checks of `ReleaseSafe` are not the cause:
the build without them is slower.

A sample of the loop of `update()` alone (`sample`, 1 ms, 5 s per build; one profile each, so only a direction), the share of the
time of the active thread by where the function is:

| Where the time is | Old engine | 1.1.0 `ReleaseSafe` | 1.1.0 `ReleaseFast` |
|---|---|---|---|
| The library's C functions (`ghostty_render_state_row_cells_get` and what it calls) | 37.4 % | 40.0 % | 27.3 % |
| `malloc` and `free` (a text buffer per cell and the binding's vectors) | 30.0 % | 24.9 % | 22.6 % |
| The Rust binding (`libghostty_vt`: style, graphemes, conversion) | 12.4 % | 18.9 % | 16.1 % |
| holzWave's `read_row` (with parts of the binding inlined) | 20.2 % | 16.1 % | 33.8 % |
| Frames in 9 s of the same loop | 24,177 | 20,752 | 18,489 |

What it shows: in every build the time goes into the calls that read one cell at a time (about 8,000 cells per frame, with a
handful of calls and one text allocation each; `read_row` in `core/src/ghostty.rs`). With 1.1.0 the binding adds work in that
loop that the old one did not show as separate functions: the conversion of the style (`Style::try_from`, 3 % of the time) and
the reading of the cell text (`graphemes_utf8`, 4 %), and its vectors grow with `RawVec::finish_grow`. The distribution between
the three builds moves with the inlining of the Rust side, so the table does not name one function as the cause; it names the
per-cell protocol. That `ReleaseFast` is slower than `ReleaseSafe` here was reproduced in every round and is not explained.

### What holzWave could do about it, without leaving `ReleaseSafe`

Options for the owner, none of them done and none measured beyond what is above:

1. **Accept it and say so.** 1.3 MiB more for a pane that stays nearly empty (2.4 MiB more per pane in the server group, whose pane is the engine
   plus the server's own state), nothing more for a pane that fills its history, and 16 % more engine time per full frame
   (about 0.05 ms on a 0.29 ms update). The shipped mode keeps its safety traps.
2. **Create an engine when its pane is first shown** and not when a session is restored. A restored window with many tabs
   would not pay 1.5 MiB per hidden pane. Changes the order of startup; the cost of the first frame of a pane would grow by
   the allocation.
3. **Ask Ghostty to preheat fewer pages in safe builds, or not to fill a preheated page**, or to expose the preheat count. The
   constant is compiled in (`page_preheat`) and neither the C headers of 1.1.0 nor the binding mention an option for it. Nothing was sent upstream. Patching the
   pinned archive is not an option: the archive is checked against the pin and its signature.
4. **Fewer calls per cell in `read_row`**: read the style once per run of cells with the same style, skip the text call for blank
   cells, avoid one `String` per cell. Not tried; the safe binding has no row-wise getter, which an upstream request could
   ask for.
5. **`ReleaseFast` for the shipped engine** would give 18 % less memory than the old engine, but an engine update 38 % slower
   than the old engine's and no safety trap in an engine that parses bytes from programs and the network. The owner's decision to ship
   `ReleaseSafe` rules it out; it is listed only because it was measured.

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

## Gate

The full gate of the release checklist on the final tree: commit `52cf2a9`, macOS on arm64, 2026-12-17, tree clean. `cargo`
at `~/.cargo/bin`, Zig 0.17.1, `--locked`, `npm ci` state of the repository (no package added). The machine was **not quiet**:
other projects compiled and ran containers during the whole run, and the 1-minute load average sampled every 20 seconds by
`all-gates.sh` was between 3.1 and 46.1 (median 6.6). No gate failed, so no rerun was needed; the perf gate is therefore a
guard under load, not a measurement.

| Command | Result |
|---|---|
| `sh scripts/release-preflight.sh` | not run: it is for a release version, and the version bump is not part of this work |
| `sh scripts/all-gates.sh` | exit 0, `ok 52cf2a9 4500s gates=4` in `target/all-gates/series.log` (a series of one: the checklist's three in a row were not made) |
| gate `cargo` (1514 s) | 7737 passed, 0 failed, 62 ignored in 319 test results: `cargo test --workspace --locked --offline --no-fail-fast` 5736 / 0 / 54, then the server with `--features in-process-workers` 2001 / 0 / 8. The project policy tests are part of it |
| gate `unit` (5 s) | `npm test` (builds the page with the TypeScript compiler first): 1159 passed, 0 failed |
| gate `browser` (2528 s) | `npm run test:browser`, Chromium and WebKit: 588 passed, 0 failed, no quarantined file |
| gate `perf` (453 s) | `PERF OK` for core, server and web against `perf/baseline-darwin-arm64.json` (2026-11-04). See the note below |
| `sh scripts/test-release-scripts.sh` | 61 checks, 0 failed |
| `sh scripts/test-check-package-notices.sh` | 23 checks passed; the deb, installer, rpm and AppImage branches were not exercised on this machine (tools missing), and the rpm and AppImage branches never run outside the notices job of the release workflow |
| `sh scripts/third-party-notices.sh --check` | up to date, exit 0 |
| `sh scripts/engine-advisories.sh` | engine commit `58deb5fb`: 18 advisories, 6 fixed, 0 missing, 0 unreviewed, 12 not in the library; exit 0 |
| `cargo deny check` | advisories ok, bans ok, licenses ok, sources ok, exit 0 (70 warnings, all "duplicate entries for crate") |
| `reuse lint` (reuse 6.3.0 through `uvx`) | compliant, 1632 of 1632 files with copyright and licence information |
| `sh scripts/check-dco.sh origin/main HEAD` | 29 commits signed off |
| `actionlint` | exit 0, no finding |
| `zizmor --offline .github/workflows` | zizmor 1.33.1, no findings (3 suppressed) |
| `(cd app && npm run test:web)` | 33 ok, 0 failed, 1 skipped (WebKit passkey: no virtual authenticator in that engine); Chromium 17 ok, WebKit 16 ok |
| `sh scripts/cross-check.sh all` | ok: `cargo check` of the core, the app and the host for the Linux and Windows GNU targets, each against its own engine build (one `rustls` deprecation warning, not new) |
| `sh scripts/web-container-test.sh image` | ok: the server image built its own engine in Docker and passed its 62 runtime checks |

The names of the tests: before the upgrade 6,284 names (`cargo test --workspace -- --list` and the server with the feature),
on this tree 6,330. Five names of the old list are gone: the five tests of the Zig package list of the Flatpak
(`every_zig_source_is_pinned_by_content_and_goes_below_zig_pkgs`, `the_derived_set_is_smaller_than_the_whole_list_of_ghostty`,
`the_ghostty_commit_of_the_manifest_is_the_one_of_the_pin_file`,
`the_pin_holds_a_ghostty_commit_and_an_engine_revision_that_cargo_lock_names` and
`the_tool_and_the_script_mode_say_that_the_files_are_generated_and_may_be_regenerated`). They tested files that no longer
exist, because the Flatpak now takes the engine as one checked source archive; the tests that replace them pin the engine
files by content and the pin by the commit and binding revision (`every_declared_engine_file_is_pinned_by_content`,
`the_engine_files_of_the_manifest_are_the_ones_of_the_pin`, `the_engine_pin_names_a_commit_and_a_binding_revision_that_cargo_lock_names`).
51 names are new. No other name is missing.

What the perf gate says and does not say: its limits are wide on purpose (a gross-regression guard, for example 4.447 MiB
for `server.memory_pane_empty_mib` against a baseline of 0.298), and the baseline is the old engine's, recorded on another
day. It passes with the values of "Comparison" (core empty pane 2.258 MiB against a limit of 5.392, server 2.812 MiB). So
`PERF OK` here is not an answer to the 10 % rule: the losses over 10 % under "Comparison" stand, and the baseline has not
been replaced.

Not part of the gate block and failing, known: `sh scripts/build-flatpak.sh --check` prints `manifest: ok` and then
`flatpak-check: FAILED` because `appstreamcli validate --no-net` warns `releases-not-in-order 0.0.1 << 0.0.1-beta4` for the
metainfo. The metainfo and the release versions were not changed by this work; the manifest of the engine passes.

Known failures: none. Nothing was waived.

The owner's decision on the engine is recorded under "Decision".

## Platforms

Speed was measured on macOS on arm64 only ("New engine", under load). No Linux machine ran anything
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

## Decision

2026-12-17. The owner accepted libghostty-vt 1.1.0, built `ReleaseSafe`, for 0.0.2 as it is ("accept"). The answer to the
question "Accept libghostty-vt 1.1.0 (ReleaseSafe) for 0.0.2 with the values and differences shown?" was given through the
selection dialog of the session and passed on by the coordinating agent; it is not a replacement of the baseline.

What it was made on (all measured under load, see "New engine", "Comparison" and "Gate"):

- Three losses over 10 % against the old engine: `core.memory_pane_empty_mib` 0.934 to 2.260 MiB (+142 %),
  `server.memory_pane_empty_mib` 0.430 to 2.805 MiB (+553 %) and `core.update_encode_ms` 0.426 to 0.502 ms (+18 %), with the
  cause under "Cause" (the safety fill of preheated pages, and the per-cell reads of the frame).
- The ReleaseSafe cost is accepted as the price of keeping the safety traps; no change to the build mode, the preheat or
  `read_row` was asked for.
- The six library advisories that the 1.1.0 pin fixes (see "Gate"), and the behaviour differences listed under "Behaviour
  differences", which the owner had already accepted one by one.

What stays open and was not ruled on separately by this answer:

- **Five metrics stay unmeasured**: `core.key_to_frame_p50_ms`, `core.key_to_frame_p99_ms`, `core.pane_start_ms`,
  `server.key_to_frame_p50_ms` and `server.key_to_frame_p99_ms`. The load blurred them; the new engine's median was higher in
  each and the size is not known (`core.pane_start_ms` most likely a real loss). They have not been repeated on an idle
  machine.
- The numbers above are from a loaded machine, not from the condition of the old record.
- The "Untested paths" list stands: the changed `release.yml` jobs run for the first time in the 0.0.2 release run. The
  platforms listed as not built or not run under "Platforms" are still not built or run.
- The AppStream warning of `sh scripts/build-flatpak.sh --check` (`releases-not-in-order 0.0.1 << 0.0.1-beta4`) stays.
- The Gate section's human check (starting the macOS app and comparing it with 0.0.1) was not done.

For the 0.0.2 release notes: they must state that after `tput clear` or `clear -x` with shell marks the cleared text can no
longer be scrolled back to (`ED 2` no longer scrolls into the history while a command runs), and that an empty pane takes
about 1.3 MiB more memory (core) and about 2.4 MiB more (server), which a pane that fills its history does not pay in the
end.

`perf/baseline-darwin-arm64.json` was not replaced: the perf guard keeps judging against the baseline of 2026-11-04.
