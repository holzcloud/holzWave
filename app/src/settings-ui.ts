// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The settings dialog: one modal with a labelled control per setting. It renders from `state.settings` only, which
// is the last view the core sent; a control that changes asks the core through `api.change` and shows whatever the
// core answered, so a clamped number appears clamped and a refused value goes back to the last good one. Every
// string (a theme name, a reason) goes in with `textContent`. The core's own text is never drawn: a refused value or a problem with the
// settings files is said by the fixed sentences of a reason code (docs/design.md 6.37), and a warning about the files, which may quote a
// path or a line of a person's own file, is not read at all. While it is open it consumes the keys
// (the key handler stack): nothing reaches the terminal behind it.
//
// A choice (theme, cursor blink, motion, contrast) is a group of radio buttons, not a `<select>`: WebKit builds
// the inner element of a select with an inline style attribute, which the page's strict `style-src` reports as a
// violation (measured: one `style-src-attr` per select). Radios have no such element, are one tab stop per group
// and move with the arrow keys.
import { backend } from "./bridge.js";
import { el, fitNodes, loadStyles, setText } from "./dom.js";
import { pushKeyHandler } from "./keystack.js";
import { mountFrameGroup } from "./framegroup.js";
import { mountHostShellGroup } from "./hostshell.js";
import { mountLocalNetworkGroup } from "./localnet.js";
import { clearReason, showReason } from "./reasons.js";
import type { ReasonCode } from "./reasons.js";
import { FONT_SIZE_RANGE, SCROLLBACK_RANGE, UI_SCALE_RANGE, themeLabel, typedInteger } from "./settings-model.js";
import type { SettingsValues } from "./settings-model.js";
import { state } from "./state.js";

/** What the dialog needs from `settings.ts` (injected: the dialog never imports the module that opens it). */
export interface SettingsApi {
  /** Ask the core to set `key` to `value()`; resolves to null on success and to the code of the reason on failure. */
  change(key: string, value: () => unknown): Promise<ReasonCode | null>;
  /** Ask the core to look at the files now; resolves like `change`. */
  reload(): Promise<ReasonCode | null>;
  /** Call `fn` whenever a new view was accepted; the returned function stops it. */
  watch(fn: () => void): () => void;
  /** The person asked for the key binding editor: called as the dialog closes, which then opens the editor. */
  editBindings(): void;
  /** The person asked for the AI providers dialog: called as the dialog closes, which then opens that dialog. */
  editAi(): void;
  /**
   * The person committed a UI scale in the preferences: the pinch value of this device (if there is one) goes, so the value they
   * chose applies here. Called before the request, also when the number equals the shared one.
   */
  forgetDeviceScale?(): void;
}

/** One control: the setting it shows, how to read what was entered and how to show the setting's value. */
interface Control {
  key: keyof SettingsValues;
  /** The element whose `change` event means the person changed it (a radio group's fieldset gets its radios' events). */
  node: HTMLElement;
  /** Move the keyboard to the control. */
  focus(): void;
  /** What the control holds as the typed value the core expects, or null when it is not a value. */
  read(): string | number | boolean | null;
  /** Show the setting's current value. */
  write(value: SettingsValues[keyof SettingsValues]): void;
  /** The person typed into the field since it was last committed or shown. */
  dirty: boolean;
  /** The value of the request in flight, so a second commit of the same value is not a second request. */
  pending: string | number | boolean | undefined;
}

let opened: Promise<void> | null = null;

/** Open the dialog. A second ask while it is open returns the same promise. Resolves when it is closed. */
export function openSettings(api: SettingsApi): Promise<void> {
  opened ??= show(api).finally(() => {
    opened = null;
  });
  return opened;
}

/** The text of the scrollback control: the number is an upper limit, not a promise (the engine's byte limit comes first). */
export const SCROLLBACK_HINT =
  "Upper limit per pane, for panes opened from now on. The engine also stops at a memory limit, so a pane can keep " +
  "fewer lines than this (about 1800 at 40 columns).";

/** The text of the two effect toggles: they follow reduced motion, whatever the toggles say. */
export const EFFECTS_HINT =
  "Optional effects of the drawing, off by default. Both stay off while reduced motion is in effect, from the system " +
  "or from the Motion setting below.";

/** The rows of the Settings rail, in order (docs/design.md 6.38); only the groups a platform draws get one. */
const SECTIONS = ["Appearance", "Terminal", "Accessibility", "Window frame", "Host shell", "Local network", "Security", "Notifications"];

const CURSOR_BLINK = [["system", "System"], ["on", "On"], ["off", "Off"]] as const;
const MOTION = [["system", "System"], ["reduce", "Reduce"], ["full", "Full"]] as const;
const CONTRAST = [["system", "System"], ["normal", "Normal"], ["high", "High"]] as const;

async function show(api: SettingsApi): Promise<void> {
  try {
    await loadStyles("./dialogs.css");
    await loadStyles("./settings.css");
    // The group `Local network` exists on macOS only (docs/design.md 6.24).
    if (state.os === "macos") await loadStyles("./localnet.css");
  } catch {
    // the dialog still works without its style sheets
  }

  return new Promise<void>((resolve) => {
    const backdrop = el("div", "dlg-backdrop", document.body);
    const box = el("div", "dlg settings", backdrop);
    box.setAttribute("role", "dialog");
    box.setAttribute("aria-modal", "true");
    box.setAttribute("aria-labelledby", "set-title");

    const title = el("h2", "set-title", box);
    title.id = "set-title";
    title.textContent = "Settings";
    const statusLine = el("p", "set-status", box);
    statusLine.setAttribute("role", "status");
    /** Say a plain line (empty clears it): the code and the mark of an earlier failure go with it. */
    const say = (text: string): void => {
      clearReason(statusLine);
      setText(statusLine, text);
    };
    /** Say what a request answered: nothing for success, the sentences of the code for a failure. */
    const sayResult = (reason: ReasonCode | null, ok = ""): void => {
      if (reason === null) say(ok);
      else showReason(statusLine, reason);
    };
    const warnings = el("ul", "set-warnings", box);
    const warningNodes: HTMLLIElement[] = [];
    // The rail and the panels side by side (docs/design.md 6.38): one tab per group, one group shown.
    const body = el("div", "set-body", box);
    // The rail holds the tablist (a row for each group that has a panel), a hairline and the two rows that open a dialog: those are buttons
    // outside the tablist, because they own no panel and are never chosen.
    const rail = el("div", "set-rail", body);
    const tabs = el("div", "set-tabs", rail);
    tabs.setAttribute("role", "tablist");
    tabs.setAttribute("aria-orientation", "vertical");
    tabs.setAttribute("aria-label", "Settings sections");
    el("div", "set-sep", rail).setAttribute("role", "separator");
    const links = el("div", "set-links", rail);
    /** A row of the rail that opens a dialog: a button with the look of a row, never chosen. The trailing `…` says that a dialog opens. */
    const linkRow = (text: string): HTMLButtonElement => {
      const b = el("button", "set-link", links);
      b.type = "button";
      el("span", "set-tab-name", b).textContent = text;
      return b;
    };
    const bindings = linkRow("Key bindings…");
    const providers = linkRow("AI providers…");
    const panels = el("div", "set-panels", body);

    /** One rail row and the panel it shows. */
    interface Section {
      tab: HTMLButtonElement;
      panel: HTMLDivElement;
      name: string;
    }
    const sections: Section[] = [];
    let chosen: Section | null = null;
    let sectionCount = 0;
    /** The place of a row in the rail: the order of docs/design.md 6.38, the same on every platform. A name that is not listed comes last. */
    const rankOf = (name: string): number => {
      const at = SECTIONS.indexOf(name);
      return at < 0 ? SECTIONS.length : at;
    };
    /** Choose a row: its panel shows and every other hides; the roving tab stop follows. `focus` moves the keyboard to the row. */
    const choose = (section: Section, focus = false): void => {
      chosen = section;
      for (const s of sections) {
        const on = s === section;
        s.tab.setAttribute("aria-selected", String(on));
        if (on) s.tab.setAttribute("aria-current", "true");
        else s.tab.removeAttribute("aria-current");
        s.tab.tabIndex = on ? 0 : -1;
        s.panel.hidden = !on;
      }
      if (focus) section.tab.focus();
    };
    /** Give a group its row and its panel, in its place in the order. The first row that exists is chosen. */
    const addSection = (name: string, set: HTMLFieldSetElement): Section => {
      sectionCount += 1;
      const tab = el("button", "set-tab");
      tab.type = "button";
      tab.id = `set-tab-${sectionCount}`;
      tab.setAttribute("role", "tab");
      tab.setAttribute("aria-controls", `set-panel-${sectionCount}`);
      el("span", "set-tab-name", tab).textContent = name;
      const panel = el("div", "set-panel");
      panel.id = `set-panel-${sectionCount}`;
      panel.setAttribute("role", "tabpanel");
      panel.setAttribute("aria-labelledby", tab.id);
      panel.append(set);
      const section: Section = { tab, panel, name };
      const next = sections.find((s) => rankOf(s.name) > rankOf(name));
      if (next) {
        tabs.insertBefore(tab, next.tab);
        panels.insertBefore(panel, next.panel);
        sections.splice(sections.indexOf(next), 0, section);
      } else {
        tabs.append(tab);
        panels.append(panel);
        sections.push(section);
      }
      tab.addEventListener("click", () => choose(section));
      if (chosen === null) choose(section);
      else {
        tab.setAttribute("aria-selected", "false");
        tab.tabIndex = -1;
        panel.hidden = true;
      }
      return section;
    };
    /** Take a row and its panel away. When it was the chosen one, `Appearance` is chosen, and the keyboard stays on the rail if it was there. */
    const removeSection = (section: Section): void => {
      const at = sections.indexOf(section);
      if (at < 0) return;
      // The keyboard goes to the chosen row when it was in the group or on its row, or when the group took its focus with it as it left.
      const hadFocus =
        section.panel.contains(document.activeElement) || document.activeElement === section.tab || !box.contains(document.activeElement);
      sections.splice(at, 1);
      section.tab.remove();
      section.panel.remove();
      if (chosen === section) {
        const home = sections.find((s) => s.name === "Appearance") ?? sections[0];
        if (home) choose(home, hadFocus);
      }
    };
    // A group that a platform mounts is appended to `panels` by its own module, now or after an answer from the host. It gets its row and its panel in its
    // place in the order when it draws and loses both when it leaves, so the dialog never waits for it.
    const adopted = new Map<HTMLFieldSetElement, Section>();
    const syncPlatformGroups = (): void => {
      for (const node of Array.from(panels.children)) {
        if (node instanceof HTMLFieldSetElement && node.classList.contains("set-group") && !adopted.has(node)) {
          adopted.set(node, addSection(node.querySelector(":scope > legend")?.textContent ?? "", node));
        }
      }
      for (const [set, section] of adopted) {
        if (set.isConnected) continue;
        adopted.delete(set);
        removeSection(section);
      }
    };
    const watchGroups = new MutationObserver(syncPlatformGroups);
    watchGroups.observe(panels, { childList: true, subtree: true });

    const controls: Control[] = [];
    const byNode = new Map<Element, Control>();

    const commit = async (c: Control): Promise<void> => {
      c.dirty = false;
      const typed = c.read();
      const current = state.settings?.settings[c.key];
      if (typed === null) {
        say("Enter a whole number.");
        render();
        return;
      }
      if (c.key === "ui_scale") api.forgetDeviceScale?.();
      if (typed === current || typed === c.pending) {
        render();
        return;
      }
      c.pending = typed;
      say("");
      const reason = await api.change(c.key, () => typed);
      c.pending = undefined;
      sayResult(reason);
      render();
    };

    const add = (c: Omit<Control, "dirty" | "pending">): Control => {
      const control: Control = { ...c, dirty: false, pending: undefined };
      controls.push(control);
      byNode.set(control.node, control);
      const isNumber = control.node instanceof HTMLInputElement && control.node.type === "number";
      if (isNumber) {
        // Typing is not a request: the value is committed with Enter or when the field is left.
        control.node.addEventListener("input", () => {
          control.dirty = true;
        });
      }
      control.node.addEventListener("change", () => void commit(control));
      return control;
    };

    const group = (legend: string): HTMLFieldSetElement => {
      const set = el("fieldset", "set-group");
      el("legend", "", set).textContent = legend;
      addSection(legend, set);
      return set;
    };
    const rowOf = (parent: Element, id: string, text: string): HTMLDivElement => {
      const row = el("div", "set-row", parent);
      const label = el("label", "", row);
      label.htmlFor = id;
      label.textContent = text;
      return row;
    };

    /** A group of radio buttons for one setting; `options` can be replaced (the theme list is the core's). */
    const choice = (
      parent: Element, id: string, text: string, key: "theme" | "cursor_blink" | "motion" | "contrast",
    ): { setOptions(options: readonly (readonly [string, string])[]): void } => {
      const set = el("fieldset", "set-choice", parent);
      el("legend", "", set).textContent = text;
      const list = el("div", "set-options", set);
      let radios: HTMLInputElement[] = [];
      const setOptions = (options: readonly (readonly [string, string])[]): void => {
        list.replaceChildren();
        radios = options.map(([value, label], i) => {
          const item = el("label", "set-option", list);
          const radio = el("input", "", item);
          radio.type = "radio";
          radio.name = id;
          radio.id = `${id}-${i}`;
          radio.value = value;
          el("span", "", item).textContent = label;
          return radio;
        });
      };
      add({
        key,
        node: set,
        focus: () => (radios.find((r) => r.checked) ?? radios[0])?.focus(),
        read: () => radios.find((r) => r.checked)?.value ?? null,
        write: (v) => {
          for (const r of radios) r.checked = r.value === String(v);
        },
      });
      return { setOptions };
    };

    const toggle = (
      parent: Element, id: string, text: string,
      key: "option_as_alt" | "confirm_multiline_paste" | "copy_on_select" | "smooth_scroll" | "cursor_trail", describedBy?: string,
    ): void => {
      const row = rowOf(parent, id, text);
      const node = el("input", "", row);
      node.type = "checkbox";
      node.id = id;
      if (describedBy) node.setAttribute("aria-describedby", describedBy);
      add({
        key,
        node,
        focus: () => node.focus(),
        read: () => node.checked,
        write: (v) => void (node.checked = v === true),
      });
    };

    const whole = (
      parent: Element, id: string, text: string, key: "font_size" | "ui_scale" | "scrollback_lines",
      range: readonly [number, number], unit: string, hint?: { id: string; text: string; data: string },
    ): void => {
      const row = rowOf(parent, id, text);
      const node = el("input", "", row);
      node.type = "number";
      node.id = id;
      node.min = String(range[0]);
      node.max = String(range[1]);
      node.step = "1";
      if (unit) el("span", "set-unit", row).textContent = unit;
      if (hint) {
        node.setAttribute("aria-describedby", hint.id);
        const p = el("p", "set-hint", parent);
        p.id = hint.id;
        p.setAttribute("data-hint", hint.data);
        p.textContent = hint.text;
      }
      add({
        key,
        node,
        focus: () => node.focus(),
        read: () => typedInteger(node.value),
        write: (v) => void (node.value = String(v)),
      });
    };

    // ---- the controls, grouped -------------------------------------------------------------------

    const look = group("Appearance");
    const theme = choice(look, "set-theme", "Theme", "theme");
    whole(look, "set-font-size", "Font size", "font_size", FONT_SIZE_RANGE, "px");
    whole(look, "set-ui-scale", "UI scale", "ui_scale", UI_SCALE_RANGE, "%");

    const terminal = group("Terminal");
    // Only macOS has an Option key; where Alt is always Alt the row would do nothing, so it is not built. The
    // setting stays in the file and in the core (a hand-written `true` is kept and ignored).
    if (state.os === "macos") toggle(terminal, "set-option-as-alt", "Option as Alt", "option_as_alt");
    choice(terminal, "set-cursor-blink", "Cursor blink", "cursor_blink").setOptions(CURSOR_BLINK);
    whole(terminal, "set-scrollback", "Scrollback lines", "scrollback_lines", SCROLLBACK_RANGE, "", {
      id: "set-scrollback-hint", text: SCROLLBACK_HINT, data: "scrollback",
    });
    toggle(terminal, "set-confirm-paste", "Confirm multi-line paste", "confirm_multiline_paste");
    toggle(terminal, "set-copy-on-select", "Copy on select", "copy_on_select");
    toggle(terminal, "set-smooth-scroll", "Smooth scrolling", "smooth_scroll", "set-effects-hint");
    toggle(terminal, "set-cursor-trail", "Cursor trail", "cursor_trail", "set-effects-hint");
    const effects = el("p", "set-hint", terminal);
    effects.id = "set-effects-hint";
    effects.setAttribute("data-hint", "effects");
    effects.textContent = EFFECTS_HINT;

    const access = group("Accessibility");
    choice(access, "set-motion", "Motion", "motion").setOptions(MOTION);
    choice(access, "set-contrast", "Contrast", "contrast").setOptions(CONTRAST);

    const actions = el("div", "dlg-actions", box);
    const reload = el("button", "", actions);
    reload.type = "button";
    reload.textContent = "Reload from file";
    const close = el("button", "dlg-ok", actions);
    close.type = "button";
    close.textContent = "Close settings";
    // The groups of a platform are mounted into the panels container; each one gets its row of the rail when it draws (docs/design.md 6.38).
    // `Local network` is macOS: it reads the permission itself and leaves when the system has none (6.24).
    const removeNetwork = state.os === "macos" ? mountLocalNetworkGroup(panels, null) : null;
    // `Host shell` is for a Flatpak: Linux in the desktop app only. It asks the shell and draws nothing when this is not a Flatpak (6.32).
    const removeHostShell = state.os === "linux" && backend === "tauri" ? mountHostShellGroup(panels, null) : null;
    // `Window frame` is for Windows and Linux in the desktop app (6.33). Whichever answer arrives first, the rail keeps the order of 6.38.
    const removeFrame = (state.os === "windows" || state.os === "linux") && backend === "tauri" ? mountFrameGroup(panels, state.os) : null;
    // `Security` is for Android: the one switch of the vault's protection (6.6). Its module is loaded on demand, so no other platform fetches it.
    let removeSecurity: (() => void) | null = null;
    if (state.os === "android") {
      void import("./vault.js")
        .then((m) => {
          if (!done) removeSecurity = m.mountSecurityGroup(panels, null);
        })
        .catch(() => {});
    }
    // The browser build has a group for notifications. Its module is loaded on demand, so the desktop never loads it.
    let removeNotify: (() => void) | null = null;
    if (state.os === "web") {
      void import("./webnotice.js")
        .then((m) => {
          if (!done) removeNotify = m.mountNotificationsGroup(panels, null);
        })
        .catch(() => {});
    }

    // ---- showing the state -----------------------------------------------------------------------

    let themeNames = "";

    /** Show `state.settings`. A field the person is typing into is left alone until it is committed. */
    function render(): void {
      const view = state.settings;
      if (!view) {
        say("The settings are not available.");
        return;
      }
      // The theme list is the core's; a name the core keeps but cannot find stays selectable as what it is.
      // The radio's value is the stored id; only its words come from `themeLabel` (docs/design.md 6.38).
      const known = view.themes.map((t) => t.name);
      const shown = view.themes.map((t) => [t.name, themeLabel(t.name, t.builtin)] as const);
      const options = known.includes(view.settings.theme)
        ? shown
        : [...shown, [view.settings.theme, `${view.settings.theme} (not found, aubergine is used)`] as const];
      const key = options.map(([id, label]) => `${id}\t${label}`).join("\n");
      if (key !== themeNames) {
        themeNames = key;
        theme.setOptions(options);
      }
      for (const c of controls) {
        if (c.dirty) continue;
        c.write(view.settings[c.key]);
      }
      // Every problem with the settings files is one fixed pair. The warnings are only counted to know whether there is one: their text
      // quotes a person's own files, so it is never read into the page (docs/design.md 6.37, no exception).
      fitNodes(warnings, warningNodes, view.warnings.length > 0 ? 1 : 0, () => el("li"));
      if (warningNodes[0] !== undefined && warningNodes[0].dataset["reason"] !== "files_unreadable") showReason(warningNodes[0], "files_unreadable");
    }
    render();

    // ---- closing and keys ------------------------------------------------------------------------

    let stop = (): void => {};
    let pop = (): void => {};
    let done = false;
    const finish = (): void => {
      if (done) return;
      done = true;
      removeNetwork?.();
      removeHostShell?.();
      removeFrame?.();
      removeNotify?.();
      removeSecurity?.();
      watchGroups.disconnect();
      unsize();
      stop();
      pop();
      backdrop.remove();
      resolve();
    };

    stop = api.watch(render);
    close.addEventListener("click", finish);
    bindings.addEventListener("click", () => {
      api.editBindings();
      finish();
    });
    providers.addEventListener("click", () => {
      api.editAi();
      finish();
    });
    reload.addEventListener("click", () => {
      reload.disabled = true;
      void api.reload().then((reason) => {
        reload.disabled = false;
        sayResult(reason, "Settings reloaded from the files.");
        render();
      });
    });
    backdrop.addEventListener("pointerdown", (e) => {
      if (e.target === backdrop) finish();
    });

    /** The controls Tab visits: the chosen row of the rail, every field and button of the shown panel and the footer, one radio per group (the chosen one). */
    const tabStops = (): HTMLElement[] => {
      const groups = new Set<string>();
      return Array.from(box.querySelectorAll<HTMLElement>("input, button")).filter((n) => {
        if ((n as HTMLInputElement).disabled) return false;
        // A group that is not the chosen row is not on the screen; the rail is one stop, on the chosen row.
        if (n.closest("[hidden]") !== null) return false;
        if (n.getAttribute("role") === "tab" && n.getAttribute("aria-selected") !== "true") return false;
        if (!(n instanceof HTMLInputElement) || n.type !== "radio") return true;
        if (groups.has(n.name)) return false;
        const chosen = Array.from(box.querySelectorAll<HTMLInputElement>(`input[type="radio"]`)).find(
          (r) => r.name === n.name && r.checked,
        );
        if (chosen && chosen !== n) return false;
        groups.add(n.name);
        return true;
      });
    };

    /** Tab and Shift+Tab stay inside the dialog: from its last control to its first and back. */
    const trap = (e: KeyboardEvent): void => {
      const items = tabStops();
      if (items.length === 0) return;
      const active = document.activeElement as HTMLElement | null;
      // A radio that is not the chosen one (reached with the arrows) counts as its group's stop.
      let at = active ? items.indexOf(active) : -1;
      if (at < 0 && active instanceof HTMLInputElement && active.type === "radio") {
        at = items.findIndex((n) => n instanceof HTMLInputElement && n.type === "radio" && n.name === active.name);
      }
      const next = e.shiftKey ? (at <= 0 ? items.length - 1 : at - 1) : at < 0 || at === items.length - 1 ? 0 : at + 1;
      items[next]!.focus();
    };

    // The rail is a column beside the panel or, in a narrow box, a row above it (settings.css decides); the keys follow what is drawn.
    const narrow = (): boolean => getComputedStyle(body).flexDirection === "column";
    const sizing = new ResizeObserver(() => tabs.setAttribute("aria-orientation", narrow() ? "horizontal" : "vertical"));
    sizing.observe(box);
    const unsize = (): void => sizing.disconnect();

    pop = pushKeyHandler((e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        finish();
      } else if (e.key === "Tab") {
        e.preventDefault();
        trap(e);
      } else if (
        e.target instanceof HTMLElement && e.target.getAttribute("role") === "tab" &&
        !e.altKey && !e.ctrlKey && !e.metaKey &&
        (e.key === "ArrowDown" || e.key === "ArrowUp" || e.key === "Home" || e.key === "End" || ((e.key === "ArrowRight" || e.key === "ArrowLeft") && narrow()))
      ) {
        // The rail: Up and Down (and Right and Left when the rail is a row) choose the next or the previous row (the last goes to the first and back),
        // Home and End the first and the last.
        e.preventDefault();
        const at = sections.findIndex((x) => x.tab === e.target);
        const last = sections.length - 1;
        const forward = e.key === "ArrowDown" || e.key === "ArrowRight";
        const to = e.key === "Home" ? 0 : e.key === "End" ? last : forward ? (at >= last ? 0 : at + 1) : at <= 0 ? last : at - 1;
        const section = sections[to];
        if (section) choose(section, true);
      } else if (e.key === "Enter" && e.target instanceof HTMLInputElement && e.target.type === "number") {
        // Enter commits a typed number; a button or a checkbox keeps its own Enter.
        e.preventDefault();
        const c = byNode.get(e.target);
        if (c) void commit(c);
      }
      // Everything else is the focused control's: the browser's default is left alone (typing, Space, arrows),
      // and nothing reaches the terminal or the shortcuts behind the dialog.
      return true;
    });

    // The dialog opens on its first row.
    sections[0]?.tab.focus();
  });
}
