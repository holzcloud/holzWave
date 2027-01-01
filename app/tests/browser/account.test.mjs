// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The account dialog (docs/design.md 6.29) on the main page against a scripted server: the groups and their state words, the
// keys, the password and the authenticator, each change confirmed by `Confirm it is you` once. The passkeys, the passphrase and
// the recovery code are in account-keys.test.mjs, the sessions and the hostile strings in account-sessions.test.mjs.
import assert from "node:assert/strict";
import { actionTitles, errorText, terminalHasFocus } from "./websession-lib.mjs";
import { STEP, STEP_CODE, clean, confirmWith, dialog, fixture, focusedName, holdsSecret, itemsOf, layer, legends, openAccountDialog, rowOf, runAction, statusLine, stepUpRoute } from "./account-lib.mjs";

export const backends = ["ws"];
export const backendNote = "the dialog exists on the web backend only: http() throws on the Tauri backend";

const SECRET = "JBSWY3DPEHPK3PXP";
const LINK = `otpauth://totp/holz?secret=${SECRET}&issuer=holzWave`;
const OLD = "old password value";
const NEW = "a brand new password";
const STEP_PW = "step up password";
const SAVED_OTHERS = "Saved. Your other sessions were signed out.";
const SIGNS_OUT = "Saving signs out your other sessions.";
const ALSO = "Also remove devices";
const STAY = "Your devices stay signed in unless you tick this.";
const RULE = "Use at least 12 characters. Not your username, not one repeated character.";

/** The labels of the fields, the dim lines and the first button of an open form, from top to bottom. */
const formOrder = (page, id) =>
  page.evaluate((g) => {
    const form = document.querySelector(`.account [data-group="${g}"] .acc-form`);
    return Array.from(form.querySelectorAll(".web-field > label, .acc-hint, .acc-also, .acc-save")).map((e) => e.textContent);
  }, id);

export default async function ({ page, url, errors }) {
  // ---- the palette, the dialog, the groups and their words -----------------------------------------------------------------
  {
    const state = { me: fixture() };
    const server = await openAccountDialog(page, url, state);
    const titles = await actionTitles(page);
    assert.ok(titles.includes("Account…"), "the palette lists Account…");
    assert.ok(titles.includes("Sign out"), "the palette lists Sign out");
    assert.deepEqual(await legends(page), ["Sign-in", "Saved passwords", "Sessions and devices"]);
    assert.deepEqual(await rowOf(page, "password"), { name: "Password", state: "set", button: "Change" });
    assert.deepEqual(await rowOf(page, "totp"), { name: "Authenticator app", state: "set", button: "Replace" });
    assert.deepEqual(await rowOf(page, "passkeys"), { name: "2 passkeys", state: "saved", button: "Add passkey" });
    assert.deepEqual(await rowOf(page, "passphrase"), { name: "Passphrase", state: "not set", button: "Set" });
    assert.deepEqual(await rowOf(page, "recovery"), { name: "Recovery code", state: "saved", button: "Make a new code" });
    assert.equal(await page.locator('.account fieldset.acc-section[role="group"]').count(), 3, "the three groups are fieldsets with role group");
    // The former groups are rows of the three, in this order, and each keeps its id (docs/design.md 6.29).
    assert.deepEqual(
      await page.evaluate(() =>
        Array.from(document.querySelectorAll(".account .acc-section")).map((s) => [s.querySelector(":scope > legend").className, ...Array.from(s.querySelectorAll("[data-group]")).map((g) => g.dataset.group)].join(" ")),
      ),
      ["label password totp passkeys", "label passphrase recovery", "label sessions devices"],
    );
    assert.deepEqual(
      await page.evaluate(() => Array.from(document.querySelectorAll(".account [data-group]")).map((g) => `${g.dataset.group}:${g.tagName}:${g.getAttribute("role")}`)),
      ["password:DIV:null", "totp:DIV:null", "passkeys:DIV:null", "passphrase:DIV:null", "recovery:DIV:null", "sessions:DIV:group", "devices:DIV:group"],
      "a row keeps its id",
    );
    // The row names itself to a reader of the screen: its button is described by the name and the state of the row.
    assert.deepEqual(
      await page.evaluate(() =>
        Array.from(document.querySelectorAll(".account :is([data-group=password], [data-group=totp], [data-group=passkeys], [data-group=passphrase], [data-group=recovery]) > .acc-row > .acc-main")).map((b) => `${b.textContent}: ${b.getAttribute("aria-describedby").split(" ").map((id) => document.getElementById(id).textContent).join(" ")}`),
      ),
      ["Change: Password set", "Replace: Authenticator app set", "Add passkey: 2 passkeys saved", "Set: Passphrase not set", "Make a new code: Recovery code saved"],
    );
    assert.equal(await page.evaluate(() => document.querySelectorAll(".account fieldset fieldset").length), 0, "no group inside a group");
    // A row is at least one touch target high, and a hairline separates the rows of a group.
    assert.deepEqual(
      await page.evaluate(() => {
        // `--hw-hit` is the one floor of a target: a probe that takes it as its height reads what it comes to in pixels.
        const probe = document.body.appendChild(document.createElement("div"));
        probe.style.cssText = "position:absolute;visibility:hidden;height:var(--hw-hit)";
        const hit = probe.getBoundingClientRect().height;
        probe.remove();
        const rows = Array.from(document.querySelectorAll(".account :is([data-group=password], [data-group=totp], [data-group=passkeys], [data-group=passphrase], [data-group=recovery]) > .acc-row"));
        const second = document.querySelector('.account [data-group="totp"]');
        return { rows: rows.length, tall: hit >= 28 && rows.every((r) => r.getBoundingClientRect().height >= hit - 0.5), hairline: getComputedStyle(second).borderTopWidth, first: getComputedStyle(document.querySelector('.account [data-group="password"]')).borderTopWidth };
      }),
      { rows: 5, tall: true, hairline: "1px", first: "0px" },
    );
    assert.equal(await page.evaluate(() => document.querySelector(".account .acc-section > legend").classList.contains("label")), true);
    // The third group holds the sessions, `Sign out everywhere` and then, after a hairline, the devices: no group of their own, no legend.
    assert.deepEqual(
      await page.evaluate(() => {
        const part = document.querySelector('.account [data-group="devices"]');
        const section = part.closest(".acc-section");
        const everywhere = Array.from(section.querySelectorAll("button")).find((b) => b.textContent.includes("Sign out everywhere"));
        return {
          same: section.contains(document.querySelector('.account [data-group="sessions"]')),
          after: Boolean(everywhere.compareDocumentPosition(part) & Node.DOCUMENT_POSITION_FOLLOWING),
          hairline: getComputedStyle(part.parentElement).borderTopWidth,
          legends: part.querySelectorAll("legend").length,
          fieldset: part.tagName === "FIELDSET",
        };
      }),
      { same: true, after: true, hairline: "1px", legends: 0, fieldset: false },
    );
    assert.equal(await page.evaluate(() => Math.round(document.querySelector(".dlg.account").getBoundingClientRect().width / parseFloat(getComputedStyle(document.documentElement).fontSize))), 40, "the dialog stays 40 rem wide");
    assert.equal(await page.locator('.account [data-group="password"] .acc-state').getAttribute("data-tone"), "ok");
    assert.equal(await page.locator('.account [data-group="passphrase"] .acc-state').getAttribute("data-tone"), "dim");
    assert.equal(await statusLine(page), "", "the status line is empty at first");
    assert.equal(await page.locator(".account .set-status").getAttribute("role"), "status");
    assert.equal(await dialog(page).getAttribute("aria-modal"), "true");
    assert.equal(await focusedName(page), "Change", "the first control has the focus");
    // Tab goes through every control in reading order, and round.
    const order = [];
    for (let i = 0; i < 13; i++) {
      order.push(await focusedName(page));
      await page.keyboard.press("Tab");
    }
    assert.deepEqual(order, ["Change", "Replace", "Add passkey", "Remove MacBook", "Remove Phone", "Set", "Make a new code", "Sign out", "Sign out", "Also remove devices", "Sign out everywhere", "Close account", "Change"]);
    await page.keyboard.press("Shift+Tab"); // from `Replace` back to `Change`
    await page.keyboard.press("Shift+Tab"); // and round to the last control
    assert.equal(await focusedName(page), "Close account");
    assert.equal(await dialog(page).getByRole("button", { name: "Close account", exact: true }).count(), 1);
    // Escape closes, and the keyboard is back with the terminal.
    await page.keyboard.press("Escape");
    await dialog(page).waitFor({ state: "detached" });
    await page.waitForFunction(() => document.activeElement?.id === "ime");
    assert.equal(await terminalHasFocus(page), true);
    // The dialog opens again, once, and `Close account` closes it.
    await runAction(page, "account.open");
    await runAction(page, "account.open");
    await dialog(page).waitFor();
    assert.equal(await page.getByRole("dialog", { name: "Account", exact: true }).count(), 1, "one dialog at a time");
    await dialog(page).getByRole("button", { name: "Close account", exact: true }).click();
    await dialog(page).waitFor({ state: "detached" });
    assert.equal(server.count("GET", "/api/me"), 2, "the account is read when the dialog opens");
    await clean(page, server, [], "groups");
  }

  // ---- an account that has only a provider: no Password and no Authenticator group ---------------------------------------------
  {
    const state = { me: fixture({ password: false, totp: false, passkeys: [], oidc: { id: "corp", name: "Company SSO" }, secrets: { state: "unlocked", passphrase: true, recovery: false } }) };
    const server = await openAccountDialog(page, url, state);
    assert.deepEqual(await legends(page), ["Sign-in", "Saved passwords", "Sessions and devices"]);
    assert.deepEqual(
      await page.evaluate(() => Array.from(document.querySelectorAll(".account .acc-section")).map((s) => Array.from(s.querySelectorAll(".acc-row-group")).map((g) => g.dataset.group).join(" "))),
      ["passkeys", "passphrase recovery", "sessions"],
      "a person with no password sees Passkeys alone under Sign-in",
    );
    assert.deepEqual(await rowOf(page, "passkeys"), { name: "No passkeys", state: "none", button: "Add passkey" });
    assert.deepEqual(await rowOf(page, "passphrase"), { name: "Passphrase", state: "set", button: "Change" });
    assert.deepEqual(await rowOf(page, "recovery"), { name: "Recovery code", state: "none", button: "Make a new code" });
    assert.equal(await page.getByRole("button", { name: "Replace" }).count(), 0);
    await clean(page, server, [], "provider only");
  }

  // ---- the password: the refusals at their fields, then a change after `Confirm it is you` ----------------------------------------
  {
    const state = { me: fixture() };
    const server = await openAccountDialog(page, url, state, [
      {
        method: "POST",
        path: "/api/me/password",
        answers: [
          { status: 401, body: { code: "invalid" } },
          { status: 400, body: { code: "bad_request", field: "new" } },
          STEP,
          { status: 204 },
        ],
      },
      stepUpRoute,
    ]);
    await page.getByRole("button", { name: "Change" }).first().click();
    assert.equal(await page.locator('.account [data-group="password"] .acc-row').isHidden(), true, "the form takes the place of the row");
    assert.equal(await focusedName(page), "Current password");
    assert.equal(await page.getByLabel("Current password").getAttribute("autocomplete"), "current-password");
    assert.equal(await page.getByLabel("New password").getAttribute("autocomplete"), "new-password");
    assert.equal(await page.locator('.account [data-group="password"] input.web-input').count(), 2, "two fields, as the design asks");
    assert.equal(await page.getByLabel("Current password").getAttribute("type"), "password");
    // The form says before the change what it ends, under its fields and over its buttons.
    assert.deepEqual(await formOrder(page, "password"), ["Current password", "New password", SIGNS_OUT, ALSO, STAY, "Save"]);
    // A wrong current password: the sentence at its field, both fields empty, nothing put back.
    await page.getByLabel("Current password").fill(OLD);
    await page.getByLabel("New password").fill(NEW);
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.querySelector(".acc-form .web-err")?.textContent !== "");
    assert.equal(await errorText(page), "Sign-in failed. Check your details or ask an admin.");
    assert.equal(await page.getByLabel("Current password").inputValue(), "");
    assert.equal(await page.getByLabel("New password").inputValue(), "");
    assert.equal(await page.getByLabel("Current password").getAttribute("aria-invalid"), "true", "the field that the sentence concerns");
    assert.equal(await focusedName(page), "Current password");
    // A refused new password: the rule, at the new field.
    await page.getByLabel("Current password").fill(OLD);
    await page.getByLabel("New password").fill("short");
    await page.getByRole("button", { name: "Save" }).click();
    await page.waitForFunction(() => document.querySelector(".acc-form .web-err")?.textContent.startsWith("Use at least"));
    assert.equal(await errorText(page), RULE);
    assert.equal(await page.getByLabel("New password").getAttribute("aria-invalid"), "true");
    assert.equal(await page.getByLabel("Current password").getAttribute("aria-invalid"), null, "only the field it concerns");
    assert.equal(await focusedName(page), "New password");
    assert.equal(await page.getByLabel("New password").inputValue(), "");
    // A good change: refused with a step-up request, confirmed in the layer once, then made.
    await page.getByLabel("Current password").fill(OLD);
    await page.getByLabel("New password").fill(NEW);
    await page.keyboard.press("Enter");
    await layer(page).waitFor();
    assert.equal(await page.getByLabel("Current password").inputValue(), "", "the fields were emptied before the layer");
    assert.equal(await page.getByLabel("New password").inputValue(), "");
    assert.deepEqual(await holdsSecret(page, [OLD, NEW]), [], "no password stands in the page while the layer asks");
    await confirmWith(page, STEP_PW);
    await page.waitForFunction(() => document.querySelector(".account .set-status")?.textContent.startsWith("Saved."));
    assert.equal(await statusLine(page), SAVED_OTHERS, "the account had two other sessions");
    await page.waitForSelector('.account [data-group="password"] .acc-row:not([hidden])');
    assert.equal(await page.locator('.account [data-group="password"] input').count(), 0, "the form is gone");
    assert.equal(await focusedName(page), "Change", "the focus is back on the button of the group");
    const posts = server.requests("POST", "/api/me/password");
    assert.equal(posts.length, 4, "the change was repeated once after the confirmation");
    assert.deepEqual(posts[2].json, { current: OLD, new: NEW });
    assert.deepEqual(posts[3].json, { current: OLD, new: NEW });
    assert.deepEqual(posts[0].json, { current: OLD, new: NEW });
    assert.equal(server.count("POST", "/auth/step-up"), 1, "the layer was shown once");
    assert.deepEqual(server.requests("POST", "/auth/step-up")[0].json, { password: STEP_PW, code: STEP_CODE });
    assert.equal(posts[0].headers["x-csrf-token"], "csrf-token-1");
    await clean(page, server, [OLD, NEW, STEP_PW, "short"], "password");
  }

  // ---- the authenticator: the key through the shared step, the code, a refusal that keeps the step ---------------------------------
  {
    const state = { me: fixture() };
    const server = await openAccountDialog(page, url, state, [
      {
        method: "POST",
        path: "/api/me/totp",
        reply: (request, n) =>
          request.json.step === "begin"
            ? n === 0
              ? STEP
              : { status: 200, body: { secret: SECRET, otpauth: LINK } }
            : { status: 401, body: { code: "invalid" } },
        answers: undefined,
      },
      stepUpRoute,
    ]);
    // `reply` answers begin (after a step-up) and refuses the first finish; a later finish is switched below.
    await page.getByRole("button", { name: "Replace" }).click();
    await confirmWith(page, STEP_PW);
    await page.waitForSelector(".account .lg-secret");
    assert.equal(await page.locator(".account .lg-secret").first().textContent(), "JBSW Y3DP EHPK 3PXP", "the key in groups of four");
    assert.equal(await page.locator(".account .lg-tx").textContent(), LINK);
    assert.equal(await page.getByRole("button", { name: "Copy", exact: true }).count(), 1);
    assert.equal(await page.getByRole("button", { name: "Copy link" }).count(), 1);
    assert.equal(await page.getByLabel("Code").getAttribute("autocomplete"), "one-time-code");
    assert.equal(await page.getByLabel("Code").getAttribute("inputmode"), "numeric");
    assert.equal(await page.locator('.account [data-group="totp"] .acc-row').isHidden(), true);
    // A wrong code: the sentence, the field emptied, the step kept.
    await page.getByLabel("Code").fill("123 456");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.querySelector(".acc-form .web-err")?.textContent !== "");
    assert.equal(await errorText(page), "That code did not match. Try again.");
    assert.equal(await page.getByLabel("Code").inputValue(), "");
    assert.equal(await page.getByLabel("Code").getAttribute("aria-invalid"), "true");
    assert.equal(await page.locator(".account .lg-secret").count(), 1, "a refusal keeps the step");
    assert.deepEqual(server.requests("POST", "/api/me/totp").map((r) => r.json), [{ step: "begin" }, { step: "begin" }, { step: "finish", code: "123456" }]);
    // Cancel ends the step and empties the elements of the secret.
    await page.getByRole("button", { name: "Cancel" }).click();
    assert.equal(await page.locator(".account .lg-secret, .account .lg-tx").count(), 0, "the secret elements are gone");
    assert.deepEqual(await holdsSecret(page, [SECRET, LINK, "JBSW Y3DP"]), [], "the key is nowhere in the page after the step");
    assert.equal(await focusedName(page), "Replace");
    await clean(page, server, [SECRET, LINK, STEP_PW, "123456"], "authenticator cancelled");
  }
  {
    const state = { me: fixture({ sessions: fixture().sessions.filter((s) => s.current) }) };
    const server = await openAccountDialog(page, url, state, [
      {
        method: "POST",
        path: "/api/me/totp",
        reply: (request) => (request.json.step === "begin" ? { status: 200, body: { secret: SECRET, otpauth: LINK } } : { status: 204 }),
      },
    ]);
    await page.getByRole("button", { name: "Replace" }).click();
    await page.waitForSelector(".account .lg-secret");
    assert.deepEqual(await formOrder(page, "totp"), ["Code", SIGNS_OUT, ALSO, STAY, "Save"]);
    await page.getByLabel("Code").fill("654321");
    await page.getByRole("button", { name: "Save" }).click();
    // This account has no other session, so nothing is said about one.
    await page.waitForFunction(() => document.querySelector(".account .set-status")?.textContent.startsWith("Saved."));
    assert.equal(await statusLine(page), "Saved.");
    assert.equal(await page.locator(".account .lg-secret, .account .lg-tx").count(), 0, "after the step ends the secret elements are empty");
    assert.deepEqual(server.requests("POST", "/api/me/totp").map((r) => r.json), [{ step: "begin" }, { step: "finish", code: "654321" }]);
    assert.equal(server.count("POST", "/auth/step-up"), 0, "no layer when the sign-in is recent");
    await page.keyboard.press("Escape");
    await dialog(page).waitFor({ state: "detached" });
    await clean(page, server, [SECRET, LINK, "654321"], "authenticator replaced");
  }

  // ---- `Also remove devices` in the password form: never ticked when drawn, one member when ticked, the list read again -------------
  {
    const state = { me: fixture(), devices: [{ id: 7, name: "Holz MacBook", platform: "macos", created_at: new Date().toISOString(), last_seen: new Date().toISOString(), expires_at: new Date(Date.now() + 1e9).toISOString() }] };
    const server = await openAccountDialog(page, url, state, [
      {
        method: "POST",
        path: "/api/me/password",
        reply: (request, n) => {
          if (n === 0) return { status: 401, body: { code: "invalid" } };
          if (n === 1) return STEP;
          state.devices = [];
          return { status: 204 };
        },
      },
      stepUpRoute,
    ]);
    await page.waitForSelector('.account [data-group="devices"] .dev-item');
    const reads = server.count("GET", "/api/me/devices");
    const form = page.locator('.account [data-group="password"]');
    const tick = form.getByRole("checkbox", { name: ALSO, exact: true });
    const change = form.getByRole("button", { name: "Change" });
    const fill = async () => {
      await page.getByLabel("Current password").fill(OLD);
      await page.getByLabel("New password").fill(NEW);
    };
    await change.click();
    assert.equal(await tick.isChecked(), false, "not ticked when drawn");
    assert.equal(await tick.evaluate((t) => document.getElementById(t.getAttribute("aria-describedby")).textContent), STAY, "the dim line is its description");
    // The browser draws the box, so its tick is a shape and not a colour, also with the colours of the system.
    await page.emulateMedia({ forcedColors: "active" });
    assert.notEqual(await tick.evaluate((t) => getComputedStyle(t).appearance), "none");
    await page.emulateMedia({ forcedColors: null });
    // The label is the target: a press on the words ticks the box. Enter on it sends nothing.
    await form.getByText(ALSO, { exact: true }).click();
    assert.equal(await tick.isChecked(), true);
    await tick.focus();
    await page.keyboard.press("Enter");
    assert.equal(server.count("POST", "/api/me/password"), 0, "Enter on the box sends nothing");
    assert.equal(await tick.isChecked(), true, "and does not change it");
    // Cancel forgets the tick.
    await form.getByRole("button", { name: "Cancel" }).click();
    await change.click();
    assert.equal(await tick.isChecked(), false, "Cancel forgets the tick");
    // So does a refusal.
    await tick.check();
    await fill();
    await form.getByRole("button", { name: "Save" }).click();
    await page.waitForFunction(() => document.querySelector(".acc-form .web-err")?.textContent !== "");
    assert.equal(await tick.isChecked(), false, "a refusal forgets the tick");
    // A change with the tick, repeated after the confirmation with the same choice.
    await tick.check();
    await fill();
    await form.getByRole("button", { name: "Save" }).click();
    await confirmWith(page, STEP_PW);
    await page.waitForSelector('.account [data-group="devices"] .dev-empty');
    assert.equal(await statusLine(page), SAVED_OTHERS);
    assert.equal(server.count("GET", "/api/me/devices"), reads + 1, "the devices are read again, once");
    assert.deepEqual(
      server.requests("POST", "/api/me/password").map((r) => r.json),
      [1, 2, 3].map(() => ({ current: OLD, new: NEW, devices: true })),
    );
    await page.waitForFunction(() => document.activeElement?.closest("[data-group]")?.dataset.group === "password");
    await change.click();
    assert.equal(await tick.isChecked(), false, "nor is it ticked when the form opens again");
    await clean(page, server, [OLD, NEW, STEP_PW], "devices with the password");
  }
  {
    const state = { me: fixture() };
    const server = await openAccountDialog(page, url, state, [
      {
        method: "POST",
        path: "/api/me/totp",
        reply: (request, n) => (request.json.step === "begin" ? { status: 200, body: { secret: SECRET, otpauth: LINK } } : n === 1 ? { status: 401, body: { code: "invalid" } } : { status: 204 }),
      },
    ]);
    await page.getByRole("button", { name: "Replace" }).click();
    await page.waitForSelector(".account .lg-secret");
    const tick = page.locator('.account [data-group="totp"]').getByRole("checkbox", { name: ALSO, exact: true });
    assert.equal(await tick.isChecked(), false);
    await tick.check();
    await page.getByLabel("Code").fill("123456");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.querySelector(".acc-form .web-err")?.textContent !== "");
    assert.equal(await tick.isChecked(), false, "a wrong code forgets the tick");
    await tick.check();
    await page.getByLabel("Code").fill("654321");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.querySelector(".account .set-status")?.textContent.startsWith("Saved."));
    assert.deepEqual(server.requests("POST", "/api/me/totp").map((r) => r.json), [
      { step: "begin" },
      { step: "finish", code: "123456", devices: true },
      { step: "finish", code: "654321", devices: true },
    ]);
    await clean(page, server, [SECRET, LINK, "123456", "654321"], "devices with the authenticator");
  }

  assert.deepEqual(errors, [], "the page reported errors");
}
