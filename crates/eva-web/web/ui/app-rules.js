// What an app may do: three rows, Reads, Changes, and Deletes, sends or pays. Each says Allow, Ask or Off, and
// opens to its single tools with the same three words. Eva sorts the tools and saves each press at once.
import { announce, el } from "./dom.js";
import { icon } from "./components.js";
import { request } from "./api.js";
import { action, chip, failure, flash, note, sheet, stack, sub } from "./studio.js";

// Changing the connection never submits the draft or resumes a tool call.
export function slackAccess(account, readOnly, changed) {
  const panel = sheet("Slack access", { center: true });
  const errors = stack();
  panel.body.append(
    el("strong", { text: account.label }),
    el("p", { text: readOnly
      ? "Read only. Enable Slack write tools to send messages. This affects everyone using this connection. Existing rules may allow actions without asking."
      : "Write tools are enabled. Check the rules for sending in Tools if a message is still blocked." }),
    sub("The Slack app needs chat:write. After adding this permission in Slack, reinstall the app and invite its bot to the channel."),
    sub("Changing access resets tool sharing with other programs. It won’t send or retry a message."),
    errors);
  const save = action(readOnly ? "Enable Slack writes" : "Switch to read only", async () => {
    save.disabled = true;
    try {
      await request("/api/local/plugins/accounts/" + encodeURIComponent(account.id), { method: "PUT", body: { read_only: !readOnly } });
    } catch (error) {
      errors.replaceChildren(note(failure(error), "error"));
      save.disabled = false;
      return;
    }
    panel.close();
    changed();
    flash(readOnly ? "Slack write tools enabled. Ask again when ready to send." : "Slack is read-only for new turns.");
  }, "primary");
  panel.foot.append(action("Cancel", panel.close), save);
}

const WORDS = [["allow", "Allow"], ["ask", "Ask"], ["off", "Off"]];
const path = (account, part) => "/api/local/plugins/" + encodeURIComponent(account) + "/" + part;
export const count = (n, one, many = one + "s") => n + " " + (n === 1 ? one : many);

export const readRules = account => request(path(account, "tools"));
export const saveRules = (account, body) => request(path(account, "access"), { method: "POST", body });
export const saveProgram = (account, program, on) => request(path(account, "program"), { method: "POST", body: { program, on } });

export const toolCount = report => report.groups.reduce((n, g) => n + g.tools.length, 0);

/** What an app does alone and when it asks, in one sentence. */
export function inShort(report) {
  if (report.fixed) return report.fixed;
  const by = rule => report.groups.filter(g => g.rule === rule).map(g => g.id);
  const alone = by("allow"), asks = by("ask"), off = by("off");
  const list = words => words.length < 2 ? words.join("") : words.slice(0, -1).join(", ") + " and " + words.at(-1);
  const does = { reads: "reads", changes: "changes things", danger: "deletes, sends or pays" };
  const noun = { reads: "reading", changes: "changes", danger: "deleting, sending or paying" };
  if (off.length === 3) return "All its tools are off.";
  if (alone.length === 3) return "All tool groups are set to Allow. Some tools can still require approval.";
  if (asks.length === 3) return "It asks before each step.";
  const parts = [alone.length && list(alone.map(id => does[id])) + " alone",
    asks.length && "asks before " + (asks.length === 2 && asks[0] === "changes" ? "changes" : list(asks.map(id => noun[id])))].filter(Boolean);
  return "It " + parts.join(" and ") + "." + (off.length ? " " + list(off.map(id => noun[id])).replace(/^./, c => c.toUpperCase()) + (off.length === 1 && off[0] !== "changes" ? " is off." : " are off.") : "");
}

/** The one press that lets a pasted server do what only looks. */
export function letItLook(report) {
  const reads = report.groups.find(g => g.id === "reads"), asks = reads?.rule === "ask" ? reads.tools.filter(t => t.rule === "ask").length : 0;
  return !asks ? "" : asks === 1 ? "Let the one tool that only looks run" : "Let the " + asks + " tools that only look run";
}

/** What a row says. When Eva knows the tools and all do the same, that is it. */
const saysOf = (row, listed) => listed && row.tools.length && row.tools.every(t => t.rule === row.tools[0].rule) ? row.tools[0].rule : row.rule;

/** "5 tools, 3 on Allow, 1 off": how many there are, and those that do not do what their row says. */
function factsOf(row, says) {
  if (!row.tools.length) return "No tools";
  const parts = WORDS.filter(([id]) => id !== says).map(([id, word]) => {
    const n = row.tools.filter(t => t.rule === id && !t.fresh).length;
    return n && (n === row.tools.length && n > 1 ? "all " : n + " ") + (id === "off" ? "off" : "on " + word);
  });
  return [count(row.tools.length, "tool"), ...parts].filter(Boolean).join(", ");
}

function choice(label, value, pick) {
  const box = el("div", { class: "app-rule", attrs: { role: "group", "aria-label": label } });
  box.append(...WORDS.map(([id, text]) => el("button", { type: "button", text,
    attrs: { "data-rule": id, "aria-pressed": String(id === value) }, on: { click: () => id !== value && pick(id) } })));
  return box;
}

/** `changed` hears of each saved press. The rows keep what is open while the page redraws. */
export function appRules(first, { changed = () => {} } = {}) {
  let report = first;
  const opened = new Set(), marks = new Map(), described = new Set();
  const node = el("div", { class: "studio app-rules", attrs: { "data-app-rules": first.account_id } });
  const status = stack();

  async function save(body, back) {
    status.replaceChildren();
    try {
      report = await saveRules(report.account_id, body);
      if (back) flash("Saved.", { label: "Undo", run: () => save(back) });
    } catch (e) {
      status.replaceChildren(note(failure(e), "error"));
    }
    draw();
    changed(report);
  }

  // A tool that is new or was changed asks until the person has seen it here.
  async function open(row) {
    const shown = opened.has(row.id);
    if (shown) { opened.delete(row.id); for (const tool of row.tools) marks.delete(tool.name); }
    else opened.add(row.id);
    const fresh = shown ? [] : row.tools.filter(t => t.fresh);
    for (const tool of fresh) marks.set(tool.name, tool.fresh);
    draw();
    if (!fresh.length) return;
    try {
      report = await saveRules(report.account_id, { seen: Object.fromEntries(fresh.map(t => [t.name, t.print])) });
      draw();
      changed(report);
    } catch { /* They go on asking, and stay marked. */ }
  }

  function toolRow(tool) {
    const mark = marks.get(tool.name) || tool.fresh;
    // A tool that does what its row says has no choice of its own.
    const pick = rule => save({ tools: { [tool.name]: rule === tool.follows ? null : rule } }, { tools: { [tool.name]: tool.own } });
    const about = el("details", { class: "app-tool-about", open: described.has(tool.name),
      on: { toggle: () => about.open ? described.add(tool.name) : described.delete(tool.name) } },
    el("summary", {}, el("span", { text: tool.title }), mark && chip(mark === "new" ? "New" : "Changed", "warn"), tool.note && sub(tool.note)),
    tool.summary && el("p", { text: tool.summary }), el("code", { text: tool.name }));
    return el("li", { attrs: { "data-rule-of": "tool:" + tool.name } }, about, choice(tool.title, tool.rule, pick));
  }

  function groupRow(row) {
    const shown = opened.has(row.id), some = row.tools.length > 0, says = saysOf(row, report.listed);
    const fresh = row.tools.filter(t => t.fresh), word = fresh.some(t => t.fresh === "changed") ? " new or changed" : " new";
    // What the person chose one by one comes back too.
    const own = Object.fromEntries(row.tools.filter(t => t.own && t.own === t.rule).map(t => [t.name, t.own]));
    return el("section", { attrs: { "data-rule-of": row.id } },
      el("div", { class: "app-rule-line" },
        el("button", { type: "button", class: "app-rule-open", disabled: !some, attrs: { "aria-expanded": String(shown) }, on: { click: () => open(row) } },
          icon("chevron"), el("span", {}, el("strong", { text: row.label }), sub(factsOf(row, says))),
          fresh.length > 0 && !shown && chip(fresh.length + word, "warn")),
        choice(row.label, says, rule => save({ groups: { [row.id]: rule } }, { groups: { [row.id]: row.rule }, tools: own }))),
      shown && some && el("ul", { class: "app-tools" }, row.tools.map(toolRow)));
  }

  // The control that was in use is drawn again too.
  const PARTS = ["[data-rule=allow]", "[data-rule=ask]", "[data-rule=off]", "summary", ".app-rule-open"];
  function draw() {
    const active = node.contains(document.activeElement) && document.activeElement;
    const of = active && active.closest("[data-rule-of]")?.dataset.ruleOf, part = active && PARTS.find(part => active.matches(part));
    node.replaceChildren(el("div", { class: "app-rule-rows" }, report.groups.map(groupRow)), status);
    if (of && part) [...node.querySelectorAll("[data-rule-of]")].find(row => row.dataset.ruleOf === of)?.querySelector(part)?.focus({ preventScroll: true });
  }
  draw();
  return {
    node,
    /** A newer list of Eva. What is open stays open. */
    show(next) { report = next; draw(); },
    async letLook() {
      await save({ groups: { reads: "allow" } });
      announce(inShort(report));
    },
    now: () => report,
  };
}
