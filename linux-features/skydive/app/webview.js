// Skydive on Linux in the page: elements the app's own markup names.
// <codex-linux-skydive-button> is the sidebar button,
// <codex-linux-skydive-icon-16> and -20 are the settings navigation's icon and
// <codex-linux-skydive-settings> is the content of Settings → Skydive; they
// behave as macOS's do. index.html loads this file before the app's own
// scripts; the main process is behind `codexLinuxSkydive` (preload.js).
(() => {
  "use strict";
  const bridge = globalThis.codexLinuxSkydive;
  if (bridge == null) return;
  /* The route of the settings section the Linux build carries for Skydive. */
  const SETTINGS_PATH = "/settings/native-companion";
  const REFETCH_EVERY = 2000;
  const RETRY_AFTER = 1000;
  async function request(message) {
    const reply = await bridge.request(message);
    if (reply.error != null) throw Error(reply.error);
    return reply;
  }
  async function settings(message) {
    return (await request(message)).sections ?? null;
  }
  function node(tag, props = {}, children = []) {
    const element = document.createElement(tag);
    for (const [key, value] of Object.entries(props)) {
      if (key === "className") element.className = value;
      else if (key === "text") element.textContent = value;
      else if (key === "html") element.innerHTML = value;
      else if (value !== false && value != null) element.setAttribute(key, value === true ? "" : value);
    }
    for (const child of children) if (child) element.appendChild(child);
    return element;
  }
  const fg = "var(--text-primary,var(--token-foreground))";
  const dim = "var(--text-secondary,var(--token-description-foreground))";
  const border = "var(--token-border,rgba(127,127,127,.3))";
  const danger = "var(--text-danger,var(--token-error-foreground,#e5484d))";
  const surface = "var(--color-surface,var(--token-editor-background,Canvas))";
  const STYLE = [
    /* In the app's base layer, so that the classes the navigation gives its icons win. */
    "@layer base{codex-linux-skydive-icon-16{display:inline-block;width:16px;height:16px}codex-linux-skydive-icon-20{display:inline-block;width:20px;height:20px}}",
    ":is(codex-linux-skydive-icon-16,codex-linux-skydive-icon-20) svg{display:block;width:100%;height:100%}",
    "codex-linux-skydive-settings{display:block}",
    "codex-linux-skydive-button{display:flex}",
    "codex-linux-skydive-button[hidden]{display:none}",
    /* The look of the app's own icon button beside it, from its design tokens. */
    ".cls-sd-launcher{anchor-name:--codex-skydive;display:flex;align-items:center;justify-content:center;width:var(--control-size-lg,36px);height:var(--control-size-lg,36px);border:0;border-radius:999px;padding:0;background:transparent;color:var(--color-text-secondary-ghost," + dim + ");cursor:var(--cursor-interaction,pointer);-webkit-app-region:no-drag}",
    ".cls-sd-launcher:hover{background:var(--color-background-secondary-ghost-hover,rgba(127,127,127,.12));color:var(--color-text-secondary-ghost-hover," + fg + ")}",
    ".cls-sd-launcher:active{background:var(--color-background-secondary-ghost-active,rgba(127,127,127,.2))}",
    ".cls-sd-launcher:focus-visible{outline:2px solid var(--color-ring,currentColor);outline-offset:-1px}",
    ".cls-sd-launcher svg{width:24px;height:24px;overflow:visible}",
    ".cls-sd-tip{position-anchor:--codex-skydive;position:fixed;inset:auto;position-area:top;margin:0 0 6px;max-width:320px;border:0;border-radius:8px;padding:4px 8px;background:" + surface + ";color:" + fg + ";font-size:13px;box-shadow:0 0 0 1px " + border + ",0 4px 12px rgba(0,0,0,.15);pointer-events:none}",
    ".cls-sd{display:flex;flex-direction:column;gap:24px}",
    ".cls-sd-section{display:flex;flex-direction:column;gap:8px}",
    ".cls-sd-title{font-size:13px;font-weight:500;color:" + fg + "}",
    ".cls-sd-group{display:flex;flex-direction:column;border:1px solid " + border + ";border-radius:10px}",
    ".cls-sd-row{display:flex;align-items:center;justify-content:space-between;gap:16px;padding:12px 16px}",
    ".cls-sd-row+.cls-sd-row{border-top:1px solid " + border + "}",
    ".cls-sd-text{display:flex;flex-direction:column;gap:2px;min-width:0}",
    ".cls-sd-label{font-size:14px;color:" + fg + "}",
    ".cls-sd-hint{font-size:13px;color:" + dim + "}",
    ".cls-sd-alert{display:flex;align-items:center;justify-content:space-between;gap:12px;font-size:13px;color:" + danger + "}",
    ".cls-sd-choice{position:relative;display:inline-flex}",
    ".cls-sd-controls{position:relative;display:flex;align-items:center;justify-content:flex-end;gap:8px;flex:none}",
    ".cls-sd-button{display:inline-flex;align-items:center;gap:6px;border:1px solid " + border + ";border-radius:6px;padding:4px 10px;font-size:13px;background:transparent;color:" + fg + ";cursor:pointer}",
    ".cls-sd-button:hover{background:var(--token-list-hover-background,rgba(127,127,127,.12))}",
    ".cls-sd-button:disabled{opacity:.55;cursor:default}",
    ".cls-sd-button[data-recording]{border-color:" + fg + "}",
    ".cls-sd-trash{color:" + danger + "}",
    ".cls-sd-button:disabled .cls-sd-trash{color:inherit}",
    ".cls-sd-info{font-size:13px;color:" + dim + ";text-align:right;user-select:text}",
    ".cls-sd-menu{position:absolute;top:calc(100% + 4px);right:0;z-index:50;min-width:180px;max-width:320px;display:flex;flex-direction:column;padding:4px;border:1px solid " + border + ";border-radius:8px;background:" + surface + ";box-shadow:0 6px 24px rgba(0,0,0,.2)}",
    ".cls-sd-menu[hidden]{display:none}",
    ".cls-sd-item{display:flex;flex-direction:column;align-items:flex-start;gap:1px;border:0;border-radius:5px;padding:6px 8px 6px 26px;background:transparent;color:" + fg + ";font-size:13px;text-align:left;cursor:pointer;position:relative}",
    ".cls-sd-item:hover{background:var(--token-list-hover-background,rgba(127,127,127,.12))}",
    ".cls-sd-item[aria-checked=true]:before{content:'';position:absolute;left:10px;top:12px;width:6px;height:6px;border-radius:999px;background:currentColor}",
    ".cls-sd-caption{font-size:12px;color:" + dim + "}",
    ".cls-sd-slider{width:128px}",
    ".cls-sd-switch{position:relative;width:34px;height:20px;flex:none;border:0;border-radius:999px;padding:0;color:inherit;background:" + border + ";cursor:pointer;transition:background .15s}",
    ".cls-sd-switch:after{content:'';position:absolute;top:2px;left:2px;width:16px;height:16px;border-radius:999px;background:#fff;box-shadow:0 1px 2px rgba(0,0,0,.25);transition:transform .15s}",
    ".cls-sd-switch[aria-checked=true]{background:currentColor}",
    ".cls-sd-switch[aria-checked=true]:after{transform:translateX(14px);background:" + surface + "}",
    ".cls-sd-switch:disabled{opacity:.55;cursor:default}",
    ".cls-sd-editor{display:flex;flex-direction:column;gap:12px}",
    ".cls-sd-editor-head{display:flex;align-items:center;justify-content:space-between;gap:12px}",
    ".cls-sd-editor-title{display:flex;flex-direction:column;gap:2px}",
    ".cls-sd-editor-name{font-size:15px;font-weight:500;color:" + fg + "}",
    ".cls-sd-area{width:100%;box-sizing:border-box;resize:vertical;border:1px solid " + border + ";border-radius:8px;padding:8px 10px;background:transparent;color:" + fg + ";font:13px/1.45 inherit}",
    ".cls-sd-area:focus{outline:none;border-color:" + fg + "}",
    ".cls-sd-dialog{position:fixed;inset:0;z-index:100;display:flex;align-items:center;justify-content:center;background:rgba(0,0,0,.35)}",
    ".cls-sd-dialog[hidden]{display:none}",
    ".cls-sd-dialog-box{display:flex;flex-direction:column;gap:8px;max-width:380px;padding:20px;border-radius:12px;background:" + surface + ";box-shadow:0 12px 40px rgba(0,0,0,.3)}",
    ".cls-sd-dialog-title{font-size:15px;font-weight:500;color:" + fg + "}",
    ".cls-sd-dialog-actions{display:flex;justify-content:flex-end;gap:8px;margin-top:8px}",
    ".cls-sd-discard{color:" + danger + "}",
    "[data-skydive-state] .sd-blossom{opacity:0;transition:opacity 50ms}",
    "[data-skydive-state=closed] .sd-blossom{opacity:1}",
    "[data-skydive-state] .sd-fade{opacity:0;filter:blur(4px);scale:.5;transform-origin:center;mix-blend-mode:plus-lighter;transition:opacity 350ms ease-in-out,filter 350ms ease-in-out,scale 350ms ease-in-out}",
    "[data-skydive-state=visible] .sd-chevron,[data-skydive-state=working] .sd-stop{opacity:1;filter:none;scale:1}",
    "[data-skydive-state=returning] .sd-fade{transition-duration:160ms}",
    "@media (prefers-reduced-motion:reduce){[data-skydive-state] .sd-fade,[data-skydive-state] .sd-blossom{transition:none}}",
  ].join("");
  function bytes(text) {
    return new TextEncoder().encode(text).length;
  }
  const TRASH =
    '<svg aria-hidden="true" width="14" height="14" viewBox="0 0 16 16"><path d="M6 2h4a1 1 0 0 1 1 1v1h3v1.2H2V4h3V3a1 1 0 0 1 1-1Zm.2 1.2V4h3.6v-.8ZM3.4 6.2h9.2l-.6 7a1 1 0 0 1-1 .8H5a1 1 0 0 1-1-.8Z" fill="currentColor"/></svg>';
  const KEY_NAMES = {
    " ": "Space", "+": "Plus", ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
    Enter: "Return", Escape: "Escape", Tab: "Tab", Backspace: "Backspace", Delete: "Delete", Insert: "Insert",
    Home: "Home", End: "End", PageUp: "PageUp", PageDown: "PageDown",
  };
  const MODIFIER_KEYS = new Set(["Control", "Shift", "Alt", "Meta", "Super", "Hyper", "OS", "AltGraph", "CapsLock"]);
  function accelerator(event) {
    if (MODIFIER_KEYS.has(event.key)) return null;
    let key = KEY_NAMES[event.key] ?? (/^F\d{1,2}$/.test(event.key) ? event.key : null);
    if (key == null && typeof event.key === "string" && event.key.length === 1) key = event.key.toUpperCase();
    if (key == null) return null;
    const parts = [];
    if (event.ctrlKey) parts.push("Ctrl");
    if (event.altKey) parts.push("Alt");
    if (event.shiftKey) parts.push("Shift");
    if (event.metaKey) parts.push("Super");
    parts.push(key);
    return parts.join("+");
  }
  function mount(root) {
    const page = node("div", { className: "cls-sd" });
    root.replaceChildren(page);
    const view = {
      sections: null,
      shown: null,
      loadError: null,
      changeError: null,
      loaded: false,
      changing: false,
      editing: null,
      draft: null,
      confirming: null,
      generation: 0,
      timer: 0,
      alive: true,
    };
    function schedule(delay) {
      clearTimeout(view.timer);
      if (view.alive) view.timer = setTimeout(fetchPage, delay);
    }
    async function fetchPage(retried = false) {
      if (!view.alive) return;
      if (view.loaded && document.hidden) return schedule(REFETCH_EVERY);
      const generation = ++view.generation;
      try {
        const sections = await settings({ action: "settings", refresh: !view.loaded });
        if (!view.alive || generation !== view.generation) return;
        view.sections = sections;
        view.loaded = true;
        view.loadError = null;
        render();
        if (sections != null && !view.changing) schedule(REFETCH_EVERY);
      } catch (error) {
        if (!view.alive || generation !== view.generation) return;
        if (!retried) {
          clearTimeout(view.timer);
          view.timer = setTimeout(() => fetchPage(true), RETRY_AFTER);
          return;
        }
        view.loadError = error instanceof Error ? error : Error(String(error));
        render(true);
      }
    }
    async function change(id, value, after) {
      if (view.changing) return;
      view.changing = true;
      view.changeError = null;
      view.generation += 1;
      clearTimeout(view.timer);
      render(true);
      try {
        const sections = await settings({ action: "change", id, value });
        if (sections != null) view.sections = sections;
        view.loaded = true;
        after?.();
      } catch (error) {
        view.changeError = error instanceof Error ? error : Error(String(error));
      } finally {
        view.changing = false;
        render(true);
        fetchPage();
      }
    }
    function dismiss() {
      view.changeError = null;
      render(true);
    }
    function retry() {
      view.loadError = null;
      render(true);
      fetchPage();
    }
    function alert() {
      const error = view.changeError ?? view.loadError;
      if (error == null && !(view.loaded && view.sections == null)) return null;
      const message = error?.message ?? "Skydive is unavailable";
      const action = view.changeError != null ? button("Dismiss", dismiss) : button("Retry", retry);
      return node("div", { role: "alert", className: "cls-sd-alert" }, [node("span", { text: message }), action]);
    }
    function button(label, onClick, enabled = true, extra = {}) {
      const element = node("button", { className: "cls-sd-button", type: "button", text: label, disabled: !enabled, ...extra });
      element.addEventListener("click", onClick);
      return element;
    }
    function row(item, controls) {
      return node("div", { className: "cls-sd-row", "data-kind": item.kind, "data-settings-search-entry": item.id }, [
        node("div", { className: "cls-sd-text" }, [
          node("div", { className: "cls-sd-label", text: item.label ?? "" }),
          item.hint ? node("div", { className: "cls-sd-hint", text: item.hint }) : null,
        ]),
        node("div", { className: "cls-sd-controls" }, controls),
      ]);
    }
    function actionButton(item, disabled, onClick, inline = false) {
      const element = node("button", { className: "cls-sd-button", type: "button", disabled, "data-action-id": item.id, "aria-label": inline ? item.label : null }, [
        item.isDeleteAction ? node("span", { className: "cls-sd-trash", html: TRASH }) : null,
        node("span", { text: item.value ?? "" }),
      ]);
      element.addEventListener("click", onClick);
      return element;
    }
    function choice(item, disabled) {
      const current = item.choices?.find((entry) => entry.value === item.value)?.label ?? item.value ?? "";
      const trigger = node("button", { className: "cls-sd-button", type: "button", "aria-label": item.label, "aria-haspopup": "menu", disabled, text: current + " ▾" });
      const holder = node("span", { className: "cls-sd-choice" });
      const menu = node("div", { className: "cls-sd-menu", role: "menu", hidden: true }, (item.choices ?? []).map((entry) => {
        const option = node("button", { className: "cls-sd-item", type: "button", role: "menuitemradio", "aria-checked": String(entry.value === item.value) }, [
          node("span", { text: entry.label ?? entry.value }),
          entry.caption ? node("span", { className: "cls-sd-caption", text: entry.caption }) : null,
        ]);
        option.addEventListener("click", () => {
          menu.hidden = true;
          if (entry.value !== item.value) change(item.id, entry.value);
        });
        return option;
      }));
      trigger.addEventListener("click", () => {
        menu.hidden = !menu.hidden;
      });
      holder.addEventListener("keydown", (event) => {
        if (event.key === "Escape") menu.hidden = true;
      });
      holder.addEventListener("focusout", (event) => {
        if (!holder.contains?.(event.relatedTarget)) menu.hidden = true;
      });
      holder.appendChild(trigger);
      holder.appendChild(menu);
      return [holder];
    }
    function slider(item, disabled) {
      let pending = null;
      const input = node("input", {
        className: "cls-sd-slider",
        type: "range",
        "aria-label": item.label,
        min: item.minimum,
        max: item.maximum,
        step: item.step,
        disabled,
      });
      input.value = String(item.value ?? "");
      const commit = (value) => {
        pending = null;
        if (value != null && value !== item.value) change(item.id, String(value));
      };
      input.addEventListener("input", () => {
        pending = input.value;
      });
      input.addEventListener("pointerup", () => commit(input.value));
      input.addEventListener("keyup", () => pending != null && commit(pending));
      input.addEventListener("blur", () => pending != null && commit(pending));
      return input;
    }
    function shortcut(item, disabled) {
      const label = item.shortcutLabel ?? (item.value || null);
      const recorder = node("button", { className: "cls-sd-button", type: "button", "aria-label": item.label, disabled, text: label ?? "Record Shortcut" });
      let recording = false;
      const stop = () => {
        recording = false;
        recorder.removeAttribute?.("data-recording");
        recorder.textContent = label ?? "Record Shortcut";
      };
      recorder.addEventListener("click", () => {
        if (recording) return stop();
        recording = true;
        recorder.setAttribute("data-recording", "");
        recorder.textContent = "Press a shortcut…";
      });
      recorder.addEventListener("keydown", (event) => {
        if (!recording) return;
        event.preventDefault?.();
        if (event.key === "Escape" && !event.ctrlKey && !event.altKey && !event.shiftKey && !event.metaKey) return stop();
        const accel = accelerator(event);
        if (accel == null) return;
        stop();
        change(item.id, JSON.stringify({ accelerator: accel, code: event.code ?? "" }));
      });
      recorder.addEventListener("blur", () => recording && stop());
      const controls = [recorder];
      if (item.shortcutAction === "clear") controls.push(button("Clear", () => change(item.id, ""), !disabled));
      if (item.shortcutAction === "reset") controls.push(button("Reset", () => change(item.id, ""), !disabled));
      return controls;
    }
    function control(item) {
      const disabled = item.enabled === false || view.changing;
      switch (item.kind) {
        case "toggle": {
          const on = item.value === "true";
          const toggle = node("button", { className: "cls-sd-switch", type: "button", role: "switch", "aria-label": item.label, "aria-checked": String(on), disabled });
          toggle.addEventListener("click", () => change(item.id, String(!on)));
          return [toggle];
        }
        case "choice":
          return choice(item, disabled);
        case "slider":
          return [slider(item, disabled)];
        case "shortcut":
          return shortcut(item, disabled);
        case "action":
          return [actionButton(item, disabled, () => act(item))];
        case "text":
          return [button("Edit…", () => {
            view.changeError = null;
            view.editing = item;
            render(true);
          }, !disabled)];
        default:
          return [node("span", { className: "cls-sd-info", text: item.value ?? "" })];
      }
    }
    /* An action that destroys something asks first, as macOS does, when
       the helper sends its confirmation. */
    function act(item) {
      if (item.confirm == null) return change(item.id, "");
      view.confirming = item;
      render(true);
    }
    function confirmation(item) {
      const close = () => {
        view.confirming = null;
        render(true);
      };
      return node("div", { className: "cls-sd-dialog", role: "alertdialog", "aria-modal": "true", "aria-label": item.confirm.title ?? null }, [
        node("div", { className: "cls-sd-dialog-box" }, [
          node("div", { className: "cls-sd-dialog-title", text: item.confirm.title ?? "" }),
          item.confirm.message ? node("div", { className: "cls-sd-hint", text: item.confirm.message }) : null,
          node("div", { className: "cls-sd-dialog-actions" }, [
            button("Cancel", close),
            button(item.confirm.button ?? item.value ?? "", () => {
              view.confirming = null;
              change(item.id, "");
            }, !view.changing, { className: "cls-sd-button cls-sd-discard" }),
          ]),
        ]),
      ]);
    }
    function section(entry) {
      const controls = entry.controls ?? [];
      const clears = new Map();
      for (const item of controls) {
        if (item.kind !== "choice" || item.clearActionID == null) continue;
        const clear = controls.find((other) => other.id === item.clearActionID && other.kind === "action" && other.isDeleteAction);
        if (clear) clears.set(item.id, clear);
      }
      const hidden = new Set(clears.values());
      const rows = controls.filter((item) => !hidden.has(item)).map((item) => {
        const parts = control(item);
        const clear = clears.get(item.id);
        if (clear) parts.push(actionButton(clear, view.changing || clear.enabled === false, () => act(clear), true));
        return row(item, parts);
      });
      return node("section", { className: "cls-sd-section", "aria-label": entry.title || null }, [
        entry.title ? node("div", { className: "cls-sd-title", role: "heading", text: entry.title }) : null,
        node("div", { className: "cls-sd-group" }, rows),
      ]);
    }
    function editor(item) {
      const area = node("textarea", { className: "cls-sd-area", "aria-label": item.label, rows: "13", spellcheck: "false", autofocus: true, disabled: view.changing });
      area.value = view.draft ?? item.value ?? "";
      const limit = Number(item.maximum) || Infinity;
      const latest = () => view.sections?.flatMap((entry) => entry.controls ?? []).find((control) => control.id === item.id) ?? null;
      const available = () => latest()?.kind === "text" && latest()?.enabled !== false;
      const dirty = () => area.value !== (item.value ?? "");
      const save = button("Save", () => change(item.id, area.value, () => {
        view.editing = null;
        view.draft = null;
      }), false);
      const sync = () => {
        view.draft = area.value;
        save.disabled = !available() || !dirty() || view.changing || bytes(area.value) > limit;
      };
      const close = () => {
        view.editing = null;
        view.draft = null;
        view.changeError = null;
        render(true);
      };
      const dialog = node("div", { className: "cls-sd-dialog", role: "alertdialog", "aria-modal": "true", hidden: true }, [
        node("div", { className: "cls-sd-dialog-box" }, [
          node("div", { className: "cls-sd-dialog-title", text: "Discard changes?" }),
          node("div", { className: "cls-sd-hint", text: "You have unsaved changes. If you leave now, your changes will be lost." }),
          node("div", { className: "cls-sd-dialog-actions" }, [
            button("Keep editing", () => {
              dialog.hidden = true;
            }),
            button("Discard changes", close, true, { className: "cls-sd-button cls-sd-discard" }),
          ]),
        ]),
      ]);
      const back = button("Back", () => {
        if (!dirty()) return close();
        dialog.hidden = false;
      });
      area.addEventListener("input", sync);
      sync();
      setTimeout(() => area.focus?.(), 0);
      const error = view.changeError ? node("div", { role: "alert", className: "cls-sd-alert", text: view.changeError.message }) : null;
      return node("div", { className: "cls-sd-editor" }, [
        node("div", { className: "cls-sd-editor-head" }, [
          node("div", { className: "cls-sd-editor-title" }, [
            node("div", { className: "cls-sd-editor-name", role: "heading", text: item.label ?? "" }),
            item.hint ? node("div", { className: "cls-sd-hint", text: item.hint }) : null,
          ]),
          node("div", { className: "cls-sd-controls" }, [back, save]),
        ]),
        area,
        error,
        dialog,
      ]);
    }
    function render(force = false) {
      if (view.editing != null) {
        if (!force) return;
        page.replaceChildren(editor(view.editing));
        return;
      }
      const shown = JSON.stringify([view.sections, view.loadError?.message, view.changeError?.message, view.changing, view.loaded, view.confirming?.id]);
      if (!force && shown === view.shown) return;
      view.shown = shown;
      const confirming = view.confirming ? confirmation(view.confirming) : null;
      page.replaceChildren(...[alert(), ...(view.sections ?? []).map(section), confirming].filter(Boolean));
    }
    fetchPage();
    return () => {
      view.alive = false;
      clearTimeout(view.timer);
    };
  }
  /* Skydive's mark: a six-petal blossom with a pointer in it. */
  const BLOSSOM =
    "M6.76 4.38A3.3 3.3 0 0 1 13.24 4.38A3.3 3.3 0 0 1 16.48 10A3.3 3.3 0 0 1 13.24 15.62" +
    "A3.3 3.3 0 0 1 6.76 15.62A3.3 3.3 0 0 1 3.52 10A3.3 3.3 0 0 1 6.76 4.38Z";
  const POINTER = "M7.05 6.55 13.35 9.2 10.75 10.75 9.2 13.35Z";
  const NAV_ICON =
    `<svg aria-hidden="true" viewBox="0 0 20 20"><path d="${BLOSSOM}" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>` +
    `<path d="${POINTER}" fill="currentColor"/></svg>`;
  /* The button's glyph: the mark while Skydive is closed, a chevron while the
     composer is shown, a stop disc while a task runs. All three are drawn and
     `data-skydive-state` picks one; the style cross-fades them with macOS's
     blur and scale, 350 ms (160 ms while returning). */
  const GLYPH =
    '<svg aria-hidden="true" viewBox="0 0 20 20">' +
    `<g class="sd-blossom"><path d="${BLOSSOM}${POINTER}" fill="light-dark(#303238, white)" fill-opacity=".44" fill-rule="evenodd"/></g>` +
    '<path class="sd-fade sd-chevron" d="M5 7.5 10 12.5 15 7.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>' +
    '<path class="sd-fade sd-stop" d="M10 1.25a8.75 8.75 0 1 1 0 17.5 8.75 8.75 0 1 1 0-17.5Z M7.8 6.8h4.4q1 0 1 1v4.4q0 1-1 1H7.8q-1 0-1-1V7.8q0-1 1-1Z" ' +
    'fill="currentColor" fill-rule="evenodd"/></svg>';
  const LABELS = { closed: "Open Skydive", returning: "Open Skydive", visible: "Hide Skydive", working: "Stop Skydive" };
  const ACTIONS = { closed: "open", returning: "open", visible: "hide", working: "stop" };
  const FAILURE_SHOWN = 4000;

  /* What every button shows. The main process sends the helper's state when
     it changes, from the first time a button asks for it. */
  const launcher = { state: null, pending: false, failure: null, timer: 0, buttons: new Set() };
  function phase() {
    const { working, visible, returning } = launcher.state;
    return working ? "working" : visible ? "visible" : returning ? "returning" : "closed";
  }
  function show(change) {
    Object.assign(launcher, change);
    for (const button of launcher.buttons) button.render();
  }
  bridge.onEvent((message) => {
    if (message.state) show({ state: message.state });
    if (message.openSettings) window.postMessage({ type: "navigate-to-route", path: SETTINGS_PATH }, "*");
  });
  async function activate() {
    if (launcher.pending) return;
    const action = ACTIONS[phase()];
    clearTimeout(launcher.timer);
    show({ pending: true, failure: null });
    try {
      await request({ action });
      show({ pending: false });
    } catch (error) {
      show({ pending: false, failure: `${action === "stop" ? "Couldn’t stop Skydive" : "Couldn’t open Skydive"}: ${error.message}` });
      launcher.timer = setTimeout(() => show({ failure: null }), FAILURE_SHOWN);
    }
  }
  class SkydiveButton extends HTMLElement {
    #button = node("button", { className: "cls-sd-launcher", type: "button", html: GLYPH });
    #tip = node("div", { className: "cls-sd-tip", role: "tooltip", popover: "manual" });
    #hovered = false;
    constructor() {
      super();
      this.#button.addEventListener("click", activate);
      this.#button.addEventListener("contextmenu", (event) => {
        event.preventDefault();
        request({ action: "menu" }).catch(() => {});
      });
      for (const [name, hovered] of [["pointerenter", true], ["pointerleave", false], ["focus", true], ["blur", false]]) {
        this.#button.addEventListener(name, () => {
          this.#hovered = hovered;
          this.render();
        });
      }
    }
    connectedCallback() {
      this.replaceChildren(this.#button, this.#tip);
      launcher.buttons.add(this);
      this.render();
      request({ action: "state" }).then(show, () => {});
    }
    disconnectedCallback() {
      launcher.buttons.delete(this);
      this.#hovered = false;
    }
    /* A failure shows itself in the tooltip, hovered or not. */
    render() {
      this.hidden = launcher.state?.installed !== true;
      if (this.hidden) return;
      const state = phase();
      const label = LABELS[state];
      this.#button.setAttribute("data-skydive-state", state);
      this.#button.setAttribute("aria-label", label);
      if (state === "working") this.#button.removeAttribute("aria-expanded");
      else this.#button.setAttribute("aria-expanded", String(state === "visible"));
      this.#button.setAttribute("aria-busy", String(launcher.pending));
      this.#tip.textContent = launcher.failure ?? label;
      this.#tip.togglePopover(launcher.failure != null || this.#hovered);
    }
  }
  class SkydiveIcon extends HTMLElement {
    connectedCallback() {
      this.innerHTML = NAV_ICON;
    }
  }
  class SkydiveSettings extends HTMLElement {
    #unmount = null;
    connectedCallback() {
      this.#unmount ??= mount(this);
    }
    disconnectedCallback() {
      this.#unmount?.();
      this.#unmount = null;
    }
  }
  document.head.appendChild(node("style", { text: STYLE }));
  customElements.define("codex-linux-skydive-button", SkydiveButton);
  // An element class has one name.
  for (const size of [16, 20]) customElements.define(`codex-linux-skydive-icon-${size}`, class extends SkydiveIcon {});
  customElements.define("codex-linux-skydive-settings", SkydiveSettings);
})();
