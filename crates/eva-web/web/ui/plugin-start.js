// Connect several new services at once. Existing accounts stay as they are.
import { el } from "./dom.js";
import { currentSessionRevision, checkPlugin, createPluginAccount, checkGithubLogin, selectPluginBrowser } from "./api.js";
import { inShort } from "./app-rules.js";
import { offerAdapter, launcherIssue } from "./plugin-setup.js";
import { smallBrowserFirst } from "./small-browser.js";

const services = [
  ["playwright", "Playwright", "Open pages and read their contents."],
  ["chrome-devtools", "Chrome DevTools", "Inspect a page in Chrome."],
  ["blender", "Blender", "Read a 3D scene. Requires Blender 5.1+."],
  ["free-search", "Web search", "Optional. Sends searches to Exa, without a key."],
  ["github-cli", "GitHub", "Read releases in one repository."],
  ["firecrawl-local", "Firecrawl Local", "Read public pages. Building can take a few minutes."],
];
const note = (text) => el("p", { class: "hint", text });
const control = (text, click, id) => el("button", { type: "button", class: "btn sm", text, id, on: { click } });
const browser = (row) => row.plugin.setup.browser;
// On a Mac there is only Eva's small browser. The person's Chrome is never started.
const ownBrowser = (row) => Boolean(browser(row)) && row.plugin.setup.host_os === "macos";
const canInstall = (row) => browser(row)?.supported && !browser(row).damaged;
const validRepo = (name) => /^[\w-]{1,39}\/[\w.-]{1,100}$/.test(name) && !/\/\.{1,2}$/.test(name);

export function pluginSetupButton(plugins, refresh) {
  const options = services.flatMap(([id, title, about]) => {
    const plugin = plugins.find((p) => p.id === id);
    if (!plugin?.setup || plugin.added || plugin.account_id || plugin.accounts?.length) return [];
    return [{ plugin, id, title, about, issue: launcherIssue(plugin.setup.missing_launcher) }];
  });
  if (!options.some((row) => !row.issue)) return null;
  return control("Add several", () => openSetup(options, refresh), "add-plugins");
}

function openSetup(options, refresh) {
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
    browserChoice.hidden = !browsers.length || !browsers.every(canInstall) || browsers.every(ownBrowser);
    browserHint.textContent = (browsers.some(r => !browser(r).system) ? "No system browser detected. " : "") +
      (browsers.some(r => !browser(r).installed) ? "Download a separate Chromium browser." : "Use Eva’s installed Chromium.");
    apply.textContent = selected.length ? "Connect " + selected.length + " & check" : "Connect";
    apply.disabled = !selected.length || needsScope;
    status.textContent = needsScope ? "Enter owner/repository and check sign-in." :
      selected.some((r) => offerAdapter(r.plugin)) ? "Eva will install the marked adapters." : "Eva’s agents can use them then. They read alone and ask before changes.";
  }
  const optionsGrid = el("div", { class: "plugin-start-grid" }, choices.map(r => r.label));
  // Keep the optional browser download in view when selecting a browser
  // on a short screen. A download is never selected by default.
  choices.filter(browser).at(-1)?.label.after(browserChoice);
  body.append(note("Choose new connections. Existing accounts stay unchanged."), optionsGrid, github);
  update();
  document.body.append(dialog);
  dialog.showModal();

  let installed = false;
  async function connect(row) {
    row.retry = false;
    if (ownBrowser(row) && !installed) {
      try { await smallBrowserFirst(browser(row)); } catch (e) { row.retry = true; return e.message; }
      installed = true;
    }
    const saved = await createPluginAccount({ first_connection: true, service: row.id,
      label: row.id + "-main", fields: row.fields, install_adapter: offerAdapter(row.plugin) });
    if (!active()) return;
    if (!saved?.ok || !saved.account?.id) throw new Error();
    row.account = saved.account;
    const managed = row.account.managed_browser === true;
    if (browser(row) && !ownBrowser(row) && row.headless !== managed) {
      const result = await selectPluginBrowser(row.account.id, row.id, !row.headless ? "system" : installed ? "use" : "install", managed);
      if (!active()) return;
      if (!result?.ok || result.managed_browser !== row.headless || row.headless && !result.browser_installed) throw new Error();
      installed ||= row.headless;
    }
    const seen = await checkPlugin(row.account.id, { signal: stop.signal });
    return seen.ok ? "Ready. " + inShort(seen.app) : "Connected. " + seen.problem;
  }
  function connectionError(row, error) {
    if (row.account) return "Connected. Check the browser and the tools on its page.";
    if (error?.status === 409) return "Connection changed or installation in progress. Refresh Plugins to review.";
    row.retry = true;
    return row.id === "blender"
      ? "Couldn’t install. Check uv, Git, Python 3.10+ and access to Blender and PyPI."
      : "Couldn’t confirm the connection. Check the requirements or retry.";
  }
  function resultCard(row) {
    const button = row.retry ? control("Retry " + row.title, () => run(row))
      : row.account && el("a", { class: "btn sm", href: "#/plugins?app=" + encodeURIComponent(row.account.id), text: "Open" });
    return el("div", { class: "plugin-start-result" }, el("strong", { text: row.title }), row.message, button);
  }
  const showResults = () => body.replaceChildren(...rows.map(resultCard));

  async function run(retry) {
    if (busy || !active() || (retry ? !retry.retry || !rows.includes(retry) : started || apply.disabled)) return;
    busy = started = true;
    apply.disabled = body.inert = true;
    close.textContent = "Stop after this one";
    title.textContent = "Checking connections";
    if (!retry) {
      rows = picked();
      installed = rows.some((r) => browser(r)?.installed);
      for (const row of rows) {
        row.fields = row.id === "github-cli" ? { login, repository: repo.value.trim() } : {};
        row.headless = Boolean(browser(row) && !browserChoice.hidden && headless.checked);
        row.message = note("Waiting");
      }
    }
    apply.hidden = true;
    showResults();
    const queue = retry ? [retry] : rows;
    for (const [index, row] of queue.entries()) {
      if (!active()) return;
      status.textContent = (index + 1) + " of " + queue.length + " · " + row.title;
      row.message.textContent = offerAdapter(row.plugin) ? "Installing and checking…" : "Checking…";
      try { row.message.textContent = await connect(row) || ""; } catch (error) { row.message.textContent = connectionError(row, error); }
    }
    if (!active()) return;
    body.inert = busy = false;
    title.textContent = "Connected";
    status.textContent = rows.filter((r) => r.account).length + " of " + rows.length + " connected.";
    close.textContent = "Done";
    showResults();
    body.scrollTop = 0;
    close.focus();
  }
}
