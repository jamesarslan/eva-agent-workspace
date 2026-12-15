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
  const base = { ready: true, key_state: "ready", enabled_harnesses: [], managed_browser: false,
    allowed_tools: [], omp_chat_tools: [], pi_chat_tools: [], enabled_projects: [] };
  const accounts = ["e000000000000011","e000000000000022"].map((id, i) =>
    ({ ...base, id, label: i ? "Pages" : "Testing" }));
  const browser = { supported: true, installed: false, system: null, version: "123.4", damaged: false };
  const plugins = ["playwright", "chrome-devtools"].map((id, i) => ({
    id, label: i ? "Chrome DevTools" : "Playwright", category: "Browser", added: true,
    fields: [], transport: "stdio", accounts: [accounts[i]],
    setup: { auth: "none", host_os: "macos", installed: true, installable: true, launcher: "node", browser },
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
    for (const [i, a] of accounts.entries()) {
      if (path === "/api/local/plugins/" + a.id + "/tools" && opts.method === "GET") {
        return Response.json({ reachable: true, tools: [{ name: "test_page", reads_only: false, allowed: false }] });
      }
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
  const review = i => $('[data-plugin-access="' + accounts[i].id + '"] button');
  const box = i => $('[data-browser-choice="' + accounts[i].id + '"]');
  const action = (i, name) => box(i)?.querySelector('[data-browser-action="' + name + '"]');
  const ready = (i, name) => action(i, name)?.disabled === false;
  const fit = i => [document.documentElement, box(i)].every(n => n.scrollWidth <= n.clientWidth + 1);
  try {
    location.hash = "#/plugins";
    await wait(() => review(0), "browser inventory");
    review(0).click();
    await wait(() => ready(0, "install") && $('[data-plugin-check]')?.textContent.includes("Page access untested"), "install");
    check(box(0).open && box(0).textContent.includes("130 MB") && !posts.length && fit(0), "wrong initial state");
    action(0, "install").click();
    await wait(() => release && box(0)?.textContent.includes("Setting up"), "installing");
    check(!action(0, "install") && posts.length === 1, "duplicate install");
    release();
    await wait(() => ready(0, "system") && box(0)?.textContent.includes("Headless browser selected"), "selected");
    check(fit(0) && !accounts[1].managed_browser, "selection leak");
    review(1).click();
    await wait(() => ready(1, "use"), "existing browser");
    const before = revision;
    action(1,"use").click();
    await wait(() => revision > before && box(1)?.textContent.includes("changed elsewhere") && ready(1, "system"), "stale selection");
    check(box(1).open && fit(1), "error hidden");
    browser.system = "chrome";
    action(1, "system").click();
    await wait(() => ready(1, "use") && box(1)?.textContent.includes("Chrome detected"), "system browser");
    check(accounts[0].managed_browser && !accounts[1].managed_browser && !box(1).open, "wrong account reset");
    Object.assign(browser, { installed: false, damaged: true });
    location.hash = "#/settings";
    await wait(() => !review(0), "settings");
    location.hash = "#/plugins";
    await wait(() => review(0), "re-enter");
    if (!box(0)) review(0).click();
    await wait(() => ready(0, "repair"), "repair");
    check(!action(0, "use") && !action(0, "install") && box(0).open && fit(0), "unsafe damaged selection");
    action(0,"repair").click();
    await wait(() => ready(0, "system") && box(0)?.textContent.includes("Headless browser selected"), "repaired");
    check(posts.map(b => b.action).join() === "install,use,system,repair" &&
      posts.map(b => b.expected_managed).join() === "false,false,true,true" &&
      posts.map(b => b.service).join() === "playwright,chrome-devtools,chrome-devtools,playwright" &&
      posts.every(b => Object.keys(b).sort().join() === "action,expected_managed,service"), "payload");
    return "ok";
  } finally { window.fetch = original; }
})()
