// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The hit floor (docs/design.md section 6, "Size tokens for touch") for four more dialogs of the desktop app: Connections, the key
// binding editor, the sync popover (set up and not set up) and What's new (three releases, so the tab row and All versions are drawn). Each is opened against the stub and measured with a mouse and with a
// finger at UI scale 100 % and 75 % (hit-lib.mjs). The other surfaces are in hit.test.mjs and hit-web.test.mjs.
import assert from "node:assert/strict";
import { CONTROLS, measureSurfaces, mockSettings, open, runAction } from "./hit-lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await measureSurfaces(page, url, SURFACES);
  assert.deepEqual(errors, [], "the page reported errors");
}

const SURFACES = [
  {
    name: "Connections",
    kinds: `${CONTROLS}, .cx-row-choice`,
    async open(page, url, scale) {
      await mockSettings(page, scale);
      await page.addInitScript((l) => window.__MOCK__.on("connections_list", () => structuredClone(l)), CONNECTIONS);
      await page.setViewportSize({ width: 1280, height: 800 });
      await page.goto(`${url}index.html?renderer=canvas`);
      await page.waitForSelector(".divider");
      await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
      await runAction(page, "connections.open");
      await page.waitForSelector(".dlg.conns .cx-list button");
      // The first saved connection is chosen: its form is the one with the most rows.
      await page.locator(".conns .cx-list button").first().click();
      await page.waitForSelector(".conns .cx-row-choice");
      return ".dlg.conns";
    },
  },
  {
    name: "sync popover, not set up",
    kinds: `${CONTROLS}, .set-row, .sy-address`,
    open: (page, url, scale) => openSync(page, url, scale, OFF),
  },
  {
    name: "sync popover, set up",
    kinds: `${CONTROLS}, .set-row, .sy-address, .sy-target`,
    open: (page, url, scale) => openSync(page, url, scale, ON),
  },
  {
    name: "What's new",
    kinds: `${CONTROLS}, .wn-tabs [role=tab]`,
    async open(page, url, scale) {
      await page.addInitScript((v) => {
        window.__MOCK__.on("whats_new_seen", () => "0.0.3");
        window.__MOCK__.on("whats_new", async () => structuredClone(v));
        window.__MOCK__.on("whats_new_mark_seen", () => null);
      }, NOTES);
      await open(page, url, scale);
      await runAction(page, "whats_new.open");
      await page.waitForSelector(".dlg.whatsnew .wn-tabs [role=tab]");
      return ".dlg.whatsnew";
    },
  },
  {
    name: "key binding editor",
    kinds: `${CONTROLS}, .kb-row`,
    async open(page, url, scale) {
      await open(page, url, scale);
      await runAction(page, "keybindings.open");
      await page.getByRole("dialog", { name: "Key bindings" }).waitFor();
      await page.waitForSelector(".keybindings .kb-row");
      return ".dlg.keybindings";
    },
  },
];

const note = (version, date, title) => ({ version, date, title, points: [`${title}: first point.`, `${title}: second point.`, `${title}: third point.`] });
const NOTES = { version: "0.0.3", unseen: 0, store: "never", releases: [note("0.0.3", "2026-12-24", "Quicker search"), note("0.0.2", "2026-12-20", "Steadier pane moves"), note("0.0.1", "2026-12-01", "The first release")] };

const OFF = { configured: false, endpoint: "", user: "", state: "off", last: null, files: 0, conflicts: 0, error: null, restart: false, removed: 0 };
const ON = { ...OFF, configured: true, endpoint: "https://cloud.example.org/remote.php/dav/files/holz/holzwave", user: "holz", state: "idle", last: 1760000000, files: 3, conflicts: 1 };

/** The sync popover with the status the core answers: the form of a sync that is not set up, or the page of one that is. */
async function openSync(page, url, scale, status) {
  await mockSettings(page, scale);
  await page.addInitScript((st) => {
    window.__MOCK__.on("sync_status", () => structuredClone(st));
  }, status);
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForSelector(".sync-btn");
  await page.locator(".sync-btn").click();
  await page.waitForSelector(".dlg.sync");
  await page.waitForSelector(".sync .sy-chip");
  return ".dlg.sync";
}

const CONNECTIONS = [
  { id: "talos", name: "Talos", kind: "ssh", host: "10.0.4.12", port: 22, user: "holz", auth: "key", key_path: "~/.ssh/id_ed25519", jump: null, startup: "", reconnect_attempts: 5, reconnect_delay_secs: 3, shell: "", has_secret: true },
  { id: "web", name: "Web", kind: "docker", host: "web-1", port: 22, user: "", auth: "key", key_path: "", jump: null, startup: "", reconnect_attempts: 5, reconnect_delay_secs: 3, shell: "", has_secret: false },
];

