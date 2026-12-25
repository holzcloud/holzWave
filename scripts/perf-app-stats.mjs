// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The two statistics of the whole-app measurement, in a module of their own: the driver and its scenarios both use them,
// and a scenario that imports the driver would wait for it for ever.

/** The median: the middle value, or the mean of the two middle ones. */
export function median(values) {
  const v = [...values].sort((a, b) => a - b);
  const n = v.length;
  return n % 2 === 1 ? v[(n - 1) / 2] : (v[n / 2 - 1] + v[n / 2]) / 2;
}

/** The nearest-rank percentile: the value at rank `ceil(p / 100 * n)`, as core/tests/perf_report computes it. */
export function percentile(values, p) {
  const v = [...values].sort((a, b) => a - b);
  return v[Math.min(v.length, Math.max(1, Math.ceil((p / 100) * v.length))) - 1];
}
