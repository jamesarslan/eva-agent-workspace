// Work deliberately starts with no plugins. A selection belongs to this open
// launch dialog and to one project. Changing the model, trust or another option
// keeps the picks, but Eva checks each one again before a session can use it.
import { el, clear } from "./dom.js";
import { icon } from "./components.js";
import { fetchWorkPlugins, saveWorkPlugins, currentSessionRevision } from "./api.js";

const MAX_ACCOUNTS = 4;
const MAX_TOOLS = 24;
const TOOL_NAME = /^(?:eva_|mcp__)([a-zA-Z0-9_-]+?)_([1-4])__([a-zA-Z0-9_-]+)$/;
const hint = text => el("p", { class: "hint", text });

// "list_pods on Test cluster" for the name Eva gave a plugin tool, or "" for any other tool.
export function workPluginTool(session, name) {
  const [, service, position, tool] = TOOL_NAME.exec(String(name || "")) || [];
  if (!tool) return "";
  const label = session?.omp_plugin_launch?.labels?.[Number(position) - 1];
  return tool + " on " + ((typeof label === "string" && label.trim()) || service);
}

// The position comes from the original registration. Older sessions
// recorded the OMP alias without a display label, or with the `mcp__` prefix
// that OMP now keeps for its own MCP servers.
export function workPluginLaunch(session) {
  const record = session?.omp_plugin_launch;
  if (session?.harness !== "omp" || !Array.isArray(record?.tools) ||
      !record.tools.length || record.tools.length > MAX_TOOLS) return null;
  const groups = new Map();
  for (const name of record.tools) {
    const parts = typeof name === "string" && name.length <= 64 && TOOL_NAME.exec(name);
    if (!parts) return null;
    const [, service, position, tool] = parts;
    const label = Array.isArray(record.labels) && record.labels[Number(position) - 1];
    const named = typeof label === "string" && label.trim();
    const unique = named && record.labels.indexOf(label) === record.labels.lastIndexOf(label);
    const key = service + "_" + position;
    if (!groups.has(key)) groups.set(key, { title: named ? label + " · " + service : service, tools: [] });
    groups.get(key).tools.push(unique ? tool : name);
  }
  const block = el("div", { class: "work-plugin-launch" },
    el("strong", { text: "Plugin tools at launch · " + record.tools.length }));
  for (const group of groups.values()) {
    block.append(el("div", {}, el("span", { text: group.title }),
      el("div", { class: "mono", text: group.tools.join(", ") })));
  }
  block.append(hint(record.full ? "Eva checks each call. A resumed session gets these tools again after a new check."
    : "Eva checks each call. Resuming a session does not restore plugin access."));
  return block;
}

const countTools = map => [...map.values()].reduce((n, tools) => n + tools.size, 0);
const plural = n => n + (n === 1 ? " plugin tool" : " plugin tools");

export function workPluginPicker({ onChange = null } = {}) {
  const box = el("details", { class: "work-plugins", id: "work-launch-plugins", hidden: true });
  const label = el("span", { text: "Choose plugin tools" });
  const title = el("summary", {}, label, icon("chevron"));
  const panel = el("div", { class: "work-plugins-body" });
  const status = hint("");
  status.setAttribute("role", "status");
  const groups = el("div", { class: "work-plugins-list" });
  const selected = new Map();
  // What the person picked in each project, before the current check confirms it.
  const picks = new Map();
  const names = new Map();
  const list = map => [...map].map(([account_id, tools]) => ({ account_id, tools: [...tools] }));
  const accounts = () => list(selected);
  const count = () => countTools(selected);
  const wanted = () => (loaded ? selected : picks.get(folder) || new Map());
  let scope = "", blocked = "", loaded = false, seq = 0, folder = "", dropped = [];
  let saved = [], revision = "", saving = false;
  const session = currentSessionRevision();
  let controller;
  // OMP's own sign-in keeps the whole agent unless the person wants only the picked tools.
  let reach = "full", canFull = false, last = null;
  const reachRadio = (value, text, about) => el("label", {},
    el("input", { type: "radio", name: "omp-reach", value, checked: value === reach,
      on: { change: () => { reach = value; const open = box.open; sync(last); box.open = open; } } }),
    el("span", {}, el("strong", { text }), el("small", { text: about })));
  const reachBox = el("div", { class: "omp-reach", hidden: true, attrs: { role: "radiogroup", "aria-label": "What OMP can use" } },
    reachRadio("full", "Full OMP + these tools", "Everything OMP can do, with your access choice."),
    reachRadio("only", "Only these tools", "OMP reads and edits files and uses your picks. No commands, helpers, advisor or worktree."));

  const manage = el("a", { class: "link", text: "Manage plugins", href: "#/plugins", target: "_blank",
    rel: "noopener noreferrer", attrs: { "aria-label": "Manage plugins in a new tab" } });
  const reset = el("button", { class: "btn sm quiet", type: "button", text: "Clear selection",
    on: { click: () => { selected.clear(); picks.delete(folder); dropped = []; update(); } } });
  const refresh = el("button", { class: "btn sm", type: "button", text: "Refresh",
    on: { click: () => load() } });
  const search = el("input", { type: "search", placeholder: "Find a tool", attrs: { "aria-label": "Find a project tool" },
    on: { input: () => update() } });
  const all = el("button", { class: "btn sm", type: "button", text: "Select shown", on: { click: () => {
    for (const input of visible()) {
      if (!selected.has(input.dataset.account)) selected.set(input.dataset.account, new Set());
      selected.get(input.dataset.account).add(input.value);
    }
    update();
  } } });
  const use = el("button", { class: "btn sm", type: "button", text: "Use saved list",
    on: { click: () => {
      if (session !== currentSessionRevision()) return;
      selected.clear();
      dropped = [];
      for (const row of saved) selected.set(row.account_id, new Set(row.tools));
      search.value = "";
      update();
    } } });
  const save = el("button", { class: "btn sm", type: "button", text: "Save for folder",
    on: { click: () => store(accounts()) } });
  const forget = el("button", { class: "btn sm quiet", type: "button", text: "Forget list",
    on: { click: () => store([]) } });
  const notice = hint("");
  notice.setAttribute("role", "status");
  const destination = hint("");
  panel.append(reachBox, destination,
    status, el("div", { class: "actions" }, search, all, reset), groups,
    el("div", { class: "actions" }, use, save, forget, refresh, manage), notice);
  box.append(title, panel);

  const visible = () => [...groups.querySelectorAll("label:not([hidden]) input")];
  async function store(choices) {
    if (saving || !loaded || !scope || session !== currentSessionRevision()) return;
    const ticket = seq;
    saving = true;
    update();
    try {
      const result = await saveWorkPlugins(JSON.parse(scope)[0], choices, revision);
      if (ticket !== seq || session !== currentSessionRevision()) return;
      if (typeof result?.revision !== "string" || Boolean(result.revision) !== Boolean(choices.length)) throw new Error();
      revision = result.revision;
      saved = choices;
      notice.textContent = saved.length ? "Saved. Choose Use saved list next time." : "Saved list removed.";
    } catch {
      if (ticket === seq) notice.textContent = "Couldn’t save. Refresh and check project access.";
    } finally {
      if (ticket === seq) { saving = false; update(); }
    }
  }

  function update() {
    const n = count(), kept = countTools(wanted());
    label.textContent = n ? plural(n) + " selected" + (selected.size > 1 ? " · " + selected.size + " accounts" : "") :
      !kept ? "Choose plugin tools" : blocked ? plural(kept) + " paused" :
        controller ? "Checking " + plural(kept) + "…" : plural(kept) + " not checked";
    const lost = countTools(new Map(dropped.map(row => [row, row.tools])));
    if (lost) label.textContent += " · " + lost + " removed";
    if (blocked && kept) status.textContent = blocked + " Your " + plural(kept) + (kept === 1 ? " comes" : " come") +
      " back when this changes. A session started now does not use " + (kept === 1 ? "it." : "them.");
    const inputs = groups.querySelectorAll("input");
    const total = inputs.length, sources = groups.childElementCount;
    if (loaded && sources) {
      status.textContent = total + (total === 1 ? " tool" : " tools") + " listed for " +
        sources + (sources === 1 ? " account." : " accounts.") +
        (total > MAX_TOOLS || sources > MAX_ACCOUNTS ?
          " Choose up to " + MAX_TOOLS + " tools across " + MAX_ACCOUNTS + " accounts." : "");
    }
    reset.hidden = !kept;
    search.hidden = total < 5;
    save.hidden = !n;
    forget.hidden = !revision;
    use.hidden = !saved.length;
    save.disabled = forget.disabled = saving;
    const filter = search.value.trim().toLowerCase();
    for (const input of inputs) {
      const match = input.value + " " + input.closest("fieldset").querySelector("legend").textContent;
      input.closest("label").hidden = !match.toLowerCase().includes(filter);
      const account = selected.get(input.dataset.account);
      input.checked = Boolean(account?.has(input.value));
      input.disabled = !input.checked && (n >= MAX_TOOLS || (!account && selected.size >= MAX_ACCOUNTS));
    }
    for (const group of groups.children) group.hidden = !group.querySelector("label:not([hidden])");
    const next = visible().filter(i => !i.checked);
    for (const input of reachBox.querySelectorAll("input")) input.checked = input.value === reach;
    all.hidden = !next.length || n + next.length > MAX_TOOLS ||
      new Set([...selected.keys(), ...next.map(i => i.dataset.account)]).size > MAX_ACCOUNTS;
    if (filter && !visible().length) status.textContent = "No matching tools.";
    onChange?.();
  }

  // Puts the picks back that this project, agent and model may still use, and says why others went.
  function recheck(shared) {
    const before = picks.get(folder) || new Map();
    const inputs = [...groups.querySelectorAll("input")];
    dropped = [];
    for (const [id, tools] of before) {
      const missing = new Set();
      for (const tool of tools) {
        const free = count() < MAX_TOOLS && (selected.has(id) || selected.size < MAX_ACCOUNTS);
        if (!free || !inputs.some(i => i.dataset.account === id && i.value === tool)) { missing.add(tool); continue; }
        if (!selected.has(id)) selected.set(id, new Set());
        selected.get(id).add(tool);
      }
      if (missing.size) dropped.push({ tools: missing, text: (names.get(id) || "An account") + ": " + [...missing].join(", ") +
        (shared.has(id) && allowedAccounts && !allowedAccounts.includes(id) ? " is not allowed for this agent." :
          " is no longer shared with OMP in this project.") });
    }
    if (dropped.length) notice.textContent = "Removed from your selection. " + dropped.map(row => row.text).join(" ");
    else if (before.size) notice.textContent = "Eva checked your tools again after the change.";
  }

  function accountTools(account) {
    const label = [account.label, account.service, account.read_only ? "Read only" : ""].filter(Boolean).join(" · ");
    const group = el("fieldset", {}, el("legend", { text: label }));
    for (const name of new Set(account.tools)) {
      if (typeof name !== "string" || !/^[a-zA-Z0-9_-]{1,64}$/.test(name)) continue;
      const check = el("input", { type: "checkbox", value: name, attrs: { "data-account": account.id } });
      check.addEventListener("change", () => {
        if (!group.isConnected) return;
        const tools = selected.get(account.id) || new Set();
        if (check.checked && count() < MAX_TOOLS && (tools.size || selected.size < MAX_ACCOUNTS)) tools.add(name);
        else tools.delete(name);
        if (tools.size) selected.set(account.id, tools);
        else selected.delete(account.id);
        update();
      });
      group.append(el("label", {}, check, el("span", { text: name })));
    }
    if (group.childElementCount > 1) groups.append(group);
  }

  function invalidate() {
    if (loaded) picks.set(folder, new Map([...selected].map(([id, tools]) => [id, new Set(tools)])));
    ++seq;
    controller?.abort();
    controller = null;
    loaded = false;
    saved = [];
    revision = search.value = notice.textContent = "";
    saving = false;
    selected.clear();
    clear(groups);
    update();
  }

  async function load() {
    invalidate();
    refresh.hidden = Boolean(blocked);
    if (blocked || !scope) {
      status.textContent = blocked;
      update();
      return;
    }
    const ticket = seq;
    controller = new AbortController();
    refresh.disabled = true;
    status.textContent = "Checking project access…";
    update();
    try {
      const data = await fetchWorkPlugins(JSON.parse(scope)[0], { signal: controller.signal });
      if (ticket !== seq || session !== currentSessionRevision()) return;
      if (!Array.isArray(data?.accounts)) throw new Error();
      const seen = new Set();
      for (const account of data.accounts) {
        if (typeof account?.id !== "string" || !account.id || seen.has(account.id) || !Array.isArray(account.tools)) throw new Error();
        seen.add(account.id);
        names.set(account.id, [account.label, account.service].filter(Boolean).join(" · "));
        if (!allowedAccounts || allowedAccounts.includes(account.id)) accountTools(account);
      }
      if (!groups.childElementCount) {
        status.textContent = data.reason || "Connect a project in Plugins, then share individual tools with OMP.";
      }
      revision = data.revision || "";
      if (revision) {
        const inputs = [...groups.querySelectorAll("input")];
        if (Array.isArray(data.saved) && data.saved.length && data.saved.length <= MAX_ACCOUNTS &&
            data.saved.flatMap(row => row.tools).length <= MAX_TOOLS &&
            data.saved.every(row => row.tools.every(name =>
              inputs.some(i => i.dataset.account === row.account_id && i.value === name)))) {
          saved = data.saved;
          use.textContent = "Use saved list · " + saved.flatMap(row => row.tools).length;
        } else notice.textContent = "The saved list is unavailable. Check project access or save a new list.";
      }
      recheck(seen);
      loaded = true;
    } catch {
      if (ticket !== seq) return;
      clear(groups);
      status.textContent = countTools(wanted()) ?
        "Couldn’t check your tools. Refresh, or clear the selection to continue without plugins." :
        "Couldn’t load project tools. Refresh or continue without plugins.";
    } finally {
      if (ticket === seq) {
        controller = null;
        refresh.disabled = false;
        update();
      }
    }
  }

  box.addEventListener("toggle", () => {
    if (box.open && !box.hidden && !loaded && !controller) load();
  });
  let allowedAccounts;
  function sync(options) {
    const { project, agent, account, preset, target, effort, trust, worktree, advisor, enabled, unavailable, allowed } = last = options;
    const show = enabled && agent === "omp" && Boolean(project);
    canFull = Boolean(options.full && !account && target);
    reachBox.hidden = !canFull;
    const full = canFull && reach === "full";
    const reason = !show ? "" : (!account && !target) || account?.startsWith("vp_")
      ? "Choose a shared API or local model account, or an available OMP model."
      : project.sandbox_enabled ? "Plugins aren’t available for sandboxed projects."
        : !full && (worktree || advisor) && canFull ? "Turn off Advisor and the separate worktree, or choose Full OMP."
        : !full && (worktree || advisor) || (account && preset && preset !== "default")
          ? target ? "Turn off Advisor and the separate worktree." : "Project tools require the Default preset with Advisor and separate worktree off."
        : unavailable ? "Check the selected account first." : "";
    const key = show ? JSON.stringify([project.id, agent, account, preset, trust, worktree, advisor, reason, target, effort, allowed, full]) : "";
    allowedAccounts=allowed;
    if (scope === key) {
      if (!scope && project) folder = project.id;
      return;
    }
    invalidate();
    dropped = [];
    if (project) folder = project.id;
    scope = key;
    destination.hidden = Boolean(reason);
    destination.textContent = full
      ? "This session stays on " + target + ". Results can also reach OMP's advisor and helpers, on the models they use."
      : target ? "Selecting tools pins " + target + " for this session. OMP keeps read, write and edit alongside your selection."
      : "Results go to this model. Eva checks each call. A saved list never grants access.";
    blocked = reason;
    box.hidden = !show;
    box.open = false;
    status.textContent = blocked;
    update();
    if (show && !blocked && wanted().size) load();
  }

  // Why a session cannot start yet, so picked tools are never left out without a word.
  const waiting = () => (!scope || blocked || loaded || !countTools(wanted()) ? "" :
    controller ? "Eva is still checking your plugin tools. Try again in a moment." :
      "Eva could not check your plugin tools. Refresh them or clear the selection.");
  // For a draft: the picks of the current project with the account names to explain a lost one.
  const draft = () => ({ project: folder, accounts: list(wanted()).map(row => ({ ...row, name: names.get(row.account_id) || "" })), reach });
  function restore({ project, accounts: rows, reach: kept = reach }) {
    reach = kept;
    for (const row of rows) names.set(row.account_id, row.name);
    if (rows.length) picks.set(project, new Map(rows.map(row => [row.account_id, new Set(row.tools)])));
  }
  function dispose() { invalidate(); picks.clear(); }
  return { box, sync, accounts, reach: () => (canFull ? reach : "only"), waiting, draft, restore, dispose };
}
