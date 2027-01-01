// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Renders the PNGs of docs/design from docs/design/haarlinie-voll.html, and checks that the page still draws.
//
//   node docs/design/render.cjs --view <data-v> [--os mac|win|lin|web] --out <png>   one view, the element #stage
//   node docs/design/render.cjs --phones <element id> --out <png>                 one row of phones, that element
//   node docs/design/render.cjs --check                                           every view and every phones row
//   node docs/design/render.cjs --dump <data-v|phones id|all>                     the SHA-256 of the markup of one view or row, or a
//                                                                                 JSON object with one for every view and phones row
//   --html <file>                                                                 with any mode: render this copy of the design page
//                                                                                 instead of the committed one (the default is unchanged)
//
// The dump makes a change that is meant to touch one view provable: a copy of the page before the change (`git show
// <commit>:docs/design/haarlinie-voll.html`) and the page after it are dumped and compared, and every key whose value differs
// is a view or row that changed.
//
// The page is opened from its file address in headless Chromium at 1400 by 1000 with a device scale factor of 2; the stage is made exactly 1120 by 680 (the page fits it to the width of the window otherwise). Every request that is not a file address is refused, so the web font host is never reached; the
// bundled faces of app/src/fonts (JetBrains Mono and Manrope) are put into the page instead, so the images do not
// depend on what the machine has installed. The view buttons (`#views button[data-v=...]`) and the platform buttons
// (`#os button[data-os=...]`) are the page's own.
//
// It needs `playwright-core` (the version app/package.json pins) in app/node_modules, or anywhere `require` finds it,
// and a Chromium that Playwright can launch (PLAYWRIGHT_BROWSERS_PATH points at one that is not in the default place).
// A later change that draws something new in the page reuses this script for its images.
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { pathToFileURL } = require('url');

const PAGE = path.join(__dirname, 'haarlinie-voll.html');
const FONTS = path.join(__dirname, '..', '..', 'app', 'src', 'fonts');
const VIEWPORT = { width: 1400, height: 1000 };
const SCALE = 2;

/** playwright-core from app/node_modules, else wherever `require` finds it. */
function loadPlaywright() {
  try {
    return require(path.join(__dirname, '..', '..', 'app', 'node_modules', 'playwright-core'));
  } catch {
    return require('playwright-core');
  }
}

/** The @font-face rules of the bundled faces, as data URLs: the page is a file and a font from another file may be refused. */
function fontCss() {
  const face = (family, file, weight, style) => {
    const data = fs.readFileSync(path.join(FONTS, file)).toString('base64');
    return `@font-face{font-family:'${family}';font-style:${style};font-weight:${weight};font-display:block;src:url(data:font/woff2;base64,${data}) format('woff2')}`;
  };
  return [
    face('JetBrains Mono', 'JetBrainsMono-Regular.woff2', '400 500', 'normal'),
    face('JetBrains Mono', 'JetBrainsMono-Bold.woff2', '600 800', 'normal'),
    face('JetBrains Mono', 'JetBrainsMono-Italic.woff2', '400', 'italic'),
    face('Manrope', 'Manrope-Variable-latin.woff2', '200 800', 'normal'),
  ].join('\n');
}

const usage = () => {
  console.error('usage: node docs/design/render.cjs --view <data-v> [--os mac|win|lin|web] --out <png>');
  console.error('       node docs/design/render.cjs --phones <element id> --out <png>');
  console.error('       node docs/design/render.cjs --check');
  console.error('       node docs/design/render.cjs --dump <data-v|phones id|all>');
  console.error('       any mode: --html <file> renders that copy of the design page');
  process.exit(2);
};

function parse(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--check') out.check = true;
    else if (['--view', '--os', '--phones', '--out', '--dump', '--html'].includes(a)) {
      const v = argv[++i];
      if (v === undefined || v.startsWith('--')) usage();
      out[a.slice(2)] = v;
    } else usage();
  }
  const modes = [out.check, out.view, out.phones, out.dump].filter((m) => m !== undefined).length;
  if (modes !== 1) usage();
  if ((out.view || out.phones) && !out.out) usage();
  if (out.os && !['mac', 'win', 'lin', 'web'].includes(out.os)) usage();
  if (out.os && !out.view) usage();
  return out;
}

/** The page in a fresh browser: the fonts in, every request that is not a file address refused. `file` is another copy of the page. */
async function open(file = PAGE) {
  const { chromium } = loadPlaywright();
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: VIEWPORT, deviceScaleFactor: SCALE });
  const problems = [];
  const refused = [];
  page.on('pageerror', (e) => problems.push(`page error: ${e.message}`));
  await page.route('**/*', (route) => {
    const url = route.request().url();
    if (url.startsWith('file:') || url.startsWith('data:')) return route.continue();
    refused.push(url);
    return route.abort();
  });
  await page.goto(pathToFileURL(path.resolve(file)).href);
  await page.addStyleTag({ content: fontCss() });
  // `#fit` has a 1 px border on each side, so 1122 px leave the stage 1120 px: its own size, and a scale of 1.
  await page.addStyleTag({ content: '#fit{width:1122px}' });
  await page.evaluate(() => {
    fit();
    return document.fonts.ready;
  });
  return { browser, page, problems, refused };
}

async function show(page, view, os) {
  if (os) await page.click(`#os button[data-os="${os}"]`);
  await page.click(`#views button[data-v="${view}"]`);
  await page.evaluate(() => document.fonts.ready);
}

async function check(file) {
  const { browser, page, problems, refused } = await open(file);
  const failures = [...problems];
  const views = await page.$$eval('#views button', (bs) => bs.map((b) => b.dataset.v));
  if (views.length === 0) failures.push('the view picker has no buttons');
  for (const view of ['kipane', 'kistates', 'kiask', 'kioffer', 'kiapprove', 'kiapprovestates', 'kiwrite', 'kiwritestates', 'kicommand', 'kicommandstates', 'kiset', 'kichats', 'kisidecards', 'kiactions', 'kiexplain', 'kidescribe', 'kiwsh', 'kiwshstates', 'kidevice', 'kidevicestates', 'kimon', 'kimonstates', 'attn']) if (!views.includes(view)) failures.push(`the view ${view} is missing`);
  for (const view of views) {
    await show(page, view);
    const stage = await page.$eval('#stage .m', (m) => m.children.length).catch(() => 0);
    const note = await page.$eval('#note', (n) => n.textContent.trim().length);
    if (stage === 0) failures.push(`the view ${view} drew nothing`);
    if (note === 0) failures.push(`the view ${view} has no note`);
  }
  // The card of a `wsh ai` request: the two buttons and the words that say the destination leaves this computer, and four cards in the states view.
  await show(page, 'kiwsh');
  const wshText = await page.$eval('#stage', (n) => n.textContent);
  for (const words of ['Send once', "Don't send", 'leaves this computer']) if (!wshText.includes(words)) failures.push(`the view kiwsh does not show ${words}`);
  await show(page, 'kiwshstates');
  const wshCards = await page.$$eval('#stage .aw-card', (n) => n.length);
  if (wshCards !== 4) failures.push(`the view kiwshstates holds ${wshCards} cards, not 4`);
  // The on-device model: the chat with its row and the place word, and the four frames of the states view with the button and the reason.
  await show(page, 'kidevice');
  const deviceText = await page.$eval('#stage', (n) => n.textContent);
  for (const words of ['Apple on-device', 'on device']) if (!deviceText.includes(words)) failures.push(`the view kidevice does not show ${words}`);
  await show(page, 'kidevicestates');
  const deviceFrames = await page.$$eval('#stage .ad-frame', (n) => n.length);
  if (deviceFrames !== 4) failures.push(`the view kidevicestates holds ${deviceFrames} frames, not 4`);
  const deviceStates = await page.$eval('#stage', (n) => n.textContent);
  for (const words of ['Check again', 'Apple Intelligence is switched off.']) if (!deviceStates.includes(words)) failures.push(`the view kidevicestates does not show ${words}`);
  // The monitor of another computer: the pane with the host's name in its header, and the four frames of the states view with the words of each state.
  await show(page, 'kimon');
  const monText = await page.$eval('#stage', (n) => n.textContent);
  for (const words of ['talos-1 · 1 s', 'system', 'node server']) if (!monText.includes(words)) failures.push(`the view kimon does not show ${words}`);
  await show(page, 'kimonstates');
  const monFrames = await page.$$eval('#stage .mo-frame', (n) => n.length);
  if (monFrames !== 4) failures.push(`the view kimonstates holds ${monFrames} frames, not 4`);
  const monStates = await page.$eval('#stage', (n) => n.textContent);
  for (const words of ['Connecting to talos-1', 'No answer from talos-1', 'Not supported: build-mac does not run Linux']) if (!monStates.includes(words)) failures.push(`the view kimonstates does not show ${words}`);
  // The host key question for a host known by a key of another type (6.36): the mark, the label and the sentence with the known
  // type beside the bar in place of the first-contact sentence, which this view does not show.
  if (!views.includes('hostkey-other')) failures.push('the view hostkey-other is missing');
  else {
    await show(page, 'hostkey-other');
    const other = await page.$eval('#stage', (n) => {
      const note = n.querySelector('.hk-other');
      return { text: n.textContent, note: note?.textContent ?? '', bar: note ? note.style.borderLeft : '' };
    });
    for (const words of ['!', 'Another key known', 'of the type ecdsa-sha2-nistp256, but not this one']) if (!other.note.includes(words)) failures.push(`the view hostkey-other does not show ${words}`);
    if (!other.bar.startsWith('2px solid')) failures.push('the view hostkey-other has no bar beside the sentence');
    if (other.text.includes('has not seen this host')) failures.push('the view hostkey-other says the host was never seen');
  }
  // The attention marks: the four kinds with their words in the legend, and one tab that shows all four side by side.
  await show(page, 'attn');
  const attnText = await page.$eval('#stage', (n) => n.textContent);
  for (const words of ['waits for you', 'rang the bell', 'command failed', 'command finished']) if (!attnText.includes(words)) failures.push(`the view attn does not show ${words}`);
  const attnAll = await page.$$eval('#stage .tab', (tabs) => tabs.map((t) => [...t.querySelectorAll('.attn .mk')].map((m) => m.textContent).join('')));
  if (attnAll[1] !== '?▲!✓') failures.push(`the second tab of the view attn shows ${attnAll[1]}, not ?▲!✓`);
  // The browser build: seven views, each with the words its section of docs/design.md fixes, and a platform without window buttons.
  for (const view of ['web-signin', 'web-first-admin', 'web-invite', 'web-unlock', 'web-account', 'web-people', 'web-window']) if (!views.includes(view)) failures.push(`the view ${view} is missing`);
  const webWords = {
    'web-signin': ['Sign in with a passkey', 'Sign-in failed. Check your details or ask an admin.', 'Continue with Keycloak'],
    'web-first-admin': ['Set up this server', 'Setup token', 'Password and authenticator app', 'Use at least 12 characters. Not your username, not one repeated character.'],
    'web-invite': ['You were invited', 'Copy link', 'I have saved this code', 'Tick the box to continue.'],
    'web-unlock': ['Your saved passwords are locked', 'That did not unlock your secrets.', 'Use recovery code', 'an admin can reset your secrets'],
    'web-account': ['Confirm it is you', 'Sign out everywhere', 'this session', 'Recovery code', 'Also remove devices'],
    'web-people': ['locked out', 'Unlock sign-in', 'Reset secrets', 'Invitation link', 'Open invitations'],
    'web-window': ['Drop to upload', 'Download', 'secrets locked', 'Unlock', 'session ends in 4 min', 'Not available in the browser.', 'blocked by the browser'],
  };
  for (const [view, wanted] of Object.entries(webWords)) {
    if (!views.includes(view)) continue;
    await show(page, view);
    const text = await page.$eval('#stage', (n) => n.textContent);
    for (const words of wanted) if (!text.includes(words)) failures.push(`the view ${view} does not show ${words}`);
    const buttons = await page.$$eval('#stage .wc', (ns) => ns.filter((n) => getComputedStyle(n).display !== 'none').length);
    if (buttons !== 0) failures.push(`the view ${view} shows ${buttons} window button groups`);
  }
  await show(page, 'web-invite');
  if ((await page.$$eval('#stage [aria-disabled="true"]', (n) => n.length)) !== 1) failures.push('the view web-invite does not show the disabled Continue of the recovery step');
  for (const [os, groups] of [['mac', 1], ['web', 0]]) {
    await show(page, 'alltag', os);
    const shown = await page.$$eval('#stage .wc', (ns) => ns.filter((n) => getComputedStyle(n).display !== 'none').length);
    if (shown !== groups) failures.push(`the platform ${os} shows ${shown} window button groups, not ${groups}`);
  }
  await page.click('#os button[data-os="mac"]');
  // The chords of the AI actions follow the platform switch: the symbols on macOS, the words on Windows and Linux.
  const keysOf = { mac: ['⇧⌘Y', '⇧⌘G'], win: ['Ctrl+Shift+Y', 'Ctrl+Shift+G'], lin: ['Ctrl+Shift+Y', 'Ctrl+Shift+G'], web: ['Ctrl+Shift+Y', 'Ctrl+Shift+G'] };
  for (const [os, wanted] of Object.entries(keysOf)) {
    await show(page, 'kiactions', os);
    const text = await page.$eval('#stage', (n) => n.textContent);
    for (const chord of wanted) if (!text.includes(chord)) failures.push(`the view kiactions does not show ${chord} under ${os}`);
  }
  await page.click('#os button[data-os="mac"]');
  const phones = await page.$$eval('#phones .ph1', (n) => n.length);
  if (phones !== 3) failures.push(`#phones holds ${phones} phones, not 3`);
  const chatPhones = await page.$$eval('#phones-chat .ph1', (n) => n.length);
  if (chatPhones !== 2) failures.push(`#phones-chat holds ${chatPhones} phones, not 2`);
  const providerPhones = await page.$$eval('#phones-aiset .ph1', (n) => n.length);
  if (providerPhones !== 2) failures.push(`#phones-aiset holds ${providerPhones} phones, not 2`);
  const consentPhones = await page.$$eval('#phones-consent .ph1', (n) => n.length);
  if (consentPhones !== 2) failures.push(`#phones-consent holds ${consentPhones} phones, not 2`);
  const approvalPhones = await page.$$eval('#phones-approval .ph1', (n) => n.length);
  if (approvalPhones !== 2) failures.push(`#phones-approval holds ${approvalPhones} phones, not 2`);
  const writePhones = await page.$$eval('#phones-write .ph1', (n) => n.length);
  if (writePhones !== 2) failures.push(`#phones-write holds ${writePhones} phones, not 2`);
  const commandPhones = await page.$$eval('#phones-command .ph1', (n) => n.length);
  if (commandPhones !== 2) failures.push(`#phones-command holds ${commandPhones} phones, not 2`);
  const sidePhones = await page.$$eval('#phones-side .ph1', (n) => n.length);
  if (sidePhones !== 2) failures.push(`#phones-side holds ${sidePhones} phones, not 2`);
  // The AI button of a phone strip (docs/design.md 6.6) is drawn only while calls wait, so always with its count, and it is a touch
  // target: 22 px at the half scale of the mock, which stands for 44 px.
  const stripButtons = await page.$$eval('.phones .ph1 .t .ro', (ns) =>
    ns.filter((n) => n.textContent.trim().startsWith('✦ AI')).map((n) => {
      const r = n.getBoundingClientRect();
      return { row: n.closest('.phones').id, count: n.querySelector(':scope > .ax-n')?.textContent ?? null, w: r.width, h: r.height };
    }),
  );
  for (const b of stripButtons) if (b.count === null || !/^· \d+$/.test(b.count)) failures.push(`#${b.row} draws the AI button of a phone strip without a count`);
  for (const row of ['phones-approval', 'phones-command', 'phones-strip']) {
    const mine = stripButtons.filter((b) => b.row === row);
    if (mine.length === 0) failures.push(`#${row} draws no AI button with a count in its phone strip`);
    for (const b of mine) if (b.w < 21.5 || b.h < 21.5) failures.push(`the AI button of #${row} is ${Math.round(b.w)} by ${Math.round(b.h)}, under 22 px`);
  }
  // A full strip: the lock chip, the writer label with Take over and the count all fit; the label keeps its word for assistive technology
  // and draws only its shape.
  const stripPhones = await page.$$eval('#phones-strip .ph1', (n) => n.length);
  if (stripPhones !== 1) failures.push(`#phones-strip holds ${stripPhones} phones, not 1`);
  const full = await page.$eval('#phones-strip .ph1 .t', (t) => {
    const box = t.getBoundingClientRect();
    const parts = ['.sv-chip', '.sv-take', '.lk-chip', '.ro:has(> .ax-n)'].map((s) => t.querySelector(s));
    const word = t.querySelector('.sv-chip .st-word');
    return {
      present: parts.every((n) => n !== null),
      inside: parts.every((n) => n === null || (n.getBoundingClientRect().left >= box.left - 0.5 && n.getBoundingClientRect().right <= box.right + 0.5)),
      word: word?.textContent ?? null, wordDrawn: word ? word.getBoundingClientRect().width > 1 : null, shape: t.querySelector('.sv-chip .sv-sq') !== null,
      count: t.querySelector('.ax-n')?.textContent ?? null,
    };
  }).catch(() => null);
  if (!full) failures.push('#phones-strip draws no top strip');
  else {
    if (!full.present) failures.push('#phones-strip lacks the writer label, Take over, the lock chip or the count');
    if (!full.inside) failures.push('#phones-strip: an item of the full strip is outside it');
    if (full.word !== 'WATCHING' || full.wordDrawn !== false || !full.shape) failures.push('#phones-strip: the writer label does not keep its word undrawn beside its shape');
    if (full.count !== '· 2') failures.push(`#phones-strip: the count is ${full.count}, not · 2`);
  }
  const actionPhones = await page.$$eval('#phones-actions .ph1', (n) => n.length);
  if (actionPhones !== 2) failures.push(`#phones-actions holds ${actionPhones} phones, not 2`);
  const wshPhones = await page.$$eval('#phones-wsh .ph1', (n) => n.length);
  if (wshPhones !== 2) failures.push(`#phones-wsh holds ${wshPhones} phones, not 2`);
  const attnPhones = await page.$$eval('#phones-attn .ph1', (n) => n.length);
  if (attnPhones !== 2) failures.push(`#phones-attn holds ${attnPhones} phones, not 2`);
  // Touch (docs/design.md 6.6): the key row states, the selection, pinch and pane list rows, and the tablet view.
  const keyPhones = await page.$$eval('#phones-keys .ph1', (n) => n.length);
  if (keyPhones !== 4) failures.push(`#phones-keys holds ${keyPhones} phones, not 4`);
  const selectPhones = await page.$$eval('#phones-select .ph1', (n) => n.length);
  if (selectPhones !== 3) failures.push(`#phones-select holds ${selectPhones} phones, not 3`);
  // The three states of ctrl differ by a shape (an underline, a mark before the label), not by colour alone; alt stays idle in the locked phone.
  const sticky = await page.$$eval('#phones-keys .ph1', (phones) =>
    phones.map((ph) => {
      const shape = (k) => {
        if (!k) return null;
        const underline = getComputedStyle(k).textDecorationLine.includes('underline');
        const content = getComputedStyle(k, '::before').content;
        return { underline, mark: content !== 'none' && content !== 'normal' };
      };
      return { row: ph.querySelectorAll('.acc').length, ctrl: shape(ph.querySelector('[data-key="ctrl"]')), alt: shape(ph.querySelector('[data-key="alt"]')) };
    }),
  );
  if (sticky.length === 4) {
    const [idle, armed, locked, hardware] = sticky;
    if (!idle.ctrl || idle.ctrl.underline || idle.ctrl.mark) failures.push('#phones-keys: the idle ctrl key shows an underline or a mark');
    if (!armed.ctrl || !armed.ctrl.underline || armed.ctrl.mark) failures.push('#phones-keys: the armed ctrl key is not an underline without a mark');
    if (!locked.ctrl || !locked.ctrl.underline || !locked.ctrl.mark) failures.push('#phones-keys: the locked ctrl key does not show an underline and a mark');
    if (!locked.alt || locked.alt.underline || locked.alt.mark) failures.push('#phones-keys: alt in the locked phone is not idle');
    if (hardware.row !== 0) failures.push('#phones-keys: the phone with a hardware keyboard still draws the key row');
    for (const [i, ph] of [idle, armed, locked].entries()) if (ph.row !== 1) failures.push(`#phones-keys: phone ${i + 1} draws ${ph.row} key rows, not 1`);
  }
  // Every touch target drawn in these rows is 22 px at the half scale of the mock, which stands for 44 px.
  for (const row of ['phones-keys', 'phones-select']) {
    const small = await page.$$eval(`#${row} .acc span, #${row} .bn span, #${row} .it, #${row} .ws, #${row} .sm-h, #${row} .sm-menu span`, (ns) =>
      ns.map((n) => n.getBoundingClientRect()).filter((r) => r.width > 0 && (r.width < 21.5 || r.height < 21.5)).map((r) => `${Math.round(r.width)} by ${Math.round(r.height)}`),
    );
    if (small.length > 0) failures.push(`#${row} draws ${small.length} touch targets under 22 px (${small.join(', ')})`);
  }
  const selectText = await page.$eval('#phones-select', (n) => n.textContent);
  for (const words of ['UI scale 125 %', 'Copy', 'Paste']) if (!selectText.includes(words)) failures.push(`#phones-select does not show ${words}`);
  const handles = await page.$$eval('#phones-select .sm-h', (n) => n.length);
  if (handles !== 2) failures.push(`#phones-select draws ${handles} selection handles, not 2`);
  const paneRows = await page.$$eval('#phones-select .it .sm-pn', (n) => n.length);
  if (paneRows !== 3) failures.push(`#phones-select lists ${paneRows} panes, not 3`);
  if (!views.includes('tablet')) failures.push('the view tablet is missing');
  else {
    await show(page, 'tablet');
    const tablet = await page.$$eval('#stage [data-target]', (ns) => ns.map((n) => n.getBoundingClientRect()).filter((r) => r.width > 0 || r.height > 0));
    const tabletSmall = tablet.filter((r) => r.width < 43.5 || r.height < 43.5);
    if (tablet.length < 20) failures.push(`the view tablet draws ${tablet.length} touch targets, fewer than 20`);
    if (tabletSmall.length > 0) failures.push(`the view tablet draws ${tabletSmall.length} touch targets under 44 px`);
    const tabletParts = await page.$eval('#stage', (n) => ({
      keyRow: n.querySelectorAll('.acc').length,
      panes: n.querySelectorAll('.tb-area .pane').length,
      band: n.querySelectorAll('.tb-hit').length,
      windowButtons: [...n.querySelectorAll('.wc')].filter((w) => getComputedStyle(w).display !== 'none').length,
    }));
    if (tabletParts.keyRow !== 1) failures.push(`the view tablet draws ${tabletParts.keyRow} key rows, not 1`);
    if (tabletParts.panes !== 2) failures.push(`the view tablet draws ${tabletParts.panes} panes, not 2`);
    if (tabletParts.band !== 1) failures.push(`the view tablet draws ${tabletParts.band} divider touch areas, not 1`);
    if (tabletParts.windowButtons !== 0) failures.push('the view tablet draws window buttons');
    const band = await page.$eval('#stage .tb-hit', (n) => n.getBoundingClientRect().width).catch(() => 0);
    if (Math.round(band) !== 24) failures.push(`the divider touch area of the view tablet is ${Math.round(band)} px wide, not 24`);
  }
  // Lock, notice and hand-over (docs/design.md 6.6): two rows of phones, the three chip states told apart by a glyph and a word, and the exact words of the spec.
  const lockPhones = await page.$$eval('#phones-lock .ph1', (n) => n.length);
  if (lockPhones !== 7) failures.push(`#phones-lock holds ${lockPhones} phones, not 7`);
  const handoverPhones = await page.$$eval('#phones-handover .ph1', (n) => n.length);
  if (handoverPhones !== 4) failures.push(`#phones-handover holds ${handoverPhones} phones, not 4`);
  const serverPhones = await page.$$eval('#phones-server .ph1', (n) => n.length);
  if (serverPhones !== 3) failures.push(`#phones-server holds ${serverPhones} phones, not 3`);
  // Web view too old (docs/design.md 6.6): one phone, the notice alone with the record's words, its hairline, the ! mark and the underline, and no button.
  const webviewPhones = await page.$$eval('#phones-webview .ph1', (n) => n.length);
  if (webviewPhones !== 1) failures.push(`#phones-webview holds ${webviewPhones} phones, not 1`);
  const webview = await page.$eval('#phones-webview', (n) => {
    const box = n.querySelector('.wv-box'), label = n.querySelector('.wv-lbl');
    return { text: n.textContent.replace(/\s+/g, ' '), border: box && getComputedStyle(box).borderTopWidth, deco: label && getComputedStyle(label).textDecorationLine, mark: n.querySelector('.wv-lbl > .wv-mk')?.textContent, targets: n.querySelectorAll('[data-target], button').length };
  }).catch(() => null);
  if (!webview) failures.push('#phones-webview draws nothing');
  else {
    for (const words of ['Web view too old', 'holzWave needs Android System WebView 125 or later. This phone has version 91.', 'Update Android System WebView in the Play Store, then open holzWave again.']) if (!webview.text.includes(words)) failures.push(`#phones-webview does not say ${words}`);
    if (webview.border !== '1px') failures.push('the notice of #phones-webview has no 1 px hairline');
    if (!/underline/.test(webview.deco ?? '') || webview.mark !== '!') failures.push('the label of #phones-webview lacks the underline or the ! mark');
    if (webview.targets !== 0) failures.push('#phones-webview draws a button; the notice has none');
  }
  // Notices on a phone (docs/design.md 6.6): three phones, each notice a line of at least 22 px at the half scale; the first refuses a link with the warn
  // tone, an underline and the ! mark, the second is plain, the third stacks the plain hand-over line above the warn line.
  const noticePhones = await page.$$eval('#phones-notice .ph1', (n) => n.length);
  if (noticePhones !== 3) failures.push(`#phones-notice holds ${noticePhones} phones, not 3`);
  const notices = await page.$$eval('#phones-notice .ph1', (phs) =>
    phs.map((ph) => ({
      lines: [...ph.querySelectorAll('.lk-note[data-target]')].map((n) => {
        const r = n.getBoundingClientRect();
        return { text: n.textContent.trim(), tone: n.dataset.tone ?? null, deco: getComputedStyle(n).textDecorationLine, mark: getComputedStyle(n, '::before').content, top: r.top, bottom: r.bottom, h: r.height, role: n.getAttribute('role') };
      }),
    })),
  );
  const refusalWords = 'No app on this device can open this link.';
  const [warnPhone, plainPhone, stackPhone] = notices;
  if (warnPhone && plainPhone && stackPhone) {
    for (const l of notices.flatMap((n) => n.lines)) {
      if (l.h < 21.5) failures.push(`#phones-notice draws a line ${Math.round(l.h)} px high, under 22 px`);
      if (l.role !== 'status') failures.push('#phones-notice draws a line that is not a status region');
    }
    const one = warnPhone.lines;
    if (one.length !== 1 || one[0].text !== refusalWords || one[0].tone !== 'warn' || !/underline/.test(one[0].deco) || !one[0].mark.includes('!')) failures.push('#phones-notice: the first phone does not draw one warn line with an underline and the ! mark saying the refusal');
    const plain = plainPhone.lines;
    if (plain.length !== 1 || plain[0].text !== 'That request is not waiting any more.' || plain[0].tone !== null || /underline/.test(plain[0].deco) || plain[0].mark.includes('!')) failures.push('#phones-notice: the second phone does not draw one plain line with no mark and no underline');
    const two = stackPhone.lines;
    if (two.length !== 2 || two[0].text !== 'Copied report.pdf (1.2 MB) out' || two[1].text !== refusalWords || two[1].tone !== 'warn') failures.push('#phones-notice: the third phone does not draw the hand-over line and then the warn line');
    else if (two[0].bottom > two[1].top) failures.push('#phones-notice: the hand-over line and the notice under it overlap');
  }
  const specNotice = fs.readFileSync(path.join(__dirname, '..', 'design.md'), 'utf8').replace(/\s+/g, ' ');
  for (const w of ['A phone draws no status line', 'the hand-over line first', 'and not again in the notice']) if (!specNotice.includes(w)) failures.push(`docs/design.md does not say: ${w}`);
  const noticeText = (await page.$eval('#phones-notice', (n) => n.textContent)).replace(/\s+/g, ' ');
  for (const w of [refusalWords, 'That request is not waiting any more.', 'Copied report.pdf (1.2 MB) out']) {
    if (!specNotice.includes(w)) failures.push(`docs/design.md does not hold the words: ${w}`);
    if (!noticeText.includes(w)) failures.push(`#phones-notice does not show: ${w}`);
  }
  // Opening a link on a phone (docs/design.md 6.6 and 6.31): three phones. The first selects a printed address and its menu reads Open, Copy, Paste, each a
  // target of at least 22 px at the half scale; the second asks first, with Cancel and the solid Open of at least 22 px; the third says the refusal in the warn line.
  const linkPhones = await page.$$eval('#phones-link .ph1', (n) => n.length);
  if (linkPhones !== 3) failures.push(`#phones-link holds ${linkPhones} phones, not 3`);
  const linkRow = await page.$$eval('#phones-link .ph1', (phs) =>
    phs.map((ph) => {
      const size = (n) => {
        const r = n.getBoundingClientRect();
        return { text: n.textContent.trim(), w: r.width, h: r.height, primary: n.classList.contains('p') };
      };
      const dialog = ph.querySelector('[role="alertdialog"]');
      return {
        menus: [...ph.querySelectorAll('.sm-menu')].map((m) => [...m.querySelectorAll('span')].map(size)),
        handles: ph.querySelectorAll('.sm-h').length,
        sel: [...ph.querySelectorAll('.sel')].map((n) => n.textContent),
        dialogs: ph.querySelectorAll('[role="alertdialog"]').length,
        dialogText: dialog ? dialog.textContent.replace(/\s+/g, ' ') : '',
        buttons: dialog ? [...dialog.querySelectorAll('[data-target]')].map(size) : [],
        notes: [...ph.querySelectorAll('.lk-note[data-target]')].map((n) => ({ ...size(n), tone: n.dataset.tone ?? null, deco: getComputedStyle(n).textDecorationLine, mark: getComputedStyle(n, '::before').content })),
      };
    }),
  );
  const [selPhone, askPhone, refusedPhone] = linkRow;
  if (selPhone && askPhone && refusedPhone) {
    const menu = selPhone.menus[0] ?? [];
    if (selPhone.menus.length !== 1 || menu.map((b) => b.text).join(' ') !== 'Open Copy Paste') failures.push('#phones-link: the first phone does not draw one menu reading Open, Copy, Paste in that order');
    for (const b of menu) if (b.w < 21.5 || b.h < 21.5) failures.push(`#phones-link: the menu button ${b.text} is ${Math.round(b.w)} by ${Math.round(b.h)} px, under 22 px`);
    if (selPhone.handles !== 2) failures.push(`#phones-link: the first phone draws ${selPhone.handles} selection handles, not 2`);
    if (selPhone.sel.length !== 1 || selPhone.sel[0] !== 'https://example.com/a') failures.push('#phones-link: the first phone does not select exactly the address https://example.com/a');
    if (askPhone.dialogs !== 1) failures.push(`#phones-link: the second phone draws ${askPhone.dialogs} questions, not 1`);
    for (const w of ['Open this link?', 'The text says', 'The link goes to', 'https://example.org/docs']) if (!askPhone.dialogText.includes(w)) failures.push(`#phones-link: the question does not show: ${w}`);
    if (askPhone.buttons.map((b) => b.text).join(' ') !== 'Cancel Open') failures.push('#phones-link: the question does not draw the two buttons Cancel and Open');
    else if (askPhone.buttons[0].primary || !askPhone.buttons[1].primary) failures.push('#phones-link: the question does not draw Cancel plain and Open solid');
    for (const b of askPhone.buttons) if (b.w < 21.5 || b.h < 21.5) failures.push(`#phones-link: the question's button ${b.text} is ${Math.round(b.w)} by ${Math.round(b.h)} px, under 22 px`);
    const refusal = refusedPhone.notes;
    if (refusal.length !== 1 || refusal[0].text !== refusalWords || refusal[0].tone !== 'warn' || !/underline/.test(refusal[0].deco) || !refusal[0].mark.includes('!')) failures.push('#phones-link: the third phone does not draw one warn line with an underline and the ! mark saying the refusal');
    else if (refusal[0].h < 21.5) failures.push(`#phones-link: the refusal line is ${Math.round(refusal[0].h)} px high, under 22 px`);
    if (refusedPhone.menus.length !== 0) failures.push('#phones-link: the third phone still draws a menu');
  }
  for (const w of ['a third 44 px button before the two', '**By touch.**', 'its two buttons are at least 44 px', 'never opens a link']) if (!specNotice.includes(w)) failures.push(`docs/design.md does not say: ${w}`);
  const chips = await page.$$eval('#phones-lock > div:first-child .lk-chip', (ns) =>
    ns.map((n) => ({ state: n.dataset.state, label: n.textContent.trim(), glyph: n.querySelector('svg[data-glyph]')?.dataset.glyph, shape: n.querySelector('svg')?.innerHTML, border: getComputedStyle(n).borderTopStyle })),
  );
  if (chips.length !== 3) failures.push(`the first phone of #phones-lock draws ${chips.length} chip states, not 3`);
  else {
    const labels = chips.map((c) => c.label);
    if (labels.join('|') !== 'LOCKED|OPEN|NO LOCK') failures.push(`the chip labels are ${labels.join('|')}, not LOCKED|OPEN|NO LOCK`);
    if (new Set(chips.map((c) => c.glyph)).size !== 3 || new Set(chips.map((c) => c.shape)).size !== 3) failures.push('the three chip states do not each have a glyph of their own');
    if (chips[2].border !== 'dashed') failures.push('the chip Not protected has no dashed border');
    if (chips[0].border === 'dashed' || chips[1].border === 'dashed') failures.push('a chip other than Not protected has a dashed border');
  }
  // Every touch target of these rows is 22 px at the half scale of the mock; the unlock sheet's Unlock button, the chip, the switch, both
  // hand-over rows and the sheet's Connections row are among them.
  for (const [row, wanted] of [['phones-lock', ['.lk-chip', '.lk-sw', '.lk-btn']], ['phones-handover', ['.ho-row', '.ho-ent', '.sh-row']], ['phones-server', ['.sh-row']]]) {
    const small = await page.$$eval(`#${row} [data-target]`, (ns) => ns.map((n) => n.getBoundingClientRect()).filter((r) => r.width < 21.5 || r.height < 21.5).map((r) => `${Math.round(r.width)} by ${Math.round(r.height)}`));
    if (small.length > 0) failures.push(`#${row} draws ${small.length} touch targets under 22 px (${small.join(', ')})`);
    for (const sel of wanted) if ((await page.$$eval(`#${row} ${sel}[data-target]`, (n) => n.length)) === 0) failures.push(`#${row} draws no ${sel} target`);
  }
  // The switch of the preferences row in both states: told apart by its word, the side of the knob, a filled or a hollow knob, the outline and the wash (never by colour alone).
  const switches = await page.$$eval('#phones-lock .lk-sw[role="switch"]', (ns) =>
    ns.map((n) => {
      const st = getComputedStyle(n), knob = getComputedStyle(n.querySelector('i'));
      const kr = n.querySelector('i').getBoundingClientRect(), nr = n.getBoundingClientRect();
      return { word: n.textContent.trim(), checked: n.getAttribute('aria-checked'), knobRight: kr.left + kr.width / 2 > nr.left + nr.width / 2, filled: knob.backgroundColor !== 'rgba(0, 0, 0, 0)', washed: st.backgroundColor !== 'rgba(0, 0, 0, 0)', outline: st.borderTopColor };
    }),
  );
  const swOn = switches.filter((w) => w.checked === 'true'), swOff = switches.filter((w) => w.checked === 'false');
  if (swOn.length < 1 || swOn.some((w) => w.word !== 'ON' || !w.knobRight || !w.filled || !w.washed)) failures.push('#phones-lock: the switch in the state ON is not the word ON, the knob at the right, filled, with a wash');
  if (swOff.length !== 1) failures.push(`#phones-lock draws ${swOff.length} switches in the state OFF, not 1`);
  else if (swOff[0].word !== 'OFF' || swOff[0].knobRight || swOff[0].filled || swOff[0].washed || swOff.every((w) => swOn.some((o) => o.outline === w.outline))) failures.push('#phones-lock: the switch in the state OFF is not the word OFF, the knob at the left, hollow, with no wash and an outline of its own');
  // The sync popover while locked: Turn off is disabled with a dashed border, its reason is the paused line (named as its description), Close and Sync now are not disabled.
  const syncLocked = await page.$$eval('#phones-lock .ph1', (phs) => {
    const ph = phs.find((p) => /Sync while locked/.test(p.parentElement.lastElementChild?.textContent ?? ''));
    if (!ph) return null;
    const btns = [...ph.querySelectorAll('.lk-btn')].map((b) => ({ text: (b.querySelector('.ar-l:not(.ar-h)') ?? b).textContent.trim(), disabled: b.getAttribute('aria-disabled') === 'true', border: getComputedStyle(b).borderTopStyle, desc: b.getAttribute('aria-describedby'), solid: getComputedStyle(b).backgroundColor !== 'rgba(0, 0, 0, 0)' }));
    const why = ph.querySelector('#lk-why');
    return { btns, why: why ? why.textContent.replace(/\s+/g, ' ').trim() : null, whyId: why ? why.id : null, chip: ph.querySelector('.chip')?.textContent.trim() };
  });
  if (!syncLocked) failures.push('#phones-lock draws no phone for the sync popover while locked');
  else {
    const off = syncLocked.btns.find((b) => b.text === 'Turn off');
    if (syncLocked.btns.map((b) => b.text).join('|') !== 'Close|Turn off|Sync now') failures.push(`the locked sync popover has the buttons ${syncLocked.btns.map((b) => b.text).join('|')}, not Close|Turn off|Sync now`);
    if (!off || !off.disabled || off.border !== 'dashed') failures.push('the locked sync popover: Turn off is not disabled with a dashed border');
    if (off && off.desc !== syncLocked.whyId) failures.push('the locked sync popover: the paused line is not the description of Turn off');
    if (syncLocked.btns.filter((b) => b.text !== 'Turn off').some((b) => b.disabled || b.border === 'dashed')) failures.push('the locked sync popover: Close or Sync now looks disabled');
    if (!/Paused: secrets are locked$/.test(syncLocked.why ?? '') || syncLocked.chip !== 'paused') failures.push('the locked sync popover does not say paused and Paused: secrets are locked');
  }
  if ((await page.$$eval('#phones-handover .ho-row[data-target]', (n) => n.length)) !== 2) failures.push('#phones-handover does not draw exactly two sheet rows');
  if ((await page.$$eval('#phones-handover .ho-ent[data-target]', (n) => n.length)) !== 2) failures.push('#phones-handover does not draw exactly two palette entries');
  // The sheet's groups (docs/design.md 6.6): Connections with its one row Connections…, before Files, in each phone that draws the sheet's added groups.
  for (const row of ['phones-handover', 'phones-server']) {
    const groups = await page.$eval(`#${row}`, (n) => {
      const ph = [...n.querySelectorAll('.ph1')].find((p) => p.querySelector('.sh-row'));
      if (!ph) return null;
      return { caps: [...ph.querySelectorAll('.cap')].map((c) => c.textContent.trim()), rows: [...ph.querySelectorAll('.sh-row')].map((r) => r.textContent.trim()) };
    });
    if (!groups) failures.push(`#${row} draws no sheet with the group Connections`);
    else {
      const at = groups.caps.indexOf('Connections');
      if (at < 0 || groups.caps.indexOf('Files') !== at + 1) failures.push(`#${row}: the sheet's groups are ${groups.caps.join('|')}, not Connections before Files`);
      if (groups.rows.join('|') !== 'Connections…') failures.push(`#${row}: the group Connections has the rows ${groups.rows.join('|')}, not Connections…`);
    }
  }
  // The words of the spec, each in the spec and in the page, so the two stay in step. No password field anywhere (the app only starts the system prompt).
  const spec = fs.readFileSync(path.join(__dirname, '..', 'design.md'), 'utf8');
  const lockText = (await page.$eval('#phones-lock', (n) => n.textContent)).replace(/\s+/g, ' ');
  const handoverText = (await page.$eval('#phones-handover', (n) => n.textContent)).replace(/\s+/g, ' ');
  const words = {
    lock: [
      'Secrets are locked', 'Unlock with your fingerprint, face or screen lock to use saved passwords, keys and the AI key.', 'Not now', 'Not unlocked',
      'Locked: unlock to connect',
      'Paused: secrets are locked',
      'This device has no screen lock. holzWave still keeps your secrets encrypted with a key of this device, but anyone who can open the phone can use them. Set a screen lock in the system settings to protect them.', 'Use protected mode', 'Dismiss',
      'Protect secrets with the screen lock', 'Asked once when you open holzWave and again after 5 minutes in the background. Live connections keep running while locked.', 'Anyone who can open this phone can then use your saved passwords and keys.', 'This applies to this device only', 'Turn off', 'Keep on',
      'Saved secrets can no longer be read', 'The key that protected them is gone from this device. Your passwords, keys and the AI key have to be entered again.', 'Start fresh', 'Nothing else is lost: layouts, history and settings stay.',
    ],
    handover: [
      'Copy a file into the shell folder', 'Copy a file out of the shell folder', 'Copied report.pdf (1.2 MB) to ~/handover/report.pdf', 'Copied report.pdf (1.2 MB) to ~/handover/report-2.pdf', 'Copied report.pdf (1.2 MB) out',
      'report.pdf is 612 MB; the limit is 256 MB', 'Could not copy the file', 'File to copy out, from the shell folder',
      'holzWave is running', '3 shells, 1 connection', 'Stop all',
      'Connections…',
    ],
  };
  const specText = spec.replace(/\s+/g, ' ');
  for (const [name, list, text] of [['lock', words.lock, lockText], ['handover', words.handover, handoverText]]) {
    for (const w of list) {
      if (!specText.includes(w)) failures.push(`docs/design.md does not hold the words: ${w}`);
      if (!text.includes(w)) failures.push(`#phones-${name} does not show: ${w}`);
    }
  }
  for (const w of ["the popover's `Turn off` is disabled", 'dim with a dashed border', '`ON` has the knob at the right', '`OFF` has the knob at the left']) if (!specText.includes(w)) failures.push(`docs/design.md does not say: ${w}`);
  if ((await page.$$eval('#phones-lock input, #phones-lock [type="password"]', (n) => n.length)) !== 0) failures.push('#phones-lock draws an input or a password field');
  // Nothing is drawn for what is not built: no file browser, no folder mirror, no all-files permission, no account screen.
  for (const [name, text] of [['lock', lockText], ['handover', handoverText]]) {
    for (const bad of ['All files', 'Mirror', 'Browse', 'Sign in', 'Enter password', 'PIN']) if (text.includes(bad)) failures.push(`#phones-${name} names a feature that is not built: ${bad}`);
  }
  failures.push(...problems.filter((p) => !failures.includes(p)));
  await browser.close();
  console.log(`${views.length} views, ${phones} + ${chatPhones} + ${providerPhones} + ${consentPhones} + ${approvalPhones} + ${writePhones} + ${commandPhones} + ${sidePhones} + ${actionPhones} + ${wshPhones} + ${attnPhones} + ${keyPhones} + ${selectPhones} + ${lockPhones} + ${handoverPhones} + ${serverPhones} + ${stripPhones} + ${webviewPhones} + ${noticePhones} + ${linkPhones} phones, ${refused.length} requests refused (the web font host)`);
  if (failures.length > 0) {
    for (const f of failures) console.error(`FAIL ${f}`);
    process.exit(1);
  }
  console.log('ok');
}

const sha256 = (text) => crypto.createHash('sha256').update(text).digest('hex');

/**
 * The SHA-256 of the rendered markup of every view (the stage and the note under the picker) and of every row of phones (the
 * markup inside the row), by id. `which` is one id or `all`; no image is made.
 */
async function dump(which, file) {
  const { browser, page, problems } = await open(file);
  try {
    const views = await page.$$eval('#views button', (bs) => bs.map((b) => b.dataset.v));
    const rows = await page.$$eval('.phones', (ns) => ns.map((n) => n.id));
    const hashes = {};
    for (const view of views) {
      if (which !== 'all' && which !== view) continue;
      await show(page, view);
      const stage = await page.$eval('#stage', (n) => n.innerHTML);
      const note = await page.$eval('#note', (n) => n.textContent);
      hashes[view] = sha256(`${stage}\n${note}`);
    }
    for (const row of rows) {
      if (which !== 'all' && which !== row) continue;
      hashes[row] = sha256(await page.$eval(`#${row}`, (n) => n.innerHTML));
    }
    if (which !== 'all' && hashes[which] === undefined) throw new Error(`no view or phones row ${which}`);
    console.log(which === 'all' ? JSON.stringify(hashes, null, 2) : hashes[which]);
  } finally {
    await browser.close();
  }
  if (problems.length > 0) {
    for (const p of problems) console.error(`FAIL ${p}`);
    process.exit(1);
  }
}

async function main() {
  const args = parse(process.argv.slice(2));
  if (args.check) return check(args.html);
  if (args.dump !== undefined) return dump(args.dump, args.html);
  const { browser, page, problems } = await open(args.html);
  try {
    if (args.view) {
      await show(page, args.view, args.os);
      await page.locator('#stage').screenshot({ path: args.out });
    } else {
      const target = page.locator(`#${args.phones}`);
      if ((await target.count()) !== 1) throw new Error(`no element #${args.phones}`);
      await target.screenshot({ path: args.out });
    }
  } finally {
    await browser.close();
  }
  if (problems.length > 0) {
    for (const p of problems) console.error(`FAIL ${p}`);
    process.exit(1);
  }
  console.log(`wrote ${args.out}`);
}

main().catch((e) => {
  console.error(e.message);
  process.exit(1);
});
