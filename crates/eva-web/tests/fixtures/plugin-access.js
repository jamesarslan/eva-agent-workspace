// Exercise the real Plugins route against synthetic, in-memory account responses.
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
      accounts: [{ ...account, id: "a000000000000002", name: "inbox", label: "Inbox" }] },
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
  let writes = 0, checks = 0;
  let projectLists = 0, githubLogins = 0;
  const workspace = "a".repeat(32), connection = "b".repeat(32), pageId = "c".repeat(32);
  const notionChecks = [];
  let finishNotionLogin;
  let finishGithubLogin;
  const permissions = [];
  const batches = [];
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
    if (path === "/api/local/plugins") return Response.json({ plugins, agents });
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
    if (path === "/api/local/plugins/" + browserId + "/tools" && opts.method === "GET") {
      return Response.json({ reachable: true, tools: [] });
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
    if (path === "/api/local/plugins/" + id + "/tools" && opts.method === "GET") {
      checks++;
      return Response.json({ reachable: true, tools: [
        { name: "list_issues", reads_only: true, allowed: true, summary: "Find issues.\n" + "LongFilter".repeat(90) },
        { name: "write_issue", reads_only: false, allowed: true },
        { name: "new_tool", reads_only: true, allowed: false },
      ] });
    }
    if (path === "/api/local/plugins/" + id + "/sharing" && opts.method === "POST") {
      const body = JSON.parse(opts.body);
      batches.push(body);
      if (batches.length === 1) {
        account.pi_chat_tools = ["write_issue"];
        return Response.json({ error: "Review again." }, { status: 409 });
      }
      Object.assign(account, body.next);
      return Response.json({ ok: true, account });
    }
    if (path === "/api/local/plugins/accounts/" + id && opts.method === "PUT") {
      const body = JSON.parse(opts.body);
      const field = Object.keys(body).join();
      check(["omp_chat_tools", "pi_chat_tools"].includes(field), "sharing changed other settings");
      account[field] = body[field];
      writes++;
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
    const access = () => query('[data-plugin-access="' + id + '"]');
    const share = () => query('[data-omp-sharing="' + id + '"]');
    const pi = () => query('[data-pi-sharing="' + id + '"]');
    const engine = '#plugin-access select[aria-label="Chat engine"]';
    const agent = '#plugin-access select[aria-label="Agent"]';
    await wait(access, "installed account");
    const page = name => query('[data-plugin-page="' + name + '"]');
    const active = name => page(name)?.getAttribute("aria-selected") === "true";
    const press = key => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
    const visible = node => !!node?.getClientRects().length;
    const directory = () => [...document.querySelectorAll("[data-plugin-id]")].map(node => node.dataset.pluginId);
    const fits = node => visible(node) && node.scrollWidth <= node.clientWidth + 1 &&
      node.getBoundingClientRect().right <= innerWidth + 1;
    check(active("catalog") && !visible(access()) && !visible(query(".mcp-section")), "overlapping plugin views");
    check(directory().length === plugins.length && new Set(directory()).size === plugins.length,
      "duplicate or missing directory service");
    page("catalog").focus();
    press("ArrowRight");
    check(active("access") && document.activeElement === page("access") && fits(query("#plugin-access")) &&
      !visible(query("#plugins-filter")) && !visible(query("#plugin-catalog")), "keyboard access view");
    check(access().textContent.includes("Connection unchecked"), "saved account called verified");
    value(agent, "desk");
    check(access().textContent.includes("policy excludes"), "agent access ignores config");
    check(access().textContent.includes("[agents.desk].plugins") && access().textContent.includes(id), "missing policy guidance");
    value(agent, "eva");
    for (const other of ["codex", "claude", "classic", "agy"]) {
      value(engine, other);
      check(access().textContent.includes("Unavailable in this engine"), "implied plugin access for " + other);
    }
    value(engine, "omp");
    check(query("#plugin-access").textContent.includes("Plan mode, sandboxed projects and saved CLI profiles") &&
      query("#plugin-access").textContent.includes("shared API or local model account") &&
      query("#plugin-access").textContent.includes("each session"), "missing OMP limits");
    check(query('#plugin-access a[href="#/models?tab=agents"]'), "missing agent setup link");
    check(access().textContent.includes("OMP sharing off"), "project flag became an OMP grant");
    value(engine, "freehand");
    check(access().textContent.includes("FreeHand off"), "disabled FreeHand");
    check(query("#plugin-access").textContent.includes("every tool on a shared server without asking"), "FreeHand server scope");
    value(agent, "reader");
    check(access().textContent.includes("FreeHand sharing blocked"), "restricted FreeHand preview");
    value(agent, "eva");
    value(engine, "omp");
    page("access").focus();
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
    value("#plugins-filter", "saved");
    check(directory().sort().join() === "github,imap", "connected filter");
    value("#plugins-filter", "category:Browsers");
    check(directory().sort().join() === "chrome-devtools,playwright", "recommended service missing from category");
    value("#plugins-search-input", "Team A", "input");
    check(!directory().length && visible(query("#plugin-catalog button")), "category search empty state");
    query("#plugin-catalog button").click();
    check(directory().length === plugins.length && document.activeElement?.id === "plugins-search-input" &&
      !query("#plugins-filter").value && !query("#plugins-search-input").value, "clear search and filter");
    check(!checks && !writes && !installs.length, "preview requested tools or changed permissions");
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
    check(query(".plugin-guide").textContent.includes("Compatible Chat engines") &&
      query(".plugin-guide").textContent.includes("OMP Safe mode"), "missing browser compatibility");
    check(query('.plugin-guide a[href="https://example.com/guide"]')?.rel.includes("noopener"), "safe guide link");
    check(query('.plugin-guide a[href="https://example.com/setup"]')?.rel.includes("noreferrer"), "runtime installer link");
    check(query('.plugin-guide a[href="https://example.com/chrome"]')?.rel.includes("noopener"), "Chrome link");
    check(query(".plugin-guide").textContent.includes("Linux runs stable Chrome or a supported system Chromium package without a window"), "Linux host hint");
    check(!query(".plugin-setup-form input:checked"), "automatic account access");
    check(query('[data-plugin-save-account="playwright"]').disabled, "unavailable package manager offered installation");
    const options = query(".plugin-setup-form .plugin-setup-more");
    check(!options.open && options.querySelector("summary").textContent.includes("Off"), "new permission defaults");
    options.open = true;
    options.querySelector('input[id$="-h-eva"]').click();
    check(options.querySelector("summary").textContent.includes("1 selected") && !writes, "permission selection lost");
    options.querySelector('input[id$="-h-eva"]').click();
    check(options.querySelector("summary").textContent.includes("Off") && !writes, "permissions did not reset");
    check(query(".plugin-setup-form").textContent.includes("FreeHand can call the whole server without asking"), "FreeHand setup warning");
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
    connect().click();
    check(connect().disabled && connect().textContent.includes("Installing"), "duplicate install possible");
    connect().click();
    await wait(() => query('[data-plugin-account-form="chrome-devtools"]')?.textContent.includes("Install unavailable"),
      "recoverable install error");
    check(query("#plugins-filter").value === "new", "failed install lost its filter");
    check(installs.length === 1 && installs[0].install_adapter === true && installs[0].service === chrome.id &&
      !installs[0].enabled_harnesses.length && !installs[0].allow_read_only_tools, "unexpected access during install");
    connect().click();
    const manage = () => query('[data-plugin-install="chrome-devtools"]');
    await wait(() => manage()?.textContent === "Install adapter" && !manage().disabled, "legacy adapter offer");
    check(!maintenance.length && !query("#plugins-filter").value && visible(manage()),
      "connected account lost in Available filter or installed on refresh");
    query('[data-plugin-add-open="chrome-devtools"]').click();
    const browserName = "#plugin-form-chrome-devtools-label";
    check(query(browserName).value === "chrome-devtools-2", "duplicate account name offered");
    value(browserName, " CHROME-DEVTOOLS-main ", "input");
    connect().click();
    check(query(browserName).validity.customError && installs.length === 2, "duplicate account triggered installation");
    value(browserName, "Second browser", "input");
    check(query(browserName).validity.valid, "account error stayed after editing");
    query('[data-plugin-account-form="chrome-devtools"] button.quiet').click();
    manage().click();
    await wait(() => manage()?.textContent === "Reinstall adapter" && !manage().disabled, "repair after install");
    check(!manage().closest("details").open, "routine setup prompts repair");
    manage().closest(".plugin-maintenance").open = true;
    manage().closest("details").open = true;
    check(visible(manage()), "adapter maintenance unreachable");
    manage().click();
    await wait(() => maintenance.length && !manage().disabled, "reinstall adapter");
    check(maintenance.length === 2 && maintenance[0].repair === false && maintenance[1].repair === true &&
      maintenance.every((request) => Object.keys(request).length === 2 && request.service === chrome.id),
      "repair changed the account");
    query('[data-plugin-id="imap"] > summary').click();
    await wait(() => query('[data-plugin-id="imap"] .plugin-account-card'), "trigger settings");
    check(!query('[data-plugin-id="imap"] [data-plugin-tools-toggle]'), "trigger offered MCP tools");
    value("#plugins-filter", "new");
    page("access").click();
    check(visible(access()), "catalog category hid connected accounts in access");
    access().querySelector("button").click();
    await wait(() => share()?.querySelector("input"), "OMP sharing controls");
    const add = () => query('[data-plugin-add-open="github"]');
    const edit = () => query('[data-plugin-edit-account="' + id + '"]');
    for (const [action, key] of [[add, "github"], [edit, id]]) {
      action().focus();
      action().click();
      const form = query('[data-plugin-account-form="' + key + '"]');
      check(form.contains(document.activeElement) && fits(form), "account form lost focus or overflowed");
      form.querySelector("button.quiet").click();
      check(document.activeElement === action() && !document.contains(form), "cancel lost account focus");
    }
    const toolsPanel = query('[data-plugin-tools-account="' + id + '"]');
    check(active("catalog") && !query("#plugins-filter").value &&
      visible(query('[data-plugin-account-card="' + id + '"]')), "account review stayed filtered");
    const reveal = () => {
      const item = query('[data-plugin-account-card="' + id + '"] .plugin-individual');
      if (item && !item.open) item.querySelector("summary").click();
    };
    reveal();
    check([share(), pi()].every((node) => node.compareDocumentPosition(toolsPanel) & Node.DOCUMENT_POSITION_FOLLOWING),
      "Chat sharing hidden below the tool list");
    check(!writes && checks === 1, "review touched unrelated accounts");
    share().open = true;
    check(share().querySelectorAll("input").length === 2 && !share().querySelector("input:checked"), "shared unapproved or default tool");
    check(share().textContent.includes("Excluded in Safe mode"), "missing read-only restriction");
    check(toolsPanel.textContent.includes("grants no engine access"), "missing bulk selection limits");
    check(toolsPanel.textContent.includes("do not limit FreeHand"), "FreeHand approval warning");
    const issueTool = () => query("#plugin-tool-" + id + "-list_issues");
    issueTool().focus();
    for (const checked of [false, true]) {
      issueTool().click();
      check(document.activeElement === issueTool() && issueTool().checked === checked && !writes,
        "editing permission draft lost keyboard focus or saved prematurely");
    }
    share().open = true;
    share().querySelector('[data-chat-select="all"]').click();
    check(!writes && share().textContent.includes("2 selected"), "bulk selection changed permissions before saving");
    share().querySelector("button[type=submit]").click();
    await wait(() => access()?.textContent.includes("2 shared") && !share()?.querySelector("button")?.disabled, "sharing saved");
    check(writes === 1, "more than one save");
    check(access().textContent.includes("1 eligible on this list"), "missing effective tool count");
    check(access().textContent.includes("list_issues") && !access().textContent.includes("write_issue"), "safe mode listed a write tool");
    value(engine, "pi");
    check(access().textContent.includes("Pi sharing off") && !pi().querySelector("input:checked"), "Pi inherited OMP choices");
    check(query("#plugin-access").textContent.includes("requires an API connection"), "missing Pi connection requirement");
    reveal();
    pi().open = true;
    pi().querySelector('[data-chat-select="all"]').click();
    check(pi().textContent.includes("2 selected"), "missing Pi bulk selection");
    pi().querySelector('[data-chat-select="clear"]').click();
    check(pi().textContent.includes("0 selected"), "Pi bulk clear failed");
    pi().querySelector('[data-chat-select="read"]').click();
    check(pi().textContent.includes("1 selected") && writes === 1, "read-only selection saved without consent");
    pi().querySelector("button[type=submit]").click();
    await wait(() => access()?.textContent.includes("1 shared") && !pi()?.querySelector("button")?.disabled, "Pi sharing saved");
    check(writes === 2 && account.pi_chat_tools.join() === "list_issues" && account.omp_chat_tools.length === 2, "Pi changed OMP grants");
    value(engine, "omp");
    share().open = true;
    reveal();
    pi().open = true;
    page("access").click();
    check(fits(query("#plugin-access")), "clipped access panel");
    page("catalog").click();
    for (const target of [share(), pi(), query('[data-plugin-id="playwright"] .plugin-guide')]) {
      check(fits(target), "clipped or hidden " + (target.id || target.className));
    }
    share().querySelector('[data-chat-stop="omp"]').click();
    await wait(() => access()?.textContent.includes("OMP sharing off"), "sharing stopped");
    check(writes === 3 && !account.omp_chat_tools.length && account.pi_chat_tools.length === 1, "OMP revocation changed Pi sharing");
    value(engine, "pi");
    check(access().textContent.includes("1 shared"), "Pi no longer listed after OMP revocation");
    reveal();
    pi().open = true;
    pi().querySelector('[data-chat-stop="pi"]').click();
    await wait(() => access()?.textContent.includes("Pi sharing off"), "Pi sharing stopped");
    check(writes === 4 && !account.pi_chat_tools.length, "Pi revocation did not stick");
    for (const term of ["new_tool", "Team A", "GitHub"]) {
      value("#plugins-search-input", term, "input");
      check(!!access(), "missing search match " + term);
    }
    value("#plugins-search-input", "unsearchable.example.com", "input");
    check(!access(), "searched account settings");
    value("#plugins-search-input", "github-cli", "input");
    query('[data-plugin-setup="github-cli"]').click();
    const github = () => query('[data-plugin-account-form="github-cli"]');
    await wait(github, "GitHub CLI form");
    const login = () => query("[data-check-github-login]");
    const name = () => query("#plugin-form-github-cli-f-login");
    const repo = () => query("#plugin-form-github-cli-f-repository");
    check(!githubLogins && !github().querySelector('[type="password"]') &&
      !github().querySelector("input:checked"), "GitHub prefetched identity, requested a key or granted access");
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
    check(!github().querySelector("input:checked") && githubLogins === 3 && writes === 4 && checks === 1, "login check changed access");
    query('[data-plugin-alternative="github"]').click();
    await wait(() => query('[data-plugin-id="github"] [data-plugin-alternative="github-cli"]'), "alternate GitHub route");
    value("#plugins-search-input", "notion-cli", "input");
    query('[data-plugin-setup="notion-cli"]').click();
    const notion = () => query('[data-plugin-account-form="notion-cli"]');
    await wait(notion, "Notion CLI form");
    const ncheck = () => query("[data-check-notion-login]");
    const ninput = key => query("#plugin-form-notion-cli-f-" + key + "_id");
    check(!notionChecks.length && !notion().querySelector('[type="password"]') &&
      !notion().querySelector("input:checked"), "Notion checked or shared without a request");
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
      !notion().querySelector("input:checked") && notionChecks.length === 3 && writes === 4 && checks === 1, "wrong page or access");
    query('[data-plugin-alternative="notion"]').click();
    await wait(() => query('[data-plugin-id="notion"] [data-plugin-alternative="notion-cli"]'), "alternate Notion route");
    value("#plugins-search-input", "firecrawl-free", "input");
    query('[data-plugin-setup="firecrawl-free"]').click();
    await wait(() => query('[data-plugin-alternative="firecrawl-cloud"]'), "keyed alternative");
    check(query('[data-plugin-id="firecrawl-free"] .plugin-guide').textContent.includes("Compatible Chat engines"), "missing search compatibility");
    check(!query('[data-plugin-install="firecrawl-free"]') &&
      !query('[data-plugin-save-account="firecrawl-free"]').textContent.includes("Install"), "hosted adapter download");
    query('[data-plugin-alternative="firecrawl-cloud"]').click();
    await wait(() => query('[data-plugin-account-form="firecrawl-cloud"]'), "open keyed form from a filtered list");
    check(query('[data-plugin-id="firecrawl-cloud"] a[href="https://example.com/keys"]')?.rel.includes("noreferrer"), "Firecrawl key link");
    query('[data-plugin-alternative="free-search"]').click();
    await wait(() => query('[data-plugin-account-form="free-search"]'), "open Exa alternative");
    check(writes === 4 && checks === 1, "alternative performed an automatic connection");
    value("#plugins-search-input", "Team A", "input");
    const start = () => query('[data-plugin-sharing="' + id + '"]');
    const dialog = () => query("#plugin-sharing");
    const apply = () => query("[data-sharing-apply]");
    const choose = (col, mode) => value('[data-sharing-bulk="' + col + '"]', mode);
    const box = (col, tool) => query('[data-sharing-col="' + col + '"][value="' + tool + '"]');
    await wait(() => start() && !start().disabled, "choose Chat tools");
    start().click();
    check(apply().disabled && dialog().open && !box(1, "list_issues").checked, "initial draft");
    const row = box(1, "list_issues").closest(".sharing-row");
    const description = row.querySelector(".sharing-description");
    check(!visible(description), "expanded all descriptions by default");
    row.querySelector("summary").click();
    check(fits(description) && description.textContent.includes("LongFilter".repeat(90)) &&
      description.clientWidth > row.clientWidth * 0.6 && !description.querySelector("details"),
      "long tool description clipped, hidden or too narrow");
    row.querySelector("summary").click();
    check(apply().disabled && !box(1, "list_issues").checked, "reading a description changed permissions");
    choose(1, "read");
    check(box(0, "new_tool").checked && box(1, "new_tool").checked &&
      !box(1, "write_issue").checked && !box(2, "new_tool").checked, "bulk read leaked grants");
    box(2, "new_tool").click();
    box(0, "new_tool").click();
    check(!box(1, "new_tool").checked && !box(2, "new_tool").checked, "revoke failed");
    for (const node of [dialog(), query(".sharing-list"), query(".sharing-head")]) {
      check(node.scrollWidth <= node.clientWidth + 1, "overflow in " + node.className);
    }
    check(query(".sharing-list").getBoundingClientRect().bottom <=
      query(".sharing-actions").getBoundingClientRect().top + 1, "tools overlap save");
    query("[data-sharing-cancel]").click();
    await wait(() => !dialog(), "cancel review");
    check(!batches.length && !account.omp_chat_tools.length, "saved on cancel");
    start().click();
    box(1, "new_tool").click();
    apply().click();
    await wait(() => dialog()?.textContent.includes("changed elsewhere"), "stale review");
    check(batches.length === 1 && !account.omp_chat_tools.length, "stale write retried");
    query("[data-sharing-cancel]").click();
    await wait(() => !dialog() && start() && !start().disabled, "permissions refresh");
    start().click();
    check(box(2, "write_issue").checked && !box(1, "new_tool").checked, "review did not reload");
    value('#plugin-sharing input[type="search"]', "new_tool", "input");
    choose(1, "all");
    choose(2, "read");
    check(!box(1, "list_issues").checked && box(2, "write_issue").checked, "filter changed hidden choices");
    apply().click();
    apply().click();
    await wait(() => !dialog() && batches.length === 2, "one save");
    check(checks === 2 && batches[1].expected.pi_chat_tools.join() === "write_issue", "stale selection after retry");
    check(account.allowed_tools.join() === "list_issues,new_tool,write_issue" &&
      account.omp_chat_tools.join() === "new_tool" && account.pi_chat_tools.join() === "new_tool,write_issue" &&
      account.enabled_harnesses.join() === "eva,omp" && writes === 4, "wrong account or Chat side effects");
    const projects = () => query("#plugin-projects");
    const project = (key) => query('[data-project-toggle="' + key + '"]');
    const confirm = () => query('[data-project-confirm="p_local"]');
    const open = () => query('[data-plugin-projects="' + id + '"]');
    check(!projectLists && !permissions.length, "projects touched before choosing Projects");
    open().click();
    await wait(() => project("p_local"), "account project chooser");
    check(projectLists === 1 && projects().textContent.includes("each new Work session") &&
      projects().textContent.includes("agent and tool permissions on every call") &&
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
      !confirm() && batches.length === 2 && writes === 4 && checks === 2, "stale retry or unexpected sharing");
    query("#plugin-projects .dialog-head button").click();
    await wait(() => !projects() && start(), "close project review");
    const { reviewProjects, reviewSharing } = await import("/ui/plugin-sharing.js");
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
    const names = ["browser_navigate", "browser_snapshot", "browser_click"];
    reviewSharing({ ...account, allowed_tools: [], omp_chat_tools: [], pi_chat_tools: [] },
      names.map((name) => ({ name })), () => issues.push("first task filter granted tools"), () => null, "playwright");
    query("[data-sharing-first]").click();
    check(apply().disabled && query(".sharing-list").querySelectorAll(".sharing-row:not([hidden])").length === 2 &&
      !query(".sharing-list input:checked"), "filter granted tools or failed to narrow the list");
    choose(1, "all");
    check(box(1, names[0]).checked && box(1, names[1]).checked && !box(1, names[2]).checked, "filter included an unrelated tool");
    value('#plugin-sharing input[type="search"]', "click", "input");
    check(query("[data-sharing-first]").getAttribute("aria-pressed") === "false" &&
      !box(1, names[2]).closest(".sharing-row").hidden, "search failed to clear task filter");
    query("[data-sharing-cancel]").click();
    await wait(() => !dialog(), "cancel task review");
    start().click();
    check(box(0, "new_tool").checked && box(1, "new_tool").checked, "missing saved choices");
    location.hash = "#/settings";
    await wait(() => !dialog(), "close dialog on navigation");
  } finally {
    window.fetch = original;
  }
  return issues;
})()
