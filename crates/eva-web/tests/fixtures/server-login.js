// Some hosted services let a client list tools before a user has signed in.
(async () => {
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label);
  };
  const id = "e000000000000002";
  const account = { id, label: "Team", ready: true, key_state: "ready", enabled_harnesses: ["eva"],
    allowed_tools: [], omp_chat_tools: [], pi_chat_tools: [], enabled_projects: [] };
  const plugins = [{ id: "calendar", label: "Calendar", added: true, category: "Work", transport: "stdio",
    accounts: [account], setup: { auth: "server-login", host_os: "windows" } }];
  const agents = [{ id: "eva", name: "Eva", engine: "harness", enabled: true, policy_accounts: [id] }];
  const state = () => document.querySelector('[data-app-page="' + id + '"] .app-state')?.textContent || "";
  const row = () => document.querySelector('[data-your-plugin="' + id + '"]');
  let checks = 0;
  const original = window.fetch;
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/local/plugins") return Response.json({ plugins, agents });
    if (path === "/api/local/plugins/" + id + "/check" && opts.method === "POST") {
      checks++;
      account.tested = { ok: checks !== 2, at: new Date().toISOString(), why: checks === 2 ? "Offline" : undefined };
      return Response.json(checks === 2 ? { ok: false, problem: "Offline" } : { ok: true, app: {} });
    }
    if (path === "/api/local/plugins/" + id + "/tools") return Response.json({ account_id: id, label: "Team", listed: "", groups: [], programs: [] });
    if (path.startsWith("/api/local/plugins/") || (opts.method || "GET") !== "GET") throw new Error(path);
    return original.call(window, url, opts);
  };
  const test = () => [...document.querySelectorAll(".app-page button, .your-plugin button")].find(b => b.textContent === "Test");
  try {
    location.hash = "#/plugins";
    await wait(row, "account");
    if (!row().textContent.includes("Not tested yet") || checks) return "premature check";
    test().click();
    await wait(() => row()?.textContent.includes("Answers, sign-in not checked"), "listed status");
    if (row().textContent.includes("Works")) return "false sign-in";
    row().querySelector("a").click();
    await wait(() => state().includes("sign-in not checked"), "the same on its page");
    if (state().includes("Works")) return "false sign-in on the page";
    document.querySelector('.app-page [aria-haspopup="menu"]').click();
    const item = () => [...document.querySelectorAll("[role=menuitem]")].find(item => item.textContent.trim() === "Test");
    await wait(item, "the menu");
    item().click();
    await wait(() => checks === 2 && state().includes("Offline") && state().includes("Did not work"), "offline status");
    return "ok";
  } finally { window.fetch = original; }
})()
