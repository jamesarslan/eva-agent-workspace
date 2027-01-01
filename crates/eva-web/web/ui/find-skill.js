// Skills from the public hubs: under an answer that looked for one, and on the Skills page. Eva has read and
// checked each one already. Everything a maker wrote is shown as text. Adding happens only with a press here.
import { el, announce } from "./dom.js";
import { request, usesBrowserAccess } from "./api.js";
import { action, chip, failure, head, list, loading, note, row, select, send, sheet, stack, sub } from "./studio.js";
import { writeSkill } from "./view-market.js";

const several = (n, one, many = one + "s") => n + " " + (n === 1 ? one : many);
const few = names => names.length > 4 ? names.slice(0, 3).join(", ") + " and " + (names.length - 3) + " more" : list(names);

// What it holds, in one line: only text, or also programs that stay out.
export function contents(item) {
  const { scripts, others, omitted, documents, programs } = item;
  const held = scripts.length ? "Instructions and " + several(scripts.length, "script") + " (" + few(scripts.map(s => s.split("/").pop())) + "). Eva leaves the scripts out, so steps that need them do not work."
    : omitted == null ? "Instructions. Eva could not see whether scripts or other files belong to it."
    : omitted > others ? "Instructions. Eva left " + several(omitted, "file") + " out, and scripts may be among them."
    : (documents > 1 ? "Only instructions, " + documents + " documents." : "Only instructions.");
  return [held, others ? several(others, "other file") + (others === 1 ? " stays" : " stay") + " out." : "",
    programs.length ? "Uses these commands: " + few(programs) + "." : ""].filter(Boolean).join(" ");
}

const source = item => /^https:\/\/(github\.com|skills\.sh|clawhub\.ai)\//.test(item.link)
  ? el("a", { href: item.link, target: "_blank", rel: "noreferrer noopener", text: item.source + " ↗" }) : sub(item.source);

export function skillRow(item, buttons) {
  return el("article", { class: "found-skill", attrs: { "data-found-skill": item.id } },
    row(el("strong", { text: item.name }), source(item), item.link && sub(item.licence ? "Licence: " + item.licence : "No licence named")),
    el("p", { text: item.about }), sub(contents(item)),
    el("div", { class: "found-check" + (item.serious ? " bad" : "") }, ...item.says.map(text => el("span", { text }))),
    row(...buttons));
}

// The whole text, before anything is added.
function read(market, item, add) {
  const ui = sheet(item.name, { size: "wide" });
  ui.body.append(loading("Opening the text…"));
  market("found", { id: item.id }).then(({ files, installed, summary }) => {
    const names = Object.keys(files).sort((a, b) => (b === "SKILL.md") - (a === "SKILL.md") || a.localeCompare(b));
    const text = el("pre", { class: "market-document", tabIndex: 0, text: files["SKILL.md"] });
    const other = installed && installed.digest !== summary.digest;
    ui.body.replaceChildren(el("p", { text: item.about }), sub(contents(item)),
      other ? note("Your library has another skill with this name. " + (item.link ? "To replace it, search for it on the Skills page and choose Review." : "Ask for another name for this one."), "warn") : "",
      names.length > 1 ? select("Document", names.map(n => [n, n]), "SKILL.md", n => { text.textContent = files[n]; text.scrollTop = 0; }) : "", text);
    if (add && !other) ui.foot.append(action(add.label, () => { ui.close(); add.run(); }, "primary"));
  }, e => ui.body.replaceChildren(note(failure(e), "error")));
  ui.foot.append(action("Close", ui.close, "quiet"));
}

// `place`: { agent, name }. `data`: { query, items, problems, project }. Without items nobody has searched yet.
export function skillCard({ text, data }, place) {
  const message = /^chat\/([1-9][0-9]*)$/.exec(place.key)?.[1];
  const market = (op, args) => request("/api/market", {
    method: "POST", redirect: "error", body: { op, ...args },
    headers: { "X-Eva-Agent": "active", ...(message ? { "X-Eva-Skill-Card": message } : {}) },
  });
  const box = el("section", { class: "studio connect-box skill-box", attrs: { "aria-label": "Skills for this" } });
  const { query, project } = data;
  const targets = [project && ["project", project.id, "this project", project.name], ["agent", place.agent, place.name, place.name]].filter(Boolean);
  let [target] = targets, items = data.items, problems = data.problems || [], held = {}, notes = {};
  const to = () => ({ [target[0]]: target[1] });
  const has = item => held[item.id]?.to.includes(target[0] + ":" + target[1]);

  async function change(item, op) {
    notes = { [item.id]: loading(op === "add" ? "Adding " + item.name + "…" : "Taking it back…") };
    draw();
    try {
      const done = await market(op, { id: item.id, to: to() });
      const said = op === "add" ? item.name + " is added for " + done.label + ". It counts from the next message."
        : done.label + " no longer has " + item.name + ". It stays in your library.";
      notes = { [item.id]: note(said, "ok") };
      announce(said);
    } catch (e) { notes = { [item.id]: note(failure(e), "error") }; }
    await look();
  }
  // After a reload, and after each press: who has them now.
  async function look() {
    try { held = (await market("holders", { ids: (items || []).map(i => i.id) })).items; } catch { /* The next press shows the refusal. */ }
    draw();
  }
  async function search() {
    box.replaceChildren(loading("Searching the public hubs for “" + query + "”…"));
    try { ({ items, problems } = await market("find", { query })); } catch (e) {
      return box.replaceChildren(note(failure(e), "error"), row(action("Try again", search, "primary")));
    }
    announce(items.length ? several(items.length, "skill") + " found." : "No skill found.");
    draw();
  }

  function draw() {
    if (!items) {
      box.replaceChildren(el("strong", { text: "A skill could help here" }), sub(text),
        row(action("Search the public hubs for “" + query + "”", search, "primary")), sub("Only these words go to GitHub, ClawHub and skills.sh."));
      return;
    }
    const missing = problems.length ? sub("Not everything could be asked. " + problems.join(" ")) : "";
    if (!items.length) {
      if (usesBrowserAccess()) {
        box.replaceChildren(el("strong", { text: "No skill about “" + query + "” found" }), missing,
          sub("Ask " + place.name + " to try different search words."));
        return;
      }
      box.replaceChildren(el("strong", { text: "No skill about “" + query + "” found" }), missing,
        sub("Ask " + place.name + " to write one. It looks at what the task needs and shows you the draft."),
        row(action("Write it yourself", () => writeSkill("", undefined, query, { key: "for " + query }))));
      return;
    }
    const rows = items.map(item => {
      const add = { label: "Add for " + target[2], run: () => change(item, "add") };
      return stack(skillRow(item, item.serious ? [chip("Eva does not add this one", "warn"), action("Read it", () => read(market, item), "quiet")]
        : has(item) ? [chip("Added for " + target[2], "ok"), action("Read it", () => read(market, item), "quiet"), action("Take it back", () => change(item, "take"), "quiet")]
          : [action(add.label, add.run, "primary"), action("Read it", () => read(market, item, add), "quiet")]), notes[item.id] || "");
    });
    box.replaceChildren(row(el("strong", { text: "Skills about “" + query + "”" }),
      targets.length > 1 && select("Add for", targets.map(t => [t[0], (t[0] === "project" ? "For the project " : "For ") + t[3]]), target[0], kind => {
        target = targets.find(t => t[0] === kind);
        notes = {};
        draw();
      })), ...rows, missing);
  }
  draw();
  if (items?.length) void look();
  return box;
}

// On the Skills page: the same rows. Review opens the page's own preview, where it is installed.
export function hubResults(query, { review, more }) {
  const box = stack();
  const search = action("Search the public hubs for “" + query + "”", async () => {
    box.replaceChildren(loading("Searching the public hubs for “" + query + "”…"));
    try {
      const { items, problems } = await send("/api/market", { op: "find", query });
      box.replaceChildren(head("From the public hubs", chip(String(items.length))),
        ...(items.length ? items.map(item => skillRow(item, [action("Review", () => review(signal => send("/api/market", { op: "found", id: item.id }, signal)))]))
          : [note("No skill about “" + query + "” found.")]),
        problems.length ? sub("Not everything could be asked. " + problems.join(" ")) : "",
        row(action("Browse skill hubs", more, "quiet")));
      announce(items.length ? several(items.length, "skill") + " found." : "No skill found.");
    } catch (e) { box.replaceChildren(note(failure(e), "error"), row(search)); }
  }, "primary");
  box.append(row(search), sub("Only these words go to GitHub, ClawHub and skills.sh."));
  return box;
}
