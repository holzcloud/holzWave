<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# The whole app: first baseline

Measured on 2026-12-25 on a **shared Mac**: a desktop session with other projects running, some of them compiling and testing
at times, and a macOS system process that kept one core busy all day. Nothing of another project was stopped. The screen was
**locked**, so every figure that needs a painted window is not measured on macOS. The figures are in
[`current-darwin-arm64.json`](current-darwin-arm64.json) and [`app-linux-aarch64.json`](app-linux-aarch64.json).

## Machine

| | |
|---|---|
| CPU | Apple M1 Max, 10 cores (8 performance, 2 efficiency) |
| Memory | 32 GB |
| System | macOS 27.3 (26C62) |
| Power | mains, battery at 100 % |
| Screen | locked for every run |
| Linux VM | Docker Desktop 29.10.2, 10 cores, 7.7 GiB, arm64 Ubuntu 26.04 |

## Build

| | |
|---|---|
| Commit | `0510c64`, both records |
| Runtime figures | the release build (thin LTO, one codegen unit) with the cargo feature `perf-harness` and the identifier `ch.holzcloud.holzwave.perf`; no shipped build has either |
| Sizes | the normal release packages built by the release scripts, without the harness, never published |
| Toolchain | rustc 1.100.1, Zig 0.17.1, Node 22.24.0 on the Mac |
| Debug information | the toolchain's `rust-objcopy` cannot load `libLLVM.dylib` by itself; for every macOS build of this record the compiler got `DYLD_FALLBACK_LIBRARY_PATH` for it, so the builds are stripped as released ones are |

## Method

```sh
sh scripts/perf-app.sh --only macos
sh scripts/perf-app.sh --only linux
node scripts/perf-size.mjs --build
node scripts/perf-size.mjs --released v0.0.1     # and v0.0.2
sh scripts/perf-check.sh --measure-only core    # and server, each followed by perf-baseline.mjs
```

The window is 1200 x 800 logical pixels; with eight panes (four columns, two rows) each pane was 33 columns by
17 rows on macOS and 36 by 17 in the VM. Every launch is a new process with an empty
data folder; the file caches of the system stay warm. Five launches per scenario, ten for the start. A run waits up to 30
minutes for a 1-minute load below 2.0 and then measures anyway.

- **Memory** (`app.memory_*`): the physical footprint on macOS, the proportional set size in the VM, summed over the app and
  its web engine processes; programs in panes are not counted. "Many panes" is eight empty panes. The figure per pane with
  full scrollback is what one more empty pane adds plus what filling it with 30,000 lines of 150 characters adds.
- **Idle and animation** (`app.idle_*`): after a settle of 10 s, a window of 30 s; CPU in percent of one core, wake-ups per
  second, with the window focused, unfocused, hidden and minimised; the animation is a looping two-frame picture.
- **Wake-ups** mean two things: on macOS the package idle wake-ups of Activity Monitor, with interrupt wake-ups beside them; in
  the VM the voluntary context switches of all threads. They are not comparable.
- **Start** (`app.start_*`): from the launch to the window built and to the first painted frame.
- **Key to paint** (`app.key_to_paint_*`): in the page, from a key to the task after the animation frame that drew its echo
  by `cat`: alone, while another pane runs `yes`, and with eight panes. The page's clock is about 1 ms coarse.
- **Output** (`app.output_*`): a 64 MiB file printed, as MiB per second and painted frames per second.
- **First use** (`app.first_use_*`): the first opening of the settings dialog and of a PDF preview in a fresh process.
- **Core and server** (`core.*`, `server.*`): the existing release tests, as in `scripts/perf-check.sh`.

## Load

macOS app launches (7 of 10 launches started or ended at a 1-minute load of 2.0 or more):

| Scenario | Launches | Lowest load | Highest load |
|---|---|---|---|
| memory | 5 | 1.91 | 2.27 |
| panes | 5 | 1.69 | 13.17 |

Linux VM launches, the load inside the VM (8 of 45 launches started or ended at a 1-minute load of 2.0 or more):

| Scenario | Launches | Lowest load | Highest load |
|---|---|---|---|
| memory | 5 | 1.19 | 1.96 |
| idle | 5 | 0.07 | 2.06 |
| animation | 5 | 0.07 | 3.39 |
| panes | 5 | 0.21 | 1 |
| start | 10 | 0.86 | 1.59 |
| latency | 5 | 1.59 | 6.18 |
| settings | 5 | 1.05 | 1.91 |
| pdf | 5 | 1.05 | 1.66 |

The core and server runs waited for a 1-minute load below 4 (not 2) and started at 3.96 and 3.89 on the Mac; the server run ended at 17.6 because another
project compiled during it. The package builds ran under load, which does not change a size.

## macOS figures

Shared Mac, screen locked: only what needs no painted window.

| Metric | Median | p95 | Unit | Launches |
|---|---|---|---|---|
| `app.memory_many_panes_mib` | 177.05 | 177.43 | mib | 5 |
| `app.memory_one_pane_mib` | 159.05 | 159.77 | mib | 5 |
| `app.memory_pane_scrollback_mib` | 5.66 | 5.9 | mib | 5 |

Core and server, the same commit:

| Metric | Median | p95 | Unit | Launches |
|---|---|---|---|---|
| `core.key_to_frame_p50_ms` | 0.06 | 0.07 | ms | 5 |
| `core.key_to_frame_p99_ms` | 0.15 | 0.29 | ms | 5 |
| `core.memory_pane_empty_mib` | 2.26 | 2.26 | mib | 5 |
| `core.memory_pane_images_mib` | 72.72 | 73.71 | mib | 5 |
| `core.memory_pane_scrollback_mib` | 12.33 | 12.33 | mib | 5 |
| `core.pane_output_mib_s` | 56.59 | 57.18 | mib_s | 5 |
| `core.pane_start_ms` | 3.43 | 4.53 | ms | 10 |
| `core.parse_mib_s` | 66.8 | 67.12 | mib_s | 5 |
| `core.search_frame_10000_ms` | 0.6 | 0.73 | ms | 5 |
| `core.search_frame_100_ms` | 0.45 | 0.56 | ms | 5 |
| `core.update_encode_ms` | 0.5 | 0.52 | ms | 5 |
| `server.key_to_frame_p50_ms` | 0.3 | 0.37 | ms | 9 |
| `server.key_to_frame_p99_ms` | 0.6 | 2.62 | ms | 9 |
| `server.memory_pane_empty_mib` | 2.82 | 2.84 | mib | 5 |
| `server.memory_pane_scrollback_mib` | 5.25 | 5.3 | mib | 5 |
| `server.reattach_ms` | 4.1 | 4.28 | ms | 10 |

## Linux VM figures (informational)

**Informational only, no budget depends on them.** A virtual X server, software drawing (which is why memory and the CPU of a
visible animation are far above any real desktop), a sandbox of the web engine turned off in the throwaway container, a
wake-up counted as a voluntary context switch.

| Metric | Median | p95 | Unit | Launches |
|---|---|---|---|---|
| `app.first_use_pdf_ms` | 175.54 | 215.28 | ms | 5 |
| `app.first_use_settings_ms` | 25 | 28 | ms | 5 |
| `app.idle_focused_animation_cpu_percent` | 454.59 | 470.49 | percent | 5 |
| `app.idle_focused_cpu_percent` | 1.37 | 1.7 | percent | 5 |
| `app.idle_focused_wakeups_per_s` | 95.44 | 186.11 | per_s | 5 |
| `app.idle_hidden_cpu_percent` | 0.27 | 0.4 | percent | 5 |
| `app.idle_hidden_tab_animation_cpu_percent` | 12.03 | 13.23 | percent | 5 |
| `app.idle_hidden_wakeups_per_s` | 15.6 | 16 | per_s | 5 |
| `app.idle_minimised_animation_cpu_percent` | 11.73 | 13.46 | percent | 5 |
| `app.idle_minimised_cpu_percent` | 0.23 | 0.4 | percent | 5 |
| `app.idle_minimised_wakeups_per_s` | 17.7 | 18.53 | per_s | 5 |
| `app.idle_unfocused_cpu_percent` | 0.63 | 1 | percent | 5 |
| `app.idle_unfocused_wakeups_per_s` | 15.5 | 20.6 | per_s | 5 |
| `app.key_to_paint_output_p99_ms` | 57 | 60 | ms | 5 |
| `app.key_to_paint_p50_ms` | 20 | 26 | ms | 5 |
| `app.key_to_paint_p99_ms` | 36 | 43 | ms | 5 |
| `app.key_to_paint_panes_p99_ms` | 41 | 42 | ms | 5 |
| `app.memory_many_panes_mib` | 929.22 | 931.03 | mib | 5 |
| `app.memory_one_pane_mib` | 870.49 | 890.68 | mib | 5 |
| `app.memory_pane_scrollback_mib` | 10.76 | 11.07 | mib | 5 |
| `app.output_frames_fps` | 31.87 | 35.88 | fps | 5 |
| `app.output_mib_s` | 25.07 | 45.32 | mib_s | 5 |
| `app.start_first_frame_ms` | 501.5 | 694 | ms | 10 |
| `app.start_ready_ms` | 125.5 | 227 | ms | 10 |

## Package sizes

MiB. A release has no asset for the parts of the macOS app or for the server image. The amd64 packages were built under CPU
emulation: the release script stops there because the AppImage cannot be built that way (`failed to run linuxdeploy`), so the
deb and rpm are the files its container build had made and checked, and the AppImage has no figure.

| Metric | 0510c64 (this record) | release 0.0.2 | release 0.0.1 |
|---|---|---|---|
| `size.linux_amd64_appimage_mib` | - | 91.49 | 91.11 |
| `size.linux_amd64_deb_mib` | 18.21 | 17.8 | 17.27 |
| `size.linux_amd64_rpm_mib` | 14.3 | 14 | 13.58 |
| `size.linux_arm64_appimage_mib` | 93.63 | 93.29 | 92.99 |
| `size.linux_arm64_deb_mib` | 18.11 | 17.71 | 17.29 |
| `size.linux_arm64_rpm_mib` | 14.14 | 13.85 | 13.54 |
| `size.macos_app_binary_mib` | 32.02 | - | - |
| `size.macos_app_mib` | 34.63 | - | - |
| `size.macos_dmg_mib` | 16.12 | 15.74 | 15.61 |
| `size.macos_wsh_mib` | 0.63 | - | - |
| `size.server_image_mib` | 242.19 | - | - |
| `size.windows_setup_mib` | 13.32 | 12.2 | 11.96 |

## Engine upgrade

The core and server figures before and after the upgrade to libghostty-vt 1.1.0, from the records of that upgrade
([engine-1.1.0.md](engine-1.1.0.md)), with the figures of this commit beside them. Grid 160 x 50; core memory is per pane of
eight held at once, server memory per pane of 50. Before: commit `e7f5a9c`, 2026-12-13, load below 2.0. After: commit
`1480c7a`, 2026-12-17, under a load of 4.9 to 21.8. Now: commit `0510c64`, 2026-12-25. Whole-app figures from before
the upgrade do not exist.

| Metric | Old engine | 1.1.0 | This commit | Unit |
|---|---|---|---|---|
| `core.key_to_frame_p50_ms` | 0.13 | 0.14 | 0.06 | ms |
| `core.key_to_frame_p99_ms` | 0.58 | 1.11 | 0.15 | ms |
| `core.memory_pane_empty_mib` | 0.93 | 2.26 | 2.26 | mib |
| `core.memory_pane_images_mib` | 65.98 | 69.68 | 72.72 | mib |
| `core.memory_pane_scrollback_mib` | 13.8 | 12.32 | 12.33 | mib |
| `core.pane_output_mib_s` | 48.19 | 40.81 | 56.59 | mib_s |
| `core.pane_start_ms` | 9.77 | 6.42 | 3.43 | ms |
| `core.parse_mib_s` | 64.55 | 68.78 | 66.8 | mib_s |
| `core.search_frame_10000_ms` | 0.67 | 0.61 | 0.6 | ms |
| `core.search_frame_100_ms` | 0.48 | 0.44 | 0.45 | ms |
| `core.update_encode_ms` | 0.43 | 0.5 | 0.5 | ms |
| `server.key_to_frame_p50_ms` | 0.52 | 1.02 | 0.3 | ms |
| `server.key_to_frame_p99_ms` | 1.15 | 3.3 | 0.6 | ms |
| `server.memory_pane_empty_mib` | 0.43 | 2.81 | 2.82 | mib |
| `server.memory_pane_scrollback_mib` | 6.7 | 5.26 | 5.25 | mib |
| `server.reattach_ms` | 9.72 | 6.18 | 4.1 | ms |

## Not measured

- `app.idle_focused_cpu_percent` (macOS): the screen is locked
- `app.idle_focused_wakeups_per_s` (macOS): the screen is locked
- `app.idle_focused_interrupts_per_s` (macOS): the screen is locked
- `app.idle_unfocused_cpu_percent` (macOS): the screen is locked
- `app.idle_unfocused_wakeups_per_s` (macOS): the screen is locked
- `app.idle_unfocused_interrupts_per_s` (macOS): the screen is locked
- `app.idle_hidden_cpu_percent` (macOS): the screen is locked
- `app.idle_hidden_wakeups_per_s` (macOS): the screen is locked
- `app.idle_hidden_interrupts_per_s` (macOS): the screen is locked
- `app.idle_minimised_cpu_percent` (macOS): the screen is locked
- `app.idle_minimised_wakeups_per_s` (macOS): the screen is locked
- `app.idle_minimised_interrupts_per_s` (macOS): the screen is locked
- `app.idle_focused_animation_cpu_percent` (macOS): the screen is locked
- `app.idle_hidden_tab_animation_cpu_percent` (macOS): the screen is locked
- `app.idle_minimised_animation_cpu_percent` (macOS): the screen is locked
- `app.start_ready_ms` (macOS): the screen is locked
- `app.start_first_frame_ms` (macOS): the screen is locked
- `app.key_to_paint_p50_ms` (macOS): the screen is locked
- `app.key_to_paint_p99_ms` (macOS): the screen is locked
- `app.key_to_paint_output_p99_ms` (macOS): the screen is locked
- `app.key_to_paint_panes_p99_ms` (macOS): the screen is locked
- `app.output_mib_s` (macOS): the screen is locked
- `app.output_frames_fps` (macOS): the screen is locked
- `app.first_use_settings_ms` (macOS): the screen is locked
- `app.first_use_pdf_ms` (macOS): the screen is locked
- `size.linux_amd64_appimage_mib` (packages): the AppImage build fails under CPU emulation on this Mac
- `app.idle_*_interrupts_per_s` (Linux VM): Linux has no counter for interrupt wake-ups
- every runtime figure on Windows, on real Linux hardware and on an Intel Mac: not run

## Notes

- **Animations out of view.** In the VM a looping picture costs CPU when it cannot be seen: 12.03 % of a core
  behind another tab and 11.73 % with the window minimised, against 0.27 % and
  0.23 % without it. On macOS this is not measured.
- **Idle wake-ups.** In the VM the app wakes about 17.7 times a second while minimised and
  95.44 times a second while focused and idle.
- **What the VM can count.** CPU time, voluntary context switches and proportional memory from `/proc`; no interrupt
  wake-ups, no energy figure, nothing about a GPU.
- **What `powermetrics` can add** (macOS): wake-ups that lead to package idle exits, GPU time on some hardware and an
  "energy impact" per process, a rough proxy. It needs `sudo` and was not run. By hand, with the app idle:
  `sudo powermetrics --samplers tasks --show-process-energy -i 5000 -n 6`
