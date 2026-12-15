// One review for the account and its two independent Chat grants.
import { el } from "./dom.js";

const fields = ["allowed_tools", "omp_chat_tools", "pi_chat_tools"];
const captions = ["Allow", "OMP", "Pi"];
const piName = (name) => name.replace(/[.-]/g, "_");
const supported = (name, col) => name.length > 0 && [...name].length <= 128 &&
  !/[\s*?\[\]]/.test(name) && (col !== 2 || /^[a-zA-Z0-9_.-]+$/.test(name));

export function reviewSharing(account, tools, save, describe) {
  if (document.getElementById("plugin-sharing")) return;
  const expected = Object.fromEntries(fields.map((f) => [f, [...account[f]].sort()]));
  const selected = fields.map((f) => new Set(expected[f]));
  const names = new Set(tools.map((t) => t.name));
  const hiddenCount = expected.allowed_tools.filter((n) => !names.has(n)).length;
  const button = (text, click, attrs, style = "") =>
    el("button", { class: "btn sm " + style, type: "button", text, attrs, on: { click } });
  const result = el("span", { class: "hint", attrs: { role: "status" } });
  const error = el("p", { class: "notice warn", hidden: true, attrs: { role: "alert" } });
  const search = el("input", { type: "search", placeholder: "Find a tool", attrs: { "aria-label": "Find a tool" } });
  const list = el("div", { class: "sharing-list" });
  const cancel = button("Cancel", () => dialog.close(), { "data-sharing-cancel": "" });
  const apply = button("Save changes", submit, { "data-sharing-apply": "" }, "primary");
  const controls = el("div", { class: "sharing-controls" });
  const rows = new Map();
  let saving = false;
  const dialog = el("dialog", { class: "dialog sharing-dialog", id: "plugin-sharing",
    attrs: { "aria-labelledby": "sharing-title", "aria-describedby": "sharing-explainer" } },
    el("div", { class: "sharing-top" },
      el("h2", { id: "sharing-title", class: "dialog-title", text: "Chat tools · " + (account.label || account.name) }),
      el("p", { id: "sharing-explainer", class: "hint", text: "Allowed tools can run without asking. Selecting OMP or Pi allows that tool and sends its results to the Chat model." }),
      el("details", { class: "hint" }, el("summary", { text: "Where these choices apply" }),
        el("p", { text: "Agent policies still apply. Safe mode requires the server’s read-only label. Plan, sandboxed projects and saved CLI profiles get no tools here. Pi needs an API connection. Work and FreeHand have separate controls." }),
        el("p", { text: "Clearing Allow removes both Chat choices for that tool. New tools stay off." })),
      hiddenCount ? el("p", { class: "hint", text: hiddenCount + " previously approved but unlisted. Their permissions stay unchanged." }) : null),
    controls, error,
    el("div", { class: "sharing-actions" }, result, cancel, apply));
  const empty = el("p", { class: "hint", text: "No tools match.", hidden: true });
  const visible = () => tools.filter((t) => !rows.get(t.name).row.hidden);
  function set(name, col, checked) {
    if (checked && !supported(name, col)) return;
    if (checked) {
      selected[col].add(name);
      selected[0].add(name);
    } else {
      selected[col].delete(name);
      if (col === 0) for (const set of selected) set.delete(name);
    }
  }
  function update() {
    const filter = search.value.toLowerCase().trim();
    for (const [name, { row, boxes, label }] of rows) {
      row.hidden = !label.includes(filter);
      boxes.forEach((box, i) => { box.checked = selected[i].has(name); });
    }
    const shown = visible();
    empty.hidden = shown.length > 0;
    for (const [col, picker] of pickers.entries()) {
      picker.options[0].textContent = captions[col] + " " + selected[col].size;
      picker.disabled = !shown.length;
    }
    const changed = fields.some((f, i) => expected[f].length !== selected[i].size ||
      expected[f].some((n) => !selected[i].has(n)));
    const collision = new Set([...selected[2]].map(piName)).size !== selected[2].size;
    const writes = tools.filter((t) => !t.reads_only &&
      fields.some((f, i) => selected[i].has(t.name) && !expected[f].includes(t.name))).length;
    error.hidden = !collision;
    error.textContent = collision ? "Pi treats dots and hyphens as underscores. Pick just one of the matching names." : "";
    result.textContent = shown.length + " of " + tools.length + " shown" +
      (writes ? " · " + writes + (writes === 1 ? " new tool may make changes" : " new tools may make changes") : "");
    apply.disabled = !changed || collision || saving;
  }

  const pickers = captions.map((caption, i) => {
    const picker = el("select", { attrs: { "aria-label": caption + " · change shown tools", "data-sharing-bulk": i } },
      el("option", { value: "", disabled: true, selected: true, text: caption }),
      el("option", { value: "read", text: "Add read-only" }),
      el("option", { value: "all", text: "Add all shown" }),
      el("option", { value: "none", text: "Clear shown" }));
    picker.addEventListener("change", () => {
      for (const t of visible()) {
        if (picker.value !== "read" || t.reads_only) set(t.name, i, picker.value !== "none");
      }
      picker.value = "";
      update();
    });
    return picker;
  });
  controls.append(el("div", { class: "sharing-grid sharing-head" }, search, pickers), list);
  for (const tool of tools) {
    const name = tool.name;
    const boxes = captions.map((caption, col) => el("input", {
      type: "checkbox", value: name, disabled: !supported(name, col) && !selected[col].has(name),
      attrs: { "aria-label": caption + " · " + name, "data-sharing-col": col },
      on: { change: (ev) => { set(name, col, ev.target.checked); update(); } },
    }));
    const heading = el("div", { class: "sharing-title" }, el("strong", { text: tool.title || name }),
      el("span", { class: tool.reads_only ? "read" : "write", text: tool.reads_only ? "Read only" : "May edit" }));
    const row = el("div", { class: "sharing-grid sharing-row" },
      el("details", {}, el("summary", {}, heading), el("code", { text: name }), describe(tool)),
      boxes.map((box, col) => el("label", {}, box,
        !supported(name, col) ? el("span", { class: "hint", text: "N/A" }) : null)));
    rows.set(name, { row, boxes, label: (name + " " + (tool.title || "")).toLowerCase() });
    list.append(row);
  }
  list.append(empty);
  search.addEventListener("input", update);
  async function submit() {
    if (saving || apply.disabled) return;
    controls.inert = saving = cancel.disabled = apply.disabled = true;
    apply.textContent = "Saving…";
    const next = Object.fromEntries(fields.map((f, i) => [f, [...selected[i]].sort()]));
    try {
      await save(account.id, expected, next);
      dialog.close();
    } catch (e) {
      saving = cancel.disabled = false;
      cancel.textContent = "Close";
      apply.hidden = true;
      error.hidden = false;
      error.textContent = e?.status === 409
        ? "Tools or permissions changed elsewhere. Close this review and check the updated choices."
        : "Could not confirm the changes. Refresh Plugins to check the saved choices.";
    }
  }
  function dismiss() { dialog.close(); }
  window.addEventListener("hashchange", dismiss);
  dialog.addEventListener("cancel", (e) => { if (saving) e.preventDefault(); });
  dialog.addEventListener("close", () => {
    window.removeEventListener("hashchange", dismiss);
    dialog.remove();
    document.querySelector('[data-plugin-sharing="' + CSS.escape(account.id) + '"]')?.focus({ preventScroll: true });
  }, { once: true });
  document.body.append(dialog);
  update();
  dialog.showModal();
}
