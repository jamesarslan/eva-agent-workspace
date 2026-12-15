// A chat filter only narrows saved grants. Opening it lists configuration,
// never a tool server, and changing the filter never changes account grants.
import { el } from "./dom.js";
import { currentSessionRevision, fetchLocalPlugins } from "./api.js";

export const CHAT_ENGINES = {
  harness: "Eva Native", freehand: "FreeHand", omp: "OMP", pi: "Pi",
  classic: "Classic", claude: "Claude", codex: "Codex", agy: "Antigravity",
};

export function pluginAccessReason(plugin, account, agent, engine) {
  if (plugin.transport === "none") return "Triggers only";
  if (agent?.enabled === false) return "Agent disabled";
  if (!["omp", "pi", "harness", "freehand"].includes(engine)) return "Unavailable in this engine";
  if (agent && !agent.policy_accounts?.includes(account.id)) return "Agent policy excludes this account";
  if (!agent && account.eva_allowed_by_config === false) return "Main assistant policy excludes this account";
  const enabled = account.enabled_harnesses || [];
  if (engine === "freehand") {
    if (agent?.freehand_server_access === false) return "FreeHand sharing blocked by safety level, agent restrictions or platform";
    if (!enabled.includes("freehand")) return "FreeHand off";
  }
  if (["omp", "pi"].includes(engine) && !account[engine + "_chat_tools"]?.length) return CHAT_ENGINES[engine] + " sharing off";
  if (engine === "harness" && !enabled.includes("eva")) return "Eva Native off";
  return "";
}

export function dismissChatPlugins() {
  document.getElementById("chat-plugins")?.close();
}

function engineNote({ engine, profile, mode, sandboxed }) {
  if (!["omp", "pi", "harness", "freehand"].includes(engine)) {
    return "This engine manages its own tools. Choose Eva Native or OMP to use connected accounts.";
  }
  if (engine === "harness") return "";
  if (mode === "plan") return "Plan mode leaves Eva plugins out of this agent’s request.";
  if (sandboxed) return "This project uses a sandbox. Eva leaves its plugins out.";
  if (profile) return "This saved agent sign-in uses its own tools. For Eva plugins, choose a shared API account or a supported agent default.";
  if (engine === "freehand") return "FreeHand can use every tool on a shared server without asking.";
  return "";
}

// undefined means inherit from the latest question. null explicitly restores
// saved permissions. [] is an intentional request to use no plugin accounts.
export async function chooseChatPlugins({ agentId, engine, profile, mode, sandboxed, limit, current, onChoose, onManage }) {
  if (document.getElementById("chat-plugins")) return;
  const revision = currentSessionRevision();
  const controller = new AbortController();
  const body = el("div", { class: "dialog-body" });
  const result = el("div", { class: "hint", attrs: { role: "status" }, text: "Loading accounts…" });
  const actions = el("div", { class: "chat-plugins-actions" });
  const manage = el("a", { class: "btn sm quiet", href: "#/plugins", text: "Manage plugins",
    on: { click: () => { onManage?.(agentId, engine); close(); } } });
  const dialog = el("dialog", { class: "dialog chat-plugins", id: "chat-plugins",
    attrs: { "aria-labelledby": "chat-plugins-heading" } },
    el("div", { class: "dialog-head" },
      el("div", {}, el("h2", { id: "chat-plugins-heading", class: "dialog-title", text: "Plugins for this chat" }),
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
  const timeout = setTimeout(() => controller.abort(), 9000);
  dialog.addEventListener("close", () => {
    controller.abort();
    clearTimeout(timeout);
    window.removeEventListener("hashchange", close);
    dialog.remove();
    document.querySelector(".chat-plugins-pill")?.focus({ preventScroll: true });
  }, { once: true });
  let report;
  try {
    report = await fetchLocalPlugins({ fresh: true, signal: controller.signal });
    if (!Array.isArray(report?.plugins)) throw new Error();
  } catch {
    result.textContent = "Couldn’t load saved permissions. Check the connection in Plugins and try again.";
    return;
  } finally { clearTimeout(timeout); }
  if (!active()) return close();
  const agent = report.agents?.find((row) => row.id === agentId);
  const note = engineNote({engine, profile, mode, sandboxed});
  const readOnly = ["omp", "pi"].includes(engine) && agent?.[engine + "_read_only"];
  const rows = [];
  for (const plugin of report.plugins) for (const account of plugin.accounts || []) {
    if (plugin.transport === "none" || !/^[0-9a-f]{16}$/.test(account?.id)) continue;
    const reason = !agent ? "Agent access unavailable" : plugin.setup?.missing_launcher || !account.ready || account.needs_key
      ? "Check connection" : pluginAccessReason(plugin, account, agent, engine);
    const names = account[engine + "_chat_tools"] || [];
    const detail = names.length ? names.length + (names.length === 1 ? " shared tool" : " shared tools") : "Enabled";
    rows.push({ id: account.id, title: plugin.label || plugin.id,
      subtitle: [account.label || account.name, reason || detail,
        !reason && plugin.setup?.auth === "server-login" && "May ask you to sign in"].filter(Boolean).join(" · "),
      names: reason ? [] : names, reason });
  }
  rows.sort((a,b) => Number(!!a.reason) - Number(!!b.reason) || a.title.localeCompare(b.title));
  if (note) body.append(el("p", { class: "hint", text: note }));
  if (readOnly) body.append(el("p", { class: "hint", text: "Only tools marked read-only can run at this level." }));
  const list = el("div", { class: "chat-plugins-list" });
  const defaults = el("input", { type: "checkbox", checked: !limit, id: "chat-plugins-default" });
  const stored = rows.filter(r => !r.reason).map(r => r.id);
  let picked = new Set(limit || stored);
  const boxes = new Map();
  const apply = el("button", { class: "btn sm primary", type: "button", text: "Use in chat", on: { click: () => {
    if (!active()) return close();
    onChoose(defaults.checked ? null : [...picked].sort());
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
    const n = picked.size;
    const stale = [...picked].some(id => !boxes.has(id));
    result.textContent = unrestricted
      ? "Follows your saved permissions, including new connections and custom MCP servers."
      : (n ? "Limited to " + n + (n === 1 ? " account." : " accounts.") : "All Eva plugins off.") +
        (stale ? " Includes a removed account. Turn all off to clear it." : "") +
        " Custom MCP servers are excluded.";
    apply.disabled = n > 128 && !unrestricted;
    if (apply.disabled) result.textContent = "Select up to 128 accounts.";
  }
  defaults.addEventListener("change", () => {
    if (!defaults.checked) picked = new Set(stored);
    refresh();
  });
  const modeRow = el("label", { class: "chat-plugins-default" }, defaults, "Use saved permissions");
  body.prepend(modeRow);
  for (const row of rows) {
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
    if (row.names.length) account.append(el("details", { class: "hint" },
      el("summary", { text: "Tool names" }), el("code", { text: row.names.join(", ") })));
    list.append(account);
  }
  if (!rows.length) list.append(el("p", { class: "hint", text: "No connected accounts yet. Add one in Plugins." }));
  body.append(list, el("p", { class: "hint", text:
    "Applies from your next message. This limits Eva’s shared accounts only. The agent’s own tools and earlier messages stay available." }));
  actions.append(clear, apply);
  refresh();
}
