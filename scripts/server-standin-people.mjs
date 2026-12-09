// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The throwaway person of the server stand-in (scripts/server-standin.sh): one administrator made through the page's own set-up
// screen, who approves the codes of devices in Chromium and watches a session in a tab. Not for any other use.
//
//   node scripts/server-standin-people.mjs setup   --state DIR --origin URL --spki HASH
//   node scripts/server-standin-people.mjs approve --state DIR --origin URL --spki HASH CODE
//   node scripts/server-standin-people.mjs watch   --state DIR --origin URL --spki HASH [--limit SECONDS] SESSION
//   node scripts/server-standin-people.mjs devices --state DIR --origin URL --spki HASH
//
// `--state` is the stand-in's state directory. The one-time set-up token is read from `setup.token` in it; the person's password
// and the secret of the authenticator are kept in `person.json` and the browser's sign-in in `person.state.json`, both mode 0600,
// and none of the three is ever printed, passed in an argument or put in a log. `--spki` is the SHA-256 hash (base64) of the public
// key of the stand-in's certificate: Chromium is started with `--ignore-certificate-errors-spki-list` for that one key, so
// no other certificate is accepted, and `--host-resolver-rules` that map the stand-in's name to this computer, so no DNS is asked.
// The browser is the `playwright-core` of app/package.json and the codes come from app/tests/web/totp.mjs.
//
// Exit status: 0 when what was asked was done, 1 when the page did not do it, 2 for a wrong call.

import { createRequire } from "node:module";
import { chmodSync, readFileSync, writeFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import { join } from "node:path";
import { Authenticator, secretOfLink } from "../app/tests/web/totp.mjs";

const USERNAME = "standin";
const DISPLAY_NAME = "Stand-in person";
/** The name of the stand-in as the page sees it: a name that points at this computer on the public name servers too. */
const HOST = "hw.localtest.me";
const STEP_LIMIT_MS = 30_000;

/** The time as the script's `now_ms` reads it: milliseconds of a clock that only runs forward, the same for every process here. */
const now = () => Number(process.hrtime.bigint() / 1_000_000n);
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

function usage(text) {
  console.error(`server-standin-people: ${text}`);
  process.exit(2);
}

// ---- the call -----------------------------------------------------------------------------------------------------------------

const [command, ...rest] = process.argv.slice(2);
const flags = new Map();
const positional = [];
for (let i = 0; i < rest.length; i += 1) {
  if (rest[i].startsWith("--")) {
    if (i + 1 >= rest.length) usage(`${rest[i]} needs a value`);
    flags.set(rest[i].slice(2), rest[(i += 1)]);
  } else {
    positional.push(rest[i]);
  }
}
const stateDir = flags.get("state") ?? usage("--state is missing");
const origin = flags.get("origin") ?? usage("--origin is missing");
const spki = flags.get("spki") ?? usage("--spki is missing");
if (!/^https:\/\/[a-z0-9.-]+(:\d{2,5})?$/.test(origin)) usage("--origin is not an https address");
if (!/^[A-Za-z0-9+/]{43}=$/.test(spki)) usage("--spki is not the base64 of a SHA-256 hash");
const files = {
  token: join(stateDir, "setup.token"),
  person: join(stateDir, "person.json"),
  browser: join(stateDir, "person.state.json"),
};

// ---- helpers ------------------------------------------------------------------------------------------------------------------

/** Wait until `read` answers something, or fail with what was waited for. */
async function until(read, what, ms = STEP_LIMIT_MS) {
  const t0 = Date.now();
  for (;;) {
    const value = await read().catch(() => undefined);
    if (value) return value;
    if (Date.now() - t0 >= ms) throw new Error(`timeout: ${what}`);
    await sleep(100);
  }
}

/** A file only the owner can read. */
function keep(file, text) {
  writeFileSync(file, text, { mode: 0o600 });
  chmodSync(file, 0o600);
}

function loadPlaywright() {
  return createRequire(new URL("../app/package.json", import.meta.url))("playwright-core");
}

/** Chromium headless, trusting the one key of the stand-in's certificate and reaching its name on this computer. */
async function launch() {
  const args = [`--ignore-certificate-errors-spki-list=${spki}`, `--host-resolver-rules=MAP ${HOST} 127.0.0.1`];
  // Software GL hung in the first measurements of the page tests on a Mac.
  if (process.platform === "darwin") args.push("--use-angle=metal", "--enable-unsafe-swiftshader");
  return loadPlaywright().chromium.launch({ args });
}

function readPerson() {
  try {
    const person = JSON.parse(readFileSync(files.person, "utf8"));
    if (typeof person.password !== "string" || typeof person.secret !== "string") throw new Error("shape");
    return person;
  } catch {
    throw new Error("there is no person yet: run `sh scripts/server-standin.sh people setup` first");
  }
}

/** The browser as the person left it: the sign-in is kept in a file, so a second call needs no new code. */
async function openAsPerson(browser) {
  let storageState;
  try {
    storageState = JSON.parse(readFileSync(files.browser, "utf8"));
  } catch {
    storageState = undefined;
  }
  const context = await browser.newContext({ storageState, viewport: { width: 1100, height: 700 } });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(`page error: ${e.message}`));
  return { context, page, errors };
}

async function saveBrowser(context) {
  keep(files.browser, JSON.stringify(await context.storageState()));
}

/** Sign in on the sign-in page with the password and the next code of the authenticator, and keep the step the code used. */
async function signInOnPage(page, person) {
  await page.getByLabel("Username").fill(person.username);
  await page.getByLabel("Password", { exact: true }).fill(person.password);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByLabel("Code").waitFor();
  const authenticator = new Authenticator(person.secret, person.lastStep ?? 0);
  await page.getByLabel("Code").fill(await authenticator.next());
  person.lastStep = authenticator.lastStep;
  keep(files.person, JSON.stringify(person));
  await page.getByRole("button", { name: "Sign in" }).click();
}

/** What the page shows first when it is opened: the application, the sign-in box, or the dialog that asks about a device. */
async function whatIsShown(page) {
  return until(async () => {
    if ((await page.getByRole("dialog", { name: "Authorize device" }).count()) > 0) return "dialog";
    if ((await page.locator("canvas#term").count()) > 0) return "app";
    if ((await page.locator(".lg-box").count()) > 0) return "sign-in";
    return undefined;
  }, "the page shows the application or the sign-in box");
}

// ---- setup --------------------------------------------------------------------------------------------------------------------

async function setup() {
  const token = readFileSync(files.token, "utf8").trim();
  if (!/^hwb_[A-Za-z0-9_-]{20,}$/.test(token)) throw new Error("setup.token holds no setup token");
  const person = { username: USERNAME, password: `${randomBytes(18).toString("base64url")}-Aa1`, secret: "", lastStep: 0 };
  const browser = await launch();
  try {
    const context = await browser.newContext({ viewport: { width: 1100, height: 700 } });
    const page = await context.newPage();
    await page.goto(`${origin}/`);
    await page.waitForSelector(".lg-box");
    const title = (await page.locator("h2").first().textContent())?.trim();
    if (title !== "Set up this server") throw new Error(`the first screen says '${title}', not 'Set up this server'`);
    await page.getByLabel("Setup token").fill(token);
    await page.getByLabel("Username").fill(person.username);
    await page.getByLabel("Display name").fill(DISPLAY_NAME);
    await page.getByLabel("Password and authenticator app").check();
    await page.getByLabel("Password", { exact: true }).fill(person.password);
    await page.getByRole("button", { name: "Continue" }).click();
    await page.waitForSelector(".lg-secret");
    person.secret = secretOfLink((await page.locator(".lg-tx").textContent()).trim());
    // Keep the secret before anything else can fail: the server has the person now.
    keep(files.person, JSON.stringify(person));
    const authenticator = new Authenticator(person.secret);
    await page.getByLabel("Code").fill(await authenticator.next());
    person.lastStep = authenticator.lastStep;
    keep(files.person, JSON.stringify(person));
    await page.getByRole("button", { name: "Continue" }).click();
    await page.waitForSelector(".lg-code");
    await page.getByLabel("I have saved this code").check();
    await page.getByRole("button", { name: "Continue", exact: true }).click();
    await page.waitForSelector("canvas#term");

    // The two switches of the server are the administrator's: the page's own request function turns them on.
    const switches = await page.evaluate(async () => {
      const { http } = await import(new URL("bridge.js", location.href).href);
      return http("POST", "/api/admin/device-access", { remote: true, sync: true });
    });
    if (switches?.remote?.on !== true || switches?.sync?.on !== true) throw new Error("the two switches (Remote sessions, Sync target) are not on");
    await saveBrowser(context);
    console.log(`person: an administrator '${person.username}' made through the set-up screen; Remote sessions and Sync target are on`);
  } finally {
    await browser.close().catch(() => {});
  }
}

// ---- approve ------------------------------------------------------------------------------------------------------------------

/** A sign-in that has grown old asks for the password before a change (also before the lookup of a code): answer it, once. */
async function answerStepUp(page, person) {
  const layer = page.getByRole("dialog", { name: "Confirm it is you" });
  if ((await layer.count()) === 0) return false;
  await page.locator("#web-step-field").fill(person.password);
  await page.getByRole("button", { name: "Confirm" }).click();
  await layer.waitFor({ state: "detached", timeout: 10_000 }).catch(() => {});
  return true;
}

/** What the open dialogs say, bounded: for the message of a step that did not happen. It holds nothing the person typed. */
async function dialogsSay(page) {
  const texts = await page.locator('[role="dialog"]').allInnerTexts().catch(() => []);
  return texts.join(" | ").replace(/\s+/g, " ").slice(0, 300);
}

async function approve(code) {
  if (!/^[A-Z0-9]{4}-?[A-Z0-9]{4}$/i.test(code)) usage("the code is not one of the form XXXX-XXXX");
  const person = readPerson();
  const browser = await launch();
  try {
    const { context, page, errors } = await openAsPerson(browser);
    await page.goto(`${origin}/#device=${code.toUpperCase()}`);
    // A person who is not signed in meets the sign-in box first; the page keeps the code through it.
    if ((await whatIsShown(page)) === "sign-in") await signInOnPage(page, person);
    const dialog = page.getByRole("dialog", { name: "Authorize device" });
    await dialog.waitFor();
    try {
      await until(async () => {
        await answerStepUp(page, person);
        return (await dialog.locator(".dev-kv").count()) > 0;
      }, "the dialog shows who asks");
    } catch (e) {
      throw new Error(`${e.message}; the dialogs say: ${await dialogsSay(page)}`);
    }
    await dialog.getByRole("button", { name: "Approve" }).click();
    // A sign-in that has grown old asks for the password first.
    try {
      await until(async () => {
        await answerStepUp(page, person);
        return (await dialog.locator(".dev-status").innerText()).includes("Device approved.");
      }, "the dialog says Device approved.");
    } catch (e) {
      throw new Error(`${e.message}; the dialogs say: ${await dialogsSay(page)}`);
    }
    await saveBrowser(context);
    if (errors.length > 0) console.error(`server-standin-people: ${errors.join("; ")}`);
    console.log(`approved: the code of a device was approved at ${now()} ms`);
  } finally {
    await browser.close().catch(() => {});
  }
}

// ---- devices ------------------------------------------------------------------------------------------------------------------

/** How many devices the person has, as the page's own request for the Account devices list says. Prints `devices: N`. */
async function devices() {
  const person = readPerson();
  const browser = await launch();
  try {
    const { context, page } = await openAsPerson(browser);
    await page.goto(`${origin}/`);
    if ((await whatIsShown(page)) === "sign-in") await signInOnPage(page, person);
    await page.waitForSelector("canvas#term");
    const listed = await page.evaluate(async () => {
      const { http } = await import(new URL("bridge.js", location.href).href);
      return http("GET", "/api/me/devices");
    });
    if (!Array.isArray(listed?.devices)) throw new Error("the list of devices is not a list");
    await saveBrowser(context);
    console.log(`devices: ${listed.devices.length}`);
  } finally {
    await browser.close().catch(() => {});
  }
}

// ---- watch --------------------------------------------------------------------------------------------------------------------

/** Open the Connections dialog from the palette, as a person does. */
async function openConnections(page) {
  await until(async () => {
    // The page learns its key table a moment after it is drawn, and registers some entries later still: the palette is asked
    // again, and closed again, until it lists the entry.
    await page.keyboard.press("Control+Shift+P");
    if ((await page.getByRole("combobox").count()) > 0) {
      await page.keyboard.type("Connections");
      const entry = page.getByRole("option").filter({ hasText: /^\s*Connections/ }).first();
      const listed = await entry.waitFor({ timeout: 1000 }).then(() => true, () => false);
      if (listed) {
        await entry.click();
        if (await page.locator(".dlg.conns").waitFor({ timeout: 3000 }).then(() => true, () => false)) return true;
      }
      await page.keyboard.press("Escape");
    }
    await sleep(300);
    return undefined;
  }, "the palette lists Connections…", 30_000);
}

async function watch(session) {
  if (!/^\d{1,10}$/.test(session)) usage("the session number is not a number");
  const limit = Number(flags.get("limit") ?? "0");
  if (!Number.isFinite(limit) || limit < 0) usage("--limit is not a number of seconds");
  readPerson();
  const browser = await launch();
  let stop = false;
  for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => (stop = true));
  try {
    const { context, page } = await openAsPerson(browser);
    await page.goto(`${origin}/`);
    if ((await whatIsShown(page)) === "sign-in") {
      await signInOnPage(page, readPerson());
      await page.waitForSelector("canvas#term");
    }
    await saveBrowser(context);
    await openConnections(page);
    const row = page.locator(`.cx-sess[data-session="${session}"]`);
    await until(async () => (await row.count()) > 0, `the Connections list holds the session ${session}`);
    await row.locator(`button[data-key="attach-${session}"]`).click();
    await page.waitForSelector(".dlg.conns", { state: "detached" });

    // The header of the pane that shows a session carries a × that detaches; its state word and writer label are what is read.
    const header = 'xpath=//div[contains(@class,"panehead")][.//button[@title="Detach session"]]';
    const read = () =>
      page
        .locator(header)
        .first()
        .evaluate((el) => ({
          state: (el.querySelector(".ph-ctx")?.textContent ?? "").replace(/\s+/g, " ").trim(),
          writer: (el.querySelector(".ph-writer-word")?.textContent ?? "").trim(),
        }))
        .catch(() => ({ state: "", writer: "", gone: true }));
    await until(async () => (await page.locator(header).count()) > 0, "the pane that shows the session");
    const began = Date.now();
    let last = "";
    for (;;) {
      const seen = await read();
      const line = `state=${seen.gone ? "pane-gone" : seen.state === "" ? "-" : JSON.stringify(seen.state)} writer=${seen.writer === "" ? "-" : seen.writer}`;
      if (line !== last) {
        console.log(`watch: ${now()} ms ${line}`);
        last = line;
      }
      if (seen.state.startsWith("Session ended") || stop) break;
      if (limit > 0 && Date.now() - began > limit * 1000) {
        console.log(`watch: stopped after ${limit} s`);
        break;
      }
      await sleep(50);
    }
  } finally {
    await browser.close().catch(() => {});
  }
}

// ---- main ---------------------------------------------------------------------------------------------------------------------

try {
  if (command === "setup") await setup();
  else if (command === "approve") await approve(positional[0] ?? usage("approve needs the code"));
  else if (command === "watch") await watch(positional[0] ?? usage("watch needs a session number"));
  else if (command === "devices") await devices();
  else usage("the commands are setup, approve, watch and devices");
} catch (e) {
  console.error(`server-standin-people: ${String(e?.message ?? e).split("\n").slice(0, 6).join("\n")}`);
  process.exit(1);
}
process.exit(0);
