// Configuration lives on the host. A tool list cannot establish that a
// browser works. Switching one account never grants tools to the other.
(async () => {
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label);
  };
  const check = (v, why) => { if (!v) throw new Error(why); };
  const base = { ready: true, key_state: "ready", enabled_harnesses: ["eva"], managed_browser: false,
    allowed_tools: [], omp_chat_tools: [], pi_chat_tools: [], enabled_projects: [],
    tested: { ok: true, at: new Date().toISOString() } };
  const accounts = ["e000000000000011","e000000000000022"].map((id, i) =>
    ({ ...base, id, label: i ? "Pages" : "Testing" }));
  const browser = { supported: true, installed: false, system: null, version: "123.4", megabytes: 101, damaged: false };
  const plugins = ["playwright", "chrome-devtools"].map((id, i) => ({
    id, label: i ? "Chrome DevTools" : "Playwright", category: "Browser", added: true,
    fields: [], transport: "stdio", accounts: [accounts[i]],
    setup: { auth: "none", host_os: "linux", installed: true, installable: true, launcher: "node", browser },
  }));
  const original = window.fetch;
  let revision = 0, release;
  const posts = [];
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/local/plugins") {
      revision++;
      return Response.json({ plugins, agents: [] });
    }
    if (path === "/api/local/small-browser") {
      if (JSON.parse(opts.body).action === "get") {
        Object.assign(browser, { installed: true, damaged: false });
        for (const a of accounts) a.ready = true;
      }
      return Response.json({ installed: browser.installed, megabytes: 101, job: null });
    }
    for (const a of accounts) {
      if (path === "/api/local/plugins/" + a.id + "/tools") return Response.json({ account_id: a.id, label: a.label, listed: "", groups: [], programs: [] });
      if (path === "/api/local/plugins/" + a.id + "/browser" && opts.method === "POST") {
        const body = JSON.parse(opts.body);
        posts.push(body);
        const finish = () => {
          if (posts.length === 2) {
            a.managed_browser = true;
            return Response.json({ detail: "Refresh browser" }, { status: 409 });
          }
          a.managed_browser = body.action !== "system";
          Object.assign(browser, { installed: true, damaged: false });
          return Response.json({ ok: true, managed_browser: a.managed_browser, browser_installed: true });
        };
        return posts.length === 1 ? new Promise(resolve => { release = () => resolve(finish()); }) : finish();
      }
    }
    if (path.startsWith("/api/local/plugins/") || (opts.method || "GET") !== "GET") throw new Error(path);
    return original.call(window, url, opts);
  };
  const $ = sel => document.querySelector(sel);
  const state = () => $(".app-state")?.textContent || "";
  const go = i => { location.hash = "#/plugins?app=" + accounts[i].id; };
  const pick = async (i, name) => {
    await wait(() => $('[data-app-page="' + accounts[i].id + '"] [aria-haspopup="menu"]'), "the page of the app");
    $('.app-page [aria-haspopup="menu"]').click();
    const item = () => [...document.querySelectorAll("[role=menuitem]")].find(item => item.textContent.trim() === name);
    await wait(item, "the menu with " + name);
    item().click();
  };
  const box = i => $('[data-browser-choice="' + accounts[i].id + '"]');
  const action = (i, name) => box(i)?.querySelector('[data-browser-action="' + name + '"]');
  const ready = (i, name) => action(i, name)?.disabled === false;
  const fit = i => [document.documentElement, box(i)].every(n => n.scrollWidth <= n.clientWidth + 1);
  try {
    go(0);
    await wait(() => ready(0, "install") && state().includes("No system browser detected"), "install");
    check(box(0).open && box(0).textContent.includes("from Google, 101 MB") && !posts.length && fit(0), "wrong initial state");
    action(0, "install").click();
    await wait(() => release && box(0)?.textContent.includes("Setting up"), "installing");
    check(!action(0, "install") && posts.length === 1, "duplicate install");
    release();
    await wait(() => $(".app-page").textContent.includes("Headless browser selected for Testing") && !box(0), "selected");
    check(!accounts[1].managed_browser && state().includes("Answers, no page opened yet"), "selection leak or a false state: " + state());
    await pick(0, "Browser");
    await wait(() => ready(0, "system") && box(0).open, "the way back");
    check(fit(0), "too wide");
    go(1);
    await wait(() => ready(1, "use"), "existing browser");
    const before = revision;
    action(1, "use").click();
    await wait(() => revision > before && box(1)?.textContent.includes("changed elsewhere") && ready(1, "system"), "stale selection");
    check(box(1).open && fit(1), "error hidden");
    browser.system = "chrome";
    action(1, "system").click();
    await wait(() => $(".app-page").textContent.includes("System browser selected for Pages"), "system browser");
    check(accounts[0].managed_browser && !accounts[1].managed_browser, "wrong account reset");
    Object.assign(browser, { installed: false, damaged: true });
    location.hash = "#/settings";
    await wait(() => !$(".app-page"), "settings");
    go(0);
    await wait(() => ready(0, "repair"), "repair");
    check(!action(0, "use") && !action(0, "install") && box(0).open && fit(0), "unsafe damaged selection");
    action(0, "repair").click();
    await wait(() => $(".app-page").textContent.includes("Headless browser selected for Testing"), "repaired");
    check(posts.map(b => b.action).join() === "install,use,system,repair" &&
      posts.map(b => b.expected_managed).join() === "false,false,true,true" &&
      posts.map(b => b.service).join() === "playwright,chrome-devtools,chrome-devtools,playwright" &&
      posts.every(b => Object.keys(b).sort().join() === "action,expected_managed,service"), "payload");
    // A Mac has no choice: one press gets the small browser, and nothing offers the person's Chrome.
    for (const p of plugins) { p.setup.host_os = "macos"; p.accounts[0].ready = false; }
    Object.assign(browser, { installed: false, damaged: false, system: null });
    location.hash = "#/settings";
    await wait(() => !$(".app-page"), "settings again");
    go(1);
    const get = () => [...(box(1)?.querySelectorAll("button") || [])].find(b => b.textContent === "Get it, 101 MB");
    await wait(get, "the one press");
    check(state().includes("small browser is missing") && !box(1).querySelector("[data-browser-action]") && fit(1), "a choice on a Mac: " + state());
    get().click();
    await wait(() => state().includes("Answers") && box(1)?.textContent.includes("Works in Eva’s small browser"), "going on with the small browser");
    check(!get(), "asked again");
    check(posts.length === 4, "a Mac changed a saved choice");
    return "ok";
  } finally { window.fetch = original; }
})()
