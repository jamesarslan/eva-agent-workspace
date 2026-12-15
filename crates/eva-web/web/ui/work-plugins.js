// Work deliberately starts with no plugins. A selection belongs to this open
// launch dialog and to one combination of project, model and trust settings.
import { el, clear } from "./dom.js";
import { icon } from "./components.js";
import { fetchWorkPlugins } from "./api.js";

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
  let controller;

  const manage = el("a", { class: "link", text: "Manage plugins", href: "#/plugins", target: "_blank",
    rel: "noopener noreferrer", attrs: { "aria-label": "Manage plugins in a new tab" } });
  const reset = el("button", { class: "btn sm quiet", type: "button", text: "Clear selection",
    on: { click: () => { selected.clear(); update(); } } });
  const refresh = el("button", { class: "btn sm", type: "button", text: "Refresh",
    on: { click: () => load() } });
  panel.append(hint("For this session only. Results go to this model. Eva asks before the first call and checks permissions on every call."),
    status, groups, el("div", { class: "actions" }, refresh, reset, manage));
  box.append(title, panel);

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
    for (const input of inputs) {
      const account = selected.get(input.dataset.account);
      input.checked = Boolean(account?.has(input.value));
      input.disabled = !input.checked && (n >= MAX_TOOLS || (!account && selected.size >= MAX_ACCOUNTS));
    }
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
      if (ticket !== seq || !box.isConnected) return;
      if (!Array.isArray(data?.accounts)) throw new Error();
      const seen = new Set();
      for (const account of data.accounts) {
        if (typeof account?.id !== "string" || !account.id || seen.has(account.id) || !Array.isArray(account.tools)) throw new Error();
        seen.add(account.id);
        accountTools(account);
      }
      if (!groups.childElementCount) {
        status.textContent = data.reason || "Connect a project in Plugins, then share individual tools with OMP.";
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
  function sync({ project, agent, account, preset, trust, worktree, advisor, enabled, unavailable }) {
    const show = enabled && agent === "omp" && Boolean(project);
    const reason = !show ? "" : !account || account.startsWith("vp_")
      ? "Choose a shared API or local model account to use project tools."
      : project.sandbox_enabled ? "Plugins aren’t available for sandboxed projects."
      : worktree || advisor || (preset && preset !== "default")
        ? "Project tools require the Default preset with Advisor and separate worktree off."
        : unavailable ? "Check the selected account first." : "";
    const key = show ? JSON.stringify([project.id, agent, account, preset, trust, worktree, advisor, reason]) : "";
    if (scope === key) return;
    scope = key;
    blocked = reason;
    box.hidden = !show;
    box.open = false;
    invalidate();
  }
  return { box, sync, accounts, dispose: invalidate };
}
