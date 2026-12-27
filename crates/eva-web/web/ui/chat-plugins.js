// A chat filter only narrows saved grants. Opening it lists configuration,
// never a tool server, and changing the filter never changes account grants.
import { el } from "./dom.js";
import { hasVendorSharing, projectKey } from "./plugin-sharing.js";
import { currentSessionRevision, fetchLocalPlugins, fetchNativeSources } from "./api.js";
import { openDraft, restoreScroll } from "./drafts.js";
import { ACP_ENGINE_LABELS } from "./agent-model.js";

export const CHAT_ENGINES = {
  harness: "Eva Native", freehand: "FreeHand", omp: "OMP", pi: "Pi",
  classic: "Classic", claude: "Claude", codex: "Codex", agy: "Antigravity",
  ...ACP_ENGINE_LABELS,
};

export function isVendorEngine(engine) {
  return engine === "codex" || engine === "claude";
}

/** The program this account still needs. One with a sign-in uses the hosted server and needs none. */
export const missingLauncher = (plugin, account) => account.signed_in ? "" : plugin.setup?.missing_launcher;

export function pluginAccessReason(plugin, account, agent, engine) {
  if (plugin.transport === "none") return "Triggers only";
  if (plugin.id === "my-chrome" && engine !== "harness") return "Works only with Eva Native";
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
  if (engine === "harness") return "Eva Native can use these apps in every project. What each may do alone is on its page in Plugins.";
  if (mode === "plan") return "Plan mode leaves Eva plugins out of this agent’s request.";
  if (sandboxed) return "This project uses a sandbox. Eva leaves its plugins out.";
  if (profile) return "This saved agent sign-in uses its own tools. For Eva plugins, choose a shared API account or a supported agent default.";
  if (engine === "freehand") return "FreeHand starts these apps itself and does not ask.";
  return engine === "omp"
    ? "OMP Chat shares tools across projects. Choose tools separately for each Work session. Independent OMP sessions can load their own tools."
    : "Pi Chat shares tools across projects.";
}

/** Read what the agent of a chat could use. It lists configuration and starts nothing. */
export async function readTools({ agentId, engine, nativeTools, project }, signal) {
  const native = nativeTools && engine === "harness";
  const [report, inventory] = await Promise.all([
    fetchLocalPlugins({ fresh: true, signal }),
    native ? fetchNativeSources(agentId, project, signal) : null,
  ]);
  if (!Array.isArray(report?.plugins) ||
      (native && (!Array.isArray(inventory?.servers) || !Array.isArray(inventory?.skills)))) throw new Error("Couldn’t load the saved permissions.");
  return { report, inventory };
}

// The apps, servers and skills of this chat, each with the reason why it cannot be used here.
function toolRows({ agentId, engine, profile, mode, sandboxed, project, vendorTools, nativeTools }, { report, inventory }) {
  const agent = report.agents?.find((row) => row.id === agentId);
  const native = nativeTools && engine === "harness";
  const vendor = isVendorEngine(engine) && vendorTools;
  const paused = ["omp", "pi", "freehand"].includes(engine) && (mode === "plan" || sandboxed || profile);
  const blocked = vendor ? (mode === "plan" ? "Plan mode" : sandboxed ? "Sandbox on" : "")
    : isVendorEngine(engine) ? "Update Eva on this computer" : "";
  const rows = [];
  for (const plugin of report.plugins) for (const account of plugin.accounts || []) {
    if (plugin.transport === "none" || !/^[0-9a-f]{16}$/.test(account?.id)) continue;
    const reason = !agent ? "Agent access unavailable" : missingLauncher(plugin, account) || !account.ready || account.needs_key
      ? "Check connection" : blocked || pluginAccessReason(plugin, account, agent, engine) ||
        (vendor ? vendorProjectReason(plugin, account, project) : "");
    const names = account[engine + "_chat_tools"] || [];
    const approval = engine === "harness" && Array.isArray(account.allowed_tools)
      ? account.allowed_tools.length ? account.allowed_tools.length + (account.allowed_tools.length === 1 ? " tool runs" : " tools run") + " alone" : "Asks before each step"
      : "";
    const detail = names.length ? names.length + (names.length === 1 ? " shared tool" : " shared tools")
      : [account.read_only && "Read only", approval].filter(Boolean).join(" · ");
    rows.push({ group: "accounts", id: account.id, title: plugin.label || plugin.id, account: account.label || account.name || "",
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
  return { rows, agent, native, vendor, paused, blocked };
}

// An older accounts-only filter excludes custom MCP but leaves skills unchanged.
const pickedFrom = (limit, vendor, stored) => new Set(!limit ? vendor ? [] : stored : Array.isArray(limit)
  ? [...limit, ...stored.filter(id => id.startsWith("skill:"))]
  : [...limit.accounts, ...limit.servers.map(id => "server:" + id), ...limit.skills.map(name => "skill:" + name)]);
function scopeOf(picked) {
  const ids = [...picked].sort();
  return {
    accounts: ids.filter(id => !id.includes(":")),
    servers: ids.filter(id => id.startsWith("server:")).map(id => id.slice(7)),
    skills: ids.filter(id => id.startsWith("skill:")).map(id => id.slice(6)),
  };
}

/**
 * The same choice for the lists of the message box: { apps, skills } with one switch for each row, and
 * `note`, the names of the apps that are on. A press on a switch gives `onChoose` the new limit.
 */
export function toolSwitches(ask, found, onChoose) {
  const { rows, native, vendor, paused } = toolRows(ask, found);
  const stored = rows.filter(row => !row.reason).map(row => row.id);
  const picked = pickedFrom(ask.limit, vendor, stored);
  const flip = (row) => () => {
    if (!picked.delete(row.id)) picked.add(row.id);
    const all = !vendor && picked.size === stored.length && stored.every(id => picked.has(id));
    onChoose(all ? null : native ? scopeOf(picked) : scopeOf(picked).accounts);
  };
  const entry = (row) => {
    const on = picked.has(row.id) && !paused;
    return { id: row.id, text: row.title, line: row.reason || (row.group === "accounts" ? row.account : row.subtitle), on, stay: true,
      disabled: paused || (Boolean(row.reason) && !on), reason: paused ? engineNote({ ...ask, vendor }) : row.reason, pick: flip(row) };
  };
  const apps = rows.filter(row => row.group !== "skills").map(entry);
  const skills = rows.filter(row => row.group === "skills").map(entry);
  // Names while the agent's own permissions count, and a number once this chat has its own choice.
  const names = [...new Set(apps.filter(row => row.on).map(row => row.text))];
  const some = (list) => list.some(row => row.on) ? list.filter(row => row.on).length + " of " + list.filter(row => row.on || !row.disabled).length : list.length ? "Off" : "";
  return { apps, skills, skillsNote: ask.limit ? some(skills) : "",
    note: ask.limit ? some(apps) : names.length > 2 ? names.slice(0, 2).join(", ") + " +" + (names.length - 2) : names.join(", ") || (apps.length ? "Off" : "") };
}

/** Whether the tools of a chat with this program follow Eva. The others bring their own. */
export const hasTools = (engine, vendorTools) => ["omp", "pi", "harness", "freehand"].includes(engine) || (isVendorEngine(engine) && vendorTools);

// undefined means inherit from the latest question. null explicitly restores
// saved permissions. [] is an intentional request to use no plugin accounts.
// `belongs` names the chat, project, mode and agent the picks are for. `draft` continues them.
export async function chooseChatPlugins({ belongs, draft = null, agentId, engine, profile, mode, sandboxed, project, vendorTools, nativeTools, limit, resolveScope, current, onChoose, onManage }) {
  if (document.getElementById("chat-plugins")) return;
  const revision = currentSessionRevision();
  const controller = new AbortController();
  const body = el("div", { class: "dialog-body" });
  const result = el("div", { class: "hint", attrs: { role: "status" }, text: "Loading tools…" });
  const actions = el("div", { class: "chat-plugins-actions" });
  const manage = el("a", { class: "btn sm quiet", href: "#/plugins", text: "Manage plugins",
    on: { click: () => onManage?.() } });
  const dialog = el("dialog", { class: "dialog chat-plugins", id: "chat-plugins",
    attrs: { "aria-labelledby": "chat-plugins-heading" } },
    el("div", { class: "dialog-head" },
      el("div", {}, el("h2", { id: "chat-plugins-heading", class: "dialog-title", text: "Tools for this chat" }),
        el("span", { class: "hint", text: CHAT_ENGINES[engine] || engine })),
      el("button", { class: "btn sm quiet", type: "button", text: "Cancel", on: { click: () => {
        close();
        unfinished.discard();
      } } })),
    body, actions);
  body.append(result);
  actions.append(manage);
  document.body.append(dialog);
  dialog.showModal();
  let picks = null;
  const unfinished = openDraft("chat-tools", {
    label: "Tools for this chat", root: dialog, restored: Boolean(draft),
    snapshot: () => ({ belongs, picks: picks ? picks() : draft?.data.picks || null, scroll: body.scrollTop }),
    compare: () => picks?.(),
  });
  dialog.addEventListener("cancel", () => unfinished.park());
  const active = () => dialog.open && revision === currentSessionRevision() && current();
  function close() { dialog.close(); }
  window.addEventListener("hashchange", close);
  let timeout;
  dialog.addEventListener("close", () => {
    controller.abort();
    clearTimeout(timeout);
    window.removeEventListener("hashchange", close);
    dialog.remove();
    unfinished.end();
    document.getElementById("chat-plus")?.focus({ preventScroll: true });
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
  const ask = { agentId, engine, profile, mode, sandboxed, project, vendorTools, nativeTools };
  let found;
  try {
    found = await readTools(ask, controller.signal);
  } catch {
    result.textContent = "Couldn’t load saved permissions. Check the connection in Plugins and try again.";
    return;
  } finally { clearTimeout(timeout); }
  if (!active()) return close();
  const { rows, agent, native, vendor, paused, blocked } = toolRows(ask, found);
  const custom = engine === "harness" || engine === "freehand";
  const note = engineNote({ engine, profile, mode, sandboxed, vendor });
  const readOnly = (vendor || ["omp", "pi"].includes(engine)) && agent?.[engine + "_read_only"];
  const info = el("details", { class: "hint chat-plugins-about" },
    el("summary", { text: "How access works" }),
    el("p", { text: note }),
    el("p", { text: "Changes start with your next message. Earlier messages and the agent’s own tools stay available." }));
  if (paused || blocked || vendor || engine === "freehand") info.open = true;
  if (readOnly && !paused && !blocked) body.append(el("p", { class: "hint", text: "Only tools marked read-only can run at this level." }));
  const list = el("div", { class: "chat-plugins-list" });
  const defaults = el("input", { type: "checkbox", checked: !vendor && !limit, id: "chat-plugins-default" });
  const stored = rows.filter(r => !r.reason).map(r => r.id);
  let picked = pickedFrom(limit, vendor, stored);
  const boxes = new Map();
  const groups = new Map();
  const scope = () => scopeOf(picked);
  const apply = el("button", { class: "btn sm primary", type: "button", text: "Use in chat", on: { click: () => {
    if (!active()) return close();
    unfinished.done();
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
  const kept = draft?.data.picks;
  if (kept) {
    // A connection can be gone by now. Say so instead of sending a name that means nothing.
    const usable = kept.ids.filter(id => rows.some(r => r.id === id && (!r.reason || picked.has(id))));
    const lost = kept.ids.length - usable.length;
    defaults.checked = kept.defaults;
    picked = new Set(usable);
    if (lost && !kept.defaults) body.append(el("p", { class: "hint chat-plugins-lost", attrs: { role: "status" },
      text: lost + (lost === 1 ? " tool you picked is no longer available. It was left out."
        : " tools you picked are no longer available. They were left out.") }));
  }
  picks = () => ({ defaults: defaults.checked, ids: [...picked].sort() });
  body.append(list, empty, info);
  actions.append(clear, apply);
  refresh();
  if (kept) restoreScroll(body, draft.data.scroll);
  else unfinished.rebase();
}
