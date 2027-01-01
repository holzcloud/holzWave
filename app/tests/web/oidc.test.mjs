// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Single sign-on in a real browser: the browser leaves for a provider on another origin (https://127.0.0.1:<port> is another
// site than the page's host) and comes back by a top-level GET that carries the 10-minute Lax cookie, and ends on the
// signed-in page with the Strict session cookie. A replayed callback, a callback without the cookie and an identity outside
// the allowed domain and group all end on the failed sentence, and no account is made for them.
import { runTest, openPage, signIn, openPeople, check, equal, poll, answered, nativeClient, setSwitches } from "./lib.mjs";

const FAILED = "Sign-in failed. Check your details or ask an admin.";
const UNCONFIRMED = "Your provider did not confirm a recent sign-in, so nothing was changed. Sign in at the provider again, then try once more.";

await runTest("oidc", { oidc: true }, async ({ harness, open }) => {
  const idpOrigin = harness.idpOrigin;
  check(idpOrigin !== null && idpOrigin.startsWith("https://127.0.0.1:"), "the harness started a provider on 127.0.0.1");
  const admin = await harness.account({ role: "admin" });
  const adminContext = await open({ allow: [idpOrigin] });
  const adminPage = await adminContext.context.newPage();
  await signIn(adminPage, harness, admin);

  /** The number of people the administrator's dialog lists now. */
  const people = async () => {
    const dialog = await openPeople(adminPage);
    const rows = await adminPage.locator(".people tbody tr").count();
    await dialog.getByRole("button", { name: "Close" }).click();
    return rows;
  };
  const strip = (address) => {
    const url = new URL(address);
    return `${url.origin}${url.pathname}`;
  };
  const allowed = { sub: "sub-alice", email: "alice@example.org", name: "Alice Anders", groups: [] };
  const before = await people();
  const hops = [];
  let callbackUrl = "";
  let cookiesBefore = null;
  let sessionCookie = null;

  // ---- the hop: start, provider, callback, signed in ---------------------------------------------------------------------
  await harness.idp(allowed);
  {
    const context = await open({ allow: [idpOrigin] });
    const page = await context.context.newPage();
    // A request event fires for every step of a redirect chain, which a committed navigation does not.
    page.on("request", (request) => {
      if (request.isNavigationRequest() && request.frame() === page.mainFrame()) hops.push(strip(request.url()));
    });
    page.on("request", (request) => {
      if (new URL(request.url()).pathname === "/auth/oidc/callback") callbackUrl = request.url();
    });
    await page.goto(`${harness.origin}/`);
    await page.waitForSelector(".lg-box");
    cookiesBefore = await context.context.cookies(harness.origin);
    await page.getByRole("link", { name: "Continue with Company" }).click();
    await page.waitForSelector("canvas#term", { timeout: 30_000 });
    const after = await context.context.cookies(harness.origin);
    sessionCookie = after.find((c) => c.name === "__Host-hw_session");
    check(sessionCookie !== undefined, "the session cookie is set after the return");
    equal(sessionCookie.sameSite, "Strict", "the session cookie's SameSite");
    equal(sessionCookie.httpOnly, true, "the session cookie is HttpOnly");
    equal(sessionCookie.secure, true, "the session cookie is Secure");
    equal(after.some((c) => c.name === "__Host-hw_oidc"), false, "the transaction cookie is gone after the return");
    equal(cookiesBefore.some((c) => c.name === "__Host-hw_oidc"), false, "no transaction cookie before the hop");
    context.expectClean("the context of the hop");
  }
  check(hops.some((h) => h.startsWith(`${idpOrigin}/authorize`)), "the browser went to the provider");
  check(hops.some((h) => h === `${harness.origin}/auth/oidc/callback`), "the browser came back on the callback");
  const afterFirst = await people();
  equal(afterFirst, before + 1, "one account was made for the identity");

  // ---- the same subject with another address reaches the same account ----------------------------------------------------------
  await harness.idp({ ...allowed, email: "alice.renamed@example.org" });
  {
    const context = await open({ allow: [idpOrigin] });
    const page = await context.context.newPage();
    await page.goto(`${harness.origin}/`);
    await page.waitForSelector(".lg-box");
    await page.getByRole("link", { name: "Continue with Company" }).click();
    await page.waitForSelector("canvas#term", { timeout: 30_000 });
    context.expectClean("the context of the second sign-in");
  }
  equal(await people(), afterFirst, "the same subject with another address made no second account");

  // ---- a device link and single sign-on: the code is lost on the round trip, and Open again opens it once more ----------------------
  // The page leaves for the provider, so the code of the link cannot come back with the callback (accepted); the person's secrets are
  // locked after a single sign-on, and the same browser loading the link again as a new document gets the dialog.
  {
    const native = nativeClient(harness);
    await setSwitches(adminPage, { remote: true });
    await harness.idp(allowed);
    const grant = await native.start("Test laptop", "macos");
    equal(grant.status, 200, "a native client can start a grant once a switch is on");
    const context = await open({ allow: [idpOrigin] });
    const page = await context.context.newPage();
    await page.goto(`${harness.origin}/#device=${grant.userCode}`);
    await page.waitForSelector(".lg-box");
    await page.getByRole("link", { name: "Continue with Company" }).click();
    await page.waitForSelector("canvas#term", { timeout: 30_000 });
    await page.waitForTimeout(400);
    equal(await page.getByRole("dialog", { name: "Authorize device" }).count(), 0, "the code did not come back from the provider");
    const state = (await (await context.context.request.get(`${harness.origin}/api/session`)).json()).state;
    equal(state, "locked", "the secrets of a person who signed in through a provider are locked");
    // What Open again does: the same browser loads the link once more, as a new document.
    const again = await context.context.newPage();
    await again.goto(`${harness.origin}/#device=${grant.userCode}`);
    const dialog = again.getByRole("dialog", { name: "Authorize device" });
    await dialog.waitFor({ timeout: 8_000 });
    await poll(async () => ((await dialog.locator(".dev-kv").count()) > 0 ? true : undefined), "the dialog shows who asks");
    equal((await dialog.locator(".dev-code").innerText()).trim(), grant.userCode, "the code of the link");
    equal(new URL(again.url()).hash, "", "the fragment is not in the address bar");
    await dialog.getByRole("button", { name: "Approve" }).click();
    await poll(async () => ((await dialog.locator(".dev-status").innerText()).includes("Device approved.") ? true : undefined), "the dialog says Device approved.");
    const got = await native.poll(grant.deviceCode);
    equal(got.state, "approved", "the app gets its token");
    equal((await native.me(got.token)).status, 200, "the token signs the device in");
    // The device ends its own sign-in so that nothing of this block is left behind.
    equal((await native.call("DELETE", "/api/device/me", { token: got.token })).status, 204, "the device ends its own sign-in");
    context.expectClean("the context of the device link after a single sign-on");
  }

  // ---- the callback again, and the callback without the cookie -------------------------------------------------------------------
  {
    const context = await open({ allow: [idpOrigin] });
    const page = await context.context.newPage();
    await page.goto(callbackUrl);
    await page.waitForSelector(".lg-box");
    equal(await page.evaluate(() => location.search), "", "the page took the error mark out of the address after a replayed callback");
    equal(await answered(page), FAILED, "the sentence after a replayed callback");
    equal(await page.locator("canvas#term").count(), 0, "no application after a replayed callback");
    context.expectClean("the context of the replay");
  }

  // A fresh flow whose first two steps are made by hand, so that the callback address is in hand before anything uses it. The
  // owner's context holds the transaction cookie; a stranger's context does not.
  await harness.idp({ ...allowed, email: "alice@example.org" });
  {
    const owner = await open({ allow: [idpOrigin] });
    const started = await owner.context.request.get(`${harness.origin}/auth/oidc/corp/start`, { maxRedirects: 0 });
    equal(started.status(), 302, "the start answers with a redirect");
    // The answer that sends the browser to the provider carries the transaction cookie; its flags are read from the header.
    const lax = (await started.headersArray()).filter((h) => h.name.toLowerCase() === "set-cookie").map((h) => h.value).find((v) => v.startsWith("__Host-hw_oidc="));
    check(lax !== undefined, "the start answer sets the transaction cookie");
    const attributes = lax.split(";").slice(1).map((part) => part.trim().toLowerCase());
    check(attributes.includes("samesite=lax"), `the transaction cookie is SameSite=Lax (${attributes.join(", ")})`);
    check(attributes.includes("httponly"), "the transaction cookie is HttpOnly");
    check(attributes.includes("secure"), "the transaction cookie is Secure");
    check(attributes.includes("path=/"), "the transaction cookie has Path=/");
    check(attributes.includes("max-age=600"), `the transaction cookie lives 10 minutes (${attributes.join(", ")})`);
    check(!attributes.some((a) => a.startsWith("domain=")), "the transaction cookie has no Domain");
    const approved = await owner.context.request.get(started.headers().location, { maxRedirects: 0 });
    equal(approved.status(), 302, "the provider answers with a redirect");
    const caught = approved.headers().location;
    check(caught.startsWith(`${harness.origin}/auth/oidc/callback?`), "the provider returns to the callback");

    const stranger = await open({ allow: [idpOrigin] });
    const strangerPage = await stranger.context.newPage();
    await strangerPage.goto(caught);
    await strangerPage.waitForSelector(".lg-box");
    equal(await strangerPage.evaluate(() => location.search), "", "the page took the error mark out of the address after a callback without the cookie");
    equal(await answered(strangerPage), FAILED, "the sentence after a callback without the cookie");
    equal(await strangerPage.locator("canvas#term").count(), 0, "no application without the cookie");
    stranger.expectClean("the context without the cookie");

    // The stranger's try spent nothing that belongs to the owner: the owner's browser still gets in with the same address.
    const ownerPage = await owner.context.newPage();
    await ownerPage.goto(caught);
    await ownerPage.waitForSelector("canvas#term", { timeout: 30_000 });
    owner.expectClean("the context of the owner");
  }

  // ---- a signed-in person confirms who they are, and the provider does not say when they signed in there ------------------------------
  {
    await harness.idp(allowed);
    const context = await open({ allow: [idpOrigin] });
    const page = await context.context.newPage();
    const session = async () => (await context.context.cookies(harness.origin)).find((c) => c.name === "__Host-hw_session")?.value;
    let asked = "";
    page.on("request", (request) => {
      if (request.url().startsWith(`${idpOrigin}/authorize`)) asked = request.url();
    });
    await page.goto(`${harness.origin}/`);
    await page.waitForSelector(".lg-box");
    await page.getByRole("link", { name: "Continue with Company" }).click();
    await page.waitForSelector("canvas#term", { timeout: 30_000 });
    equal(new URL(asked).searchParams.get("max_age"), null, "an ordinary sign-in asks for no age");
    const held = await session();
    // The link of `Confirm it is you` is this address.
    await page.evaluate(() => location.assign("/auth/oidc/corp/start"));
    const layer = page.getByRole("alertdialog", { name: UNCONFIRMED });
    await layer.waitFor({ timeout: 30_000 });
    equal(new URL(asked).searchParams.get("max_age"), "300", "the confirmation asks for a recent sign-in");
    equal(new URL(asked).searchParams.get("prompt"), "login", "and for the credentials");
    equal(await page.evaluate(() => location.search), "", "the flag is not in the address");
    equal(await session(), held, "the old session goes on");
    await layer.getByRole("button", { name: "Close" }).click();
    await page.reload();
    await page.waitForSelector("canvas#term", { timeout: 30_000 });
    await page.waitForTimeout(400);
    equal(await layer.count(), 0, "a reload says nothing");
    context.expectClean("the context of a confirmation without a time");
  }

  // ---- identities the provider entry does not allow ----------------------------------------------------------------------------
  const refusedIdentities = [
    ["another domain and no group", { sub: "sub-eve", email: "eve@evil.test", name: "Eve", groups: ["other"] }],
    ["another domain, an e-mail that is not verified", { sub: "sub-mal", email: "mal@evil.test", name: "Mal", groups: [], email_verified: false }],
  ];
  const countBeforeRefusals = await people();
  for (const [what, identity] of refusedIdentities) {
    await harness.idp(identity);
    const context = await open({ allow: [idpOrigin] });
    const page = await context.context.newPage();
    await page.goto(`${harness.origin}/`);
    await page.waitForSelector(".lg-box");
    await page.getByRole("link", { name: "Continue with Company" }).click();
    await page.getByRole("alert").waitFor();
    equal(await answered(page), FAILED, `the sentence for ${what}`);
    equal(await page.locator("canvas#term").count(), 0, `no application for ${what}`);
    context.expectClean(`the context of ${what}`);
  }
  // The provider says no.
  {
    await harness.idp({ ...allowed, deny: true });
    const context = await open({ allow: [idpOrigin] });
    const page = await context.context.newPage();
    await page.goto(`${harness.origin}/`);
    await page.waitForSelector(".lg-box");
    await page.getByRole("link", { name: "Continue with Company" }).click();
    await page.getByRole("alert").waitFor();
    equal(await answered(page), FAILED, "the sentence for a provider error");
    context.expectClean("the context of the provider's error");
  }
  equal(await people(), countBeforeRefusals, "the refused identities made no account");
  adminContext.expectClean("the administrator's context");

  console.log(
    `oidc: hops: ${[...new Set(hops)].join(" -> ")}; cookies before: no transaction cookie; start answer: transaction cookie __Host-, Lax, HttpOnly, Secure, Path=/, 600 s; ` +
      `after: session cookie Strict, HttpOnly, Secure, transaction cookie gone; replay and missing cookie: the failed sentence and the error mark taken out of the address; ` +
      `refused: ${refusedIdentities.map(([w]) => w).join("; ")}, provider error; people: ${before} -> ${afterFirst} -> ${countBeforeRefusals} (unchanged by the refusals)`,
  );
});
