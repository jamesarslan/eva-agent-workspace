// Shared controls for the desktop workspace. Public catalog text is always
// rendered as text, even when a file contains HTML or a Markdown image.
import { el, announce } from "./dom.js";
import { icon } from "./components.js";
import { request } from "./api.js";

export const row = (...nodes) => el("div", { class: "studio-row" }, ...nodes);
export const stack = (...nodes) => el("div", { class: "studio-stack" }, ...nodes);
export const sub = (text) => el("span", { class: "studio-sub", text });
export const head = (text, ...extras) => el("div", { class: "studio-heading" }, el("h2", { text }), ...extras);
export const chip = (text, kind = "") => el("span", { class: "studio-chip " + kind, text });
export const action = (label, click, kind = "", mark = "") =>
  el("button", { class: "studio-action " + kind, type: "button", on: { click } }, mark && icon(mark), label);
export const link = (label, href, kind = "") => el("a", { class: "studio-action " + kind, href, text: label });
export const note = (text, kind = "") => el("div", { class: "studio-note " + kind, text, role: kind === "error" ? "alert" : "status" });
export const loading = (what) => el("div", { class: "studio-loading", role: "status" }, el("span", { class: "studio-orbit" }), what);
export const failure = (e) => e?.serverError || e?.message || "Eva could not finish that request.";
export const send = (path, body, signal) => request(path, {
  method: "POST", redirect: "error", headers: { "X-Eva-Agent": "active" }, body, signal,
});
export const field = (label, input, hint = "") =>
  el("label", { class: "studio-field" }, el("span", { text: label }), input, hint && sub(hint));
export function select(label, options, value, change) {
  const box = el("select", { class: "studio-input", attrs: { "aria-label": label } },
    options.map(([key, text, disabled]) => el("option", { value: key, text, disabled: !!disabled })));
  box.value = value;
  if (change) box.addEventListener("change", () => change(box.value));
  return box;
}

export function check(label, checked, onChange, hint = "") {
  const box = el("input", { type: "checkbox", checked });
  box.addEventListener("change", () => onChange(box.checked, box));
  return el("label", { class: "studio-check" }, box,
    el("span", {}, el("span", { text: label }), hint && sub(hint)));
}
export function nav(options, value, change, label = "Sections") {
  return el("div", { class: "studio-nav", role: "group", attrs: { "aria-label": label } },
    options.map(([key, text, count]) => {
      const node = action(text, () => change(key));
      node.setAttribute("aria-pressed", String(key === value));
      if (Number.isInteger(count)) node.append(el("small", { text: count }));
      return node;
    }));
}

export function sheet(title, { center = false, size = "", onClose = null } = {}) {
  const name = el("h2", { text: title });
  const body = el("div", { class: "studio-sheet-body" });
  const foot = el("footer", { class: "studio-sheet-foot" });
  const dialog = el("dialog", { class: "studio-sheet studio " + (center ? "center " : "") + size, attrs: { "aria-label": title } });
  const close = () => dialog.close();
  const x = action("", close, "quiet square", "close");
  x.setAttribute("aria-label", "Close");
  dialog.append(el("header", {}, name, x), body, foot);
  const cleanup = () => {
    window.removeEventListener("hashchange", close);
    dialog.remove();
    onClose?.();
  };
  window.addEventListener("hashchange", close);
  dialog.addEventListener("close", cleanup, { once: true });
  document.body.append(dialog);
  dialog.showModal();
  return { dialog, name, body, foot, close };
}

export function flash(message) {
  document.getElementById("studio-flash")?.remove();
  const toast = el("div", { id: "studio-flash", text: message });
  document.body.append(toast);
  announce(message);
  setTimeout(() => toast.remove(), 4800);
}

export function readPref(key, fallback) {
  try { return JSON.parse(localStorage.getItem("eva.studio." + key)) ?? fallback; } catch { return fallback; }
}
export function writePref(key, value) {
  try { localStorage.setItem("eva.studio." + key, JSON.stringify(value)); } catch { /* Optional device preference */ }
}

export function svgNode(name, attrs, ...children) {
  const node = document.createElementNS(document.querySelector("svg").namespaceURI, name);
  for (const [k,v] of Object.entries(attrs)) node.setAttribute(k, v);
  node.append(...children);
  return node;
}
