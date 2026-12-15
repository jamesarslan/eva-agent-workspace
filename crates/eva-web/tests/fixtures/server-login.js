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
  const get = attr => document.querySelector('[data-plugin-' + attr + '="' + id + '"]');
  const status = () => get("check")?.textContent || "";
  const access = () => get("access")?.textContent || "";
  let checks = 0, requests = 0;
  const original = window.fetch;
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/local/plugins") return Response.json({ plugins, agents });
    if (path === "/api/local/plugins/accounts/" + id + "/test" && opts.method === "POST") {
      checks++;
      return Response.json(checks === 2 ? { ok: false, detail: "Offline" } :
        { ok: true, ready: true, tools_count: 1, sign_in_verified: false });
    }
    if (path === "/api/local/plugins/" + id + "/tools" && opts.method === "GET") {
      requests++;
      return Response.json({ reachable: true, sign_in_verified: false,
        tools: [{ name: "list_calendars", reads_only: true, allowed: false }] });
    }
    if (path.startsWith("/api/local/plugins/") || (opts.method || "GET") !== "GET") throw new Error(path);
    return original.call(window, url, opts);
  };
  try {
    location.hash = "#/plugins";
    await wait(() => get("access"), "account");
    if (!access().includes("Sign-in unverified") || checks || requests) return "premature check";
    get("access").querySelector("button").click();
    await wait(() => get("test-account"), "test button");
    if (get("test-account").textContent !== "Check tools") return "ambiguous test button";
    get("tools-toggle").click();
    const listed = "Tools listed · Sign-in unverified";
    await wait(() => status().includes(listed) && access().includes(listed), "listed status");
    get("test-account").click();
    await wait(() => checks === 1 && status().includes(listed) && access().includes(listed), "test status");
    if (get("account-card").textContent.includes("check passed")) return "false sign-in";
    get("test-account").click();
    await wait(() => checks === 2 && access().includes("Check failed") && status().includes("failed"), "offline status");
    if (requests !== 1) return "unexpected listing";
    return "ok";
  } finally { window.fetch = original; }
})()
