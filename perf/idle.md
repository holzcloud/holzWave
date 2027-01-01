<!--
  SPDX-FileCopyrightText: 2027 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Idle CPU and wake-ups per window state

Since `0510c64` the page stops its timers, the blink and drawing while a window is not in front, asks for state on change
instead of polling, macOS asks the kernel for a shell's directory instead of starting a helper, and a Windows pane waits
for its process instead of polling (compiled, not run). **The effect on CPU and wake-ups has not been measured yet**: the
after column below is empty, for the reasons given. What the page does
is covered by browser tests with a fake clock, which is not a measurement of a running app.

| Window state | CPU before | Wake-ups before | CPU after | Wake-ups after |
|---|---|---|---|---|
| focused | 1.37 % (p95 1.7) | 95.4/s (p95 186) | not measured | not measured |
| unfocused | 0.63 % (p95 1.0) | 15.5/s (p95 20.6) | not measured | not measured |
| hidden | 0.27 % (p95 0.4) | 15.6/s (p95 16.0) | not measured | not measured |
| minimised | 0.23 % (p95 0.4) | 17.7/s (p95 18.5) | not measured | not measured |
| animation, focused | 455 % (p95 470) | none taken | not measured | none taken |
| animation, behind another tab | 12.0 % (p95 13.2) | none taken | not measured | none taken |
| animation, minimised | 11.7 % (p95 13.5) | none taken | not measured | none taken |

The figures are medians of 5 launches; CPU is percent of one core.

## Conditions

**Before.** The Linux VM figures of the [first baseline](app-baseline.md), file
[`app-linux-aarch64.json`](app-linux-aarch64.json): 2026-12-25, commit `0510c64`, release build with the measurement
harness, arm64 Ubuntu 26.04 in Docker Desktop on an Apple M1 Max shared with other work, virtual X server, software
drawing, load inside the VM 0.07 to 2.06 (3.39 for the animation). A wake-up there is a voluntary context switch of any
thread. **These figures are information only**: a container is not a Linux desktop, and no budget depends on them.

**After.** Tried on 2027-01-01 on commit `a251f21` (same Mac, load between 17 and 54 from other work).

## Not measured

| What | Reason | Command |
|---|---|---|
| macOS, every state, before and after (`app.idle_*`, 15 figures) | the screen was locked | `sh scripts/perf-app.sh --only macos --scenario idle` |
| macOS interrupt wake-ups (`app.idle_*_interrupts_per_s`) | the same; Linux has no such counter | the same, with the screen unlocked |
| Linux VM after, every state | the package build ran out of memory: the compiler was killed in a 7.7 GiB Docker VM that other projects' containers shared, also with one build job | `sh scripts/perf-app.sh --only linux --scenario idle` |
| Linux VM before, measured again beside the after run | the same | the same, on `0510c64` |
| Windows, and Linux on real hardware | not run | none: the harness measures macOS and the Linux VM |

## Budgets

No budget for an idle figure is approved or proposed, so no state is judged as passed or failed:

```sh
node scripts/perf-verdict.mjs --metrics app.idle_ perf/app-linux-aarch64.json
```

answers `Budgets: approved`, `no budget for app.idle_` and `BUDGET CANNOT JUDGE` (exit 2). The approved budgets cover
memory and package sizes only.
