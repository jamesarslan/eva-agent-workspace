// An offline-first library. The only network requests outside Eva follow
// an explicit Browse or Search action. Never render remote markup or icons.
import { el } from "./dom.js";
import { fetchLocalPlugins, request } from "./api.js";
import { action, check, chip, failure, field, flash, head, link, loading, nav, note, row, select,
  send, sheet, stack, sub, svgNode } from "./studio.js";
import { openDraft, takeDraft } from "./drafts.js";
import { hubResults } from "./find-skill.js";
import { fileChanges } from "./text-diff.js";
import { ownSkills } from "./own-skills.js";

const sources = [
  ["OpenAI", "openai/skills", "skills/.curated", "Coding, documents and design"],
  ["Anthropic", "anthropics/skills", "skills", "Creative tools and authoring"],
  ["Hermes", "NousResearch/hermes-agent", "skills", "Agent workflows and automation"],
  ["OpenClaw", "openclaw/openclaw", "skills", "Apps, media and utilities"],
  ["Vercel", "vercel-labs/agent-skills", "skills", "Front ends and deployment"],
  ["Inference optimisation","sybil-solutions/inference-optimisation-skill","","Performance and local models"],
];
const titles = {
  "project-orientation": "Explore a project", "parallel-review": "Parallel review",
  "compare-models": "Compare models", "browser-check": "Browser checks",
  "inbox-triage": "Inbox triage", "daily-brief": "Daily briefing",
  "handoff-notes": "Handoff notes", "connection-check": "Connection checks",
  "research-brief": "Research brief", "session-supervision": "Monitor sessions",
  "work-planning": "Plan a team", "memory-care": "Organize memory",
  "video-work": "Work with video",
};
const title = (s) => titles[s.name] || s.name;
const market = (op, args = {}, signal) => send("/api/market", { op, ...args }, signal);
const day = (iso) => new Date(iso).toLocaleString();
// Reads the market again when it is the page on screen.
let refreshShown = () => {};

// How to continue an unfinished skill. Library and Suggestions open these forms too, on other pages.
export const skillDrafts = {
  skill: draft => writeSkill("", draft.held?.afterInstall, "", { draft }),
  "skill-edit": draft => editSkill(draft.data.skill, "", draft),
  "skill-import": draft => importDoc(draft),
};
const keptNote = (kept, draft) => kept && !draft ? sub("Your unfinished text is back. Cancel discards it.") : "";

// The list of agents may have changed since the panel opened, so read it again.
async function putBack(digest, version) {
  const now = await market("inspect", { digest });
  return market("restore", { digest, stamp: now.stamp, version });
}

// Lightweight local illustrations. Each drawing is a different sampled
// surface, rendered in one path. No network fonts, analytics or image loads.
function art(i) {
  const shape = i % 8;
  const svg = svgNode("svg", { viewBox: "0 0 360 134", preserveAspectRatio: "xMidYMid slice", "aria-hidden": "true", class: "market-art art-" + shape });
  const point = (u, v) => {
    const { sin, cos, PI } = Math, t = u * 2 * PI, a = v * 2 * PI;
    const ring = 49 + 21 * cos(t);
    switch (shape) {
      case 0: return [120 * (v - .5) + 32 * sin(t) * sin(7 * v), 39 * cos(t) - 25 * sin(6 * v)];
      case 1: return [1.32 * ring * cos(a), .5 * ring * sin(a) + 21 * sin(t)];
      case 2: return [(v - .5) * 195, 43 * sin(2 * a + u * 3) * cos(t / 3) + 18 * sin(4 * a + t)];
      case 3: return [90 * sin(t) * cos(a / 2), 34 * sin(2 * t + a) + 19 * sin(t)];
      case 4: return [80 * (v - .5) + 44 * Math.sign(cos(t)) * Math.sqrt(Math.abs(cos(t))), 36 * sin(t) - 38 * (v - .5)];
      case 5: return [62 * cos(a) * sin(t / 2), 54 * cos(t / 2) + 10 * sin(3 * a) * sin(t / 2)];
      case 6: return [(48 + 28 * cos(t)) * cos(a * 2), 35 * sin(t) + 22 * cos(a * 3)];
      default: return [96 * (u - .5) + 49 * cos(a), 23 * sin(a + t) + 31 * cos(t)];
    }
  };
  let line = "";
  for (let r = 0; r <= 36; r++) for (let k = 0; k <= 84; k++) {
    const [x,y] = point(k/84, r/36);
    line += (k ? "L" : "M") + x.toFixed(1) + " " + y.toFixed(1);
  }
  svg.append(svgNode("path", { d: line, fill: "none", stroke: "currentColor", "stroke-width": ".68", transform: "translate(180 67) rotate(-13)" }));
  return svg;
}

function sourceLink(item) {
  if (!/^https:\/\/(github\.com|skills\.sh|clawhub\.ai)\//.test(item.link)) return sub(item.source);
  return el("a", { href: item.link, target: "_blank", rel: "noreferrer noopener", text: item.source + " ↗" });
}
function preview(fileRequest, refresh) {
  const controller = new AbortController();
  const panel = sheet("Skill details", { size: "wide", onClose: () => controller.abort() });
  const { body, foot, close, name } = panel;
  const cancel = action("Close", close, "quiet");
  foot.append(cancel);
  const load = async () => {
    body.replaceChildren(loading("Opening skill…"));
    try {
      const result = await fileRequest(controller.signal);
      if (!panel.dialog.open) return;
      const { summary: skill, files, token, installed, versions = [] } = result;
      const update = installed && installed.digest !== skill.digest;
      name.textContent = title(skill);
      const short = /^[a-f0-9]{40}$/.test(skill.version) ? skill.version.slice(0, 10) : skill.version;
      const doc = el("pre", { class: "market-document", tabIndex: 0, text: files["SKILL.md"] });
      const names = Object.keys(files).sort((a,b) => a === "SKILL.md" ? -1 : b === "SKILL.md" ? 1 : a.localeCompare(b));
      const picker = select("Document", names.map(n => [n,n]), "SKILL.md", n => { doc.textContent = files[n]; doc.scrollTop = 0; });
      const status = el("div", { role: "status" });
      const excluded = skill.omitted == null ? "Only SKILL.md is included." :
        skill.omitted ? skill.omitted + " other files are excluded, including any programs." : "All listed documents are included.";
      body.replaceChildren(row(sourceLink(skill), short && chip(short), chip(skill.builtin ? "Built in" : token ? "Preview" : "Installed")),
        el("p", { text: skill.description }),
        skill.builtin ? "" : note(excluded + " Some instructions may need separate apps or commands. Review the source and license before use.", "warn"),
        update ? head("Changes from your installed version") : "",
        update ? fileChanges(installed.files, files) : "",
        head("Documents", chip(names.length)), names.length > 1 && picker || sub("SKILL.md"), doc,
        el("details", { class: "studio-details" }, el("summary", { text: "Version and SHA-256" }), sub(skill.version || "Local file"), el("code", { text: skill.digest })),
        versions.length ? history(skill, files, versions, status) : "", status);
      const assign = () => { close(); window.location.hash = "#/agents?skill=" + encodeURIComponent(skill.key); };
      if (token && installed && !update) {
        status.append(note("This version is already installed."));
        foot.replaceChildren(cancel);
      } else if (token) {
        const save = action(update ? "Replace installed version" : "Install locally", async () => {
          save.disabled = true;
          try {
            if (update) {
              const done = await market("replace", { token, digest: installed.digest, stamp: installed.stamp, acknowledged: true });
              refresh();
              return replaced(done, title(skill) + " is updated" + (installed.agents.length ? " for " + installed.agents.join(", ") : "") + ".");
            }
            await market("install", { token, digest: skill.digest, acknowledged: true });
            close(); refresh();
            flash("Installed " + title(skill) + ". Enable it in an agent’s skills.");
          } catch (e) { save.disabled = false; status.replaceChildren(note(failure(e), "error")); }
        }, "primary");
        save.disabled = true;
        body.append(check("I reviewed these documents", false, value => save.disabled = !value,
          !update ? "The skill stays off until you choose an agent. Its instructions can influence what that agent does." :
            installed.agents.length ? "Used by " + installed.agents.join(", ") + ". They get this version in their next message. The version you have now stays in Earlier versions." :
              "The version you have now stays in Earlier versions."));
        foot.replaceChildren(cancel, save);
      } else {
        const remove = action("Remove", () => {
          const yes = action("Remove skill", async () => {
            yes.disabled = true;
            try {
              await market("remove", { digest: skill.digest, stamp: result.stamp });
              close(); refresh(); flash("Skill removed from the library and assigned agents.");
            } catch (e) { status.replaceChildren(note(failure(e), "error")); yes.disabled = false; }
          }, "danger");
          const earlier = versions.length ? " Its earlier versions are removed too." : "";
          const impact = result.agents?.length ? "It will also be disabled for " + result.agents.join(", ") + "." : "No agents use this skill.";
          status.replaceChildren(note("Remove " + title(skill) + " from your library? " + impact + earlier + " Saved chats will stay.", "warn"));
          foot.replaceChildren(cancel, yes);
          body.scrollTop = body.scrollHeight;
        }, "danger");
        const change = skill.builtin
          ? action("Make your own copy", () => { close(); copySkill(skill, files["SKILL.md"]); })
          : action("Edit skill", () => { close(); editSkill(skill, files["SKILL.md"]); });
        foot.replaceChildren(skill.builtin ? cancel : remove, change, action("Choose agent", assign, "primary"));
      }
    } catch (e) {
      if (panel.dialog.open) body.replaceChildren(note(failure(e), "error"), action("Try again", load));
    }
  };
  function replaced({ summary, undo }, message) {
    const status = el("div", { role: "status" });
    const back = action("Undo", async () => {
      back.disabled = true;
      try {
        await putBack(summary.digest, undo);
        refresh(); close();
        flash(title(summary) + " is back to the version you had before.");
      } catch (e) { back.disabled = false; status.replaceChildren(note(failure(e), "error")); }
    });
    body.replaceChildren(note(message, "ok"), sub("The version you had before is saved in Earlier versions."), row(back), status);
    body.scrollTop = 0;
    foot.replaceChildren(action("Done", close, "primary"));
  }
  function history(skill, files, versions, status) {
    return el("details", { class: "studio-details market-versions" }, el("summary", { text: "Earlier versions · " + versions.length }),
      ...versions.map(version => {
        const changes = stack();
        const restore = action("Put this version back", async () => {
          restore.disabled = true;
          try {
            const done = await putBack(skill.digest, version.id);
            refresh();
            replaced(done, title(skill) + " uses the version from before " + day(version.replaced_at) + ".");
          } catch (e) { restore.disabled = false; status.replaceChildren(note(failure(e), "error")); }
        });
        const compare = action("Compare", () => {
          if (changes.childElementCount) { changes.replaceChildren(); compare.textContent = "Compare"; return; }
          changes.replaceChildren(sub("What changes if you put it back:"), fileChanges(files, version.files));
          compare.textContent = "Hide changes";
        }, "quiet");
        return stack(row(el("strong", { text: "Used until " + day(version.replaced_at) }), sub(version.source), compare, restore), changes);
      }));
  }
  void load();
}

function editSkill(skill, text, draft = null) {
  const kept = draft || takeDraft("skill-edit", skill.digest);
  const panel = sheet("Edit " + title(skill), { size: "wide" });
  const body = el("textarea", { class: "studio-input mono", rows: 18, value: kept?.data.text ?? text });
  const reviewed = () => { panel.draft.done(); panel.close(); refreshShown(); };
  panel.body.append(sub("Keep the name in the first lines. You review the changes before Eva uses them."), keptNote(kept, draft),
    field("Instructions", body));
  panel.foot.append(action("Cancel", panel.cancel, "quiet"), action("Review changes", () => {
    if (!body.value.trim()) { body.focus(); return; }
    preview(signal => market("edit", { digest: skill.digest, body: body.value }, signal), reviewed);
  }, "primary"));
  panel.draft = openDraft("skill-edit", { key: skill.digest, label: "Edit " + title(skill), root: panel.dialog, restored: !!kept,
    snapshot: () => ({ skill: { digest: skill.digest, name: skill.name }, text: body.value }) });
  body.focus();
}

function copySkill(skill, text) {
  writeSkill(text.replace(/^---\n[\s\S]*?\n---\n+/, ""), undefined, "my-" + skill.name, { key: "copy " + skill.name, summary: skill.description,
    intro: "Eva’s starter skills stay as they are. Change this copy, then choose it for an agent in place of the original." });
}

// Reviewed from Suggestions. The draft holds the whole new SKILL.md.
export function improveSkill(digest, text, afterReplace) {
  preview(signal => market("edit", { digest, body: text }, signal), afterReplace);
}

function publicShelf(refresh, preset = null) {
  let tab = preset ? "repo" : "sources";
  let controller;
  const panel = sheet("Skill hubs", { size: "wide", onClose: () => controller?.abort() });
  const result = stack();
  const status = stack();
  const repo = el("input", { class: "studio-input", placeholder: "owner/repository", maxLength: 255, value: preset?.[1] || "" });
  const folder = el("input", { class: "studio-input", placeholder: "Optional folder", maxLength: 400, value: preset?.[2] || "" });
  const query = el("input", { class: "studio-input", type: "search", placeholder: "Try markdown or design", maxLength: 120 });
  let results = [];
  const draw = (q = "") => {
    const matches = results.filter(x => [x.name,x.detail,x.source].join(" ").toLowerCase().includes(q.toLowerCase()));
    result.replaceChildren(...matches.map(item => {
      const review = action("Review", () => preview(signal => market("review", { item: item.item }, signal), refresh));
      return el("article", { class: "studio-line" }, stack(el("strong", { text: item.name }), sub(item.detail), sourceLink(item)), review);
    }));
    if (!matches.length) result.append(note("No matching skill documents. Try another search or folder."));
  };
  const lookup = async (target, args) => {
    controller?.abort();
    const ticket = controller = new AbortController();
    result.replaceChildren(loading(target === "browse" ? "Reading the public folder…" : "Searching " + (args.hub === "skills" ? "skills.sh" : "ClawHub") + "…"));
    status.replaceChildren();
    try {
      const response = await market(target, args, ticket.signal);
      if (ticket.signal.aborted) return;
      results = response.items;
      const filter = el("input", { type: "search", class: "studio-input", placeholder: "Filter results", attrs: { "aria-label": "Filter results" } });
      filter.oninput = () => draw(filter.value.trim());
      status.replaceChildren(head(results.length + " results", response.cached && chip("Cached")), filter);
      draw();
    } catch (e) {
      if (!ticket.signal.aborted) result.replaceChildren(note(failure(e), "error"));
    }
  };
  function render() {
    controller?.abort();
    const repoTab = tab === "repo";
    const sourceTab = tab === "sources";
    const menu = nav([["sources","Collections"],["repo","GitHub"],["clawhub","ClawHub"],["skills","skills.sh"]], tab, key => { tab = key; render(); });
    const form = el("form", { class: "studio-stack" });
    if (sourceTab) {
      form.append(sub("Select a public collection to read its file list from GitHub."),
        ...sources.map(entry => {
          const [name,id,path,detail] = entry;
          return el("div", { class: "studio-line" }, stack(el("strong", { text: name }), sub(detail), sub(id)),
            action("Browse", () => {
              repo.value = id; folder.value = path; tab = "repo"; render(); formSubmit();
            }));
        }));
    } else {
      form.append(repoTab ? field("Public GitHub repository",repo) : field("Search " + (tab === "skills" ? "skills.sh" : "ClawHub"), query),
        repoTab ? field("Folder", folder) : sub("A review opens the exact publisher and version, when available."),
        sub(repoTab ? "Only the public repository and folder go to GitHub." :
          tab === "skills" ? "Your search goes to skills.sh. A review reads public files from GitHub." : "Your search goes to ClawHub. Eva downloads only SKILL.md when you review a result."),
        el("button", { class: "studio-action primary", type: "submit", text: repoTab ? "Browse repository" : "Search" }));
      form.onsubmit = ev => { ev.preventDefault(); formSubmit(); };
    }
    status.replaceChildren(); result.replaceChildren();
    panel.body.replaceChildren(menu, form, status, result);
    panel.body.scrollTop = 0;
  }
  function formSubmit() {
    if (tab === "repo") void lookup("browse", { repo: repo.value.trim(), folder: folder.value.trim() });
    else void lookup("search", { hub: tab, query: query.value.trim() });
  }
  render();
  if (preset) formSubmit();
  panel.foot.append(sub("Community skills require review."), action("Done", panel.close));
}

// Converting a conversation into guidance is a deliberate edit. No hidden
// generation request, and the installed skill still needs agent approval.
// `key` tells one starting text from another, so each keeps its own draft.
export function writeSkill(seed = "", afterInstall = () => refreshShown(), suggestedName = "",
  { summary: suggestedSummary = "", intro = "", key = "new", draft = null } = {}) {
  const kept = draft || takeDraft("skill", key);
  intro ||= kept?.data.intro;
  const panel = sheet("Create a skill", { size:"wide" });
  const title = el("input",{class:"studio-input",placeholder:"review-release-notes",maxLength:64});
  const summary = el("input",{class:"studio-input",placeholder:"When should an agent use this skill?",maxLength:360});
  const body = el("textarea",{class:"studio-input",rows:15,placeholder:"Describe the steps and how to verify the result."});
  if(suggestedName) title.value=suggestedName.toLowerCase().replace(/[^a-z0-9]+/g,"-").slice(0,64).replace(/^-|-$/g,"");
  body.value = seed;
  summary.value = suggestedSummary;
  if (kept) [title.value,summary.value,body.value] = [kept.data.name,kept.data.summary,kept.data.steps];
  const status = stack(keptNote(kept, draft));
  panel.body.append(sub(intro || (seed
    ? "This draft starts with a saved answer. Replace specific details with reusable steps and remove private information."
    : "Write reusable instructions for your agents. Keep passwords, private details and keys out of skills.")),
    field("Skill name",title,"Use lowercase letters, numbers and dashes."),
    field("Description",summary),field("Instructions",body),status);
  panel.draft = openDraft("skill",{key:draft?.key || key,label:"Create a skill",root:panel.dialog,restored:!!kept,
    snapshot:()=>({name:title.value,summary:summary.value,steps:body.value,intro}),held:()=>({afterInstall})});
  panel.foot.append(action("Cancel",panel.cancel,"quiet"),action("Review skill",()=>{
    const name=title.value.trim(),description=summary.value.trim(),steps=body.value.trim();
    if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(name) || name.length>64) {
      status.replaceChildren(note("Choose a short name like release-review."));title.focus();return;
    }
    if (!description || !steps) {
      status.replaceChildren(note("Add a description and instructions."));
      (description?body:summary).focus();return;
    }
    const source="---\nname: "+name+"\ndescription: "+JSON.stringify(description)+"\n---\n\n"+steps+"\n";
    preview(signal=>market("paste",{body:source},signal),()=>{panel.draft.done();panel.close();afterInstall();});
  },"primary"));
  title.focus();
}

function importDoc(draft = null) {
  const kept = draft || takeDraft("skill-import");
  const panel = sheet("Import SKILL.md", { center: true });
  const input = el("input", { class: "studio-input", type: "file", accept: ".md,text/markdown" });
  const body = el("textarea", { class: "studio-input mono", rows: 11,
    placeholder: "---\nname: project-check\ndescription: Check the project’s release notes.\n---\nCompare the recorded changes with the release notes." });
  body.value = kept?.data.text || "";
  const error = stack(keptNote(kept, draft));
  input.onchange = async () => {
    const file = input.files[0];
    if (!file) return;
    if (file.size > 131072) { input.value = ""; error.replaceChildren(note("Choose a text file under 128 KB.", "error")); return; }
    try { body.value = await file.text(); error.replaceChildren(); }
    catch { error.replaceChildren(note("The document could not be opened.", "error")); }
  };
  panel.body.append(sub("Choose a Markdown document or paste instructions. Keep passwords and keys out of skills."),
    field("Local document",input), field("Instructions",body),error);
  panel.draft = openDraft("skill-import",{label:"Import SKILL.md",root:panel.dialog,restored:!!kept,snapshot:()=>({text:body.value})});
  panel.foot.append(action("Cancel",panel.cancel,"quiet"),action("Review",()=>{
    if (!body.value.trim()) { body.focus(); return; }
    const source = body.value;
    preview(signal=>market("paste",{body:source},signal),()=>{ panel.draft.done(); panel.close(); refreshShown(); });
  },"primary"));
}

function reviewLibrary(refresh) {
  const request = new AbortController();
  const panel = sheet("Review library", { size: "wide", onClose: () => request.abort() });
  const { body, foot, close } = panel;
  foot.append(action("Close",close,"quiet"),link("View usage","#/usage"));
  let filter = "all";
  const size = bytes => bytes < 1024 ? bytes + " B" : bytes < 1048576 ?
    (bytes / 1024).toFixed(1) + " KB" : (bytes / 1048576).toFixed(1) + " MB";
  async function load() {
    body.replaceChildren(loading("Checking saved skills…"));
    try {
      const { items, capacity } = await market("health", {}, request.signal);
      if (!panel.dialog.open) return;
      const unused = s => s.usage.unused, free = s => !s.usage.agents.length;
      const bytes = items.reduce((t,s)=>t+s.usage.bytes,0);
      const review = s => preview(signal=>market("inspect",{digest:s.digest},signal),()=>{refresh();load();});
      function draw() {
        const rows = items.filter(s=>filter==="all" || (filter==="idle"?unused(s):free(s)));
        const outcomes = ({ done, failed, stopped, corrected }) => [done && done + " finished", failed && failed + " failed",
          stopped && stopped + " stopped", corrected && corrected + " corrected"].filter(Boolean).join(" · ");
        rows.sort((a,b)=>Number(free(b))-Number(free(a)) || a.usage.reads-b.usage.reads || a.name.localeCompare(b.name));
        body.replaceChildren(head("Installed skills",chip(items.length+" of "+capacity),chip(size(bytes))),
          sub("Counts show successful Eva Native skill reads over the last 90 days. Sizes cover saved packages. Built-in skills are kept separately."),
          sub("Results show how the messages ended in which an agent opened the installed version. Corrected means your next message read like a correction."),
          nav([["all","All",items.length],["free","Unassigned",items.filter(free).length],
            ["idle","Unused for 60 days",items.filter(unused).length]],filter,key=>{filter=key;draw();},"Filter skills"),
          ...(rows.length ? rows.map(s=>{
            const { reads, last, agents, bytes, results }=s.usage;
            return el("div",{class:"market-usage-row"},stack(row(el("strong",{text:s.name}),unused(s) && chip("Unused for 60 days")),
              sub(agents.length ? agents.join(", ") : "No assigned agents"),
              sub((reads ? reads+" read"+(reads===1?"":"s")+" · Last read "+last+" UTC" : "No reads in 90 days")+" · "+size(bytes)),
              outcomes(results) && sub("Results: "+outcomes(results))),
              action("Review",()=>review(s)));
          }) : [sub(items.length ? "No skills match this filter." : "Your library has no installed skills.")]),
          sub("Review each skill before removing it. Chats and saved memories stay in place."));
      }
      draw();
    } catch (e) {
      if (panel.dialog.open) body.replaceChildren(note(failure(e),"error"),action("Try again",load));
    }
  }
  load();
}

export function renderMarket(host, { openPlugin, openKit }) {
  if (host.querySelector(".market-page")) return;
  let section = "skills", bucket = "all", featured = 0, data, plugins, pluginError;
  const root = el("section", { class: "studio studio-page market-page" });
  host.replaceChildren(root);
  const titleBar = el("header", { class: "studio-mast" },
    stack(el("h1",{text:"Skills"}), sub("Teach your agents new things. Choose what each one may use in Agents.")),
    row(action("Review library",()=>reviewLibrary(refresh)),action("New skill",()=>writeSkill()),
      action("Import file",()=>importDoc()), action("Skill hubs",()=>publicShelf(refresh),"primary","plus")));
  const content = el("div", { class: "market-content" });
  const own = ownSkills();
  const tabs = el("div", { class: "market-toolbar" });
  const filter = el("input", { type: "search", class: "studio-input", attrs: { "aria-label": "Search the market" } });
  const jump = (key) => { section = key; bucket = "all"; filter.value = ""; tools(); draw(); };
  const browse = (s) => preview(signal => market("inspect",{digest:s.digest},signal),refresh);
  function tools() {
    filter.placeholder = section === "skills" ? "Search local skills" : "Search " + section;
    tabs.replaceChildren(nav([["skills","Skills",data.skills.length],["plugins","Plugins",plugins?.length],["kits","Kits",data.kits.length]],section,jump),
      filter,nav([["all","All"], [section === "kits" ? "included" : "installed", section === "plugins" ? "Connected" : section === "skills" ? "Installed" : "With skills"]],
        bucket,v=>{bucket=v;tools();draw();},"Show"));
  }
  function draw() {
    const phrase = filter.value.trim().toLowerCase();
    const matches = (...text) => text.join(" ").toLowerCase().includes(phrase);
    const groups = new Map();
    function add(category,item) {
      if (!groups.has(category)) groups.set(category,[]);
      groups.get(category).push(item);
    }
    const card = (name,label,description,status,click,i,tag) => el("button",{ type:"button",
      class:"market-card",on:{ click } },
      i >= 0 ? art(i) : null,
      el("span",{class:"market-copy"},sub(label),el("strong",{text:name}),sub(description),
        el("span",{class:"market-card-bottom"},chip(status,tag),el("span",{text:"↗",attrs:{"aria-hidden":true}}))));
    content.replaceChildren();
    if (section==="skills") {
      const library=data.skills.filter(s=>!s.builtin);
      if (bucket==="all") { content.append(own.root); own.show(phrase); }
      if (!phrase && bucket==="all") {
        const picks = data.skills.filter(s=>s.builtin);
        const pick = picks[featured % picks.length];
        if (pick) {
          const cycle = action("Next skill",()=>{featured=(featured+1)%picks.length;draw();content.querySelector(".market-next")?.focus({preventScroll:true});},"quiet market-next","forward");
          content.append(el("section",{class:"market-hero"},art(featured%picks.length),
            stack(el("span",{class:"market-kicker",text:"Eva starter skills   /   "+String(featured+1).padStart(2,"0")+" of "+String(picks.length).padStart(2,"0")}),
              el("h2",{text:title(pick)}),el("p",{text:pick.description}),
              row(action("Read skill",()=>browse(pick),"primary"),cycle))));
          content.append(head("Public collections",action("Browse skill hubs",()=>publicShelf(refresh),"quiet","forward")),
            el("div",{class:"market-hubs"},sources.map((entry,i)=>el("button",{type:"button",class:"market-hub", on:{click:()=>publicShelf(refresh,entry)}},
              el("span",{class:"hub-symbol art-"+i,text:["◉","A","✦","⌘","▲","≋"][i]}),
              el("strong",{text:entry[0]}),sub(entry[3])))));
        }
      }
      for (const [i,s] of [...library,...data.skills.filter(x=>x.builtin)].entries()) {
        if ((bucket==="installed"&&s.builtin)||!matches(title(s),s.name,s.source,s.description,s.category)) continue;
        add(s.category, card(title(s),s.source,s.description,s.builtin?"Built in":"Installed",()=>browse(s),s.builtin?data.skills.indexOf(s):i+1,s.builtin?"":"ok"));
      }
    } else if (section==="plugins") {
      if (!plugins) { content.append(pluginError ? note(pluginError,"error") : loading("Loading plugins…")); return; }
      for (const p of plugins) {
        const installed=p.accounts?.length>0||p.added;
        if ((bucket==="installed"&&!installed)||!matches(p.label,p.id,p.summary,p.category)) continue;
        add(p.category||"Apps",card(p.label,p.transport==="none"?"Setup guide":"Eva plugin",p.summary,installed?"Manage":"Set up",()=>openPlugin(p.id),-1,installed?"ok":""));
      }
    } else {
      data.kits.forEach((k,i)=>{
        if ((bucket==="included"&&!k.skills.length)||!matches(k.name,k.description,k.skills.map(x=>x.name)))return;
        add("Project kits",card(k.name,k.version,k.description,k.skills.length+" skills",()=>openKit(k.id),i,""));
      });
    }
    for (const [key,items] of groups) {
      content.append(head(key, chip(items.length)),el("div",{class:"market-grid"},items));
    }
    if (section==="skills" && phrase && bucket==="all") {
      if (!groups.size) content.append(note("No skill of yours matches “" + filter.value.trim() + "”."));
      content.append(hubs(filter.value.trim()));
    } else if (!groups.size) {
      content.append(section==="skills" && !phrase ? stack(note("No community skills installed. Explore a hub or import a local SKILL.md."),action("Browse skill hubs",()=>publicShelf(refresh))) :
        note("No results. Try another word or filter."));
    }
  }
  // Results stay while the same words stand in the field, also when the library is read again.
  let found = { words: "", node: null };
  function hubs(words) {
    if (found.words !== words) found = { words, node: hubResults(words, { review: request => preview(request, refresh), more: () => publicShelf(refresh) }) };
    return found.node;
  }
  filter.addEventListener("input",draw);
  async function refresh() {
    if (!data) root.replaceChildren(titleBar, loading("Opening your local library…"));
    try {
      data = await request("/api/market");
      if (!root.isConnected) return;
      root.replaceChildren(titleBar,tabs,content);
      tools(); draw();
    } catch (e) { root.replaceChildren(titleBar, note(failure(e),"error"), action("Try again",refresh)); }
  }
  refreshShown = () => { if (root.isConnected) void refresh(); };
  void refresh();
  fetchLocalPlugins().then(report=>{plugins=report.plugins||[];},e=>{pluginError=failure(e);}).finally(()=>{
    if (root.isConnected && data) { tools(); if(section==="plugins") draw(); }
  });
}
