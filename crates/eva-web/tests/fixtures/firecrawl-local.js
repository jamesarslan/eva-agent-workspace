// The server describes the host. A Windows client may be managing a Linux machine.
(async () => {
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label);
  };
  const id = "e000000000000003";
  const service = "firecrawl-local";
  const setup = { auth: "none", version: "0.1.1", host_os: "windows", installable: false, installed: false,
    missing_launcher: "unsupported" };
  const local = { id: service, label: "Firecrawl Local", category: "search", added: false,
    fields: [], transport: "stdio", accounts: [], setup };
  const hosted = { id: "firecrawl-free", label: "Hosted", category: "search", added: false, fields: [],
    transport: "http", setup: { auth: "none" } };
  const account = { id, ready: true, label: "Pages", read_only: true, key_state: "ready",
    enabled_harnesses: [], allowed_tools: [], omp_chat_tools: [], pi_chat_tools: [] };
  const row = () => document.querySelector('[data-plugin-id="firecrawl-local"]');
  const get = attr => document.querySelector('[data-plugin-' + attr + '="firecrawl-local"]');
  const checkFit = () => ![document.documentElement, row()].some(n => n.scrollWidth > n.clientWidth + 1);
  const original = window.fetch;
  let submissions = [], checks = 0, finish;
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/local/plugins") return Response.json({ plugins: [local, hosted], agents: [] });
    if (path === "/api/local/plugins/accounts" && opts.method === "POST") {
      submissions.push(JSON.parse(opts.body));
      return new Promise(resolve => { finish = () => {
        Object.assign(local, { added: true, accounts: [account] });
        Object.assign(setup, { installed: true, launcher: service });
        resolve(Response.json({ account }));
      }; });
    }
    if (path === "/api/local/plugins/" + id + "/check") {
      checks++;
      account.enabled_harnesses = ["eva"];
      account.tested = { ok: true, at: new Date().toISOString() };
      return Response.json({ ok: true, app: { groups: [{ id: "reads", label: "Reads", rule: "allow", tools: [] }], programs: [] } });
    }
    if (path === "/api/local/plugins/" + id + "/tools") return Response.json({ account_id: id, label: "Pages", listed: "", groups: [], programs: [] });
    if (path.startsWith("/api/local/plugins/") || (opts.method || "GET") !== "GET") throw new Error(path);
    return original.call(window, url, opts);
  };
  try {
    location.hash = "#/plugins";
    await wait(row, "Windows inventory");
    if (get("setup")) return "unsupported install shortcut";
    row().querySelector("summary").click();
    await wait(() => row()?.querySelector('[data-plugin-alternative="firecrawl-free"]'), "hosted option");
    if (get("account-form")) return "offered unsupported install";
    if (row().textContent.includes("Needs unsupported")) return "missing platform explanation";
    if (!checkFit()) return "unsupported guide overflow";
    location.hash = "#/settings";
    await wait(() => !row(), "settings");
    Object.assign(setup, { host_os: "linux", installable: true, launcher: "cargo",
      missing_launcher: "rustc", launcher_docs_url: "https://rustup.rs/" });
    location.hash = "#/plugins";
    await wait(() => get("setup"), "Linux shortcut");
    if (!get("account-form")) get("setup").click();
    await wait(() => get("save-account"), "missing compiler");
    if (!get("save-account").disabled || !row().textContent.includes("Get Rust") ||
        row().textContent.includes("Node.js") || !checkFit()) return "launcher";
    Object.assign(setup, { missing_launcher: null, launcher_docs_url: null });
    Array.from(row().querySelectorAll("button")).find(b => b.textContent === "Check again").click();
    await wait(() => get("save-account") && !get("save-account").disabled, "compiler available");
    if (get("save-account").textContent !== "Install & connect" || submissions.length) return "premature install";
    const access = row().querySelector(".native-access input");
    if (!access?.checked) return "missing Eva Native choice";
    access.click();
    get("save-account").click();
    await wait(() => finish && row().textContent.includes("Building on"), "install progress");
    get("save-account").click();
    const [post] = submissions;
    if (!get("save-account").disabled || submissions.length !== 1 || post.service !== service ||
        !post.install_adapter || JSON.stringify(post.enabled_harnesses) !== "[]" || ["allow_read_only_tools", "allowed_tools"].some(key => key in post) || !checkFit()) return "implicit grant or duplicate";
    finish();
    const page = () => document.querySelector('[data-app-page="' + id + '"]');
    await wait(() => page()?.textContent.includes("Works, checked"), "the page of the new app");
    page().querySelector('[aria-haspopup="menu"]').click();
    const items = () => [...document.querySelectorAll("[role=menuitem]")].map(item => item.textContent.trim());
    await wait(() => items().includes("Repair the installation"), "its menu: " + items());
    if (checks !== 1 ||
        document.documentElement.scrollWidth > innerWidth + 1) return "installed status";
    return "ok";
  } finally { window.fetch = original; }
})()
