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
  const created = [], browsers = [], checked = [];
  let retry = false, finish;
  const old = window.fetch;
  const success = data => Response.json({ ok: true, ...data });
  const ids = ["playwright", "chrome-devtools", "blender", "free-search", "github-cli"];
  const app = { fixed: "", groups: [["reads", "allow"], ["changes", "ask"], ["danger", "ask"]].map(([id, rule]) => ({ id, rule, tools: [] })) };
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
        managed_browser: false, enabled_harnesses: ["eva"] };
      plugins.find(p => p.id === id).accounts.push(account);
      return success({ account });
    }
    const p = plugins.find(p => p.accounts[0]?.id === name);
    const account = p.accounts[0];
    if (action === "check") {
      checked.push(p.id);
      return p.id === "chrome-devtools" ? Response.json({ ok: false, problem: "Chrome did not start." }) : success({ app });
    }
    if (action === "browser") {
      browsers.push(input.action);
      account.managed_browser = true;
      return success({ browser_installed: true, managed_browser: true });
    }
    throw new Error("Unknown request");
  };
  try {
    let refreshed = 0;
    const open = rows => {
      const b = pluginSetupButton(rows, () => { refreshed++; });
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
    for (const id of ids) if (id !== "playwright") select(id);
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
    const card = title => [...document.querySelectorAll(".plugin-start-result")].find(row => row.querySelector("strong").textContent === title);
    await wait(() => $("#plugin-start-close").textContent === "Done", "the results");
    check(created.length === 5 && browsers.join(",") === "install,use" && checked.length === 4, "one install and one check each");
    check(created.every(row => row.first_connection && !row.secrets && !row.enabled_harnesses && !row.read_only), "a connection chose more than its account");
    check(card("Web search").textContent.includes("Ready. It reads alone and asks before changes."), "what a new app may do: " + card("Web search").textContent);
    check(card("Web search").querySelector("a").hash === "#/plugins?app=local-free-search", "no way to its page");
    check(card("Chrome DevTools").textContent.includes("Connected. Chrome did not start."), "a connected app that did not answer");
    check($(".plugin-start-actions [role=status]").textContent === "4 of 5 connected." && apply().hidden, "the sum");
    fit();
    retry = true;
    const again = [...card("Blender").querySelectorAll("button")].find(b => b.textContent === "Retry Blender");
    check(again, "retry missing");
    again.click();
    await wait(() => $(".plugin-start-actions [role=status]").textContent === "5 of 5 connected.", "the retry");
    check(created.length === 6 && checked.length === 5, "retry touched a connected app");
    $("#plugin-start-close").click();
    await wait(() => !$("#plugin-first-setup") && refreshed === 1, "closing setup");
    open([service("free-search"), service("firecrawl-local")]);
    select("free-search"); select("firecrawl-local");
    apply().click();
    await wait(() => finish, "pending connection");
    $("#plugin-start-close").click();
    finish();
    await wait(() => !$("#plugin-first-setup"), "stop");
    await new Promise(resolve => requestAnimationFrame(resolve));
    check(created.length === 7 && checked.length === 5, "stop must prevent further connects");
    return "ok";
  } finally { window.fetch = old; }
})()
