// Work deliberately starts with no plugins. A selection belongs to this open
// launch dialog and to one combination of project, model and trust settings.
import { el, clear } from "./dom.js";
import { icon } from "./components.js";
import { fetchWorkPlugins, saveWorkPlugins, currentSessionRevision } from "./api.js";

const MAX_ACCOUNTS = 4;
const MAX_TOOLS = 24;
const hint = text => el("p", { class: "hint", text });

// The position comes from the original registration. Older sessions
// recorded the OMP alias without a display label.
export function workPluginLaunch(session) {
  const record = session?.omp_plugin_launch;
  if (session?.harness !== "omp" || !Array.isArray(record?.tools) ||
      !record.tools.length || record.tools.length > MAX_TOOLS) return null;
  const groups = new Map();
  for (const name of record.tools) {
    const parts = typeof name === "string" && name.length <= 64 &&
      /^mcp__([a-zA-Z0-9_-]+?)_([1-4])__([a-zA-Z0-9_-]+)$/.exec(name);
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
  block.append(hint("Eva checks each call. Resuming a session does not restore plugin access."));
  return block;
}

export function workPluginPicker() {
  const box = el("details", { class: "work-plugins", id: "work-launch-plugins", hidden: true });
  const label = el("span", { text: "Choose plugin tools" });
  const title = el("summary", {}, label, icon("chevron"));
  const panel = el("div", { class: "work-plugins-body" });
  const status = hint("");
  status.setAttribute("role", "status");
  const groups = el("div", { class: "work-plugins-list" });
  const selected = new Map();
  const accounts = () => [...selected].map(([account_id, tools]) => ({ account_id, tools: [...tools] }));
  const count = () => accounts().reduce((n, r) => n + r.tools.length, 0);
  let scope = "", blocked = "", loaded = false, seq = 0;
  let saved = [], revision = "", saving = false;
  const session = currentSessionRevision();
  let controller;

  const manage = el("a", { class: "link", text: "Manage plugins", href: "#/plugins", target: "_blank",
    rel: "noopener noreferrer", attrs: { "aria-label": "Manage plugins in a new tab" } });
  const reset = el("button", { class: "btn sm quiet", type: "button", text: "Clear selection",
    on: { click: () => { selected.clear(); update(); } } });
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
  panel.append(destination,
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
    const n = count();
    label.textContent = n ? n + (n === 1 ? " plugin tool selected" : " plugin tools selected") +
      (selected.size > 1 ? " · " + selected.size + " accounts" : "") : "Choose plugin tools";
    const inputs = groups.querySelectorAll("input");
    const total = inputs.length, sources = groups.childElementCount;
    if (loaded && sources) {
      status.textContent = total + (total === 1 ? " tool" : " tools") + " listed for " +
        sources + (sources === 1 ? " account." : " accounts.") +
        (total > MAX_TOOLS || sources > MAX_ACCOUNTS ?
          " Choose up to " + MAX_TOOLS + " tools across " + MAX_ACCOUNTS + " accounts." : "");
    }
    reset.hidden = !n;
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
    all.hidden = !next.length || n + next.length > MAX_TOOLS ||
      new Set([...selected.keys(), ...next.map(i => i.dataset.account)]).size > MAX_ACCOUNTS;
    if (filter && !visible().length) status.textContent = "No matching tools.";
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
      return;
    }
    const ticket = seq;
    controller = new AbortController();
    refresh.disabled = true;
    status.textContent = "Checking project access…";
    try {
      const data = await fetchWorkPlugins(JSON.parse(scope)[0], { signal: controller.signal });
      if (ticket !== seq || !box.isConnected || session !== currentSessionRevision()) return;
      if (!Array.isArray(data?.accounts)) throw new Error();
      const seen = new Set();
      for (const account of data.accounts) {
        if (typeof account?.id !== "string" || !account.id || seen.has(account.id) || !Array.isArray(account.tools)) throw new Error();
        seen.add(account.id);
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
      loaded = true;
      update();
    } catch {
      if (ticket !== seq) return;
      clear(groups);
      status.textContent = "Couldn’t load project tools. Refresh or continue without plugins.";
    } finally {
      if (ticket === seq) {
        controller = null;
        refresh.disabled = false;
      }
    }
  }

  box.addEventListener("toggle", () => {
    if (box.open && !box.hidden && !loaded && !controller) load();
  });
  let allowedAccounts;
  function sync({ project, agent, account, preset, target, effort, trust, worktree, advisor, enabled, unavailable, allowed }) {
    const show = enabled && agent === "omp" && Boolean(project);
    const reason = !show ? "" : (!account && !target) || account?.startsWith("vp_")
      ? "Choose a shared API or local model account, or an available OMP model."
      : project.sandbox_enabled ? "Plugins aren’t available for sandboxed projects."
        : worktree || advisor || (account && preset && preset !== "default")
          ? target ? "Turn off Advisor and the separate worktree." : "Project tools require the Default preset with Advisor and separate worktree off."
        : unavailable ? "Check the selected account first." : "";
    const key = show ? JSON.stringify([project.id, agent, account, preset, trust, worktree, advisor, reason, target, effort, allowed]) : "";
    allowedAccounts=allowed;
    if (scope === key) return;
    scope = key;
    destination.hidden = Boolean(reason);
    destination.textContent = target
      ? "Selecting tools pins " + target + " for this session. OMP keeps read, write and edit alongside your selection."
      : "Results go to this model. Eva checks each call. A saved list never grants access.";
    blocked = reason;
    box.hidden = !show;
    box.open = false;
    invalidate();
  }
  return { box, sync, accounts, dispose: invalidate };
}
