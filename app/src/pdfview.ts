// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The PDF viewer of a preview pane: PDF.js, vendored and loaded only when a PDF is opened (dist/vendor/pdfjs). One page
// at a time is drawn to a canvas; the toolbar has previous, next, zoom and fit. The document is read through the core in
// ranges (`file_range`, the same grant as every other preview), so a large PDF is never loaded whole, and PDF.js is
// told not to run scripts, XFA forms or WebAssembly (the policy has no `wasm-unsafe-eval`). Names and numbers are put on
// the screen with `textContent`.
import { call } from "./bridge.js";
import { el, setText } from "./dom.js";

/** The parts of PDF.js this module uses; the library is loaded at run time, so its types are not imported. */
interface PdfPage {
  getViewport(o: { scale: number }): { width: number; height: number };
  render(o: { canvas: HTMLCanvasElement; viewport: unknown; transform?: number[] }): { promise: Promise<void>; cancel(): void };
  cleanup(): void;
}
interface PdfDocument {
  numPages: number;
  getPage(n: number): Promise<PdfPage>;
}
interface PdfJs {
  GlobalWorkerOptions: { workerSrc: string };
  PDFDataRangeTransport: new (length: number, initial: Uint8Array | null) => {
    requestDataRange: (begin: number, end: number) => void;
    onDataRange(begin: number, chunk: Uint8Array | null): void;
  };
  getDocument(o: Record<string, unknown>): { promise: Promise<PdfDocument>; destroy(): Promise<void> };
}

let library: Promise<PdfJs> | null = null;

/** Load PDF.js once. The path is a string at run time on purpose: the module is a file of the bundle, not of the build. */
function pdfjs(): Promise<PdfJs> {
  library ??= (async () => {
    const base = new URL("./vendor/pdfjs/", location.href).href;
    const lib = (await import(`${base}pdf.min.mjs`)) as PdfJs;
    lib.GlobalWorkerOptions.workerSrc = `${base}pdf.worker.min.mjs`;
    return lib;
  })();
  library.catch(() => {
    library = null; // a failed load is tried again on the next PDF
  });
  return library;
}

/** The first piece a document is started with; PDF.js asks for the rest as it needs it. */
const FIRST = 256 * 1024;
/** What the area of the viewer says when the document cannot be shown. */
const FAILED = "The PDF could not be shown.";
const ZOOM_MIN = 0.25;
const ZOOM_MAX = 5;

/** What the viewer gives back to the preview pane. */
export interface PdfView {
  /** A key while the pane has the focus; true when it was used. */
  key(e: KeyboardEvent): boolean;
  dispose(): void;
}

/** The longest document the viewer takes: PDF.js keeps the whole length in one buffer. */
export const MAX_PDF_BYTES = 256 * 2 ** 20;

/** The most pixels of a page's bitmap, and the longest side of it: a page can say it is any size. */
export const MAX_CANVAS_PIXELS = 2 ** 25;
export const MAX_CANVAS_SIDE = 16384;

/** The device pixels per CSS pixel a page of `width` × `height` CSS pixels is drawn with: `wanted`, or less to stay in the bounds. */
export function canvasRatio(width: number, height: number, wanted: number): number {
  return Math.min(wanted, Math.sqrt(MAX_CANVAS_PIXELS / (width * height)), MAX_CANVAS_SIDE / Math.max(width, height));
}

/** The scale that makes a page as wide as the room, but never beyond the zoom limits. */
export function fitScale(pageWidth: number, room: number): number {
  if (!(pageWidth > 0) || !(room > 0)) return 1;
  return Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, room / pageWidth));
}

/** Show the PDF behind `token` (size `size`) in `host`. `status` is where the page counter is written. */
export async function showPdf(host: HTMLElement, token: string, size: number, status: (text: string) => void): Promise<PdfView> {
  const lib = await pdfjs();

  const bar = el("div", "pdf-bar", host);
  const prev = el("button", "", bar);
  prev.type = "button";
  prev.textContent = "◀ Prev";
  const counter = el("span", "pdf-count", bar);
  const next = el("button", "", bar);
  next.type = "button";
  next.textContent = "Next ▶";
  const out = el("button", "", bar);
  out.type = "button";
  out.textContent = "−";
  out.title = "Zoom out (-)";
  const zoomText = el("span", "pdf-zoom", bar);
  const into = el("button", "", bar);
  into.type = "button";
  into.textContent = "+";
  into.title = "Zoom in (+)";
  const fit = el("button", "", bar);
  fit.type = "button";
  fit.textContent = "Fit";
  fit.title = "Fit the width (0)";
  const area = el("div", "pdf-area", host);
  const canvas = el("canvas", "pdf-canvas", area);

  // The document is read in ranges through the core.
  const read = async (begin: number, end: number): Promise<Uint8Array> => {
    const raw = await call<unknown>("file_range", { token, offset: begin, len: end - begin });
    if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
    if (ArrayBuffer.isView(raw)) return new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength);
    if (Array.isArray(raw)) return Uint8Array.from(raw as number[]);
    throw new Error("the PDF could not be read");
  };
  const first = await read(0, Math.min(size, FIRST));
  const transport = new lib.PDFDataRangeTransport(size, first);
  let gone = false;
  transport.requestDataRange = (begin, end) => {
    read(begin, Math.min(end, size))
      .then((chunk) => {
        if (!gone) transport.onDataRange(begin, chunk);
      })
      .catch(() => {
        // Closing the viewer ends the grant, so a range still on its way is refused then and nobody waits for it. While the viewer
        // is open a refused range means the document cannot be read on: ending the loading task makes a document that is still
        // opening fail with its own error (the caller says it), and one that is open says so in its area.
        if (gone) return;
        void task.destroy().catch(() => {});
        fail();
      });
  };
  const task = lib.getDocument({
    range: transport,
    length: size,
    // No scripts, no XFA forms, no WebAssembly (the policy forbids it; the decoders fall back), fonts and CMaps from the bundle.
    enableXfa: false,
    useWasm: false,
    cMapUrl: new URL("./vendor/pdfjs/cmaps/", location.href).href,
    cMapPacked: true,
    standardFontDataUrl: new URL("./vendor/pdfjs/standard_fonts/", location.href).href,
  });
  // A document that cannot be opened takes its loading task, and the worker of it, with it.
  const doc = await task.promise.catch((e: unknown) => {
    void task.destroy().catch(() => {});
    throw e;
  });

  let page = 1;
  let zoom = 0; // 0 is "fit the width"
  let fitted = -1; // the width of the area the page was last fitted to
  let rendering: { cancel(): void } | null = null;
  let failed = false;

  /** The document cannot be shown (a range that was refused, a page that is damaged): the area says so, once, and nothing is drawn. */
  const fail = (): void => {
    if (gone || failed) return;
    failed = true;
    rendering?.cancel();
    rendering = null;
    for (const b of [prev, next, out, into, fit]) b.disabled = true;
    const note = el("p", "bk-message");
    note.textContent = FAILED;
    area.replaceChildren(note);
    status(FAILED);
  };

  /** Draw the page, and report a failure of it here: a draw is started from keys and resizes, where nobody can catch it. */
  const draw = async (): Promise<void> => {
    try {
      await render();
    } catch {
      fail();
    }
  };

  const render = async (): Promise<void> => {
    if (failed) return;
    rendering?.cancel();
    rendering = null;
    const mine = ++drawn;
    let p: PdfPage;
    try {
      p = await doc.getPage(page);
    } catch (e) {
      // A page PDF.js has not fetched yet is a request to the worker. `dispose` destroys the loading task, and PDF.js
      // rejects what is still pending then (`Error("Transport destroyed")`, a plain Error with no class of its own). Nothing
      // waits for this draw any more, so that one case ends here; any other failure goes to `draw`, which says it.
      if (gone) return;
      throw e;
    }
    if (gone || mine !== drawn) return;
    const base = p.getViewport({ scale: 1 });
    fitted = area.clientWidth;
    const scale = zoom === 0 ? fitScale(base.width, fitted - 24) : zoom;
    const viewport = p.getViewport({ scale });
    const ratio = canvasRatio(viewport.width, viewport.height, Math.max(1, window.devicePixelRatio || 1));
    canvas.width = Math.floor(viewport.width * ratio);
    canvas.height = Math.floor(viewport.height * ratio);
    canvas.style.width = `${Math.floor(viewport.width)}px`;
    canvas.style.height = `${Math.floor(viewport.height)}px`;
    const task = p.render({ canvas, viewport, transform: ratio === 1 ? undefined : [ratio, 0, 0, ratio, 0, 0] });
    rendering = task;
    try {
      await task.promise;
    } catch {
      // cancelled by a newer draw
      return;
    }
    setText(zoomText, `${Math.round(scale * 100)} %`);
    p.cleanup();
  };
  let drawn = 0;

  const show = (): void => {
    setText(counter, `${page} / ${doc.numPages}`);
    status(`${page} / ${doc.numPages}`);
    prev.disabled = page <= 1;
    next.disabled = page >= doc.numPages;
    void draw();
  };
  const go = (n: number): void => {
    page = Math.max(1, Math.min(doc.numPages, n));
    area.scrollTo({ top: 0 });
    show();
  };
  const zoomBy = (factor: number): void => {
    const current = zoom === 0 ? Number.parseFloat(zoomText.textContent ?? "100") / 100 || 1 : zoom;
    zoom = Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, current * factor));
    void draw();
  };

  prev.addEventListener("click", () => go(page - 1));
  next.addEventListener("click", () => go(page + 1));
  out.addEventListener("click", () => zoomBy(1 / 1.25));
  into.addEventListener("click", () => zoomBy(1.25));
  fit.addEventListener("click", () => {
    zoom = 0;
    void draw();
  });
  // The observer reports once as soon as it starts, and a change of height alone changes nothing: a page is drawn
  // again only for a new width, because drawing clears the canvas and a second draw of the same size is a blink.
  const observer = new ResizeObserver(() => {
    if (zoom === 0 && area.clientWidth !== fitted) void draw();
  });
  observer.observe(area);

  show();

  return {
    key(e) {
      switch (e.key) {
        case "PageDown":
        case "ArrowRight":
          go(page + 1);
          return true;
        case "PageUp":
        case "ArrowLeft":
          go(page - 1);
          return true;
        case "Home":
          go(1);
          return true;
        case "End":
          go(doc.numPages);
          return true;
        case "+":
        case "=":
          zoomBy(1.25);
          return true;
        case "-":
          zoomBy(1 / 1.25);
          return true;
        case "0":
          zoom = 0;
          void draw();
          return true;
        case "ArrowDown":
          area.scrollBy({ top: 48 });
          return true;
        case "ArrowUp":
          area.scrollBy({ top: -48 });
          return true;
        case " ":
          area.scrollBy({ top: area.clientHeight * 0.9 });
          return true;
        default:
          return false;
      }
    },
    dispose() {
      gone = true;
      rendering?.cancel();
      observer.disconnect();
      // Destroying the loading task ends the worker's work on the document and frees it.
      void task.destroy().catch(() => {});
      bar.remove();
      area.remove();
    },
  };
}
