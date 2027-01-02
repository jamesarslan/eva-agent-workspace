// The project folders of a connected app, for programs that start it themselves.
import { el } from "./dom.js";
import { currentSessionRevision, fetchProjects, setPluginProject } from "./api.js";

export const OMP_WORK_GUIDE = "For OMP in Work, connect the project here and turn on OMP under Other programs. It needs a shared API or local model account. Choose its tools for each new Work session.";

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
  let allFolders = account.omp_all_folders;
  const status = el("p", { class: "hint", text: "Loading projects…", attrs: { role: "status" } });
  const list = el("div", { class: "plugin-project-list" });
  const close = el("button", { type: "button", class: "btn sm", text: "Done", on: { click: () => dialog.close() } });
  const dialog = el("dialog", { class: "dialog plugin-project-dialog", id: "plugin-projects",
    attrs: { "aria-labelledby": "plugin-project-title" } },
    el("div", { class: "dialog-head" }, el("h2", { id: "plugin-project-title",
      class: "dialog-title", text: "Projects · " + label }), close),
    el("div", { class: "dialog-body" },
      el("p", { class: "hint", text: OMP_WORK_GUIDE }),
      el("p", { class: "hint", text: "Eva Native and chats that OMP or Pi answers use the app in every project." }),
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
              (resetsTools ? "This widens the folder scope. Codex and Claude will turn off until you turn them on again."
              : vendorGrants ? "Codex and Claude tools will be limited to this project." : "Chat tools and engine switches stay unchanged.") +
              (allFolders && !connected ? " OMP will lose automatic access outside the connected projects. Disconnecting this project later will not restore it." : "") }),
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
      allFolders = saved.account.omp_all_folders;
      show((project.name || project.folder) + (next ? " connected." : " disconnected.") +
        (cleared ? " Turn on Codex and Claude again under Other programs." : ""));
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
