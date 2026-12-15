// Review only the folder preferences on a paired machine. No note bodies
// or local memory settings are read or written by this dialog.
import { currentSessionRevision, pairedProjectMemory } from "./api.js";
import { el } from "./dom.js";

export function closeRemoteMemory() {
  document.getElementById("memory-remote")?.close();
}

export function reviewRemoteMemory(folder, machine) {
  if (!machine || machine === "local" || !folder) return;
  closeRemoteMemory();
  const revision = currentSessionRevision();
  const controller = new AbortController();
  const dismiss = el("button", { class: "btn sm quiet", type: "button", text: "Close", on: { click: closeRemoteMemory } });
  const body = el("div", { class: "dialog-body" });
  const dialog = el("dialog", { id: "memory-remote", class: "dialog sheet", attrs: { "aria-labelledby": "memory-host-title" } },
    el("div", { class: "dialog-head" }, el("h2", { id: "memory-host-title", class: "dialog-title", text: "Remote memory" }), dismiss),
    body);
  let busy = false;
  const current = () => dialog.open && revision === currentSessionRevision();
  const line = text => el("p", { class: "hint", text, attrs: { role: "status" } });
  const recheck = () => el("button", { id: "memory-remote-recheck", class: "btn", type: "button",
    text: "Check again", on: { click: () => run() } });
  const location = data => el("div", { class: "remote-place" },
    el("strong", { text: machine }),
    data && el("span", { id: "memory-remote-host", text: data.target + (data.port ? " · Port " + data.port : "") }),
    el("code", { text: folder }));

  function show(report, saved) {
    const n = report.entry_count;
    const count = n + (n === 1 ? " saved note" : " saved notes");
    body.replaceChildren(location(report));
    if (report.preview) body.append(line("Preview only · No remote connection."));
    if (saved) {
      body.append(line(report.enabled
        ? "Memory on. " + (report.auto_practices ? "Marked decisions will be saved." : "Automatic saving is off.")
        : "Memory off. Existing notes are kept."), recheck());
      return;
    }
    const toggle = (id, title, checked, text) => {
      const field = el("input", { id, type: "checkbox", checked });
      const row = el("label", { class: "memory-toggle-row" }, field,
        el("span", { class: "memory-toggle-copy" },
          el("span", { class: "memory-toggle-title", text: title }),
          el("span", { class: "memory-toggle-desc", text })));
      return { field, row };
    };
    const use = toggle("memory-remote-on", "Use notes for this folder", report.enabled,
      "Only Chat and Work on " + machine + " use these notes. Turning this off keeps them.");
    const auto = toggle("memory-remote-auto", "Save marked decisions", report.auto_practices,
      "Save the first line of messages marked Decision, Constraint, Procedure or Lesson.");
    const apply = el("button", { id: "memory-remote-apply", class: "btn primary", type: "button",
      text: "Save on " + machine, on: { click: () => {
        if (apply.disabled || !current() || !apply.isConnected || busy) return;
        run({ confirmation_id: report.confirmation_id, enabled: use.field.checked,
          auto_practices: use.field.checked ? auto.field.checked : report.auto_practices }, report);
      } } });
    function update() {
      const enabled = use.field.checked;
      auto.row.hidden = !enabled;
      auto.field.disabled = !enabled;
      apply.disabled = enabled === report.enabled && (!enabled || auto.field.checked === report.auto_practices);
    }
    use.field.addEventListener("change", update);
    auto.field.addEventListener("change", update);
    body.append(line((report.enabled ? "Currently on" : "Currently off") + " · " + count + " on " + machine),
      el("div", { class: "memory-toggle-list" }, use.row, auto.row),
      el("div", { class: "remote-actions" }, recheck(), apply));
    update();
  }

  async function run(change, reviewed) {
    if (busy || !current()) return;
    busy = true;
    dismiss.disabled = Boolean(change);
    body.replaceChildren(location(reviewed), line(change ? "Saving on " + machine + "…" : "Checking this folder…"));
    try {
      const report = await pairedProjectMemory(machine, folder, change, controller.signal);
      if (!current()) return;
      if (report?.machine !== machine || report.folder !== folder || typeof report.target !== "string" ||
          !report.target || !(report.port == null || Number.isInteger(report.port)) ||
          !Number.isSafeInteger(report.entry_count) || report.entry_count < 0 ||
          ![report.exists, report.enabled, report.auto_practices].every(value => typeof value === "boolean") ||
          (change ? report.target !== reviewed.target || report.port !== reviewed.port ||
              report.enabled !== change.enabled || report.auto_practices !== change.auto_practices
            : !/^[a-f0-9]{32}$/.test(report.confirmation_id))) {
        throw new Error("Couldn’t confirm the folder settings. Check the project again.");
      }
      show(report, Boolean(change));
    } catch (error) {
      if (!current()) return;
      body.replaceChildren(location(reviewed), el("p", { attrs: { role: "alert" },
        text: error.message || "Couldn’t check this project on " + machine + "." }), recheck());
    } finally {
      busy = false;
      dismiss.disabled = false;
    }
  }

  dialog.addEventListener("cancel", e => { if (dismiss.disabled) e.preventDefault(); });
  dialog.addEventListener("close", () => {
    controller.abort();
    dialog.remove();
    document.getElementById("memory-browse-folder-btn")?.focus({ preventScroll: true });
  }, { once: true });
  window.addEventListener("hashchange", () => dialog.close(), { signal: controller.signal, once: true });
  document.body.append(dialog);
  dialog.showModal();
  run();
}
