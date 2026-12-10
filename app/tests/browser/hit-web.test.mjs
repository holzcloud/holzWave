// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The hit floor (docs/design.md section 6, "Size tokens for touch") for the web build: the sign-in page, and the dialogs Account (with the
// list of devices), People and the invitation. Each is opened against the scripted server and measured with a mouse and with a finger at UI scale 100 %
// and 75 % (hit-lib.mjs). The desktop surfaces are in hit.test.mjs.
import assert from "node:assert/strict";
import { fixture, openAccountDialog } from "./account-lib.mjs";
import { dialog as peopleDialog, openPeople, people } from "./people.test.mjs";
import { anonymous, homeStub, installRoutes, loginUrl } from "./login-lib.mjs";
import { CONTROLS, measureSurfaces, mockSettings } from "./hit-lib.mjs";

export const backends = ["ws"];
export const backendNote = "the dialogs exist on the web backend only: http() throws on the Tauri backend";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await measureSurfaces(page, url, SURFACES);
  assert.deepEqual(errors, [], "the page reported errors");
}

const iso = (secondsAgo) => new Date(Date.now() - secondsAgo * 1000).toISOString();
const device = (id, name, platform, seenAgo) => ({ id, name, platform, created_at: iso(86_400 * 9), last_seen: iso(seenAgo), expires_at: iso(-86_400 * 80) });

/** Open the main page with a scripted server, the settings of this scale and the first dialog of the surface. */
async function openWeb(page, scale, opener) {
  await mockSettings(page, scale);
  await page.setViewportSize({ width: 1280, height: 800 });
  await opener();
}

const SURFACES = [
  {
    // The login page has no UI scale setting of its own: the root size is set here as the scale would set it. The fields, the buttons (the
    // passkey, the continue, the single sign-in link) and the two kinds of choice are measured.
    name: "Sign-in page",
    kinds: `${CONTROLS}, .lg-in, .lg-option, .lg-chk`,
    async open(page, url, scale) {
      await installRoutes(
        page,
        [{ path: "/api/session", body: anonymous({ methods: { passkey: true, password: true, oidc: [{ id: "corp", name: "Company SSO" }] } }) }, homeStub],
        { origin: new URL(url).origin },
      );
      await page.setViewportSize({ width: 1280, height: 800 });
      await page.goto(loginUrl(url));
      await page.waitForSelector(".lg-box .lg-btn");
      await page.evaluate((px) => (document.documentElement.style.fontSize = `${px}px`), (12 * scale) / 100);
      return ".lg-box";
    },
  },
  {
    name: "Account",
    kinds: `${CONTROLS}, .acc-row, .acc-item, .lg-chk, .dev-item, .dev-empty`,
    async open(page, url, scale) {
      const state = { me: fixture(), devices: [device("7", "Holz MacBook", "macos", 120), device("8", "Pixel 8", "android", 5 * 3600)] };
      await openWeb(page, scale, () => openAccountDialog(page, url, state));
      await page.waitForSelector('[data-group="devices"] .dev-item');
      return ".dlg.account";
    },
  },
  {
    name: "People",
    kinds: `${CONTROLS}, .ppl-item, .ppl-option, .dev-item, .dev-empty`,
    async open(page, url, scale) {
      await openWeb(page, scale, () => openPeople(page, url, people()));
      await peopleDialog(page).waitFor();
      return ".dlg.people";
    },
  },
  {
    name: "People invitation",
    kinds: `${CONTROLS}, .ppl-option, .ppl-link-box`,
    async open(page, url, scale) {
      await openWeb(page, scale, () => openPeople(page, url, people()));
      await peopleDialog(page).getByRole("button", { name: "Invite", exact: true }).click();
      await page.waitForSelector(".dlg.people-invite");
      return ".dlg.people-invite";
    },
  },
];
