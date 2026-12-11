// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Renders assets/brand/banner.png from banner.svg with Chromium (Playwright).
// The background, logo and text are drawn flat; the screen group (#screen-tilt)
// is turned slightly towards the text, like the other holzcloud README banners.
//
//   node assets/brand/render-banner.cjs
//
// The text is Manrope (SIL Open Font License 1.1, app/src/fonts/Manrope-Variable-latin.woff2, the
// text face of the holzcloud family) and the screen is docs/design/6-desktop.png. Both are read from
// the repository and embedded as data URLs, so the render needs no installed font and no network.
const fs = require('fs');
const path = require('path');
// `playwright`, else the playwright-core of app/node_modules (the one the app's tests pin).
let chromium;
try {
  ({ chromium } = require('playwright'));
} catch {
  ({ chromium } = require(path.join(__dirname, '..', '..', 'app', 'node_modules', 'playwright-core')));
}

const dir = __dirname;
const root = path.join(dir, '..', '..');
const dataUrl = (file, type) => `data:${type};base64,${fs.readFileSync(path.join(root, file)).toString('base64')}`;
const screenHref = '../../docs/design/6-desktop.png';
const svgText = fs.readFileSync(path.join(dir, 'banner.svg'), 'utf8');
if (!svgText.includes(`href="${screenHref}"`)) throw new Error('banner.svg does not point at ' + screenHref);
const svg = svgText.replace(`href="${screenHref}"`, `href="${dataUrl('docs/design/6-desktop.png', 'image/png')}"`);
const fontCSS = `@font-face { font-family: 'Manrope'; font-weight: 200 800; src: url(${dataUrl('app/src/fonts/Manrope-Variable-latin.woff2', 'font/woff2')}) format('woff2'); }`;

const html = `<!doctype html><html><head><style>${fontCSS}
html, body { margin: 0; width: 3200px; height: 800px; overflow: hidden; background: #14091A; }
.layer { position: absolute; inset: 0; width: 3200px; height: 800px; }
.flat #screen-tilt { display: none; }
.screen svg > *:not(defs):not(#screen-tilt) { display: none; }
.screen { transform-origin: 2486px 405px; transform: perspective(2200px) rotateY(-12deg); }
</style></head><body>
<div class="layer flat">${svg}</div>
<div class="layer screen">${svg}</div>
</body></html>`;

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 3200, height: 800 } });
  await page.setContent(html, { waitUntil: 'networkidle' });
  await page.evaluate(() => document.fonts.ready);
  await page.screenshot({ path: path.join(dir, 'banner.png') });
  await browser.close();
})();
