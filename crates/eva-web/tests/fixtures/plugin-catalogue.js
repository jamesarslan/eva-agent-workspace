// The catalogue of the real Plugins page against synthetic, in-memory answers. Nothing is shared or connected
// without a press.
(async () => {
  const issues = [];
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const query = (selector) => document.querySelector(selector);
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    throw new Error("Timed out waiting for " + label);
  };
  const value = (selector, val, event = "change") => {
    const input = query(selector);
    input.value = val;
    input.dispatchEvent(new Event(event, { bubbles: true }));
  };
  const id = "a000000000000001";
  const account = {
    id, label: "Team A", name: "work", ready: true, key_state: "ready",
    enabled_harnesses: ["eva", "omp"], allowed_tools: ["list_issues", "write_issue"],
    omp_chat_tools: [], pi_chat_tools: [], fields: { url: "unsearchable.example.com" },
    enabled_projects: ["\\\\?\\C:\\Demo\\old", "C:\\Demo\\unlisted"],
  };
  const plugins = [
    { id: "notion-cli", label: "Notion CLI (read only)", added: false, category: "Work", transport: "stdio",
      fields: ["workspace_id", "connection_id", "page_id"].map(key => ({ key, label: key, required: true })),
      accounts: [], read_only_enforced: false, read_only_note: "Read only",
      setup: { host_os: "windows", auth: "none", launcher: "eva" } },
    { id: "notion", label: "Notion", added: false, category: "Work", transport: "http", accounts: [], setup: { host_os: "windows" } },
    { id: "github-cli", label: "GitHub CLI (read only)", added: false, category: "Code", transport: "stdio",
      fields: [{ key: "login", label: "Login", required: true }, { key: "repository", label: "Repository", required: true }],
      accounts: [], read_only_enforced: false, read_only_note: "Read only",
      setup: { host_os: "windows", auth: "none", launcher: "eva", launcher_docs_url: "https://cli.github.com/" } },
    { id: "github", label: "GitHub", added: true, category: "Code", transport: "http", accounts: [account], setup: { host_os: "windows" } },
    { id: "imap", label: "IMAP", added: true, category: "Mail", transport: "none",
      accounts: [{ ...account, id: "a000000000000002", name: "inbox", label: "Inbox", ready: false, needs_key: true }] },
    { id: "playwright", label: "Playwright", added: false, category: "Browser", transport: "stdio", read_only_enforced: false,
      setup: { publisher: "Microsoft", installable: true, installed: false, auth: "none", launcher: "npx", missing_launcher: "npx", host_os: "linux", application_url: "https://example.com/chrome",
        docs_url: "https://example.com/guide", launcher_docs_url: "https://example.com/setup", warning: "Check page scripts." } },
    { id: "blender", label: "Blender", added: false, category: "3D", transport: "stdio", read_only_enforced: false,
      fields: [{ key: "blender_path", label: "Blender path" }],
      setup: { publisher: "Blender Lab", installable: true, installed: false, auth: "none", launcher: "uvx", missing_launcher: "git", host_os: "macos",
        launcher_docs_url: "https://example.com/git", application_url: "https://example.com/blender" } },
    { id: "chrome-devtools", label: "Chrome DevTools", added: false, category: "Browser", transport: "stdio", read_only_enforced: false,
      setup: { publisher: "Google", installable: true, installed: false, auth: "none", launcher: "npx", host_os: "windows", application_url: "https://example.com/chrome" } },
    { id: "firecrawl-free", label: "Firecrawl (no key)", added: false, category: "Search", transport: "http",
      setup: { publisher: "Firecrawl", auth: "none", version: "hosted" } },
    { id: "firecrawl-cloud", label: "Firecrawl (API key)", added: false, category: "Search", transport: "http",
      setup: { publisher: "Firecrawl", auth: "token", version: "hosted", application_url: "https://example.com/keys" } },
    { id: "free-search", label: "Exa", added: false, category: "Search", transport: "http",
      setup: { publisher: "Exa", auth: "none", version: "hosted" } },
  ];
  const agents = [
    { id: "eva", name: "Eva", engine: "harness", enabled: true, policy_accounts: [id], omp_read_only: true, pi_read_only: true },
    { id: "desk", name: "Desk", engine: "omp", enabled: true, policy_accounts: [] },
    { id: "reader", name: "Reader", engine: "freehand", enabled: true, policy_accounts: [id], freehand_server_access: false },
  ];
  const original = window.fetch.bind(window);
  const asked = [];
  let projectLists = 0, githubLogins = 0;
  const workspace = "a".repeat(32), connection = "b".repeat(32), pageId = "c".repeat(32);
  const notionChecks = [];
  let finishNotionLogin;
  let finishGithubLogin;
  const permissions = [];
  const installs = [];
  const maintenance = [];
  const chrome = plugins.find((p) => p.id === "chrome-devtools");
  const browserId = "a000000000000003";
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/local/plugins/notion-cli/login" && opts.method === "POST") {
      notionChecks.push(JSON.parse(opts.body));
      check(opts.redirect === "error", "unexpected Notion redirect");
      if (notionChecks.length === 1) return Response.json({ error: "No active login" }, { status: 400 });
      const reply = Response.json({ ok: true, workspace_id: workspace, connection_id: connection, workspace_name: "Workshop" });
      if (notionChecks.length === 3) return new Promise(resolve => { finishNotionLogin = () => resolve(reply); });
      return reply;
    }
    if (path === "/api/local/plugins/github-cli/login" && opts.method === "POST") {
      githubLogins++;
      check(opts.redirect === "error" && opts.body === "{}", "unexpected login query");
      if (githubLogins === 1) return Response.json({ error: "No active login" }, { status: 400 });
      if (githubLogins === 2) return Response.json({ ok: true, login: "reader" });
      return new Promise((resolve) => { finishGithubLogin = () => resolve(Response.json({ ok: true, login: "reviewer" })); });
    }
    if (path === "/api/local/plugins") return Response.json({ plugins, agents, new_app_full_access:true });
    if (path === "/api/local/plugins/accounts" && opts.method === "POST") {
      const body = JSON.parse(opts.body);
      installs.push(body);
      if (installs.length === 1) return Response.json({ error: "Install unavailable" }, { status: 400 });
      const browser = { ...account, id: browserId, label: body.label, enabled_harnesses: [], allowed_tools: [] };
      chrome.accounts = [browser];
      chrome.added = true;
      // Model a previously connected browser whose adapter needs repair.
      return Response.json({ ok: true, account: browser });
    }
    const [, account_id, part] = path.match(/^\/api\/local\/plugins\/(a0+[13])\/(tools|check|who)$/) || [];
    if (part) {
      asked.push(account_id + " " + part);
      const app = { account_id, label: "Team A", service: "github", service_label: "GitHub", on: true, listed: "2026-12-20T09:00:00Z", looks_only: false, fixed: "", programs: [],
        groups: ["Reads", "Changes", "Deletes, sends or pays"].map((label, i) => ({ id: ["reads", "changes", "danger"][i], label, rule: i ? "ask" : "allow", different: 0, fresh: 0, tools: [] })) };
      return Response.json(part === "check" ? { ok: true, app } : app);
    }
    if (path === "/api/local/plugins/" + browserId + "/install" && opts.method === "POST") {
      maintenance.push(JSON.parse(opts.body));
      chrome.setup.installed = true;
      return Response.json({ ok: true, installed: true });
    }
    if (path === "/api/local/projects" && query("#plugin-projects")) {
      projectLists++;
      return Response.json({ projects: [
        { id: "p_local", name: "Local", folder: "C:\\Demo\\local", folder_exists: true },
        { id: "p_old", name: "Archived", folder: "c:/demo/OLD", folder_exists: false },
        { id: "p_missing", name: "Missing", folder: "C:\\Demo\\missing", folder_exists: false },
        { id: "p_remote", name: "Remote", folder: "C:\\Demo\\remote", remote: true, folder_exists: true },
        { id: "p_box", name: "Sandbox", folder: "C:\\Demo\\box", folder_exists: true, sandbox_enabled: true },
        { id: "p_hidden", name: "Disabled", folder: "C:\\Demo\\hidden", folder_exists: true, shown: false },
        { id: "p_share", name: "Windows share", folder: "//server/share/Orbit", folder_exists: true },
        { id: "p_posix", name: "Case sensitive", folder: "/tmp/Orbit", folder_exists: true },
      ] });
    }
    if (path === "/api/local/plugins/" + id + "/project" && opts.method === "POST") {
      const body = JSON.parse(opts.body);
      permissions.push(body);
      check(Object.keys(body).sort().join() === "enabled,project_id", "full project list or engine changes");
      if (permissions.length === 3) return Response.json({ error: "Review again." }, { status: 409 });
      if (body.enabled) account.enabled_projects.push("C:\\Demo\\local");
      else account.enabled_projects = account.enabled_projects.filter((p) => p !== "C:\\Demo\\local");
      return Response.json({ ok: true, account });
    }
    if (path.startsWith("/api/local/plugins/") || (opts.method || "GET") !== "GET") {
      issues.push("unexpected request " + path);
      return Response.json({}, { status: 400 });
    }
    return original(url, opts);
  };
  try {
    location.hash = "#/plugins";
    const connected = () => query('[data-your-plugin="' + id + '"]');
    await wait(connected, "installed account");
    const page = name => query('[data-plugin-page="' + name + '"]');
    const active = name => page(name)?.getAttribute("aria-selected") === "true";
    const press = key => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
    const visible = node => !!node?.getClientRects().length;
    const directory = () => [...document.querySelectorAll("[data-plugin-id]")].map(node => node.dataset.pluginId);
    const fits = node => visible(node) && node.scrollWidth <= node.clientWidth + 1 &&
      node.getBoundingClientRect().right <= innerWidth + 1;
    check(active("catalog") && !visible(query(".mcp-section")) && !page("access"), "overlapping plugin views");
    // "Your apps" shows the connected ones already.
    const available = plugins.filter(plugin => !plugin.accounts?.length);
    check(directory().length === available.length && new Set(directory()).size === available.length,
      "duplicate or missing directory service: " + directory());
    page("catalog").focus();
    press("ArrowRight");
    check(active("saved") && visible(connected()) && !directory().length, "saved account view");
    press("ArrowRight");
    check(active("servers") && visible(query("#custom-mcp-servers-panel")) && !visible(query(".plugin-directory")),
      "custom server page");
    const http = () => query('[data-mcp-kind="http"]');
    await wait(http, "custom server transports");
    http().focus();
    http().click();
    check(document.activeElement === http() && visible(query("#mcp-server-url")), "transport choice lost focus");
    page("servers").focus();
    press("End");
    check(active("kits") && document.activeElement === page("kits"), "starter kits focus");
    press("Home");
    check(active("catalog") && document.activeElement === page("catalog") && fits(query(".plugin-pages")),
      "catalog focus");
    page("saved").click();
    check(document.querySelectorAll("[data-your-plugin]").length === 2 && !directory().length, "connected filter");
    page("catalog").click();
    value("#plugins-filter", "category:Browsers");
    check(directory().sort().join() === "chrome-devtools,playwright", "recommended service missing from category");
    value("#plugins-search-input", "Team A", "input");
    check(!directory().length && visible(query("#plugin-catalog button")), "category search empty state");
    query("#plugin-catalog button").click();
    check(directory().length === available.length && document.activeElement?.id === "plugins-search-input" &&
      !query("#plugins-filter").value && !query("#plugins-search-input").value, "clear search and filter");
    check(!asked.length && !installs.length, "looking at the catalogue asked an app for its tools");
    const tasks = [...document.querySelectorAll(".plugin-quick-tasks [data-plugin-setup]")];
    check(tasks.map((b) => b.dataset.pluginSetup).join() === "free-search,playwright,blender,firecrawl-free",
      "first tasks duplicated, absent or out of order");
    check(tasks[0]?.textContent.includes("No key or install") && tasks[1]?.textContent.includes("Needs npm") &&
      tasks[2]?.textContent.includes("Needs Git") && tasks[3]?.textContent.includes("Optional"), "unclear requirements");
    tasks[1].focus();
    tasks[1].click();
    await wait(() => query(".plugin-guide"), "setup guide");
    check(document.activeElement === query('[data-plugin-setup="playwright"]'), "expanded service lost keyboard focus");
    check(query(".plugin-guide").textContent.includes("cannot find npx"), "missing package launcher");
    check(query(".plugin-guide").textContent.includes("turns it on for other programs") &&
      query(".plugin-guide").textContent.includes("OMP Safe mode"), "missing browser compatibility");
    check(query('.plugin-guide a[href="https://example.com/guide"]')?.rel.includes("noopener"), "safe guide link");
    check(query('.plugin-guide a[href="https://example.com/setup"]')?.rel.includes("noreferrer"), "runtime installer link");
    check(query('.plugin-guide a[href="https://example.com/chrome"]')?.rel.includes("noopener"), "Chrome link");
    check(query(".plugin-guide").textContent.includes("Linux runs stable Chrome or a supported system Chromium package without a window"), "Linux host hint");
    check(!query(".plugin-setup-form input:checked"), "automatic account access");
    check(query('[data-plugin-save-account="playwright"]').disabled, "unavailable package manager offered installation");
    check(!query('.plugin-setup-form input[type="checkbox"]'), "the form asks for permissions too");
    value("#plugin-form-playwright-label", "Test browser", "input");
    page("servers").click();
    page("catalog").click();
    check(query("#plugin-form-playwright-label")?.value === "Test browser", "draft lost when switching views");
    query('[data-plugin-setup="blender"]').click();
    await wait(() => query('[data-plugin-id="blender"] .plugin-guide'), "Blender setup");
    check(query('[data-plugin-id="blender"] .plugin-guide').textContent.includes("Install Git"), "missing Git guidance");
    check(query('[data-plugin-id="blender"] .plugin-guide').textContent.includes("macOS"), "missing host platform");
    check(query('[data-plugin-account-form="blender"] input[id$="-blender_path"]').placeholder === "/Applications/Blender.app",
      "missing Mac Blender path");
    value("#plugins-filter", "new");
    query('[data-plugin-setup="chrome-devtools"]').click();
    await wait(() => query('[data-plugin-id="chrome-devtools"] .plugin-guide'), "Chrome setup");
    check(query('[data-plugin-id="chrome-devtools"] .plugin-guide').textContent.includes("npx.cmd"), "Windows launcher hint");
    const connect = () => query('[data-plugin-save-account="chrome-devtools"]');
    check(connect()?.textContent === "Install & connect" && !installs.length, "passive installation or hidden download");
    const optIn = () => query('[data-plugin-account-form="chrome-devtools"] .native-access input');
    check(optIn()?.checked, "new apps should offer Eva Native");
    const full = () => query('[data-plugin-account-form="chrome-devtools"] .native-access:last-of-type input');
    check(full()?.checked && full() !== optIn() && full().parentNode.textContent.includes("deleting"), "missing full access choice or warning");
    full().click();
    check(!full().checked && optIn().checked, "full access could not be disabled independently");
    full().click();
    optIn().click();
    check(!full().checked && full().disabled, "unshared app offers full access");
    connect().click();
    check(connect().disabled && connect().textContent.includes("Installing"), "duplicate install possible");
    connect().click();
    await wait(() => query('[data-plugin-account-form="chrome-devtools"]')?.textContent.includes("Install unavailable"),
      "recoverable install error");
    check(query("#plugins-filter").value === "new", "failed install lost its filter");
    check(installs.length === 1 && installs[0].install_adapter === true && installs[0].service === chrome.id &&
      !optIn().checked && JSON.stringify(installs[0].enabled_harnesses) === "[]" && Object.keys(installs[0]).sort().join() === "enabled_harnesses,fields,install_adapter,label,secrets,service", "unexpected choices during install: " + Object.keys(installs[0]));
    optIn().click();
    connect().click();
    // The app is asked for its tools once, and its page shows what is left to do.
    const manage = () => query('[data-plugin-install="chrome-devtools"]');
    await wait(() => location.hash === "#/plugins?app=" + browserId && manage()?.textContent === "Install adapter" && !manage().disabled, "the page of the new app");
    check(installs[1].full_access === true, "full app access missing");
    check(JSON.stringify(installs[1].enabled_harnesses) === '["eva"]', "granted access beyond Eva Native");
    check(asked[0] === browserId + " check" && !maintenance.length && visible(manage()), "a new app was not asked once: " + asked);
    manage().click();
    await wait(() => maintenance.length && !query('[data-plugin-install]'), "adapter installed");
    const menu = async name => {
      query('.app-page [aria-haspopup="menu"]').click();
      await wait(() => query(".menu[role=menu]"), "the menu");
      [...document.querySelectorAll(".menu [role=menuitem]")].find(item => item.textContent.trim() === name).click();
    };
    await menu("Repair the installation");
    await wait(() => manage()?.textContent === "Reinstall adapter" && !manage().disabled && visible(manage()), "repair after install");
    manage().click();
    await wait(() => maintenance.length === 2 && !manage().disabled, "reinstall adapter");
    check(maintenance[0].repair === false && maintenance[1].repair === true &&
      maintenance.every((request) => Object.keys(request).length === 2 && request.service === chrome.id),
      "repair changed the account");
    await menu("Connect another account");
    const browserName = "#plugin-form-chrome-devtools-label";
    await wait(() => query(browserName), "the form of another account");
    check(query(browserName).value === "chrome-devtools-2", "duplicate account name offered");
    value(browserName, " CHROME-DEVTOOLS-main ", "input");
    connect().click();
    check(query(browserName).validity.customError && installs.length === 2, "duplicate account triggered installation");
    value(browserName, "Second browser", "input");
    check(query(browserName).validity.valid, "account error stayed after editing");
    query('[data-plugin-account-form="chrome-devtools"] button.quiet').click();
    const inbox = "a000000000000002";
    check(query('[data-your-plugin="' + inbox + '"]').innerText.includes("Something is missing"), "a missing key is not named");
    location.hash = "#/plugins?app=" + inbox;
    await wait(() => query('[data-app-page="' + inbox + '"]')?.innerText.includes("no tools for agents"), "an app without tools");
    location.hash = "#/plugins?app=" + id;
    await wait(() => query('[data-app-page="' + id + '"] [data-app-rules]'), "the page of an account");
    await menu("Connect another account");
    await wait(() => location.hash === "#/plugins" && query('[data-plugin-account-form="github"]'), "another account of a service");
    query('[data-plugin-account-form="github"] button.quiet').click();
    for (const term of ["list_issues", "Team A", "GitHub"]) {
      value("#plugins-search-input", term, "input");
      check(directory().includes("github") || visible(connected()), "missing search match " + term);
    }
    value("#plugins-search-input", "unsearchable.example.com", "input");
    check(!directory().includes("github"), "searched account settings");
    value("#plugins-search-input", "github-cli", "input");
    query('[data-plugin-setup="github-cli"]').click();
    const github = () => query('[data-plugin-account-form="github-cli"]');
    check(!github()?.textContent.includes("Full app access"), "read-only CLI offered full access");
    await wait(github, "GitHub CLI form");
    const login = () => query("[data-check-github-login]");
    const name = () => query("#plugin-form-github-cli-f-login");
    const repo = () => query("#plugin-form-github-cli-f-repository");
    check(!githubLogins && !github().querySelector('[type="password"]') &&
      github().querySelector(".native-access input:checked") && !github().querySelector("input:checked:not(.native-access input)"), "GitHub prefetched identity, requested a key or granted access");
    login().click();
    await wait(() => github().textContent.includes("gh auth login") && !login().disabled, "failed GitHub check");
    login().click();
    await wait(() => name().value === "reader" && !login().disabled, "active GitHub login");
    name().value = "";
    login().click();
    await wait(() => finishGithubLogin, "pending sign-in");
    value("#plugin-form-github-cli-f-login", "different", "input");
    finishGithubLogin();
    await wait(() => !login().disabled, "pending check settled");
    check(name().value === "different" && github().textContent.includes("Your entry was kept"), "slow check overwrote draft");
    const transfer = new DataTransfer();
    transfer.setData("text/plain", "https://github.com/example/gallery.git");
    repo().dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: transfer }));
    check(repo().value === "example/gallery", "did not recognize a clean GitHub repository link");
    check(github().querySelector(".native-access input:checked") && !github().querySelector("input:checked:not(.native-access input)") && githubLogins === 3, "login check changed access");
    query('[data-plugin-alternative="github"]').click();
    await wait(() => query('[data-plugin-id="github"] .plugin-account-link'), "alternate GitHub route");
    value("#plugins-search-input", "notion-cli", "input");
    query('[data-plugin-setup="notion-cli"]').click();
    const notion = () => query('[data-plugin-account-form="notion-cli"]');
    await wait(notion, "Notion CLI form");
    const ncheck = () => query("[data-check-notion-login]");
    const ninput = key => query("#plugin-form-notion-cli-f-" + key + "_id");
    check(!ninput("workspace").required && !ninput("connection").required && ninput("page").required &&
      !notion().querySelector('label[for$="workspace_id"] .plugin-req-mark') &&
      notion().querySelector('label[for$="page_id"] .plugin-req-mark'), "default workspace check requires manual IDs");
    notion().requestSubmit();
    check(document.activeElement === ncheck() && notion().innerText.includes("before saving"), "saved an unbound workspace");
    check(!notionChecks.length && !notion().querySelector('[type="password"]') &&
      notion().querySelector(".native-access input:checked") && !notion().querySelector("input:checked:not(.native-access input)"), "Notion checked or shared without a request");
    ncheck().click();
    await wait(() => notion().textContent.includes("ntn login") && !ncheck().disabled, "failed Notion check");
    ncheck().click();
    await wait(() => ninput("connection").value === connection && !ncheck().disabled, "active Notion login");
    check(ninput("workspace").value === workspace && notion().textContent.includes("Workshop") &&
      JSON.stringify(notionChecks[1]) === "{}", "bad Notion sign-in");
    ncheck().click();
    await wait(() => finishNotionLogin, "requested alternate workspace");
    value("#plugin-form-notion-cli-f-workspace_id", pageId, "input");
    finishNotionLogin();
    await wait(() => !ncheck().disabled, "slow Notion reply");
    check(ninput("workspace").value === pageId && notion().textContent.includes("Your entries were kept") &&
      JSON.stringify(notionChecks[2]) === JSON.stringify({workspace_id: workspace}), "stale Notion identity");
    const pasteNotion = text => {
      const dt = new DataTransfer();
      dt.setData("text/plain", text);
      const event = new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: dt });
      ninput("page").dispatchEvent(event);
      check(event.defaultPrevented, "pasted the full link");
    };
    pasteNotion("https://www.notion.so.example.com/Plan-" + pageId);
    check(!ninput("page").value, "accepted an unrelated origin");
    pasteNotion("https://example.notion.site/Plan-" + pageId + "?pvs=48#callout");
    check(ninput("page").value === pageId && ninput("page").validity.valid &&
      notion().querySelector(".native-access input:checked") && !notion().querySelector("input:checked:not(.native-access input)") && notionChecks.length === 3, "wrong page or access");
    query('[data-plugin-alternative="notion"]').click();
    await wait(() => query('[data-plugin-id="notion"] [data-plugin-alternative="notion-cli"]'), "alternate Notion route");
    value("#plugins-search-input", "firecrawl-free", "input");
    query('[data-plugin-setup="firecrawl-free"]').click();
    await wait(() => query('[data-plugin-alternative="firecrawl-cloud"]'), "keyed alternative");
    check(query('[data-plugin-id="firecrawl-free"] .plugin-guide').textContent.includes("turns it on for other programs"), "missing search compatibility");
    check(!query('[data-plugin-install="firecrawl-free"]') &&
      !query('[data-plugin-save-account="firecrawl-free"]').textContent.includes("Install"), "hosted adapter download");
    query('[data-plugin-alternative="firecrawl-cloud"]').click();
    await wait(() => query('[data-plugin-account-form="firecrawl-cloud"]'), "open keyed form from a filtered list");
    check(query('[data-plugin-id="firecrawl-cloud"] a[href="https://example.com/keys"]')?.rel.includes("noreferrer"), "Firecrawl key link");
    query('[data-plugin-alternative="free-search"]').click();
    await wait(() => query('[data-plugin-account-form="free-search"]'), "open Exa alternative");
    check(installs.length === 2, "alternative performed an automatic connection");
    const projects = () => query("#plugin-projects");
    const project = (key) => query('[data-project-toggle="' + key + '"]');
    const confirm = () => query('[data-project-confirm="p_local"]');
    check(!projectLists && !permissions.length, "projects touched before choosing Projects");
    location.hash = "#/plugins?app=" + id;
    await wait(() => query('[data-app-page="' + id + '"]'), "the page of the account");
    await menu("Projects");
    await wait(() => project("p_local"), "account project chooser");
    check(projectLists === 1 && projects().textContent.includes("each new Work session") &&
      projects().textContent.includes("outside this list"), "project prerequisites or stale membership missing");
    check(!project("p_remote") && project("p_missing").disabled && project("p_box").disabled && project("p_hidden").disabled,
      "offered a remote, missing, switched off or sandbox project");
    check(!project("p_old").disabled && project("p_old").textContent === "Disconnect", "Windows path comparison or revocation failed");
    project("p_local").click();
    check(confirm() && permissions.length === 0, "project granted without confirming");
    check(projects().scrollWidth <= projects().clientWidth + 1, "project picker overflows");
    query(".plugin-project-confirm button").click();
    check(!confirm() && permissions.length === 0, "cancel granted a project");
    project("p_local").click();
    confirm().click();
    await wait(() => project("p_local")?.textContent === "Disconnect", "only selected project connected");
    check(permissions.length === 1 && permissions[0].enabled && permissions[0].project_id === "p_local", "wrong project enabled");
    project("p_local").click();
    await wait(() => project("p_local")?.textContent === "Connect…", "revoke one project");
    check(permissions.length === 2 && !permissions[1].enabled && permissions[1].project_id === "p_local", "wrong project disconnected");
    project("p_local").click();
    confirm().click();
    await wait(() => projects()?.textContent.includes("changed elsewhere"), "stale project selection");
    check(permissions.length === 3 && !project("p_local") && account.enabled_projects.length === 2 &&
      !confirm(), "stale retry or unexpected sharing");
    query("#plugin-projects .dialog-head button").click();
    await wait(() => !projects(), "close project review");
    const { reviewProjects } = await import("/ui/plugin-sharing.js");
    for (const host of ["windows", "linux", "macos"]) {
      await reviewProjects({ ...account, enabled_projects: ["\\\\?\\UNC\\SERVER\\SHARE\\orbit", "/tmp/orbit"] }, host);
      check(project("p_share").textContent === (host === "windows" ? "Disconnect" : "Connect…"),
        "Windows UNC path compared incorrectly on " + host);
      check(project("p_posix").textContent === (host === "windows" ? "Disconnect" : "Connect…"),
        "path case changed on " + host);
      query("#plugin-projects .dialog-head button").click();
      await wait(() => !projects(), "dismiss " + host + " project review");
    }
    check(permissions.length === 3, "viewing host paths changed project access");
  } finally {
    window.fetch = original;
  }
  return issues;
})()
