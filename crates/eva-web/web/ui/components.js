// Shared UI component builders returning plain DOM nodes.

import { $, announce, el } from "./dom.js";

const MARKS = new Set(["ok", "idle", "warn", "down", "busy"]);

export function icon(name, { large = false } = {}) {
  const tpl = $("icon-tpl");
  const svg = tpl.content.firstElementChild.cloneNode(true);
  if (large) svg.classList.add("lg");
  svg.querySelector("use").setAttribute("href", "#i-" + name);
  return svg;
}

export function mark(state) {
  const cls = MARKS.has(state) ? state : "idle";
  return el("span", { class: "mark " + cls, attrs: { "aria-hidden": "true" } });
}

export function setMark(node, state) {
  const cls = MARKS.has(state) ? state : "idle";
  node.className = "mark " + cls;
}

export function chip(text, kind = "") {
  const cls = "chip" + (kind ? " " + kind : "");
  return el("span", { class: cls, text });
}

export function panel(title, { count, actions, id } = {}) {
  const countNode = el("span", {
    class: "panel-count",
    text: count === undefined || count === null ? "" : String(count),
  });
  const head = el(
    "div",
    { class: "panel-head" },
    el("h2", { class: "panel-title", text: title }),
    countNode,
    actions && actions.length ? el("div", { class: "panel-actions" }, actions) : null,
  );
  const body = el("div", { class: "panel-body" });
  const root = el("section", { class: "panel", id }, head, body);
  return { el: root, body, countNode };
}

export function notice(kind, text, { title, actions } = {}) {
  return el(
    "div",
    { class: "notice " + (kind || "info"), attrs: { role: kind === "danger" ? "alert" : "status" } },
    title ? el("div", { class: "notice-title", text: title }) : null,
    el("div", { class: "notice-text", text }),
    actions && actions.length ? el("div", { class: "notice-actions" }, actions) : null,
  );
}

export function empty(text, actionsOrOpts) {
  const isArray = Array.isArray(actionsOrOpts);
  const opts = !isArray && actionsOrOpts && typeof actionsOrOpts === "object" ? actionsOrOpts : {};
  const actions = isArray ? actionsOrOpts : opts.actions;
  const detail = opts.detail || "";
  const extra = opts.extra || null;
  return el(
    "div",
    { class: "empty" },
    el("p", { class: "empty-text", text }),
    detail ? el("p", { class: "empty-detail", text: detail }) : null,
    extra ? el("div", { class: "empty-extra" }, extra) : null,
    actions && actions.length ? el("div", { class: "actions" }, actions) : null,
  );
}

export function skeleton(rows = 3, label = "content") {
  const root = el(
    "div",
    { class: "skeleton", attrs: { "aria-busy": "true" } },
    el("span", { class: "sr-only", text: "Loading " + label }),
  );
  for (let i = 0; i < rows; i += 1) {
    root.append(el("div", { class: "skeleton-bar" }));
  }
  return root;
}

export function kv(pairs) {
  const list = el("dl", { class: "kv" });
  for (const [label, value] of pairs) {
    if (value === undefined || value === null || value === "") continue;
    list.append(el("dt", { text: label }), el("dd", null, value));
  }
  return list;
}

async function copyText(text) {
  if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch (_err) {
      // Fall through to temporary textarea fallback.
    }
  }
  try {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.setAttribute("readonly", "");
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.append(ta);
    ta.select();
    const ok = document.execCommand("copy");
    ta.remove();
    return Boolean(ok);
  } catch (_err) {
    return false;
  }
}

export function commandBox(command, { hint = "" } = {}) {
  const cmdText = String(command || "").trim();
  const copyBtn = el("button", {
    class: "btn sm",
    type: "button",
    text: "Copy",
    attrs: { "aria-label": "Copy command: " + cmdText },
  });
  let resetTimer = 0;
  copyBtn.addEventListener("click", async () => {
    const ok = await copyText(cmdText);
    copyBtn.textContent = ok ? "Copied" : "Copy failed";
    announce(ok ? "Copied command to clipboard." : "Could not copy command.");
    if (resetTimer) window.clearTimeout(resetTimer);
    resetTimer = window.setTimeout(() => {
      copyBtn.textContent = "Copy";
      resetTimer = 0;
    }, 1800);
  });

  return el(
    "div",
    { class: "cmd-box" },
    el(
      "div",
      { class: "cmd-row" },
      el("code", { class: "cmd-code", text: cmdText }),
      copyBtn,
    ),
    hint ? el("p", { class: "cmd-hint", text: hint }) : null,
  );
}

// --- Safety level helpers (one setting for the whole computer: safe, balanced, turbo) ---

function workLevelList(workLevel) {
  return workLevel && Array.isArray(workLevel.levels) ? workLevel.levels.filter((l) => l && l.id) : [];
}

export function workLevelTitle(workLevel, id) {
  const found = workLevelList(workLevel).find((l) => l.id === id);
  if (found && found.title) return found.title;
  const clean = String(id || "").trim();
  return clean ? clean.charAt(0).toUpperCase() + clean.slice(1) : "";
}

export function workLevelRaiseCommand(workLevel, id) {
  const cmds = workLevel && workLevel.raise_commands && typeof workLevel.raise_commands === "object"
    ? workLevel.raise_commands
    : {};
  const cmd = typeof cmds[id] === "string" ? cmds[id].trim() : "";
  return cmd || "eva level " + id;
}

// Returns null when the computer's safety level allows this factory level (or when that can not be told),
// otherwise the level it needs and the command to switch it on at the computer.
export function factoryLevelBlock(workLevel, factoryLevel) {
  const levels = workLevelList(workLevel);
  if (!levels.length) return null;
  const wanted = String(factoryLevel || "").trim().toLowerCase();
  const current = levels.find((l) => l.id === workLevel.level);
  if (!current || !Array.isArray(current.factory_levels)) return null;
  if (current.factory_levels.includes(wanted)) return null;
  const needs = levels.find((l) => Array.isArray(l.factory_levels) && l.factory_levels.includes(wanted));
  if (!needs) return null;
  const title = needs.title || workLevelTitle(workLevel, needs.id);
  const command = workLevelRaiseCommand(workLevel, needs.id);
  return {
    needsId: needs.id,
    needsTitle: title,
    command,
    text: "Needs " + title + ". Switch it on at the computer: " + command,
  };
}

// A plain error sentence plus, when the daemon names one, the command to run at the computer.
export function errorWithCommand(text, command, { kind = "danger", title } = {}) {
  const box = el("div", { class: "error-with-command" }, notice(kind, text, { title }));
  const cmd = String(command || "").trim();
  if (cmd) {
    box.append(commandBox(cmd, { hint: "Run this at the computer Eva runs on." }));
  }
  return box;
}
