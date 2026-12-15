// Real setup UI with a controlled owner API. No software or accounts are installed.
(async () => {
  const { pluginSetupButton } = await import("/ui/plugin-start.js");
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 4500;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const service = (id, browser = undefined) => ({
    id, transport: "stdio", accounts: [], setup: { browser, installable: Boolean(browser), installed: false },
  });
  const browser = { supported: true, installed: false };
  const plugins = [service("playwright", browser), service("chrome-devtools", browser),
    service("free-search"), service("blender"), service("github-cli"), { ...service("firecrawl-local"), added: true }];
  const created = [], browsers = [], shares = [];
  let retry = false, finish;
  const old = window.fetch;
  const success = data => Response.json({ ok: true, ...data });
  const names = {
    playwright: ["browser_navigate", "browser_snapshot", "another_tool"],
    "chrome-devtools": ["new_page", "take_snapshot", "take_snapshot"],
    blender: ["get_blendfile_summary_datablocks_for_cli"],
    "free-search": ["web_search_exa"],
    "github-cli": ["github_recent_releases", "github_repository_summary"],
  };
  const select = id => $('[data-connect="' + id + '"]').click();
  const apply = () => $("#plugin-start-apply");
  const fit = () => {
    for (const n of document.querySelectorAll("#plugin-first-setup, #plugin-first-setup .dialog-body, .plugin-start-grid, .plugin-start-result")) {
      check(n.scrollWidth <= n.clientWidth + 2, "too wide " + n.className);
    }
  };
  window.fetch = async (url, opts = {}) => {
    const { pathname, origin } = new URL(url, location.href);
    check(origin === location.origin, "external network");
    if (!pathname.startsWith("/api/local/plugins")) return old.call(window, url, opts);
    const input = JSON.parse(opts.body || "{}");
    const [, , , , name, action] = pathname.split("/");
    if (!name) return success({ plugins });
    if (name === "github-cli") return success({ login: "octo" });
    if (name === "accounts") {
      const id = input.service;
      created.push(structuredClone(input));
      if (id === "blender" && !retry) return Response.json({ error: "Installation failed." }, { status: 400 });
      if (id === "free-search" && created.filter(c => c.service === id).length > 1) {
        await new Promise(resolve => { finish = resolve; });
        return Response.json({ error: "Already installed." }, { status: 409 });
      }
      const account = { id: "local-" + id, fields: input.fields, label: input.label,
        managed_browser: false, allowed_tools: [], enabled_projects: [], enabled_harnesses: [],
        omp_chat_tools: [], pi_chat_tools: [], codex_chat_tools: [], claude_chat_tools: [] };
      plugins.find(p => p.id === id).accounts.push(account);
      return success({ account });
    }
    const p = plugins.find(p => p.accounts[0]?.id === name);
    const account = p.accounts[0];
    if (action === "tools") return success({ account_id: account.id, reachable: true,
      tools: names[p.id].map(name => ({ name, reads_only: false, allowed: false })) });
    if (action === "browser") {
      browsers.push(input.action);
      account.managed_browser = true;
      return success({ browser_installed: true, managed_browser: true });
    }
    if (action === "sharing") {
      shares.push({ name, ...input });
      Object.assign(account, input.next);
      return success({ account });
    }
    throw new Error("Unknown request");
  };
  try {
    const open = rows => {
      const b = pluginSetupButton(rows, [{ id: "codex", available: false }]);
      document.body.append(b);
      b.click();
      b.remove();
    };
    open(plugins);
    check(!created.length && apply().disabled && !$('[data-connect="firecrawl-local"]'), "setup must be opt-in");
    const headless = $("#plugin-start-headless");
    check(headless.closest("label").hidden && !headless.checked, "browser offered before selection");
    select("playwright");
    const option = headless.closest("label");
    check(!option.hidden && !headless.checked && option.textContent.includes("No system browser detected") &&
      option.getBoundingClientRect().bottom <= $(".plugin-start .dialog-body").getBoundingClientRect().bottom + 1,
      "optional Chromium download hidden or preselected");
    for (const id of Object.keys(names)) if (id !== "playwright") select(id);
    headless.click();
    check(apply().disabled, "unverified source account");
    $("#plugin-start-login").click();
    await wait(() => $(".plugin-start-scope").textContent.includes("octo"), "login");
    const repo = $(".plugin-start-scope input");
    repo.value = "demo/book";
    repo.dispatchEvent(new Event("input"));
    check(!apply().disabled && !created.length, "connection should wait for review");
    fit();
    apply().click(); apply().click();
    await wait(() => $("[data-share-engine]"), "first review");
    check(created.length === 5 && browsers.join(",") === "install,use" && !shares.length, "one install, no grants");
    check(created.every(row => row.first_connection && !row.secrets && !row.enabled_harnesses), "wrong connection scope");
    check($('[data-share-engine="codex"]').disabled && !document.querySelector('[data-share-engine]:checked'), "no agent defaults");
    check(!$('[data-first-task="chrome-devtools"]') && $('[data-first-task="playwright"]'), "exclude ambiguous tools");
    check(apply().disabled, "must choose engines");
    $('[data-share-engine="omp"]').click();
    $('[data-share-engine="pi"]').click();
    $('[data-first-task="free-search"]').click();
    plugins.find(p => p.id === "github-cli").accounts[0].fields.repository = "demo/changed";
    fit();
    apply().click();
    await wait(() => apply().hidden, "results");
    check(shares.length === 1 && shares[0].name === "local-playwright", "stale or unselected account granted");
    const { next, expected } = shares[0];
    check(!expected.enabled_projects.length && !expected.omp_chat_tools.length, "stale guard");
    for (const tools of [next.allowed_tools, next.omp_chat_tools, next.pi_chat_tools]) {
      check(tools.join() === "browser_navigate,browser_snapshot", "unexpected tools");
    }
    check(!next.codex_chat_tools.length && !next.claude_chat_tools.length, "unexpected recipient");
    fit();
    retry = true;
    const again = [...document.querySelectorAll(".plugin-start-result button")].find(b => b.textContent === "Retry Blender");
    check(again, "retry missing");
    again.click();
    await wait(() => $('[data-first-task="blender"]'), "new review");
    check(created.length === 6 && shares.length === 1 && apply().disabled, "retry touched successful account");
    check(!$('[data-first-task="playwright"]'), "already shared tools prompted again");
    $('[data-share-engine="omp"]').click();
    apply().click();
    await wait(() => apply().hidden, "final results");
    check(shares.length === 2 && shares[1].name === "local-blender", "retry must only grant the new tool");
    $("#plugin-start-close").click();
    await wait(() => !$("#plugin-first-setup"), "closing setup");
    open([service("free-search"), service("firecrawl-local")]);
    select("free-search"); select("firecrawl-local");
    apply().click();
    await wait(() => finish, "pending connection");
    $("#plugin-start-close").click();
    finish();
    await wait(() => !$("#plugin-first-setup"), "stop");
    await new Promise(resolve => requestAnimationFrame(resolve));
    check(created.length === 7 && shares.length === 2, "stop must prevent further connects");
    // A native-only computer has no CLI tool recipients. Its direct handoff
    // must not grant a server or silently approve its individual tools.
    const native = service("blender");
    plugins.splice(0, plugins.length, native);
    let target;
    pluginSetupButton(plugins, [], null, (...ids) => { target = ids; }).click();
    select("blender");
    apply().click();
    const review = () => [...document.querySelectorAll(".plugin-start-result button")]
      .find(b => b.textContent === "Review Blender");
    await wait(review, "missing Native review");
    check(!$("[data-share-engine]") && !target && apply().hidden, "Native offered automatic sharing");
    fit();
    review().click();
    await wait(() => !$("#plugin-first-setup"), "Native handoff");
    check(target?.join() === "blender,local-blender" && shares.length === 2 &&
      !native.accounts[0].enabled_harnesses.length && !native.accounts[0].allowed_tools.length,
      "wrong account or unrequested grant");
    const { renderPlugins } = await import("/ui/view-plugins.js");
    const host = $("#view-host");
    let enabled;
    renderPlugins(host, {
      fromSetup: true,
      pluginsData: { plugins: [{ ...native, label: "Blender" }] },
      expandedPluginIds: new Set([target[0]]),
      pluginAccessSelection: { reviewNative: target[1] },
      onToggleAccountHarness: (account, id, on) => { enabled = [account.id, id, on]; },
    });
    const toggle = $(".plugin-native-review input");
    check(toggle && !toggle.checked && !enabled && $(".plugin-native-review a")?.hash === "#/first-steps",
      "Native setup omitted the return or preselected access");
    fit();
    toggle.click();
    check(enabled?.join() === "local-blender,eva,true", "wrong Native account or agent");
    return "ok";
  } finally { window.fetch = old; }
})()
