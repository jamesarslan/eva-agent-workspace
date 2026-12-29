// Parts of an open Work session: its name, its end, its waiting messages, the change an approval
// would make, and the Files, Changes and Terminal panels. Each part gets what it shows as arguments.
import { el, formatDateTime } from "./dom.js";
import { icon } from "./components.js";
import { request } from "./api.js";
import { filesPane } from "./project-pane.js";
import { attachPastedSecretGuard } from "./secrets.js";
import { isLong, lineCount } from "./approval-session.js";
import { action, chip, failure, field, flash, loading, nav, note, row, send, sheet, stack, sub } from "./studio.js";

const path = (id, part) => "/api/local/work-sessions/" + encodeURIComponent(id) + "/" + part;
const post = (id, part, body = {}) => request(path(id, part), { method: "POST", body });

export const sendHeldMessage = (id, item, guide = false) => post(id, "queue/" + encodeURIComponent(item) + (guide ? "/guide" : "/send"));

// ---------------------------------------------------------------------------
// Name, archive, delete, end
// ---------------------------------------------------------------------------

/** One question with one answer. `run` closes the dialog when it succeeds. */
function ask(title, lines, { yes, no = "Cancel", danger = false, run, content = null }) {
  const ui = sheet(title, { center: true });
  const problem = stack();
  const go = action(yes, async () => {
    go.disabled = true;
    problem.replaceChildren();
    try {
      await run();
      ui.close();
    } catch (e) {
      go.disabled = false;
      problem.replaceChildren(note(failure(e), "error"));
    }
  }, danger ? "danger" : "primary");
  ui.body.append(...lines.map((text) => el("p", { text })), ...(content ? [content] : []), problem);
  ui.foot.append(action(no, ui.close, "quiet"), go);
  return { ui, go };
}

export function renameSession(session, current, done) {
  const input = el("input", {
    class: "studio-input", type: "text", value: current, maxLength: 80,
    attrs: { "aria-label": "Session name", "data-session-name": "true" },
  });
  const bar = el("div", { class: "secret-paste-bar", hidden: true });
  attachPastedSecretGuard({ inputEl: input, barEl: bar });
  const { go } = ask("Rename session", [], {
    yes: "Save", content: stack(field("Name", input), bar),
    run: async () => {
      const result = await post(session.id, "rename", { title: input.value });
      done(result.session);
      flash("Session renamed.");
    },
  });
  input.addEventListener("keydown", (ev) => {
    if (ev.key !== "Enter" || ev.isComposing) return;
    ev.preventDefault();
    go.click();
  });
  input.select();
}

export function endSession(run) {
  ask("End this session?", ["You can read it later but not continue it. Messages that wait are removed."], {
    yes: "End session", no: "Keep open", danger: true, run,
  });
}

export async function archiveSession(session, archived, done) {
  try {
    await post(session.id, "archive", { archived });
    done();
    flash(archived ? "Session archived." : "Session is back in the list.",
      archived && { label: "Undo", run: () => archiveSession(session, false, done) });
  } catch (e) {
    flash(failure(e));
  }
}

export function deleteSession(session, title, done) {
  ask("Delete this session?", [
    "“" + title + "”",
    "Eva deletes the conversation and history it saved. You cannot get them back. The project folder and the agent’s own history stay.",
  ], {
    yes: "Delete session", danger: true,
    run: async () => {
      await post(session.id, "delete");
      done();
      flash("Session deleted.");
    },
  });
}

/** Rename always works. A session that still runs has to end or stop before it can be put away. */
export function sessionActions(session, title, { onRename, onGone }) {
  const closed = !session.live;
  return [
    action("Rename", () => renameSession(session, title, onRename), "quiet"),
    closed && action(session.archived ? "Put back" : "Archive",
      () => archiveSession(session, !session.archived, onGone), "quiet"),
    closed && action("Delete", () => deleteSession(session, title, onGone), "quiet"),
  ].filter(Boolean);
}

export function archivedSessions(titleOf, onChange) {
  const ui = sheet("Archived sessions", { size: "wide" });
  async function read() {
    ui.body.replaceChildren(loading("Reading sessions…"));
    try {
      const { sessions } = await request("/api/local/work-sessions?archived=true");
      ui.body.replaceChildren(...(sessions.length ? sessions.map(show) : [note("No archived sessions.")]));
    } catch (e) {
      ui.body.replaceChildren(note(failure(e), "error"), action("Try again", read));
    }
  }
  const changed = () => { onChange(); void read(); };
  function show(session) {
    const title = titleOf(session);
    return el("section", { class: "work-copy", attrs: { "data-archived-session": session.id } },
      row(el("a", { class: "link", href: "#/work/s/" + encodeURIComponent(session.id), text: title }),
        action("Put back", () => archiveSession(session, false, changed), "quiet"),
        action("Delete", () => deleteSession(session, title, changed), "quiet")),
      sub([session.project_name, formatDateTime(session.updated_at || session.created_at)].filter(Boolean).join(" · ")));
  }
  void read();
}

// ---------------------------------------------------------------------------
// Messages that wait
// ---------------------------------------------------------------------------

/** Whether a message waits for the person. One that OMP gets after the answer about its folder does not. */
export const onHold = (item) => Boolean(item.held && !item.goes_on);
export const waitingWord = (item) => item.deliveryUnknown ? "Unconfirmed" : onHold(item) ? "On hold" : ["steer", "next"].includes(item.mode) ? "Next" : "Queued";
export const canSteerQueued = item => item.id && !item.held && !item.goes_on && !item.sending &&
  ["next", "queue"].includes(item.mode) && !item.files?.length && item.message?.trim();

// A snapshot can replace the rows before the next animation frame redraws
// the buttons. Keep the click only for the same message and the same action.
export function currentQueueItem(queue, shown) {
  const row = queue.find(item => item === shown || (shown.id && item.id === shown.id));
  if (!row || row.sending || row.message !== shown.message || row.mode !== shown.mode) return null;
  if (onHold(shown)) return onHold(row) ? row : null;
  return canSteerQueued(shown) && canSteerQueued(row) ? row : null;
}

/** Stop holds what was waiting. Each message then says so and waits for the person. */
export function waitingMessages(queue, { onSend, onRemove, disabled, folder = false, onSteer, shortcut }) {
  const held = queue.filter(onHold).length;
  const first = onSteer && queue.find(canSteerQueued);
  const goes = folder ? queue.length - held : 0;
  const label = queue.some(item => item.deliveryUnknown) ? "Check the conversation before sending an unconfirmed message again."
    : goes ? (goes === 1 ? "Your message goes on" : "Your messages go on") + " after your answer about the folder." : held === 1 ? "1 message waits. It goes first when you send another."
    : held ? held + " messages wait. They go first when you send another." : "";
  return [
    label && el("p", { class: "work-queue-held", text: label }),
    ...queue.map((item, index) => el("span", {
      class: "work-queue-chip",
      attrs: { "data-queue-index": String(index), "data-queue-mode": item.mode || "queue", "data-queue-held": String(Boolean(item.held)) },
    },
    el("span", { class: "work-queue-chip-mode", text: item.sending ? "Sending…" : waitingWord(item) }),
    el("span", { class: "work-queue-chip-text", text: item.message || "", title: item.message || "" }),
    item.files?.length ? el("span", { class: "work-queue-chip-files", title: item.files.map((file) => file.name).join(", ") },
      icon("attach"), item.files.length === 1 ? item.files[0].name : item.files.length + " files") : null,
    onSteer && canSteerQueued(item) ? el("button", {
      class: "btn sm work-queue-steer", type: "button", text: "Send now",
      title: "Give this message to the agent between steps and continue this turn.",
      attrs: { "aria-label": "Send now: " + item.message, "data-queue-interrupt": item.id },
      on: { click: () => onSteer(item) },
    }) : null,
    item === first ? el("kbd", {
      class: "kbd", text: "Enter", hidden: !shortcut, attrs: { "data-queue-shortcut": item.id },
      title: "Send this queued message now when the message box is empty",
    }) : null,
    onHold(item) && !item.sending ? el("button", {
      class: "btn sm", type: "button", text: "Send now", disabled,
      attrs: { "data-queue-send": item.id, "aria-label": "Send now: " + (item.message || "") },
      on: { click: () => onSend(item) },
    }) : null,
    el("button", {
      class: onHold(item) ? "btn sm quiet" : "work-queue-chip-remove", type: "button", text: onHold(item) ? "Remove" : "×",
      disabled: Boolean(item.sending),
      attrs: { "aria-label": "Remove queued message: " + (item.message || ""), "data-queue-remove": String(index) },
      on: { click: () => onRemove(item, index) },
    }))),
  ].filter(Boolean);
}

// ---------------------------------------------------------------------------
// The change behind an approval
// ---------------------------------------------------------------------------

/** `text` is the proposed content or edit. Long text starts closed, so the answer buttons stay near. */
export function changeReview(text, { diff = false, open } = {}) {
  const short = !isLong(text), lines = lineCount(text);
  return el("details", { class: "work-change-review", open: open ?? short },
    el("summary", { text: "Review change" + (short ? "" : " · " + lines + (lines === 1 ? " line" : " lines")) }),
    el("pre", { class: "work-approval-cmd", tabIndex: 0 }, diff ? diffLines(text) : text || "(empty file)"));
}

// ---------------------------------------------------------------------------
// Files, Changes, Terminal
// ---------------------------------------------------------------------------

function changesPane(project, session, openFile) {
  const box = stack();
  const list = stack();
  let pending, closed = false;
  const read = async (body) => {
    pending?.abort();
    pending = new AbortController();
    const signal = pending.signal;
    try {
      const data = await send("/api/agents/project-files", { project: project.id, session: session.id, changes: true, path: [], ...body }, signal);
      return closed || signal.aborted ? null : data;
    } catch (e) {
      if (!closed && !signal.aborted) list.replaceChildren(note(failure(e), "error"), row(action("Show the list", show, "quiet")));
      return null;
    }
  };
  async function show() {
    list.replaceChildren(loading("Asking Git…"));
    const data = await read({});
    if (!data) return;
    list.replaceChildren(...(data.files.length ? data.files.map((file) => {
      const name = file.path.join("/");
      return el("button", {
        type: "button", class: "agent-file-row work-change-row",
        on: { click: () => (file.change === "New" ? openFile(file.folder ? [...file.path, ""] : file.path) : showDiff(file)) },
      }, chip(file.change), el("span", { class: "mono", text: name }));
    }) : [sub("Nothing changed since the last commit.")]));
    if (data.hidden) list.append(sub(data.hidden + (data.hidden === 1 ? " private or hidden item is" : " private or hidden items are") + " not named here."));
    if (data.more) list.append(note("This list is limited. Use your own Git tool to see all changes."));
  }
  async function showDiff(file) {
    list.replaceChildren(loading("Comparing…"));
    const data = await read({ path: file.path.slice(0, -1), file: file.path.at(-1) });
    if (!data) return;
    list.replaceChildren(
      row(action("All changes", show, "quiet", "up"), el("strong", { class: "mono", text: file.path.join("/") })),
      el("pre", { class: "work-code-pre work-diff" }, ...diffLines(data.diff)));
  }
  box.append(row(sub("Files that differ from the last commit. This includes changes made outside the session."),
    action("Refresh", show, "quiet", "refresh")), list);
  void show();
  return { box, dispose() { closed = true; pending?.abort(); } };
}

/** One element for each line, marked as added or removed. Git's file header is left out. */
export function diffLines(text) {
  const at = text.startsWith("diff --git") ? text.indexOf("\n@@") : -1;
  const lines = text.slice(at + 1).replace(/\n$/, "").split("\n");
  return lines.map((line) => el("span", {
    text: line + "\n",
    attrs: { "data-line": line.startsWith("@@") ? "place" : line.startsWith("+") ? "added" : line.startsWith("-") ? "removed" : "same" },
  }));
}

/** The three panels share one place under the session details. Closed, they load nothing. */
export function sessionPanels(slot, openTerminal) {
  let tab = "", pane = null, session = null, project = null;
  const body = el("div", { class: "work-panel-body" });
  const close = () => { pane?.dispose?.(); pane = null; };
  function show(next, file = null) {
    close();
    tab = next === tab && !file ? "" : next;
    draw();
    body.replaceChildren();
    if (!tab) return;
    pane = tab === "files" ? filesPane({ ...project, session: session.id }, file)
      : tab === "changes" ? changesPane(project, session, (path) => show("files", path))
        : openTerminal({ name: project.name, folder: session.cwd, key: "work:" + session.id });
    body.append(pane.box);
    slot.scrollIntoView({ block: "nearest" });
  }
  function draw() {
    slot.replaceChildren(
      el("div", { class: "work-side-head" }, el("h2", { class: "work-side-title", text: "Folder" })),
      nav([["files", "Files"], ["changes", "Changes"], ["terminal", "Terminal"]], tab, (key) => {
        show(key);
        slot.querySelector('.studio-nav [aria-pressed="true"]')?.focus({ preventScroll: true });
      }, "Session folder"),
      body);
  }
  return {
    sync(nextSession, nextProject) {
      const usable = nextSession && nextProject && !nextSession.sandbox_enabled && !nextProject.sandbox_enabled;
      slot.hidden = !usable;
      if (!usable) return close();
      const same = session?.id === nextSession.id && project?.id === nextProject.id;
      session = nextSession;
      project = nextProject;
      if (!same) { tab = ""; close(); draw(); body.replaceChildren(); }
    },
    /** What the Files list reads, or nothing when it is not here. */
    where: () => (slot.hidden || !session ? null : { project: project.id, session: session.id, root: session.cwd }),
    /** Open one file of the folder, for an answer that names it. */
    open: (file) => show("files", file),
    /** The agent wrote or ran something, so the list may be old. */
    changed: () => pane?.renew?.(),
    dispose: close,
  };
}
