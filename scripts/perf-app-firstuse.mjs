// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Scenario "firstuse": the first opening of the settings dialog and of a PDF preview, one fresh launch each, so that the
// code loaded on first use is really loaded for the first time. Node built-ins only.

import { writeFileSync } from "node:fs";
import { join } from "node:path";

export const needsPaint = true;
export const needsHarness = true;
export const names = ["app.first_use_settings_ms", "app.first_use_pdf_ms"];

const EVENT_TIMEOUT_MS = 60_000;

/** A one-page PDF with one line of text. */
export function makePdf() {
  const stream = "BT /F1 24 Tf 40 100 Td (holzWave) Tj ET";
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    `<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`,
  ];
  let out = "%PDF-1.4\n";
  const offsets = objects.map((body, i) => {
    const at = out.length;
    out += `${i + 1} 0 obj\n${body}\nendobj\n`;
    return at;
  });
  const xref = out.length;
  out += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  out += offsets.map((at) => `${String(at).padStart(10, "0")} 00000 n \n`).join("");
  out += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(out, "latin1");
}

async function one(ctx, scenario, value) {
  const session = await ctx.session({ scenario });
  try {
    writeFileSync(join(session.workDir, "sample.pdf"), makePdf());
    await session.expect("ready", EVENT_TIMEOUT_MS);
    const ms = await session.value(value, EVENT_TIMEOUT_MS);
    if (!(Number.isFinite(ms) && ms > 0)) throw new Error("a first use without a time");
    await session.expect("done", EVENT_TIMEOUT_MS);
    return ms;
  } finally {
    await session.stop();
  }
}

export async function run(ctx) {
  const settings = [];
  const pdf = [];
  for (let i = 0; i < ctx.launches; i += 1) {
    settings.push(await one(ctx, "settings", "settings_ms"));
    pdf.push(await one(ctx, "pdf", "pdf_ms"));
  }
  return {
    metrics: [
      { name: names[0], unit: "ms", values: settings },
      { name: names[1], unit: "ms", values: pdf },
    ],
    notMeasured: [],
  };
}
