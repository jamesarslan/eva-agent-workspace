// Skills that Eva writes and improves herself: the line under an answer, and
// the part of the Skills page where a person sees, undoes and locks them.
import { el } from "./dom.js";
import { request } from "./api.js";
import { action, chip, failure, flash, head, loading, note, row, select, send, sheet, stack, sub } from "./studio.js";
import { fileChanges } from "./text-diff.js";

const PATH = "/api/own-skills";
const act = (op, args) => send(PATH, { op, ...args });
const ask = params => request(PATH + "?" + new URLSearchParams(params));
const words = { on: "On", ask: "Ask me first", off: "Off" };
const meaning = {
  on: "After a correction, a wish or a problem it solved, Eva Native keeps the lesson in a skill of its own. You see each one and can undo it.",
  ask: "Eva Native writes the skill, and it waits here until you save it.",
  off: "Eva Native writes no skills. The ones below stay in use.",
};
const did = { created: "Written", changed: "Changed", file: "Supporting file changed", put_away: "Put away" };
const from = { chat: "in Chat", work: "in Work" };

function when(seconds) {
  const date = new Date(seconds * 1000), days = Math.floor((new Date().setHours(0, 0, 0, 0) - new Date(date).setHours(0, 0, 0, 0)) / 864e5);
  return days === 0 ? "today" : days === 1 ? "yesterday" : "on " + date.toLocaleDateString();
}
const about = c => (did[c.what] || "Changed") + " " + when(c.created) +
  (c.by === "person" ? " by you" : (c.by === "look_back" ? " after a look back" : "") + (from[c.place] ? " " + from[c.place] : ""));

// Every line on the screen that shows one change. A step on one place counts on all of them.
const lines = new Map();
function changed(change) {
  for (const known of lines.values()) known.forEach((c, i) => { if (c.id === change.id) known[i] = { ...c, ...change }; });
  document.dispatchEvent(new CustomEvent("own-skill", { detail: change }));
}

// What was learned, under an answer (`{message}`) or in a Work session (`{change}`).
// `text` is shown until Eva has read what became of it.
export function learnedLine(text, params) {
  const key = JSON.stringify(params), box = el("span", { class: "learned-lines", text });
  const draw = () => {
    if (lines.get(key)?.length) box.replaceChildren(...lines.get(key).map(one));
  };
  const heard = () => box.isConnected ? draw() : document.removeEventListener("own-skill", heard);
  document.addEventListener("own-skill", heard);
  if (lines.has(key)) draw();
  else ask(params).then(found => { lines.set(key, found.changes || [found.change]); draw(); }, () => {});
  return box;
}

function one(change) {
  const says = el("span", { attrs: { role: "status" } });
  const link = (label, click) => el("button", { class: "btn link sm chat-notice-link", type: "button", text: label,
    attrs: { "aria-label": label + " " + change.name }, on: { click } });
  const line = el("span", { class: "learned-line" }, change.line);
  if (change.state === "undone" || change.state === "discarded") {
    says.textContent = change.state === "undone" ? ". Undone." : ". Discarded.";
    line.append(says);
    return line;
  }
  if (change.what !== "put_away") line.append(link("See", () => seeChange(change.id)));
  if (change.state === "done") {
    const undo = link("Undo", async () => {
      undo.disabled = true;
      try { changed((await act("undo", { id: change.id })).change); }
      catch (e) { undo.disabled = false; says.textContent = " " + failure(e); }
    });
    line.append(undo);
  }
  line.append(says);
  return line;
}

// One change with its difference. A draft can be saved here.
export function seeChange(id) {
  const panel = sheet("What Eva learned", { size: "wide" });
  const status = stack();
  const close = action("Close", panel.close, "quiet");
  panel.foot.append(close);
  const load = async () => {
    panel.body.replaceChildren(loading("Opening the skill…"));
    try {
      const { change } = await ask({ change: id });
      if (!panel.dialog.open) return;
      const waits = change.state === "waiting";
      panel.name.textContent = change.name;
      panel.body.replaceChildren(row(chip("Written by Eva"), sub(waits ? "Waits for you" : about(change))),
        waits && change.reason ? note(change.reason, "warn") : "",
        fileChanges(change.before || {}, change.after || {}), status);
      const step = (label, op, done, kind) => {
        const button = action(label, async () => {
          button.disabled = true;
          try {
            const result = await act(op, { id });
            changed(result.change || { id, state: "discarded" });
            panel.close(); flash(done);
          } catch (e) { button.disabled = false; status.replaceChildren(note(failure(e), "error")); }
        }, kind);
        return button;
      };
      panel.foot.replaceChildren(close, ...(waits
        ? [step("Discard", "discard", "The draft is discarded.", "quiet"), step("Save skill", "accept", "Saved. Eva uses it from the next message on.", "primary")]
        : change.state === "done" ? [step("Undo", "undo", "Undone.", "")] : []));
    } catch (e) {
      if (panel.dialog.open) panel.body.replaceChildren(note(failure(e), "error"), action("Try again", load));
    }
  };
  void load();
}

// The whole text of a skill, and what changed in it.
function seeSkill(agent, name) {
  const panel = sheet(name, { size: "wide" });
  panel.foot.append(action("Close", panel.close, "quiet"));
  const load = async () => {
    panel.body.replaceChildren(loading("Opening the skill…"));
    try {
      const { skill, changes } = await ask({ agent, skill: name });
      if (!panel.dialog.open) return;
      const names = Object.keys(skill.texts).sort((a, b) => (b === "SKILL.md") - (a === "SKILL.md") || a.localeCompare(b));
      const doc = el("pre", { class: "market-document", tabIndex: 0, text: skill.texts["SKILL.md"] });
      panel.body.replaceChildren(row(chip("Written by Eva")), el("p", { text: skill.description }),
        names.length > 1 ? select("Document", names.map(n => [n, n]), "SKILL.md", n => { doc.textContent = skill.texts[n]; doc.scrollTop = 0; }) : "", doc,
        changes.length ? head("What changed") : "",
        ...changes.map(c => el("details", { class: "studio-details" },
          el("summary", { text: about(c) + (c.state === "undone" ? " · Undone" : c.state === "waiting" ? " · Waits for you" : "") }),
          c.what === "put_away" ? sub("The text stayed as it was.") : fileChanges(c.before || {}, c.after || {}))));
    } catch (e) {
      if (panel.dialog.open) panel.body.replaceChildren(note(failure(e), "error"), action("Try again", load));
    }
  };
  void load();
}

// The section on the Skills page. `show(phrase)` keeps the rows that match a search.
export function ownSkills() {
  const root = el("section", { class: "own-skills", attrs: { "aria-label": "Written by Eva" } });
  let data = null, phrase = "";
  async function refresh(message) {
    try { data = await request(PATH); draw(); if (message) flash(message); }
    catch (e) { root.replaceChildren(note(failure(e), "error"), action("Try again", () => refresh())); }
  }
  const step = (label, run, message, kind = "quiet") => {
    const button = action(label, async () => {
      button.disabled = true;
      try { const result = await run(); if (result.change) changed(result.change); await refresh(message); }
      catch (e) { button.disabled = false; flash(failure(e)); }
    }, kind);
    return button;
  };
  function skillRow(agent, s) {
    const of = { agent: agent.id, skill: s.name }, away = s.state === "put_away" || s.state === "resting";
    const used = s.used ? "Used " + (s.used === 1 ? "once" : s.used + " times") + " in 90 days" : "Not used yet";
    const buttons = [action("See", () => seeSkill(agent.id, s.name), "quiet")];
    if (away) buttons.push(step("Bring back", () => act("bring_back", of), s.name + " is in use again."));
    else {
      if (s.last && s.last.what !== "put_away") buttons.push(step("Undo last change", () => act("undo", { id: s.last.id }), "Undone."));
      buttons.push(s.locked ? step("Unlock", () => act("unlock", of), "Eva may improve it again.")
        : step("Lock", () => act("lock", of), "Eva leaves it as it is now."), step("Put away", () => act("put_away", of), s.name + " is put away. Its text is kept."));
    }
    buttons.forEach(b => b.setAttribute("aria-label", b.textContent + ": " + s.name));
    return el("div", { class: "market-usage-row" }, stack(
      row(el("strong", { text: s.name }), s.locked && chip("Locked"), s.state === "marked" && chip("Not used for " + s.idle + " days"),
        away && chip(s.state === "resting" ? "Put away after " + data.away_after + " days without use" : "Put away")),
      sub(s.description), sub([s.last && about(s.last), used, data.agents.filter(a => a.skills.length).length > 1 && agent.name].filter(Boolean).join(" · "))),
      row(...buttons));
  }
  function draw() {
    if (!data) return;
    const matches = (...texts) => texts.join(" ").toLowerCase().includes(phrase);
    const rows = data.agents.flatMap(a => a.skills.filter(s => matches(s.name, s.description)).map(s => [a, s]));
    const drafts = data.drafts.filter(d => matches(d.name, d.about));
    root.hidden = !!phrase && !rows.length && !drafts.length;
    const off = data.agents.filter(a => a.off).map(a => a.name);
    const choice = select("Eva learns by herself", Object.entries(words), data.mode, async mode => {
      try { await act("mode", { mode }); await refresh(); root.querySelector("select")?.focus(); }
      catch (e) { choice.value = data.mode; flash(failure(e)); }
    });
    root.replaceChildren(
      head("Written by Eva", rows.length > 0 && chip(rows.length)),
      phrase ? "" : el("div", { class: "own-skills-choice" }, el("label", {}, el("span", { text: "Eva learns by herself" }), choice), sub(meaning[data.mode])),
      phrase || !off.length ? "" : sub("Turned off for " + off.join(", ") + " under Agents, Memory."),
      ...drafts.map(d => el("div", { class: "market-usage-row" },
        stack(row(el("strong", { text: d.name }), chip(d.is_new ? "New, waits for you" : "Change, waits for you", "warn")), sub(d.about), sub(d.reason)),
        row(action("See", () => seeChange(d.id), "primary"), step("Discard", () => act("discard", { id: d.id }).then(() => ({ change: { id: d.id, state: "discarded" } })), "The draft is discarded.")))),
      ...rows.map(([agent, skill]) => skillRow(agent, skill)),
      rows.length || drafts.length || phrase ? "" : sub("Nothing yet. A skill appears here once Eva has learned something in Chat or Work."));
  }
  const heard = () => root.isConnected ? refresh() : document.removeEventListener("own-skill", heard);
  document.addEventListener("own-skill", heard);
  void refresh();
  return { root, show(text) { phrase = text; draw(); } };
}
