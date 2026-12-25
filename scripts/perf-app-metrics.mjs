// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The names of the figures of the whole app and of the packages, and the check that a record holds them or says why not.
// Node built-ins only.

/** The window states whose idle figures are measured. */
export const IDLE_STATES = ["focused", "unfocused", "hidden", "minimised"];

/** The figures of the running app, on macOS and in the Linux VM. */
export const APP_METRICS = [
  ...IDLE_STATES.flatMap((state) => [`app.idle_${state}_cpu_percent`, `app.idle_${state}_wakeups_per_s`]),
  "app.memory_one_pane_mib",
  "app.memory_many_panes_mib",
  "app.memory_pane_scrollback_mib",
  "app.start_ready_ms",
  "app.start_first_frame_ms",
  "app.key_to_paint_p50_ms",
  "app.key_to_paint_p99_ms",
  "app.key_to_paint_output_p99_ms",
  "app.key_to_paint_panes_p99_ms",
  "app.output_mib_s",
  "app.output_frames_fps",
  "app.first_use_settings_ms",
  "app.first_use_pdf_ms",
  "app.idle_focused_animation_cpu_percent",
  "app.idle_hidden_tab_animation_cpu_percent",
  "app.idle_minimised_animation_cpu_percent",
];

/** The sizes of the packages. */
export const SIZE_METRICS = [
  "size.macos_app_mib",
  "size.macos_dmg_mib",
  ...["arm64", "amd64"].flatMap((arch) => ["deb", "rpm", "appimage"].map((kind) => `size.linux_${arch}_${kind}_mib`)),
  "size.windows_setup_mib",
  "size.server_image_mib",
];

const reasoned = (entry) => entry !== null && typeof entry === "object" && typeof entry.reason === "string" && entry.reason.trim() !== "";

/**
 * The names of the lists above that start with one of `prefixes` and are neither in `record` nor in `notMeasured` with a
 * reason. A missing record holds nothing. No matching name at all is reported too: a check of nothing is no pass.
 */
export function missingNames(record, notMeasured, prefixes) {
  const wanted = [...APP_METRICS, ...SIZE_METRICS].filter((name) => prefixes.some((prefix) => name.startsWith(prefix)));
  if (wanted.length === 0) return [`no metric starts with ${prefixes.join(", ") || "(nothing)"}`];
  const metrics = record?.metrics ?? {};
  const listed = new Set((notMeasured ?? []).filter(reasoned).map((entry) => entry.name));
  return wanted.filter((name) => !Object.hasOwn(metrics, name) && !listed.has(name));
}
