// Keeps Work easy to pick up again: what is left, and a handover.
// Eva builds every fact on the server. Nothing here asks a model or changes a project.
import { el, announce, formatDateTime } from "./dom.js";
import { request } from "./api.js";
import { download } from "./agent-transfer.js";
import { action, failure, field, flash, head, loading, note, sheet, stack, sub } from "./studio.js";
import { names, workCopies } from "./work-copies.js";

const sessionPath = (id, part) => "/api/local/work-sessions/" + encodeURIComponent(id) + "/" + part;

// Short lines. Without a task list the page says nothing about tasks, and `tasks` leaves them out
// where the list itself stands.
export function leftLines(left, tasks = Boolean(left.reported_at)) {
  const line = (label, items, none) => el("div", { attrs: { "data-left": label } }, el("dt", { text: label }),
    el("dd", {}, items.length ? items.map((text) => el("span", { text })) : el("span", { class: "work-left-none", text: none })));
  return el("dl", { class: "work-left" },
    tasks ? [
      line(left.done_count ? "Done (" + left.done_count + ")" : "Done", names(left.done, left.done_count), "No finished tasks yet."),
      line(left.left_count ? "Left (" + left.left_count + ")" : "Left", names(left.left, left.left_count), "No open tasks."),
    ] : null,
    tasks || left.waiting.length ? line("Waiting for you", left.waiting, "Nothing.") : null,
    line("Next", [left.next], ""));
}

// One card per open session. The caller asks for a refresh whenever something it shows changed.
export function leftCard(slot, sessionId, working) {
  let timer, dead = false, shown = "";
  const read = async () => {
    const left = await request(sessionPath(sessionId, "left")).catch(() => null);
    if (dead || !slot.isConnected) return;
    // In a live session, the waiting card and task list already show what runs or waits.
    const active = working();
    slot.hidden = !left || (active && !left.work_copy);
    const next = JSON.stringify([active, left]);
    if (!left || next === shown) return;
    shown = next;
    const at = left.reported_at && formatDateTime(left.reported_at);
    if (active && left.work_copy) {
      slot.replaceChildren(
        el("p", { class: "work-copy-kept", text: left.work_copy }),
        el("button", { class: "btn sm", type: "button", text: "Review work copies", on: { click: () => workCopies(sessionId) } }));
      return;
    }
    slot.replaceChildren(
      el("div", { class: "work-side-head" }, el("h2", { class: "work-side-title", text: "What is left" }),
        at && el("span", { class: "work-side-count", text: "Tasks reported " + at })),
      leftLines(left, false));
    if (left.work_copy) {
      slot.append(el("p", { class: "work-copy-kept", text: left.work_copy }),
        el("button", { class: "btn sm", type: "button", text: "Review work copies", on: { click: () => workCopies(sessionId) } }));
    }
  };
  return {
    refresh() {
      clearTimeout(timer);
      timer = setTimeout(read, 400);
    },
    stop() {
      dead = true;
      clearTimeout(timer);
    },
  };
}

// Eva fills in the facts. The three fields are the only part a person or the agent writes.
export async function createHandover(session, { canAsk, onAsk, onContinue }) {
  const ui = sheet("Create handover", { size: "wide" });
  ui.body.replaceChildren(loading("Collecting the facts…"));
  let draft;
  try {
    draft = await request(sessionPath(session.id, "handover"));
  } catch (e) {
    ui.body.replaceChildren(note(failure(e), "error"));
    return;
  }
  const input = (value, rows) => el("textarea", { class: "studio-input", rows, maxLength: 8000, value });
  const goal = input(draft.notes.goal, 3), decisions = input(draft.notes.decisions, 3), next = input(draft.notes.next, 2);
  const preview = el("pre", { class: "agent-export", tabIndex: 0, attrs: { "aria-label": "Handover preview" } });
  const status = stack();
  let current = draft, checked = true, timer, turn = 0;

  const save = action("Save file", () => {
    download(current.file_name, current.text);
    flash("Handover saved to your downloads.");
  });
  const open = session.project_id && action("Start a new session with it", () => {
    ui.close();
    onContinue("Continue this work. Read the handover first and check the current files before changing anything.\n\n" + current.text);
  }, "primary");
  function show() {
    preview.textContent = current.text;
    status.replaceChildren(...(current.hidden
      ? [note("Eva hid text that looks like a password, key or token. Check the preview before you share it.", "warn")] : []));
    for (const button of [save, open]) if (button) button.disabled = !checked;
  }
  async function check() {
    const mine = ++turn;
    try {
      const seen = await request(sessionPath(session.id, "handover"), {
        method: "POST", body: { goal: goal.value, decisions: decisions.value, next: next.value },
      });
      if (mine !== turn) return;
      current = seen;
      checked = true;
      show();
    } catch (e) {
      if (mine === turn) status.replaceChildren(note(failure(e), "error"));
    }
  }
  for (const box of [goal, decisions, next]) {
    box.addEventListener("input", () => {
      // Never save text that has not been through the scan.
      checked = false;
      turn++;
      show();
      clearTimeout(timer);
      timer = setTimeout(check, 350);
    });
  }
  const from = draft.notes_from === "agent" ? "The agent wrote these three fields in its last answers. Change them if needed."
    : "Goal starts with your first message. Add what you decided and what must stay paused.";
  const ask = canAsk && action("Ask the agent to write these", async () => {
    ask.disabled = true;
    try {
      await onAsk(draft.ask);
      ui.close();
      flash("Asked the agent. Open Create handover again after it answers.");
    } catch (e) {
      ask.disabled = false;
      status.replaceChildren(note(failure(e), "error"));
    }
  });
  ui.body.replaceChildren(
    el("p", { text: "Give this to another agent or person so they can continue. Eva wrote the facts from what it saved. " + from }),
    field("Goal", goal), field("Decisions", decisions, "What was decided, and what must stay paused."), field("Next safe step", next),
    ...(ask ? [ask] : []), status, head("Preview"), preview);
  ui.foot.replaceChildren(sub("It includes folder paths on this computer."), save, open || "");
  show();
  announce("Handover ready to review");
}
