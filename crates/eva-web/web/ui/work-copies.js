// The separate project folders of Work sessions: what is in them, which are finished, and the way back.
// The server decides what is finished. This page only shows it and asks before anything is lost.
import { el, formatDateTime, formatSize } from "./dom.js";
import { request } from "./api.js";
import { action, check, chip, failure, flash, head, loading, note, row, select, sheet, stack, sub } from "./studio.js";

const PATH = "/api/local/work-copies";
const send = (part, body = {}) => request(PATH + "/" + part, { method: "POST", body });
const copyPath = (id, part) => encodeURIComponent(id) + "/" + part;
const STATES = { in_use: ["In use"], kept: ["Kept", "warn"], finished: ["Finished", "ok"], other: ["Not from Eva"] };

export function names(list, count) {
  const rest = count - list.length;
  return [...list, ...(rest > 0 ? ["and " + rest + " more"] : [])];
}

// The button in Work. It says how many copies were finished when Eva last looked.
export function copiesButton() {
  const button = el("button", { class: "btn sm quiet", type: "button", text: "Work copies", on: { click: () => workCopies() } });
  request(PATH + "/finished").then(({ count }) => {
    if (count) button.textContent = "Work copies (" + count + " finished)";
  }).catch(() => {});
  return button;
}

function contents(copy) {
  const part = (label, items, count) => count ? el("details", {}, el("summary", { text: label + " (" + count + ")" }),
    el("ul", { class: "work-copy-files" }, names(items, count).map((text) => el("li", { text })))) : null;
  return [part("Unsaved changes", copy.changed, copy.changed_count),
    part("Commits on no branch", copy.commits, copy.commits_count),
    part("Files that Git ignores", copy.ignored, copy.ignored_count),
    part("Files that tools can make again", copy.rebuilt, copy.rebuilt_count)];
}

const facts = (...parts) => sub(parts.filter(Boolean).join(" · "));

// What happens with finished copies. Every change is saved at once.
function cleanupChoice(saved) {
  const state = stack();
  let setting = saved;
  async function save(part) {
    try {
      setting = await send("cleanup", { ...setting, ...part });
      show();
    } catch (e) {
      state.replaceChildren(note(failure(e), "error"));
    }
  }
  const mode = select("Clean up finished work copies", [["off", "Off"], ["ask", "Ask me"], ["auto", "By itself"]], setting.mode, (value) => save({ mode: value }));
  const days = el("input", { class: "studio-input work-copy-days", type: "number", min: 0, max: 365, value: setting.days, attrs: { "aria-label": "Days after the session ended" } });
  days.addEventListener("change", () => save({ days: Math.trunc(Number(days.value)) || 0 }));
  const wait = [el("span", { text: "after" }), days, el("span", { text: "days" })];
  const branch = check("Also delete the merged branch", setting.remove_branch, (on) => save({ remove_branch: on }),
    "Only a local branch that the session made. Undo brings it back.");
  function show() {
    for (const part of wait) part.hidden = setting.mode !== "auto";
    state.replaceChildren(sub(setting.mode === "off" ? "Eva leaves finished copies and does not count them."
      : setting.mode === "ask" ? "Eva counts finished copies. You remove them."
        : "Eva looks every hour. If a branch is not merged here, it asks GitHub about the pull request through your gh tool."));
  }
  show();
  return el("section", { class: "work-copy-cleanup" }, 
    el("strong", { text: "Clean up finished work copies" }), row(mode, ...wait), state, branch);
}

export function workCopies(focusId = "") {
  const ui = sheet("Work copies", { size: "wide" });
  let pulls = false;

  async function read() {
    ui.body.replaceChildren(loading(pulls ? "Checking folders and pull requests…" : "Checking folders…"));
    try {
      show(await request(PATH + (pulls ? "?pulls=true" : "")));
    } catch (e) {
      ui.body.replaceChildren(note(failure(e), "error"), action("Try again", read));
    }
  }

  function show({ copies, others, removed, finished, cleanup, total_bytes: total }) {
    const first = (copy) => (copy.id === focusId ? 2 : copy.state === "finished" ? 1 : 0);
    copies.sort((a, b) => first(b) - first(a) || b.size_bytes - a.size_bytes);
    const unmerged = copies.some((copy) => copy.state === "kept" && !copy.reason && copy.branch);
    ui.body.replaceChildren(...[
      el("p", { text: "A session can work in its own copy of a project. A copy is finished when its session has ended, nothing in it would be lost, no program uses it, and its work is merged. Eva keeps every other copy until you remove it." }),
      cleanupChoice(cleanup),
      copies.length ? head(formatSize(total) + " in " + copies.length + (copies.length === 1 ? " copy" : " copies"),
        unmerged && !pulls && action("Check pull requests", () => { pulls = true; read(); }),
        finished.count > 0 && removeFinished(copies.filter((copy) => copy.state === "finished")))
        : note("Eva has no work copies on this computer."),
      finished.count > 0 && sub("Removing the finished " + (finished.count === 1 ? "copy" : "copies") + " frees " + formatSize(finished.bytes) + "."),
      ...copies.map(copyRow),
      ...(others.length ? [head("Made by something else"), sub("Eva never removes these."), ...others.map(otherRow)] : []),
      ...(removed.length ? [head("Removed"), sub("Undo works while Git still has the last commit. Files that were in no commit do not come back."), ...removed.map(removedRow)] : []),
    ].filter(Boolean));
  }

  function removeFinished(list) {
    const button = action("Remove finished (" + list.length + ")", () => removeAll(list, button), "primary");
    return button;
  }

  // Finished copies go without a question, because Undo brings them back.
  async function removeAll(list, button) {
    button.disabled = true;
    try {
      const done = await send("remove-finished", { ids: list.map((copy) => copy.id), pulls });
      const gone = done.removed.length;
      await read();
      if (done.kept.length) {
        ui.body.prepend(note(done.kept.length + (done.kept.length === 1 ? " copy stays: " : " copies stay: ") + done.kept[0].reason, "warn"));
      }
      if (gone) {
        const one = gone === 1 ? { label: "Undo", run: () => undo(done.removed[0].id) } : null;
        flash((gone === 1 ? "Work copy removed. " : gone + " work copies removed. ") + "Freed " + formatSize(done.freed_bytes) + ".", one);
      }
    } catch (e) {
      ui.body.prepend(note(failure(e), "error"));
      button.disabled = false;
    }
  }

  async function undo(id) {
    try {
      const { text } = await send(copyPath(id, "undo"));
      await read();
      flash(text);
    } catch (e) {
      ui.body.prepend(note(failure(e), "error"));
    }
  }

  function copyRow(copy) {
    const ask = stack();
    const remove = copy.state === "in_use" ? null
      : copy.state === "finished" ? action("Remove", () => removeAll([copy], remove))
        : action("Remove", () => confirm(copy, ask, remove), "danger");
    return el("section", { class: "work-copy", attrs: { "data-work-copy": copy.id, "data-state": copy.state } },
      row(el("strong", { text: copy.title || copy.id }), chip(...STATES[copy.state]), chip(formatSize(copy.size_bytes)), remove),
      facts(copy.project_name, copy.branch, copy.ended_at ? "ended " + formatDateTime(copy.ended_at) : copy.created_at && "started " + formatDateTime(copy.created_at)),
      el("p", { text: copy.why }), ...contents(copy), sub(copy.folder), ask);
  }

  const otherRow = (copy) => el("section", { class: "work-copy" },
    row(el("strong", { text: copy.title }), chip(...STATES.other)), facts(copy.project_name, copy.branch), sub(copy.folder));

  const removedRow = (gone) => el("section", { class: "work-copy", attrs: { "data-removed-copy": gone.id } },
    row(el("strong", { text: gone.title }), chip(formatSize(gone.size_bytes)),
      gone.can_undo ? action("Undo", () => undo(gone.id)) : sub("Git no longer has its last commit.")),
    facts(gone.project_name, gone.branch && gone.branch + (gone.branch_removed ? " (deleted too)" : ""), "removed " + formatDateTime(gone.removed_at)));

  function confirm(copy, ask, remove) {
    remove.disabled = true;
    const lost = copy.reason ? "This deletes the folder. " + copy.reason + " You cannot get back what is only in this folder."
      : "This deletes the folder. Git holds everything in it" + (copy.rebuilt_count ? ", except files that tools can make again." : ".");
    const back = () => { ask.replaceChildren(); remove.disabled = false; remove.focus(); };
    const yes = action("Remove this copy", async () => {
      yes.disabled = true;
      try {
        await send(copyPath(copy.id, "remove"), { stamp: copy.stamp });
        flash("Work copy removed.");
        await read();
      } catch (e) {
        ask.replaceChildren(note(failure(e), "error"), action("Check again", read));
      }
    }, "danger");
    ask.replaceChildren(note(lost, "warn"), row(yes, action("Keep it", back)));
    yes.focus();
  }
  read();
}
