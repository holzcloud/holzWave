// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// holzWave frontend bootstrap: tabs, workspaces and tiled panes drawn on one canvas.
// No framework and no @tauri-apps/api: the Tauri global is enough for the commands and the events.
// Everything lives in a module of its own: scene (canvas, draw loop, view), chrome (bar) and status (status
// line), overlay (dividers, pane headers, selection and match boxes), keyboard and actions, pointer, selection (the
// clipboard text), search-ui (the search bar), palette (the command palette), frames (the pane mirrors), bridge,
// state, geometry. This file only starts them.
// Every window runs this same page; it listens with its own label (bridge) and says `window_ready` when it has drawn.
import { initActivity } from "./activity.js";
import { backend, call, listen, onConnection } from "./bridge.js";
import { initAiSettings } from "./aisettings.js";
import { initAsk } from "./askcard.js";
import { attention } from "./attentionstate.js";
import { initBlocks, openBlock, refreshBlocks } from "./blocks.js";
import { initChat } from "./chat.js";
import { initChrome } from "./chrome.js";
import { initConnections, pollConnections } from "./connections.js";
import { initSync, refreshSync } from "./sync.js";
import { initHistory } from "./historyview.js";
import { initHostKey } from "./hostkey.js";
import { initLoginPrompt } from "./loginprompt.js";
import { initLocalNetwork } from "./localnet.js";
import { initInline } from "./inline.js";
import { initIntegrationConfirm } from "./integrateconfirm.js";
import { initIntegrationActions } from "./integrate.js";
import { initIntegrationContext } from "./integratecontext.js";
import { decorateReply } from "./inlinecode.js";
import { sidebarChat } from "./aisidebar.js";
import { initSidebar, refreshHosts } from "./sidebar.js";
import { openConnections } from "./connections-ui.js";
import { initCopyMode } from "./copymode.js";
import { initHints } from "./hints.js";
import { initImages } from "./images.js";
import { initKeyboard } from "./keyboard.js";
import { initLinks } from "./links.js";
import { initOverlay, renderOverlay } from "./overlay.js";
import { initPhone } from "./phone.js";
import { initPalette } from "./palette.js";
import { initDragDrop, initDragDropEvents } from "./dragdrop.js";
import { initPointer } from "./pointer.js";
import { applyView, fit, focusCanvas, forgetWorker, initEvents, initScene, schedule } from "./scene.js";
import { initSearch } from "./search-ui.js";
import { change, watch as watchSettings } from "./settings.js";
import { initSelection } from "./selection.js";
import { renderStatus, showNotice } from "./status.js";
import { initPeople } from "./people.js";
import { initWebSession } from "./websession.js";
import { checkWhatsNew, initWhatsNew } from "./whatsnew.js";
import type { View } from "./types.js";

// A layout command of a window that is just going (its last pane was closed or moved away, and the shell destroys it)
// is refused with `no such window`. Nothing is left to show it to: it is not an error of the page.
window.addEventListener("unhandledrejection", (e) => {
  if (String(e.reason).includes("no such window")) e.preventDefault();
});

async function main() {
  await initActivity(); // whether the window is in front, before anything draws or starts a timer
  await initChrome(); // its styles and app_info first: the first measurement needs the bar and the status line
  await initPhone(); // the layout class of an Android window, with its stylesheet, before the first measurement
  await initScene();
  // The motion preference is resolved by now (initScene starts the settings): animated pictures play or pause by it.
  await initImages();
  initOverlay(applyView);
  initKeyboard(applyView);
  initPointer(applyView);
  initDragDrop(applyView);
  initSelection();
  await initSearch();
  await initLinks();
  await initHints();
  await initPalette();
  // File browsers and previews: panes that show files instead of a terminal.
  await initBlocks(document.getElementById("overlay") as HTMLElement, applyView, () => {
    renderStatus();
    renderOverlay();
    // The list of chat blocks can change after the layout was drawn: who waits may sit in another pane now.
    attention.changed();
  });
  // Saved connections: a palette entry for each, the manager dialog, and the state of the panes that run one.
  await initConnections(applyView, () => {
    renderStatus();
    renderOverlay();
    refreshHosts();
    schedule(); // a pane that gained or lost a connection changes which links get their dots
  }, () => void openConnections());
  // The What's new window: the palette entry and the row of the phone sheet (docs/design.md 6.39).
  initWhatsNew();
  // Encrypted sync: the state on the title bar and its popover.
  await initSync(() => {});
  // The AI chat: its title-bar button lands between the sync button and the sidebar button.
  await initChat(openBlock, { watchSettings, sidebar: sidebarChat, decorate: decorateReply });
  // The cards of the requests that programs in a pane make with `wsh ai`: a person answers them, a program never can.
  await initAsk();
  // The palette actions of the chat: they hand a message and a card to the chat module, so it must exist first.
  await initInline();
  // The providers dialog changes the two privacy settings through the same queue as the Settings dialog.
  initAiSettings({ change, watch: watchSettings });
  initHistory();
  initLoginPrompt();
  initHostKey();
  await initSidebar();
  // The Context section, the status segments and the pane chips read one answer of the core (docs/design.md 6.11).
  initIntegrationContext({
    changed: () => {
      renderStatus();
      renderOverlay();
    },
    applyView,
  });
  // The card that asks before an integration action changes something shows a returned layout the way the rest of the page does.
  initIntegrationConfirm({ applyView });
  // The palette is the way to the blocks of the tools: one entry for each view the core lists (docs/design.md 6.25).
  initIntegrationActions({ open: (source, path) => openBlock("integration", source, path, "tab"), applyView, say: showNotice });
  initCopyMode(renderStatus);
  await initEvents();
  // A layout event also follows a change of a block alone (a preview that was given another file), which the layout does not show.
  await listen<View>("layout", (view) => {
    applyView(view);
    void refreshBlocks();
  });
  await initDragDropEvents();
  // The code that exists only in a browser (full screen and the key lock, and what later joins them) is one module, loaded on the
  // web backend only, after the listeners above and before the first layout. The desktop page never requests it.
  if (backend === "web") (await import("./web.js")).initWeb();
  fit();
  applyView(await call("get_layout"));
  // A connection to a server that came back may have missed a layout change, and it may reach a new worker (after a restart
  // of the server or of the worker), which starts a pane only on `start_pane` and numbers its views from 1. So the page
  // forgets what it knew of the old worker and asks for the layout again: the view that answers starts every pane and asks
  // for a full frame of each, as a reload does. On the same worker `start_pane` of a running pane starts nothing and gives
  // the pane the size the page measured, so one full frame (and at most one size change) per pane is the whole cost. An error
  // is ignored, the next event or the next reconnect repairs it. On the desktop this never fires.
  onConnection((info) => {
    if (info.state !== "open" || !info.resumed) return;
    forgetWorker();
    void call("get_layout").then(applyView, () => {});
    // A change that was announced while the socket was down reached nobody: ask again.
    void pollConnections();
    void refreshSync();
  });
  focusCanvas();
  // The browser build asks its server once what the session is and shows the marks of it in the status line; a no-op on the desktop.
  // The palette entry of the people dialog follows, once the lookup has told whether the person is an administrator.
  void initWebSession(renderStatus).then(initPeople);
  // Every window says so once it has drawn its first layout and listens: the shell shows a window it built hidden (a
  // torn off or restored one) now, and tells it the last title and directory of its panes. A no-op for a shown one.
  await call("window_ready").catch(() => {});
  // The first window of a Mac asks once, after its first layout is on screen, whether holzWave may use the local network (docs/design.md 6.24).
  // The first start after an update shows the What's new window once the local network question, when due, is answered (6.39).
  void initLocalNetwork().catch(() => {}).then(checkWhatsNew);
}
void main();
