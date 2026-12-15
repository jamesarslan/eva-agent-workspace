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
  };
  const plugins = [
    { id: "github", label: "GitHub", added: true, category: "Code", transport: "http", accounts: [account] },
    { id: "imap", label: "IMAP", added: true, category: "Mail", transport: "none",
      accounts: [{ ...account, id: "a000000000000002", name: "inbox", label: "Inbox" }] },
    { id: "playwright", label: "Playwright", added: false, category: "Browser", transport: "stdio", read_only_enforced: false,
      setup: { publisher: "Microsoft", auth: "none", launcher: "npx", missing_launcher: "npx", host_os: "linux", application_url: "https://example.com/chrome",
        docs_url: "https://example.com/guide", launcher_docs_url: "https://example.com/setup", warning: "Check page scripts." } },
    { id: "blender", label: "Blender", added: false, category: "3D", transport: "stdio", read_only_enforced: false,
      setup: { publisher: "Blender Lab", auth: "none", launcher: "uvx", missing_launcher: "git", host_os: "macos",
        launcher_docs_url: "https://example.com/git", application_url: "https://example.com/blender" } },
    { id: "chrome-devtools", label: "Chrome DevTools", added: false, category: "Browser", transport: "stdio", read_only_enforced: false,
      setup: { publisher: "Google", auth: "none", launcher: "npx", host_os: "windows", application_url: "https://example.com/chrome" } },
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
  const batches = [];
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/local/plugins") return Response.json({ plugins, agents });
    if (path === "/api/local/plugins/" + id + "/tools" && opts.method === "GET") {
      checks++;
      return Response.json({ reachable: true, tools: [
        { name: "list_issues", reads_only: true, allowed: true },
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
    check(query("#plugin-access").textContent.includes("Work, Plan mode"), "missing OMP limits");
    check(query('#plugin-access a[href="#/models?tab=agents"]'), "missing agent setup link");
    check(access().textContent.includes("OMP sharing off"), "project flag became an OMP grant");
    value(engine, "freehand");
    check(access().textContent.includes("FreeHand off"), "disabled FreeHand");
    check(query("#plugin-access").textContent.includes("every tool on a shared server without asking"), "FreeHand server scope");
    value(agent, "reader");
    check(access().textContent.includes("FreeHand sharing blocked"), "restricted FreeHand preview");
    value(agent, "eva");
    value(engine, "omp");
    check(!checks && !writes, "preview requested tools or changed permissions");
    query('[data-plugin-setup="playwright"]').click();
    await wait(() => query(".plugin-guide"), "setup guide");
    check(query(".plugin-guide").textContent.includes("cannot find npx"), "missing package launcher");
    check(query(".plugin-guide").textContent.includes("Compatible Chat engines") &&
      query(".plugin-guide").textContent.includes("OMP Safe mode"), "missing browser compatibility");
    check(query('.plugin-guide a[href="https://example.com/guide"]')?.rel.includes("noopener"), "safe guide link");
    check(query('.plugin-guide a[href="https://example.com/setup"]')?.rel.includes("noreferrer"), "runtime installer link");
    check(query('.plugin-guide a[href="https://example.com/chrome"]')?.rel.includes("noopener"), "Chrome link");
    check(query(".plugin-guide").textContent.includes("Linux runs stable Chrome or a supported system Chromium package without a window"), "Linux host hint");
    check(!query(".plugin-setup-form input:checked"), "automatic account access");
    const options = query(".plugin-setup-form .plugin-setup-more");
    check(!options.open && options.querySelector("summary").textContent.includes("Off"), "new permission defaults");
    options.open = true;
    options.querySelector('input[id$="-h-eva"]').click();
    check(options.querySelector("summary").textContent.includes("1 selected") && !writes, "permission selection lost");
    options.querySelector('input[id$="-h-eva"]').click();
    check(options.querySelector("summary").textContent.includes("Off") && !writes, "permissions did not reset");
    check(query(".plugin-setup-form").textContent.includes("FreeHand can call the whole server without asking"), "FreeHand setup warning");
    query('[data-plugin-setup="blender"]').click();
    await wait(() => query('[data-plugin-id="blender"] .plugin-guide'), "Blender setup");
    check(query('[data-plugin-id="blender"] .plugin-guide').textContent.includes("Install Git"), "missing Git guidance");
    check(query('[data-plugin-id="blender"] .plugin-guide').textContent.includes("macOS"), "missing host platform");
    query('[data-plugin-setup="chrome-devtools"]').click();
    await wait(() => query('[data-plugin-id="chrome-devtools"] .plugin-guide'), "Chrome setup");
    check(query('[data-plugin-id="chrome-devtools"] .plugin-guide').textContent.includes("npx.cmd"), "Windows launcher hint");
    query('[data-plugin-id="imap"] > summary').click();
    await wait(() => query('[data-plugin-id="imap"] .plugin-account-card'), "trigger settings");
    check(!query('[data-plugin-id="imap"] [data-plugin-tools-toggle]'), "trigger offered MCP tools");
    access().querySelector("button").click();
    await wait(() => share()?.querySelector("input"), "OMP sharing controls");
    const toolsPanel = query("[data-plugin-tools-account]");
    const reveal = () => {
      const item = query(".plugin-individual");
      if (item && !item.open) item.querySelector("summary").click();
    };
    reveal();
    check([share(), pi()].every((node) => node.compareDocumentPosition(toolsPanel) & Node.DOCUMENT_POSITION_FOLLOWING),
      "Chat sharing hidden below the tool list");
    check(!writes && checks === 1, "review touched unrelated accounts");
    share().open = true;
    check(share().querySelectorAll("input").length === 2 && !share().querySelector("input:checked"), "shared unapproved or default tool");
    check(share().textContent.includes("Excluded in Safe mode"), "missing read-only restriction");
    check(query("[data-plugin-tools-account]").textContent.includes("grants no engine access"), "missing bulk selection limits");
    check(query("[data-plugin-tools-account]").textContent.includes("do not limit FreeHand"), "FreeHand approval warning");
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
    for (const target of [query("#plugin-access"), share(), pi(), query(".plugin-guide")]) {
      check(target.scrollWidth <= target.clientWidth + 1, "horizontal overflow in " + (target.id || target.className));
      check(target.getBoundingClientRect().right <= innerWidth + 1, "clipped " + (target.id || target.className));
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
    value("#plugins-search-input", "firecrawl-free", "input");
    query('[data-plugin-setup="firecrawl-free"]').click();
    await wait(() => query('[data-plugin-alternative="firecrawl-cloud"]'), "keyed alternative");
    check(query('[data-plugin-id="firecrawl-free"] .plugin-guide').textContent.includes("Compatible Chat engines"), "missing search compatibility");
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
    start().click();
    check(box(0, "new_tool").checked && box(1, "new_tool").checked, "missing saved choices");
    location.hash = "#/settings";
    await wait(() => !dialog(), "close dialog on navigation");
  } finally {
    window.fetch = original;
  }
  return issues;
})()
