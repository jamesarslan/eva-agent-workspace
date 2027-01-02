// Setup guidance and install controls derive from the host running Eva.
import { el } from "./dom.js";
import { chip, commandBox, notice } from "./components.js";

const LAUNCHER_NAMES = {
  node: "Node.js", npx: "npm", uvx: "uv", git: "Git", gh: "GitHub CLI", ntn: "Notion CLI",
  "neptune-memory": "Neptune Memory", eva: "Eva CLI", cc: "C build tools", cargo: "Rust and Cargo",
  rustc: "Rust", python: "Python", "firecrawl-local": "Firecrawl Local",
};

export function launcherIssue(runtime) {
  if (runtime === "unsupported") return "Unavailable on this host";
  return runtime ? "Needs " + (LAUNCHER_NAMES[runtime] || runtime) : "";
}

// A recommended service gets one row, in the same list as the rest of the
// catalog. The category filter still includes every recommendation.
const recommended = new Map([
  ["free-search", "Find public pages · No key or install"],
  ["playwright", "Browse pages in a separate browser"],
  ["blender", "Inspect and edit 3D scenes"],
  ["firecrawl-free", "Read public pages · Optional"],
]);

// Keep everyday accounts together. Each still appears under its own
// category when filtering, with exactly one setup form in the catalog.
const apps = new Map([
  ["slack", "Channel history and threads · Slack bot"],
  ["google-workspace", "Gmail, Drive and Calendar · Google OAuth"],
  ["microsoft-365", "Outlook and OneDrive · Microsoft sign-in"],
  ["notion", "Pages and databases · Sign-in or token"],
  ["github", "Repositories and issues · Access token"],
]);

// These are narrower ways to read an app, not requirements for its other accounts.
const cliMethods = new Map([
  ["notion-cli", { provider: "notion", label: "Read one page with Notion CLI" }],
  ["github-cli", { provider: "github", label: "Read one repository with GitHub CLI" }],
]);

export function cliMethod(plugin) {
  return plugin.setup && !plugin.preview ? cliMethods.get(plugin.id) : null;
}

const categoryNames = new Map(Object.entries({
  "3d": "3D design", automation: "Automation", browser: "Browsers", business: "Business",
  chat: "Chat", cloud: "Cloud services", code: "Development", data: "Databases",
  docs: "Reference", own: "Added by you", mail: "Mail & calendars", search: "Web search", voice: "Voice & calls", work: "Workspaces",
}));

export function pluginCategory(plugin) {
  const name = plugin.category?.trim() || "Other";
  return categoryNames.get(name.toLowerCase()) || name;
}

export function pluginGroups(plugins, grouped) {
  const byName = (a, b) => String(a.label || a.id).localeCompare(String(b.label || b.id));
  const saved = [], available = [], methods = [];
  for (const p of plugins) {
    if (p.added || p.accounts?.length) saved.push(p);
    else if (cliMethod(p)) methods.push(p);
    else available.push(p);
  }
  const quick = grouped ? [...recommended.keys()].map(id =>
    available.find(p => p.id === id && p.setup?.missing_launcher !== "unsupported")).filter(Boolean) : [];
  const connections = grouped ? [...apps.keys()].map(id =>
    available.find(p => p.id === id && p.setup && !p.preview)).filter(Boolean) : [];
  const categories = new Map();
  for (const plugin of available.filter(p => !quick.includes(p) && !connections.includes(p)).sort(byName)) {
    const title = grouped ? pluginCategory(plugin) : "Available";
    if (!categories.has(title)) categories.set(title, []);
    categories.get(title).push(plugin);
  }
  return [
    [saved.every(p => p.preview === true) ? "Saved examples" : "Connected", saved.sort(byName)],
    ["Everyday apps", connections, apps],
    ["Quick picks", quick, recommended],
    ...[...categories].sort(([a], [b]) => a.localeCompare(b)),
    ["Optional connections", methods.sort(byName)],
  ].filter(([, rows]) => rows.length);
}

function setupLink(href, text) {
  if (!/^https:\/\//.test(href)) return null;
  return el("a", { href, text, target: "_blank", rel: "noopener noreferrer" });
}

export function adapterActions(plugin, install, savingKey, error) {
  const account = plugin.accounts?.find((account) => account.id && !account._synthetic);
  if (!account || !install || !canManageAdapter(plugin)) return null;
  const repair = plugin.setup.installed;
  const busy = savingKey === "adapter:" + plugin.id;
  const title = repair ? "Reinstall adapter" : "Install adapter";
  const action = el("button", {
    class: "btn sm", type: "button", text: busy ? "Installing…" : title,
    disabled: Boolean(savingKey || plugin.setup.missing_launcher), attrs: { "data-plugin-install": plugin.id },
    on: { click: () => install(account.id, plugin.id, repair) },
  });
  const body = el("div", { class: "plugin-permission-options" },
    el("span", { class: "hint", text: "Download the adapter for all " + (plugin.label || plugin.id) +
      " accounts on this computer. Your saved permissions stay the same." }),
    action, error ? notice("danger", error) : null);
  if (!repair) return body;
  return el("details", { class: "plugin-setup-more", attrs: busy || error ? { open: "" } : {} },
    el("summary", { text: "Repair installation" }), body);
}

function canManageAdapter(plugin) {
  return ["playwright", "chrome-devtools", "my-chrome", "blender", "firecrawl-local"].includes(plugin.id) &&
    plugin.transport === "stdio" && plugin.setup?.installable === true && typeof plugin.setup.installed === "boolean";
}

export function offerAdapter(plugin) {
  return canManageAdapter(plugin) && !plugin.setup.installed;
}

function quickGuide(plugin) {
  return Boolean(plugin.setup) && (apps.has(plugin.id) ||
    ["playwright", "chrome-devtools", "blender", "firecrawl-local", "firecrawl-free", "firecrawl-cloud", "free-search", "github-cli", "notion-cli", "neptune-memory"].includes(plugin.id));
}

/** Say which program the computer running Eva still needs. */
export function launcherNotice(s, onRetry) {
  const runtime = s.missing_launcher;
  const installer = setupLink(s.launcher_docs_url, "Get " + (["cargo", "rustc"].includes(runtime)
    ? "Rust" : ["node", "npx"].includes(runtime) ? "Node.js" : LAUNCHER_NAMES[runtime] || runtime) + " ↗");
  const packageName = ["node", "npx"].includes(runtime) ? "Node.js LTS with npm" : LAUNCHER_NAMES[runtime];
  const hint = runtime === "neptune-memory"
    ? "Set up Neptune Memory 2.45.2 and register a graph on the Mac or Linux host running Eva. Eva checks the vendor launcher in ~/.local/bin."
    : runtime === "eva"
    ? "Install the Eva CLI beside eva-d on the computer running Eva."
    : "Eva cannot find " + runtime + ". Install " + (packageName || runtime) + " on the computer running Eva. Restart Eva if the PATH has changed.";
  return notice("warn", hint, { actions: [
    installer, el("button", { class: "btn sm", type: "button", text: "Check again", on: { click: () => onRetry?.() } }),
  ] });
}

/** eva.toml can limit the main assistant to named accounts. */
export function configNotice(account) {
  return notice("warn",
    'The main assistant cannot use this account. To grant access, add "' + account.id +
    '" to the plugins list under [agents.eva] in eva.toml and restart Eva.');
}

export function cliChoice(plugin, alternatives, review) {
  const option = alternatives.find(p => cliMethod(p)?.provider === plugin.id &&
    !p.added && !p.accounts?.length && p.setup.missing_launcher !== "unsupported");
  return option && el("button", { class: "btn sm quiet", type: "button", text: cliMethod(option).label,
    attrs: { "data-plugin-alternative": option.id }, on: { click: () => review(option.id) } });
}

function cliGuide(plugin, onRetry, alternatives, review) {
  const s = plugin.setup;
  const guide = el("div", { class: "plugin-guide cli-guide" });
  const provider = alternatives.find(p => p.id === cliMethod(plugin).provider);
  const runtime = s.missing_launcher;
  if (runtime) {
    const name = LAUNCHER_NAMES[runtime] || runtime;
    const host = { macos: "Mac", windows: "Windows computer", linux: "Linux computer" }[s.host_os] || "computer";
    guide.append(el("p", { text: "Install " + name + " on the " + host + " running Eva, then check again.",
        attrs: { role: "status" } }),
      el("div", { class: "plugin-guide-meta" }, setupLink(s.launcher_docs_url, "Get " + name + " ↗"),
        el("button", { class: "btn sm", type: "button", text: "Check again", attrs: { "data-check-launcher": "" },
          on: { click: async () => {
            await onRetry?.();
            // Refresh replaces the row. Report an unchanged prerequisite
            // there, or move to the sign-in check once the program is ready.
            const row = document.querySelector('[data-plugin-id="' + plugin.id + '"][open]');
            const retry = row?.querySelector("[data-check-launcher]");
            if (retry) {
              row.querySelector(".cli-guide [role=status]").textContent =
                "Eva still can’t find " + name + ". If you just installed it, restart Eva and check again.";
            }
            if (document.activeElement === document.body) {
              (retry || row?.querySelector("[data-check-notion-login], [data-check-github-login]"))?.focus({ preventScroll: true });
            }
          } } })));
  } else {
    if (s.scopes_note) guide.append(el("p", { text: s.scopes_note }));
    if (s.warning) guide.append(el("p", { class: "hint", text: s.warning }));
    guide.append(el("details", { class: "plugin-setup-more" },
      el("summary", { text: "Sign-in and network details" }),
      el("div", { class: "plugin-permission-options" },
        el("ol", { class: "plugin-setup-steps" }, (plugin.setup_steps || []).slice(1).map(text => el("li", { text }))),
        s.network, setupLink(s.docs_url, "Setup guide ↗"))));
  }
  if (provider && !provider.preview) {
    guide.append(el("div", { class: "plugin-guide-meta" }, el("button", { class: "btn sm quiet",
      type: "button", text: provider.accounts?.length ? "View saved " + provider.label : "Other ways to connect " + provider.label,
      attrs: { "data-plugin-alternative": provider.id }, on: { click: () => review(provider.id) } })));
  }
  return guide;
}

export function pluginSetupGuide(plugin, onRetry, alternatives, review) {
  const s = plugin.setup;
  if (cliMethod(plugin) && s.missing_launcher !== "unsupported") return cliGuide(plugin, onRetry, alternatives, review);
  const guide = el("div", { class: "plugin-guide" });
  const auth = { none: "No key", token: plugin.fields?.length && !plugin.fields.some(f => f.required) ? "Key optional" : "Key required", "server-login": "Sign in with provider" };
  const platform = { macos: "macOS", linux: "Linux", windows: "Windows" }[s.host_os];
  const localReader = plugin.id === "firecrawl-local";
  const unsupported = s.missing_launcher === "unsupported";
  const host = unsupported ? platform || "Eva host" :
    s.launcher ? (platform || "Eva host") + " · " + (LAUNCHER_NAMES[s.launcher] || s.launcher) :
    plugin.transport === "http" ? "Hosted server" : "Trigger only";
  const version = ["hosted", "builtin"].includes(s.version) ? "" : s.version;
  guide.append(el("div", { class: "plugin-guide-meta" },
    chip(host), chip(plugin.id === "neptune-memory" ? "Vendor graph access" : plugin.id === "github-cli" ? "GitHub CLI sign-in" : plugin.id === "notion-cli" ? "Notion CLI sign-in" : auth[s.auth] || "Check sign-in"), [s.publisher, version].filter(Boolean).join(" · "),
    setupLink(s.docs_url, "Setup guide ↗"),
    setupLink(s.application_url, plugin.id === "slack" ? "Create a read-only Slack app ↗" : plugin.id === "blender" ? "Get Blender ↗" :
      plugin.id === "firecrawl-cloud" ? "Get an API key ↗" : "Get Chrome ↗"),
  ));
  if (unsupported) {
    guide.append(notice("warn", "Local builds require macOS or Linux on ARM64 or x86-64. Use hosted Firecrawl or Eva Native’s built-in page reader here."));
  } else if (s.missing_launcher) {
    guide.append(launcherNotice(s, onRetry));
  }
  if (s.installed === true && !unsupported) {
    guide.append(el("span", { text: "Adapter installed in Eva. New connections reuse it." }));
  } else if (localReader && offerAdapter(plugin)) {
    guide.append(el("span", { class: "plugin-install-notice",
      text: "Eva downloads and builds the reader from crates.io. Allow several minutes and space for build files. No API key or Docker needed." }));
  } else if (offerAdapter(plugin)) {
    const tools = plugin.id === "blender" ? "uv, Git and Python 3.10 or later (3.12+ on Windows ARM64)" : "Node.js and npm";
    const app = plugin.id === "blender" ? "Blender 5.1 or later" : "the browser";
    guide.append(el("span", { class: "plugin-install-notice", text:
      (plugin.added ? "" : "Install & connect downloads this adapter to Eva’s data folder and runs it. ") +
      (s.browser && s.host_os === "macos" ? "Requires " + tools + ". The first download can take a minute."
        : s.browser?.supported ? "Requires " + tools + ". Use an installed browser or add a headless browser after connecting."
        : "Requires " + tools + ". Install " + app + " separately. The first download can take a minute.") }));
  } else if (["npx", "uvx"].includes(s.launcher)) {
    guide.append(el("span", { text: "Connecting can download and run this package on the computer running Eva." }));
  }
  const steps = Array.isArray(plugin.setup_steps) ? plugin.setup_steps.filter(Boolean) : [];
  const quick = quickGuide(plugin);
  const browser = ["playwright", "chrome-devtools"].includes(plugin.id);
  const missingNode = ["node", "npx"].includes(s.missing_launcher);
  if (browser && s.host_os === "macos") {
    guide.append(el("span", { text: "On a Mac it works in Eva’s small browser and never in your Chrome." +
      (s.browser?.installed ? "" : " Eva gets it from Google after one more press, " + (s.browser?.megabytes || 100) + " MB, once.") }));
  } else if (browser && s.browser?.supported) {
    if (!plugin.added && !s.browser.system) guide.append(el("span", { class: "hint",
      text: s.browser.installed ? "Select the existing headless browser after connecting." :
        "No system browser detected. The optional headless browser runs with a separate profile." }));
  } else if (browser && s.host_os === "windows") {
    guide.append(el("span", { text: "On the Windows computer running Eva, install stable Chrome" +
      (missingNode || s.installed ? "." : " and Node.js LTS with npm. Keep node.exe and npx.cmd in the same folder.") }));
  } else if (quick && steps.length && !unsupported && (!localReader || s.missing_launcher)) guide.append(el("span", { text: steps[0] }));
  const more = el("div", { class: "plugin-permission-options" });
  if (steps.length && !unsupported) {
    const from = localReader ? (s.installed ? 2 : s.missing_launcher ? 1 : 0) : quick ? 1 : 0;
    if (steps.length > from) more.append(el("ol", { class: "plugin-setup-steps" }, steps.slice(from).map((text) => el("li", { text }))));
  }
  if (quick || ["browser", "search"].includes(String(plugin.category).toLowerCase())) {
    more.append(el("span", { text: "Eva Native uses it in every project. The menu on its page turns it on for other programs." }));
    if (browser) {
      if (s.host_os === "linux") more.append(el("span", { text: "Linux runs stable Chrome or a supported system Chromium package without a window." }));
      more.append(el("span", { text: "In Pi and OMP Safe mode, browser navigation needs a read-only label. These servers currently omit that label for navigation." }));
    }
  }
  if (s.network) more.append(el("span", {}, el("strong", { text: "Network  " }), s.network));
  if (s.scopes_note && !unsupported) (localReader ? more : guide).append(el("span", { text: s.scopes_note }));
  const otherOptions = {
    "firecrawl-local": [["firecrawl-free", "Use hosted Firecrawl"], ["free-search", "Find pages with Exa (optional)"]],
    "firecrawl-free": [["firecrawl-local", "Read pages locally"], ["firecrawl-cloud", "Use Firecrawl with an API key"], ["free-search", "Try Exa web search"]],
  }[plugin.id];
  const cli = cliChoice(plugin, alternatives, review);
  if (cli) guide.append(el("div", { class: "plugin-guide-meta" }, cli));
  if (Array.isArray(otherOptions)) {
    const choices = otherOptions.filter(([id]) => alternatives.some((p) => p.id === id && p.setup?.missing_launcher !== "unsupported"));
    if (choices.length) guide.append(el("div", { class: "plugin-guide-meta" },
      choices.map(([id, text]) => el("button", { class: "btn sm", type: "button", text,
        attrs: { "data-plugin-alternative": id }, on: { click: () => review(id) } }))));
  }
  if (s.warning && !unsupported) guide.append(notice("warn", s.warning));
  if (s.login?.length) guide.append(el("span", { text: "Run the provider sign-in command on the computer running Eva." }), commandBox(s.login.join(" ")));
  more.append(el("small", { class: "hint", text: plugin.transport === "none"
    ? "This connection supports triggers. Checking settings does not contact the server."
    : "A successful connection check lists tools. It does not run them or verify access to a particular page, file or app." }));
  guide.append(el("details", { class: "plugin-setup-more" },
    el("summary", { text: quick ? "Setup steps and compatible Chat engines" : "Setup and network details" }), more));
  return guide;
}
