// A chat filter only narrows saved grants. Opening it lists configuration,
// never a tool server, and changing the filter never changes account grants.
import { el } from "./dom.js";
import { hasVendorSharing, projectKey } from "./plugin-sharing.js";
import { currentSessionRevision, fetchLocalPlugins, fetchNativeSources } from "./api.js";

export const CHAT_ENGINES = {
  harness: "Eva Native", freehand: "FreeHand", omp: "OMP", pi: "Pi",
  classic: "Classic", claude: "Claude", codex: "Codex", agy: "Antigravity",
};

export function isVendorEngine(engine) {
  return engine === "codex" || engine === "claude";
}

export function pluginAccessReason(plugin, account, agent, engine) {
  if (plugin.transport === "none") return "Triggers only";
  if (agent?.enabled === false) return "Agent disabled";
  if (!["omp", "pi", "harness", "freehand"].includes(engine) &&
      !(isVendorEngine(engine) && hasVendorSharing(account))) return "Unavailable in this engine";
  if (agent && !agent.policy_accounts?.includes(account.id)) return "Agent policy excludes this account";
  if (!agent && account.eva_allowed_by_config === false) return "Main assistant policy excludes this account";
  const enabled = account.enabled_harnesses || [];
  if (engine === "freehand") {
    if (agent?.freehand_server_access === false) return "FreeHand sharing blocked by safety level, agent restrictions or platform";
    if (!enabled.includes("freehand")) return "FreeHand off";
  }
  if ((isVendorEngine(engine) || ["omp", "pi"].includes(engine)) && !account[engine + "_chat_tools"]?.length) return CHAT_ENGINES[engine] + " sharing off";
  if (engine === "harness" && !enabled.includes("eva")) return "Eva Native off";
  return "";
}

export function dismissChatPlugins() {
  document.getElementById("chat-plugins")?.close();
}

function vendorProjectReason(plugin, account, project) {
  if (project?.remote || project?.machine_id) return "Choose a local project";
  if (project?.folder_exists === false || project?.shown === false) return "Project unavailable";
  if (!account.enabled_projects?.length) return "";
  const key = (folder) => projectKey(folder, plugin.setup?.host_os === "windows");
  return project?.folder && account.enabled_projects.some(p => key(p) === key(project.folder))
    ? "" : "Choose a connected project";
}

function engineNote({ engine, profile, mode, sandboxed, vendor }) {
  if (vendor && mode !== "plan" && !sandboxed) {
    return engine === "claude" ? "Select accounts for this conversation. Claude asks before each use."
      : "Select accounts for this conversation. Codex also applies its own permissions.";
  }
  if (!vendor && !["omp", "pi", "harness", "freehand"].includes(engine)) {
    return "This engine manages its own tools. Choose Eva Native or OMP to use connected accounts.";
  }
  if (engine === "harness") return "Eva Native can request tools across projects. Saved approvals let it run individual tools without asking.";
  if (mode === "plan") return "Plan mode leaves Eva plugins out of this agent’s request.";
  if (sandboxed) return "This project uses a sandbox. Eva leaves its plugins out.";
  if (profile) return "This saved agent sign-in uses its own tools. For Eva plugins, choose a shared API account or a supported agent default.";
  if (engine === "freehand") return "FreeHand can use every tool on a shared server without asking.";
  return engine === "omp"
    ? "OMP Chat shares tools across projects. Choose tools separately for each Work session."
    : "Pi Chat shares tools across projects.";
}

// undefined means inherit from the latest question. null explicitly restores
// saved permissions. [] is an intentional request to use no plugin accounts.
export async function chooseChatPlugins({ agentId, engine, profile, mode, sandboxed, project, vendorTools, nativeTools, limit, resolveScope, current, onChoose, onManage }) {
  if (document.getElementById("chat-plugins")) return;
  const revision = currentSessionRevision();
  const controller = new AbortController();
  const body = el("div", { class: "dialog-body" });
  const result = el("div", { class: "hint", attrs: { role: "status" }, text: "Loading tools…" });
  const actions = el("div", { class: "chat-plugins-actions" });
  const manage = el("a", { class: "btn sm quiet", href: "#/plugins", text: "Manage plugins",
    on: { click: () => { onManage?.(agentId, engine); close(); } } });
  const dialog = el("dialog", { class: "dialog chat-plugins", id: "chat-plugins",
    attrs: { "aria-labelledby": "chat-plugins-heading" } },
    el("div", { class: "dialog-head" },
      el("div", {}, el("h2", { id: "chat-plugins-heading", class: "dialog-title", text: "Tools for this chat" }),
        el("span", { class: "hint", text: CHAT_ENGINES[engine] || engine })),
      el("button", { class: "btn sm quiet", type: "button", text: "Cancel", on: { click: close } })),
    body, actions);
  body.append(result);
  actions.append(manage);
  document.body.append(dialog);
  dialog.showModal();
  const active = () => dialog.open && revision === currentSessionRevision() && current();
  function close() { dialog.close(); }
  window.addEventListener("hashchange", close);
  let timeout;
  dialog.addEventListener("close", () => {
    controller.abort();
    clearTimeout(timeout);
    window.removeEventListener("hashchange", close);
    dialog.remove();
    document.querySelector(".chat-plugins-pill")?.focus({ preventScroll: true });
  }, { once: true });
  if (resolveScope) {
    result.textContent = "Checking this chat’s folder and saved tools…";
    const scope = await resolveScope();
    if (!dialog.open) return;
    if (!scope || !active()) {
      result.textContent = "This chat changed or couldn’t load. Check the folder and open tools again.";
      return;
    }
    ({ project, limit } = scope);
    sandboxed = project?.sandbox_enabled;
    result.textContent = "Loading tools…";
  }
  timeout = setTimeout(() => controller.abort(), 9000);
  const native = nativeTools && engine === "harness";
  let report, inventory;
  try {
    [report, inventory] = await Promise.all([
      fetchLocalPlugins({ fresh: true, signal: controller.signal }),
      native ? fetchNativeSources(agentId, project, controller.signal) : null,
    ]);
    if (!Array.isArray(report?.plugins) ||
        (native && (!Array.isArray(inventory?.servers) || !Array.isArray(inventory?.skills)))) throw new Error();
  } catch {
    result.textContent = "Couldn’t load saved permissions. Check the connection in Plugins and try again.";
    return;
  } finally { clearTimeout(timeout); }
  if (!active()) return close();
  const agent = report.agents?.find((row) => row.id === agentId);
  const vendor = isVendorEngine(engine) && vendorTools;
  const custom = engine === "harness" || engine === "freehand";
  const paused = ["omp", "pi", "freehand"].includes(engine) && (mode === "plan" || sandboxed || profile);
  const note = engineNote({ engine, profile, mode, sandboxed, vendor });
  const readOnly = (vendor || ["omp", "pi"].includes(engine)) && agent?.[engine + "_read_only"];
  const blocked = vendor ? (mode === "plan" ? "Plan mode" : sandboxed ? "Sandbox on" : "")
    : isVendorEngine(engine) ? "Update Eva on this computer" : "";
  const rows = [];
  for (const plugin of report.plugins) for (const account of plugin.accounts || []) {
    if (plugin.transport === "none" || !/^[0-9a-f]{16}$/.test(account?.id)) continue;
    const reason = !agent ? "Agent access unavailable" : plugin.setup?.missing_launcher || !account.ready || account.needs_key
      ? "Check connection" : blocked || pluginAccessReason(plugin, account, agent, engine) ||
        (vendor ? vendorProjectReason(plugin, account, project) : "");
    const names = account[engine + "_chat_tools"] || [];
    const detail = names.length ? names.length + (names.length === 1 ? " shared tool" : " shared tools")
      : account.read_only ? "Read only" : engine === "harness" && !account.allowed_tools?.length ? "Ask before use" : "";
    rows.push({ group: "accounts", id: account.id, title: plugin.label || plugin.id,
      subtitle: [account.label || account.name, reason || detail,
        vendor && !reason && (account.enabled_projects?.length ? "Connected projects only" : "No project limit"),
        !reason && plugin.setup?.auth === "server-login" && "May ask you to sign in"].filter(Boolean).join(" · "),
      names: reason ? [] : names, reason });
  }
  rows.sort((a,b) => Number(!!a.reason) - Number(!!b.reason) || a.title.localeCompare(b.title));
  for (const server of inventory?.servers || []) {
    rows.push({ group: "servers", id: "server:" + server.id, title: server.name || server.id,
      subtitle: server.name !== server.id ? server.id : "" });
  }
  for (const skill of inventory?.skills || []) {
    rows.push({ group: "skills", id: "skill:" + skill.name, title: skill.name,
      subtitle: skill.description || "" });
  }
  const info = el("details", { class: "hint chat-plugins-about" },
    el("summary", { text: "How access works" }),
    el("p", { text: note }),
    el("p", { text: "Changes start with your next message. Earlier messages and the agent’s own tools stay available." }));
  if (paused || blocked || vendor || engine === "freehand") info.open = true;
  if (readOnly && !paused && !blocked) body.append(el("p", { class: "hint", text: "Only tools marked read-only can run at this level." }));
  const list = el("div", { class: "chat-plugins-list" });
  const defaults = el("input", { type: "checkbox", checked: !vendor && !limit, id: "chat-plugins-default" });
  const stored = rows.filter(r => !r.reason).map(r => r.id);
  // An older accounts-only filter excludes custom MCP but leaves skills unchanged.
  let picked = new Set(!limit ? vendor ? [] : stored : Array.isArray(limit)
    ? [...limit, ...stored.filter(id => id.startsWith("skill:"))]
    : [...limit.accounts, ...limit.servers.map(id => "server:" + id), ...limit.skills.map(name => "skill:" + name)]);
  const boxes = new Map();
  const groups = new Map();
  const scope = () => {
    const ids = [...picked].sort();
    return {
      accounts: ids.filter(id => !id.includes(":")),
      servers: ids.filter(id => id.startsWith("server:")).map(id => id.slice(7)),
      skills: ids.filter(id => id.startsWith("skill:")).map(id => id.slice(6)),
    };
  };
  const apply = el("button", { class: "btn sm primary", type: "button", text: "Use in chat", on: { click: () => {
    if (!active()) return close();
    onChoose(defaults.checked ? null : native ? scope() : scope().accounts);
    close();
  } } });
  const clear = el("button", { class: "btn sm", type: "button", text: "Turn all off", on: { click: () => {
    defaults.checked = false;
    picked.clear();
    refresh();
  } } });
  function refresh() {
    const unrestricted = defaults.checked;
    for (const row of rows) {
      boxes.get(row.id).checked = unrestricted ? !row.reason : picked.has(row.id);
      // A stale or inaccessible choice can be removed but never added.
      boxes.get(row.id).disabled = !!row.reason && !picked.has(row.id);
    }
    for (const group of groups.values()) {
      const available = group.rows.filter(r => !r.reason);
      const selected = available.filter(r => boxes.get(r.id).checked);
      group.count.textContent = selected.length + " of " + available.length;
      group.action.textContent = selected.length === available.length ? "Clear" : "Select all";
      group.action.hidden = !available.length;
    }
    const n = picked.size;
    const stale = [...picked].some(id => !boxes.has(id));
    const unavailable = stale || rows.some(r => r.reason && picked.has(r.id));
    if (paused) result.textContent = "Your filter applies when plugins are available again.";
    else if (unrestricted) result.textContent = native ? "Includes new plugins, enabled custom MCP servers and skills."
      : custom
      ? "Includes newly shared accounts and enabled custom MCP servers."
      : ["omp", "pi"].includes(engine) ? "Includes newly shared catalog tools. Custom MCP servers stay off."
      : "Follows your saved permissions.";
    else result.textContent = (n ? n + " selected for this chat." : native ? "All optional tools off." : "All Eva plugins off.") +
        (stale ? " Includes a removed item. Turn all off to clear it." :
          unavailable ? " Unavailable accounts stay off." : "") +
        (!native && custom && n ? " Custom MCP servers are excluded." : "");
    const values = scope();
    apply.disabled = (!unrestricted && (values.accounts.length > 128 || values.servers.length > 128 ||
      values.skills.length > 512)) || (vendor && unavailable);
    if (vendor && unavailable) result.textContent = "Remove unavailable accounts or turn all off before continuing.";
    else if (apply.disabled) result.textContent = "Select up to 128 accounts, 128 servers and 512 skills.";
  }
  defaults.addEventListener("change", () => {
    if (!defaults.checked) picked = new Set(stored);
    refresh();
  });
  const modeRow = el("label", { class: "chat-plugins-default" }, defaults, "Use saved permissions");
  if (!vendor) body.prepend(modeRow);
  const search = el("input", { type: "search", placeholder: native ? "Find a plugin, server or skill" : "Find a plugin or tool",
    attrs: { "aria-label": "Find a tool" } });
  const empty = el("p", { class: "hint", text: "No matches.", hidden: true });
  search.addEventListener("input", () => {
    const query = search.value.toLowerCase().trim();
    for (const group of groups.values()) {
      for (const row of group.rows) row.node.hidden = !row.search.includes(query);
      group.section.hidden = group.rows.every(r => r.node.hidden);
      group.action.disabled = !!query;
    }
    empty.hidden = [...groups.values()].some(g => !g.section.hidden);
  });
  if (native || rows.length > 3) body.append(search);
  for (const row of rows) {
    if (!groups.has(row.group)) {
      const name = { accounts: "Plugins", servers: "MCP servers", skills: "Skills" }[row.group];
      const count = el("span", { class: "hint" });
      const action = el("button", { class: "btn sm quiet", type: "button", attrs: { "aria-label": "Toggle " + name } });
      const section = el("section", { attrs: { "data-tool-group": row.group } },
        el("div", { class: "chat-tool-group" }, el("strong", { text: name }), count, action));
      const group = { section, count, action, rows: [] };
      action.addEventListener("click", () => {
        if (defaults.checked) picked = new Set(stored);
        defaults.checked = false;
        const all = group.rows.every(r => r.reason || picked.has(r.id));
        for (const r of group.rows) {
          if (all) picked.delete(r.id);
          else if (!r.reason) picked.add(r.id);
        }
        refresh();
      });
      groups.set(row.group, group);
      list.append(section);
    }
    const box = el("input", { type: "checkbox", attrs: { "data-chat-plugin": row.id },
      on: { change: () => {
        if (defaults.checked) picked = new Set(stored);
        defaults.checked = false;
        if (box.checked && !row.reason) picked.add(row.id);
        else picked.delete(row.id);
        refresh();
      } } });
    boxes.set(row.id, box);
    const account = el("div", { class: "chat-plugins-account" },
      el("label", {}, box, el("span", {}, el("strong", { text: row.title }),
        el("span", { class: "hint", text: row.subtitle }))));
    if (row.names?.length) account.append(el("details", { class: "hint" },
      el("summary", { text: "Tool names" }), el("code", { text: row.names.join(", ") })));
    row.node = account;
    row.search = [row.title, row.subtitle, ...(row.names || [])].join(" ").toLowerCase();
    groups.get(row.group).rows.push(row);
    groups.get(row.group).section.append(account);
  }
  if (!rows.length) list.append(el("p", { class: "hint", text: "No connected accounts yet. Add one in Plugins." }));
  body.append(list, empty, info);
  actions.append(clear, apply);
  refresh();
}
