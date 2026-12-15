// Connect new services once. Every account starts with sharing off. A second,
// explicit choice can grant only the advertised tools for one small task.
import { el } from "./dom.js";
import {
  currentSessionRevision, createPluginAccount, checkGithubLogin,
  fetchLocalPluginTools, fetchLocalPlugins, savePluginSharing, selectPluginBrowser,
} from "./api.js";
import { firstTasks, supportsSharedTool } from "./plugin-sharing.js";
import { offerAdapter, launcherIssue } from "./plugin-setup.js";

const services = [
  ["playwright", "Playwright", "Open pages and read their contents."],
  ["chrome-devtools", "Chrome DevTools", "Inspect a page in Chrome."],
  ["blender", "Blender", "Read a 3D scene. Requires Blender 5.1+."],
  ["free-search", "Web search", "Send searches to Exa without a key."],
  ["github-cli", "GitHub", "Read releases in one repository."],
  ["firecrawl-local", "Firecrawl Local", "Read public pages. Building can take a few minutes."],
];
const agents = [["omp", "OMP"], ["pi", "Pi"], ["codex", "Codex"], ["claude", "Claude"]];
const emptyAccess = () => ({
  allowed_tools: [], omp_chat_tools: [], pi_chat_tools: [], codex_chat_tools: [], claude_chat_tools: [],
});
const note = (text) => el("p", { class: "hint", text });
const control = (text, click, id) => el("button", { type: "button", class: "btn sm", text, id, on: { click } });
const browser = (row) => row.plugin.setup.browser;
const canInstall = (row) => browser(row)?.supported && !browser(row).damaged && !browser(row).missing_launcher;
const validRepo = (name) => /^[\w-]{1,39}\/[\w.-]{1,100}$/.test(name) && !/\/\.{1,2}$/.test(name);

function matchesAccess(account, access) {
  return account && Object.entries({ ...access, enabled_projects: [], enabled_harnesses: [] })
    .every(([key, values]) => Array.isArray(account[key]) && values.length === account[key].length &&
      [...account[key]].sort().every((value, i) => value === values[i]));
}

function sameAccount(account, row) {
  return account?.id === row.account.id && account.label === row.account.label &&
    account.read_only === row.account.read_only && account.managed_browser === row.headless &&
    Object.keys(account.fields || {}).length === Object.keys(row.fields).length &&
    Object.entries(row.fields).every(([key, value]) => account.fields?.[key] === value);
}

export function pluginSetupButton(plugins, available, refresh, reviewNative) {
  const options = services.flatMap(([id, title, about]) => {
    const plugin = plugins.find((p) => p.id === id);
    if (!plugin?.setup || plugin.added || plugin.account_id || plugin.accounts?.length) return [];
    return [{ plugin, id, title, about, issue: launcherIssue(plugin.setup.missing_launcher) }];
  });
  if (!options.some((row) => !row.issue)) return null;
  return control("Add several", () => openSetup(options, available, refresh, reviewNative), "add-plugins");
}

function openSetup(options, available, refresh, reviewNative) {
  if (document.getElementById("plugin-first-setup")) return;
  const revision = currentSessionRevision();
  const hash = location.hash;
  const title = el("h2", { class: "dialog-title", text: "Connect plugins", id: "plugin-start-title" });
  const body = el("div", { class: "dialog-body" });
  const status = el("p", { class: "hint", attrs: { role: "status" } });
  const close = control("Cancel", () => dialog.close(), "plugin-start-close");
  const apply = control("Connect", () => run(), "plugin-start-apply");
  apply.classList.add("primary");
  const dialog = el("dialog", { class: "dialog plugin-start", id: "plugin-first-setup",
    attrs: { "aria-labelledby": title.id } },
    el("div", { class: "dialog-head" }, title, close), body,
    el("div", { class: "plugin-start-actions" }, status, apply));
  const active = () => dialog.open && revision === currentSessionRevision() && location.hash === hash;
  const onRoute = () => { if (!active()) dialog.close(); };
  let busy = false, started = false, rows = [], login = "";
  const stop = new AbortController();
  window.addEventListener("hashchange", onRoute);
  dialog.addEventListener("close", () => {
    stop.abort();
    window.removeEventListener("hashchange", onRoute);
    dialog.remove();
    if (started && revision === currentSessionRevision() && hash === location.hash) refresh?.();
  }, { once: true });

  const loginStatus = note("Use the GitHub CLI account on the computer running Eva.");
  const repo = el("input", { placeholder: "owner/repository", maxLength: 140, spellcheck: false,
    attrs: { "aria-label": "GitHub repository" }, on: { input: update } });
  const check = control("Check sign-in", async () => {
    check.disabled = true;
    login = "";
    loginStatus.textContent = "Checking GitHub CLI…";
    update();
    try {
      const result = await checkGithubLogin();
      if (!active() || started) return;
      if (!result?.ok || typeof result.login !== "string" || !/^[a-z0-9-]{1,39}$/i.test(result.login)) throw new Error();
      login = result.login;
      loginStatus.textContent = "Signed in as " + login + ".";
    } catch {
      loginStatus.textContent = "Sign in with gh auth login on the computer running Eva, then check again.";
    } finally { check.disabled = false; if (active() && !started) update(); }
  }, "plugin-start-login");
  const github = el("div", { class: "plugin-start-scope" }, repo, check, loginStatus);
  const headless = el("input", { type: "checkbox", id: "plugin-start-headless" });
  const browserHint = note("");
  const browserChoice = el("label", { class: "plugin-start-browser" }, headless,
    el("span", {}, el("strong", { text: "Run without a browser window" }), browserHint));
  const choices = options.map((option) => {
    const input = el("input", { type: "checkbox", disabled: Boolean(option.issue),
      attrs: { "data-connect": option.id }, on: { change: update } });
    const text = option.issue || (offerAdapter(option.plugin) ? "Install adapter" : "");
    const label = el("label", { class: "plugin-start-option" }, input,
      el("span", {}, el("strong", { text: option.title }), note(option.about),
        text ? el("span", { class: "plugin-start-meta", text }) : null));
    return { ...option, input, label };
  });
  const picked = () => choices.filter((r) => r.input.checked && !r.input.disabled);
  function update() {
    const selected = picked();
    github.hidden = !selected.some((r) => r.id === "github-cli");
    const needsScope = !github.hidden && (!login || !validRepo(repo.value.trim()));
    const browsers = selected.filter((r) => browser(r));
    browserChoice.hidden = !browsers.length || !browsers.every(canInstall);
    browserHint.textContent = (browsers.some(r => !browser(r).system) ? "No system browser detected. " : "") +
      (browsers.some(r => !browser(r).installed) ? "Download a separate Chromium browser." : "Use Eva’s installed Chromium.");
    apply.textContent = selected.length ? "Connect " + selected.length + " & check" : "Connect";
    apply.disabled = !selected.length || needsScope;
    status.textContent = needsScope ? "Enter owner/repository and check sign-in." :
      selected.some((r) => offerAdapter(r.plugin)) ? "Eva will install the marked adapters." : "Sharing starts off.";
  }
  const optionsGrid = el("div", { class: "plugin-start-grid" }, choices.map(r => r.label));
  // Keep the optional browser download in view when selecting a browser
  // on a short screen. It is never selected by default.
  choices.filter(browser).at(-1)?.label.after(browserChoice);
  body.append(note("Choose new connections. Existing accounts stay unchanged."), optionsGrid, github);
  update();
  document.body.append(dialog);
  dialog.showModal();

  async function connect(row) {
    row.retry = false;
    const saved = await createPluginAccount({ first_connection: true, service: row.id,
      label: row.id + "-main", fields: row.fields, install_adapter: offerAdapter(row.plugin) });
    if (!active()) return;
    if (!saved?.ok || !saved.account?.id || !matchesAccess(saved.account, emptyAccess())) throw new Error();
    row.account = saved.account;
    if (row.headless) {
      const result = await selectPluginBrowser(row.account.id, row.id, installed ? "use" : "install", false);
      if (!active()) return;
      if (!result?.ok || !result.managed_browser || !result.browser_installed) throw new Error();
      installed = true;
    }
    const report = await fetchLocalPluginTools(row.account.id, { signal: stop.signal });
    if (!active()) return;
    if (report?.account_id !== row.account.id || !report.reachable || report.sign_in_verified === false ||
        !Array.isArray(report.tools)) throw new Error();
    const [task, ...names] = firstTasks[row.id];
    const tools = names.map((name) => report.tools.filter((t) => t.name === name));
    if (tools.some((t) => t.length !== 1 || t[0].allowed !== false)) {
      return "Connected. Review available tools in Plugins.";
    }
    row.tools = tools.flat();
    return task;
  }

  const selectedAgents = new Map();
  function review() {
    const ready = rows.filter((r) => r.tools && !r.shared);
    const chosen = ready.filter((r) => r.use.checked);
    const engines = [...selectedAgents].filter(([, box]) => box.checked).map(([id]) => id);
    const names = chosen.flatMap((r) => r.tools.map((t) => t.name));
    const limited = agents.filter(([key], i) => engines.includes(key) && names.some((n) => !supportsSharedTool(n, i + 1)));
    status.textContent = limited.length ? "Review unsupported tools for " + limited.map(([, label]) => label).join(", ") + "." :
      !engines.length ? "Choose an agent or finish without sharing." :
      !names.length ? "Select at least one task." : "Applies across projects.";
    apply.disabled = busy || !names.length || !engines.length || limited.length > 0;
    apply.textContent = "Share " + names.length + (names.length === 1 ? " tool" : " tools");
    return engines;
  }
  function showReview() {
    // Native can request a whole server. Its account switch has different
    // scope from the per-tool approvals for CLI agents.
    if (reviewNative && rows.some(r => r.account)) {
      title.textContent = "Eva Native access";
      close.textContent = "Keep sharing off";
      apply.hidden = true;
      status.textContent = "Connected accounts start with sharing off.";
      body.replaceChildren(note("Enabling an account lets Eva Native request its tools across projects. Review each account in Plugins."),
        ...rows.map(row => {
          const card = resultCard(row);
          if (row.account) card.append(control("Review " + row.title, () => {
            if (!active() || busy) return;
            dialog.close();
            reviewNative(row.id, row.account.id);
          }));
          return card;
        }));
      return;
    }
    const ready = rows.filter((r) => r.tools && !r.shared);
    if (!ready.length) return finish();
    title.textContent = "Share with Chat";
    close.textContent = "Keep sharing off";
    apply.hidden = false;
    const panel = el("div", { class: "plugin-start-agents" });
    for (const [id, label] of agents) {
      const unavailable = available.find((a) => a.id === id)?.available === false;
      const box = el("input", { type: "checkbox", disabled: unavailable,
        attrs: { "data-share-engine": id }, on: { change: review } });
      selectedAgents.set(id, box);
      panel.append(el("label", {}, box, label, unavailable ? " · unavailable" : ""));
    }
    body.replaceChildren(panel, note("Tools may run across projects without asking and send results to the model. For Codex and Claude, select the connection again in Chat."),
      ...rows.map((r) => r.card));
    for (const row of ready) {
      row.use = el("input", { type: "checkbox", checked: true, attrs: { "data-first-task": row.id },
        on: { change: review } });
      const names = row.tools.map((t) => el("code", { text: t.name }));
      row.message.textContent = firstTasks[row.id][0];
      row.card.replaceChildren(el("label", { class: "plugin-start-task" }, row.use,
        el("span", {}, el("strong", { text: row.title }), row.message,
          row.tools.some((t) => t.reads_only !== true) ? el("span", { class: "plugin-start-meta", text: "May make changes" }) : null,
          el("span", { class: "plugin-start-names" }, names))));
    }
    review();
  }

  async function share(row, engines) {
    const report = await fetchLocalPlugins({ fresh: true, signal: stop.signal });
    if (!active()) return;
    const plugin = report.plugins.find((p) => p.id === row.id);
    const account = plugin?.accounts?.find((a) => a.id === row.account.id);
    if (!sameAccount(account, row) || !matchesAccess(account, emptyAccess())) throw new Error();
    const next = emptyAccess();
    next.allowed_tools = row.tools.map((tool) => tool.name).sort();
    for (const id of engines) next[id + "_chat_tools"] = next.allowed_tools;
    const saved = await savePluginSharing(account.id, { ...emptyAccess(), enabled_projects: [] }, next, stop.signal);
    if (!active()) return;
    if (!saved?.ok || !sameAccount(saved.account, row) || !matchesAccess(saved.account, next)) throw new Error();
    row.shared = true;
    return "Shared with " + agents.filter(([id]) => engines.includes(id)).map(([, n]) => n).join(", ") + ".";
  }
  function connectionError(row, error) {
    if (row.account) {
      row.message.textContent = "Connected. Check the browser and tools in Plugins.";
      return;
    }
    if (error?.status === 409) {
      row.message.textContent = "Connection changed or installation in progress. Refresh Plugins to review.";
      return;
    }
    row.message.textContent = row.id === "blender"
      ? "Couldn’t install. Check uv, Git, Python 3.10+ and access to Blender and PyPI."
      : "Couldn’t confirm the connection. Check the requirements or retry.";
    row.retry = true;
  }
  function resultCard(row) {
    const button = row.retry ? control("Retry " + row.title, () => run(row)) : null;
    return el("div", { class: "plugin-start-result" }, el("strong", { text: row.title }), row.message, button);
  }
  function finish() {
    title.textContent = "Setup results";
    const count = rows.filter((r) => r.shared).length;
    status.textContent = count + " of " + rows.length + " plugins shared by this setup.";
    close.textContent = "Close";
    apply.hidden = true;
    for (const row of rows) {
      if (row.use && !row.use.checked) row.message.textContent = "Connected. Sharing left off.";
    }
    body.replaceChildren(...rows.map(resultCard));
  }

  let installed = false;
  async function run(retry) {
    if (busy || !active() || (retry ? !retry.retry || !rows.includes(retry) : apply.disabled || apply.hidden)) return;
    const sharing = started && !retry;
    const engines = sharing ? review() : [];
    if (sharing && apply.disabled) return;
    busy = started = true;
    apply.disabled = body.inert = true;
    close.textContent = "Stop after this one";
    title.textContent = sharing ? "Sharing tools" : "Checking connections";
    if (!sharing && !retry) {
      rows = picked();
      installed = rows.some((r) => browser(r)?.installed);
      for (const row of rows) {
        row.fields = row.id === "github-cli" ? { login, repository: repo.value.trim() } : {};
        row.headless = Boolean(browser(row) && !browserChoice.hidden && headless.checked);
        row.message = note("Waiting");
        row.card = resultCard(row);
      }
      body.replaceChildren(...rows.map((r) => r.card));
    }
    const queue = retry ? [retry] : rows.filter((r) => !sharing || (r.use?.checked && !r.shared));
    if (retry) {
      apply.hidden = true;
      for (const row of rows) {
        if (row.use && !row.use.checked) row.message.textContent = "Connected. Sharing left off.";
        if (row !== retry && row.use) row.tools = null;
        row.card = resultCard(row);
      }
      body.replaceChildren(...rows.map((r) => r.card));
    }
    for (const [index, row] of queue.entries()) {
      if (!active()) return;
      status.textContent = (index + 1) + " of " + queue.length + " · " + row.title;
      row.message.textContent = sharing ? "Saving…" : offerAdapter(row.plugin) ? "Installing and checking…" : "Checking…";
      try {
        const description = await (sharing ? share(row, engines) : connect(row));
        if (active()) row.message.textContent = description;
      } catch (error) {
        if (sharing) row.message.textContent = "Couldn’t confirm sharing. Review this account in Plugins.";
        else {
          connectionError(row, error);
          const card = resultCard(row);
          row.card.replaceWith(card);
          row.card = card;
        }
      }
    }
    if (!active()) return;
    body.inert = busy = false;
    if (sharing) finish();
    else if (!reviewNative && retry && !retry.tools && rows.every((r) => !r.tools || r.shared)) finish();
    else showReview();
    body.scrollTop = 0;
    close.focus();
  }
}
