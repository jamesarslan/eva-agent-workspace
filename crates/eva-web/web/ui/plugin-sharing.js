// Tool and project grants are separate reviews on one saved account.
import { el } from "./dom.js";
import { currentSessionRevision, fetchProjects, setPluginProject } from "./api.js";

export const OMP_WORK_GUIDE = "OMP Work requires a shared API or local model account. Connect a project, turn on OMP project and share tools with OMP Chat. Choose tools for each new Work session. Eva checks project, agent and tool permissions on every call.";

// Only the server knows host paths. Match its Windows folder forms for display,
// never submit a path or replace the account's full project list.
export function projectKey(path, windows) {
  if (!windows) return path;
  return path.replaceAll("/", "\\").toLowerCase().replace(/^\\\\\?\\unc\\/, "\\\\").replace(/^\\\\\?\\/, "");
}

export async function reviewProjects(account, host, refresh) {
  if (document.getElementById("plugin-projects")) return;
  const label = account.label || account.name || account.id;
  const key = (folder) => projectKey(folder, host === "windows");
  let enabled = new Set(account.enabled_projects.map(key));
  let vendorGrants = hasVendorGrants(account);
  const status = el("p", { class: "hint", text: "Loading projects…", attrs: { role: "status" } });
  const list = el("div", { class: "plugin-project-list" });
  const close = el("button", { type: "button", class: "btn sm", text: "Done", on: { click: () => dialog.close() } });
  const dialog = el("dialog", { class: "dialog plugin-project-dialog", id: "plugin-projects",
    attrs: { "aria-labelledby": "plugin-project-title" } },
    el("div", { class: "dialog-head" }, el("h2", { id: "plugin-project-title",
      class: "dialog-title", text: "Projects · " + label }), close),
    el("div", { class: "dialog-body" },
      el("p", { class: "hint", text: OMP_WORK_GUIDE }),
      el("p", { class: "hint", text: "Eva Native, OMP and Pi Chat use their saved permissions across projects." }),
      status, list));
  const session = currentSessionRevision();
  const active = () => dialog.open && session === currentSessionRevision();
  function dismiss() { dialog.close(); }
  window.addEventListener("hashchange", dismiss);
  dialog.addEventListener("cancel", (e) => { if (close.disabled) e.preventDefault(); });
  dialog.addEventListener("close", () => {
    window.removeEventListener("hashchange", dismiss);
    dialog.remove();
    document.querySelector('[data-plugin-projects="' + CSS.escape(account.id) + '"]')?.focus({ preventScroll: true });
  }, { once: true });
  document.body.append(dialog);
  dialog.showModal();
  let projects;
  try {
    const data = await fetchProjects();
    if (!active()) return;
    projects = data.projects.filter((p) => p?.id && p.folder && !p.remote && !p.machine_id);
  } catch {
    status.textContent = "Could not load projects. Close this window and try again.";
    return;
  }
  function show(message = "") {
    list.replaceChildren();
    const other = [...enabled].some((folder) => !projects.some((p) => key(p.folder) === folder));
    status.textContent = [message, !projects.length && "Add a local project in Chat first.",
      other && "Connections outside this list are kept."].filter(Boolean).join(" ");
    for (const project of projects) {
      const connected = enabled.has(key(project.folder));
      const reason = project.sandbox_enabled ? "Sandbox on" : !project.folder_exists ? "Folder unavailable" :
        project.shown === false ? "Project switched off" : "";
      const name = project.name || project.folder;
      const button = el("button", { type: "button", class: "btn sm", text: connected ? "Disconnect" : "Connect…",
        disabled: !connected && !!reason, attrs: { "data-project-toggle": project.id,
          "aria-label": (connected ? "Disconnect " : "Connect ") + name },
        on: { click: () => {
          const resetsTools = vendorGrants && (connected ? enabled.size === 1 : enabled.size > 0);
          if (connected && !resetsTools) return save(project, false);
          list.querySelector(".plugin-project-confirm")?.remove();
          const cancel = el("button", { type: "button", class: "btn sm", text: "Cancel",
            on: { click: () => { confirm.remove(); button.focus(); } } });
          const confirm = el("div", { class: "plugin-project-confirm" },
            el("p", { class: "hint", text: (connected ? `Disconnect ${label} from ${name}` : `Connect ${label} to ${name}`) +
              "? " + (connected ? "" : "Enabled project engines can use this account here. ") +
              (resetsTools ? "This widens the folder scope. Codex and Claude tools will turn off until you choose them again."
              : vendorGrants ? "Codex and Claude tools will be limited to this project." : "Chat tools and engine switches stay unchanged.") }),
            el("div", { class: "actions" }, cancel, el("button", { type: "button", class: "btn sm primary", text: connected ? "Disconnect project" : "Connect project",
              attrs: { "data-project-confirm": project.id }, on: { click: () => save(project, !connected) } })));
          row.append(confirm);
          cancel.focus();
        } } });
      const row = el("div", { class: "plugin-project-row" },
        el("div", {}, el("strong", { text: name }), el("code", { text: project.folder }),
          reason ? el("span", { class: "hint", text: reason }) : null), button);
      list.append(row);
    }
  }
  async function save(project, next) {
    if (!active() || close.disabled) return;
    list.inert = close.disabled = true;
    status.textContent = "Saving…";
    try {
      const saved = await setPluginProject(account.id, project.id, next);
      if (!active()) return;
      if (saved.account?.id !== account.id || !Array.isArray(saved.account.enabled_projects)) throw new Error();
      enabled = new Set(saved.account.enabled_projects.map(key));
      if (enabled.has(key(project.folder)) !== next) throw new Error();
      const cleared = vendorGrants && !hasVendorGrants(saved.account);
      vendorGrants = hasVendorGrants(saved.account);
      show((project.name || project.folder) + (next ? " connected." : " disconnected.") +
        (cleared ? " Choose Codex and Claude tools again to share them." : ""));
      list.inert = false;
      list.querySelector('[data-project-toggle="' + CSS.escape(project.id) + '"]')?.focus();
    } catch (e) {
      status.textContent = e?.status === 409 ? "Access changed elsewhere. Close this window and review the updated account." :
        e?.status === 404 ? "This account or project is no longer available." :
        "Could not confirm project access. Refresh Plugins to check the saved choices.";
      status.setAttribute("role", "alert");
      list.replaceChildren();
    } finally {
      close.disabled = false;
      if (active()) refresh?.();
    }
  }
  show();
}

function hasVendorGrants(account) {
  return Boolean(account.codex_chat_tools?.length || account.claude_chat_tools?.length);
}
export function hasVendorSharing(account) {
  return [account.codex_chat_tools, account.claude_chat_tools, account.enabled_projects].every(Array.isArray);
}
const piName = (name) => name.replace(/[.-]/g, "_");
export const supportsSharedTool = (name, col) => name.length > 0 && [...name].length <= 128 &&
  !/[\s*?\[\]]/.test(name) && (col !== 2 || /^[a-zA-Z0-9_.-]+$/.test(name)) &&
  (col < 3 || (/^[a-zA-Z0-9_-]{1,37}$/.test(name) && !name.includes("__")));

export const firstTasks = {
  "free-search": ["Search the web", "web_search_exa"],
  "notion-cli": ["Read a saved page", "notion_page_summary", "notion_page_excerpt"],
  "github-cli": ["Check recent releases", "github_repository_summary", "github_recent_releases"],
  playwright: ["Open and read a page", "browser_navigate", "browser_snapshot"],
  "chrome-devtools": ["Inspect a page", "new_page", "take_snapshot"],
  blender: ["Inspect a saved scene", "get_blendfile_summary_datablocks_for_cli"],
  "firecrawl-free": ["Read a public page", "firecrawl_scrape"],
  "firecrawl-local": ["Read a public page", "firecrawl_read_page"],
  "firecrawl-cloud": ["Read a public page", "firecrawl_scrape"],
};

export function reviewSharing(account, tools, save, describe, service) {
  if (document.getElementById("plugin-sharing")) return;
  const extended = hasVendorSharing(account);
  const fields = ["allowed_tools", "omp_chat_tools", "pi_chat_tools"];
  const captions = ["Allow", "OMP", "Pi"];
  if (extended) {
    fields.push("codex_chat_tools", "claude_chat_tools");
    captions.push("Codex", "Claude");
  }
  const expected = Object.fromEntries(fields.map((f) => [f, [...account[f]].sort()]));
  if (extended) expected.enabled_projects = [...account.enabled_projects];
  const selected = fields.map((f) => new Set(expected[f]));
  // Saved and manually selected approvals survive an agent toggle. An approval
  // added only for Chat lasts while at least one selected agent needs it.
  const explicit = new Set(expected.allowed_tools);
  const agents = selected.slice(1);
  const names = new Set(tools.map((t) => t.name));
  const hiddenCount = expected.allowed_tools.filter((n) => !names.has(n)).length;
  const button = (text, click, attrs, style = "") =>
    el("button", { class: "btn sm " + style, type: "button", text, attrs, on: { click } });
  const result = el("span", { class: "hint", attrs: { role: "status" } });
  const error = el("p", { class: "notice warn", hidden: true, attrs: { role: "alert" } });
  const search = el("input", { type: "search", placeholder: "Find a tool", attrs: { "aria-label": "Find a tool" } });
  const list = el("div", { class: "sharing-list" });
  const cancel = button("Cancel", () => dialog.close(), { "data-sharing-cancel": "" });
  const apply = button("Save changes", submit, { "data-sharing-apply": "" }, "primary");
  const controls = el("div", { class: "sharing-controls" });
  const rows = new Map();
  const [task, ...first] = Object.hasOwn(firstTasks, service) ? firstTasks[service] : [];
  let taskOnly = false;
  const filterTask = task && first.length < names.size && first.every((name) => names.has(name))
    ? button("Show tools to " + task.toLowerCase(), () => {
        taskOnly = !taskOnly;
        search.value = "";
        update();
        list.scrollTop = 0;
      }, { "data-sharing-first": "", "aria-pressed": "false" })
    : null;
  let saving = false;
  const dialog = el("dialog", { class: "dialog sharing-dialog" + (extended ? " extended" : ""), id: "plugin-sharing",
    attrs: { "aria-labelledby": "sharing-title", "aria-describedby": "sharing-explainer" } },
    el("div", { class: "sharing-top" },
      el("h2", { id: "sharing-title", class: "dialog-title", text: "Chat tools · " + (account.label || account.name) }),
      el("p", { id: "sharing-explainer", class: "hint", text: "Choosing an agent turns on Allow. Tools can run without asking and send results to the model." }),
      extended ? el("p", { class: "hint", text: "For Codex and Claude, select the account again in Chat → Plugins" +
        (account.enabled_projects.length ? " in a connected project." : " in each chat.") + " Claude asks before each use." }) : null,
      el("details", { class: "hint" }, el("summary", { text: "Where these choices apply" }),
        el("p", { text: "OMP and Pi Chat use shared tools across projects. Allow also lets Eva Native use the tool without asking when enabled." }),
        el("p", { text: "Safe mode requires the server’s read-only label. Plan and sandboxed projects get no tools here. Use OMP’s default sign-in or a shared API account for OMP, and a shared account for Pi. FreeHand uses separate controls." }),
        extended ? el("p", { text: "CLI tool names must be at most 37 letters, digits, underscores or hyphens with no double underscores." }) : null,
        extended && account.enabled_projects.length ? el("p", { text: "Codex and Claude projects · " + account.enabled_projects.join(", ") }) : null,
        el("p", { text: OMP_WORK_GUIDE }),
        el("p", { text: "Clearing Allow removes all Chat choices for that tool. New tools stay off." })),
      hiddenCount ? el("p", { class: "hint", text: hiddenCount + " previously approved but unlisted. Their permissions stay unchanged." }) : null),
    controls, error,
    el("div", { class: "sharing-actions" }, result, cancel, apply));
  const empty = el("p", { class: "hint", text: "No tools match.", hidden: true });
  const visible = () => tools.filter((t) => !rows.get(t.name).row.hidden);
  function set(name, col, checked) {
    if (checked && !supportsSharedTool(name, col)) return;
    const choices = col === 0 ? explicit : selected[col];
    if (checked) choices.add(name);
    else {
      choices.delete(name);
      if (col === 0) for (const agent of agents) agent.delete(name);
    }
    if (explicit.has(name) || agents.some(agent => agent.has(name))) selected[0].add(name);
    else selected[0].delete(name);
  }
  function update() {
    const filter = search.value.toLowerCase().trim();
    if (filterTask) {
      filterTask.textContent = taskOnly ? "Show all tools" : "Show tools to " + task.toLowerCase();
      filterTask.setAttribute("aria-pressed", String(taskOnly));
    }
    for (const [name, { row, boxes, label }] of rows) {
      row.hidden = taskOnly ? !first.includes(name) : !label.includes(filter);
      boxes.forEach((box, i) => { box.checked = selected[i].has(name); });
    }
    const shown = visible();
    empty.hidden = shown.length > 0;
    for (const [col, picker] of pickers.entries()) {
      picker.options[0].textContent = captions[col] + " " + selected[col].size;
      picker.disabled = !shown.length;
    }
    const changed = fields.some((f, i) => expected[f].length !== selected[i].size ||
      expected[f].some((n) => !selected[i].has(n)));
    const collision = new Set([...selected[2]].map(piName)).size !== selected[2].size;
    const writes = tools.filter((t) => !t.reads_only &&
      fields.some((f, i) => selected[i].has(t.name) && !expected[f].includes(t.name))).length;
    error.hidden = !collision;
    error.textContent = collision ? "Pi treats dots and hyphens as underscores. Pick just one of the matching names." : "";
    result.textContent = shown.length + " of " + tools.length + " shown" +
      (writes ? " · " + writes + (writes === 1 ? " new tool may make changes" : " new tools may make changes") : "");
    apply.disabled = !changed || collision || saving;
  }

  const pickers = captions.map((caption, i) => {
    const picker = el("select", { attrs: { "aria-label": caption + " · change shown tools", "data-sharing-bulk": i } },
      el("option", { value: "", disabled: true, selected: true, text: caption }),
      el("option", { value: "read", text: "Add read-only" }),
      el("option", { value: "all", text: "Add all shown" }),
      el("option", { value: "none", text: "Clear shown" }));
    picker.addEventListener("change", () => {
      for (const t of visible()) {
        if (picker.value !== "read" || t.reads_only) set(t.name, i, picker.value !== "none");
      }
      picker.value = "";
      update();
    });
    return picker;
  });
  if (extended) {
    const tabs = el("div", { class: "sharing-tabs", attrs: { role: "group", "aria-label": "Chat agents" } });
    for (const [label, group] of [["OMP & Pi", "main"], ["Codex & Claude", "vendor"]]) {
      const tab = button(label, () => {
        dialog.classList.toggle("show-vendor", group === "vendor");
        for (const choice of tabs.children) choice.setAttribute("aria-pressed", String(choice === tab));
      }, { "data-agents": group, "aria-pressed": String(group === "main") });
      tabs.append(tab);
    }
    controls.append(tabs);
  }
  if (filterTask) controls.append(filterTask);
  controls.append(el("div", { class: "sharing-grid sharing-head" }, search, pickers), list);
  for (const tool of tools) {
    const name = tool.name;
    const boxes = captions.map((caption, col) => el("input", {
      type: "checkbox", value: name, disabled: !supportsSharedTool(name, col) && !selected[col].has(name),
      attrs: { "aria-label": caption + " · " + name, "data-sharing-col": col },
      on: { change: (ev) => { set(name, col, ev.target.checked); update(); } },
    }));
    const title = tool.title && tool.title !== name ? tool.title :
      name.replace(/^(github|notion|firecrawl|browser)_/, "").replace(/_/g, " ").replace(/^./, c => c.toUpperCase());
    const heading = el("div", { class: "sharing-title" }, el("strong", { text: title }),
      el("span", { class: tool.reads_only ? "read" : "write", text: tool.reads_only ? "Read only" : "May edit" }));
    const description = el("div", { class: "sharing-description", id: "sharing-detail-" + rows.size },
      el("code", { text: name }), describe(tool, true));
    const row = el("div", { class: "sharing-grid sharing-row" },
      el("details", {}, el("summary", { attrs: { "aria-controls": description.id } }, heading)),
      ...boxes.map((box, col) => el("label", {}, box,
        !supportsSharedTool(name, col) ? el("span", { class: "hint", text: "N/A", attrs: { title: "This agent does not support the tool name" } }) : null)),
      description);
    rows.set(name, { row, boxes, label: (name + " " + title).toLowerCase() });
    list.append(row);
  }
  list.append(empty);
  search.addEventListener("input", () => { taskOnly = false; update(); });
  async function submit() {
    if (saving || apply.disabled) return;
    controls.inert = saving = cancel.disabled = apply.disabled = true;
    apply.textContent = "Saving…";
    const next = Object.fromEntries(fields.map((f, i) => [f, [...selected[i]].sort()]));
    try {
      await save(account.id, expected, next);
      dialog.close();
    } catch (e) {
      saving = cancel.disabled = false;
      cancel.textContent = "Close";
      controls.hidden = true;
      result.hidden = true;
      apply.hidden = true;
      cancel.focus();
      error.hidden = false;
      error.textContent = e?.status === 409
        ? "Tools or permissions changed elsewhere. Close this review and check the updated choices."
        : "Could not confirm the changes. Refresh Plugins to check the saved choices.";
    }
  }
  function dismiss() { dialog.close(); }
  window.addEventListener("hashchange", dismiss);
  dialog.addEventListener("cancel", (e) => { if (saving) e.preventDefault(); });
  dialog.addEventListener("close", () => {
    window.removeEventListener("hashchange", dismiss);
    dialog.remove();
    document.querySelector('[data-plugin-sharing="' + CSS.escape(account.id) + '"]')?.focus({ preventScroll: true });
  }, { once: true });
  document.body.append(dialog);
  update();
  dialog.showModal();
}
