// Add, share, check and stop My Chrome against synthetic account responses.
(async () => {
  const issues = [];
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const query = (selector) => document.querySelector(selector);
  const part = (name) => query('[data-plugin-id="my-chrome"] [data-my-chrome="' + name + '"], [data-app-page] [data-my-chrome="' + name + '"]');
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    throw new Error("Timed out waiting for " + label);
  };
  const id = "c000000000000001";
  const plugin = {
    id: "my-chrome", label: "My Chrome (signed in)", added: false, category: "browser", transport: "stdio", accounts: [],
    summary: "The person's own open Chrome.", read_only_enforced: false,
    setup_steps: ["Open Chrome 144 or newer.", "Paste chrome://inspect/#remote-debugging into the address bar.", "Choose Share with Eva."],
    setup: { publisher: "Google", installable: true, installed: false, auth: "none", launcher: "npx", host_os: "macos",
      warning: "The agent can see your open tabs.", scopes_note: "Eva asks before it uses Chrome.", network: "Pages you have open." },
  };
  // A second app shows that a routine still offers the others.
  const mail = { id: "demo-mail", label: "Demo mail", added: true, transport: "http", accounts: [
    { id: "d000000000000001", label: "Mail", name: "demo-mail-mail", ready: true, enabled_harnesses: [], allowed_tools: [], fields: {} }] };
  const plugins = [plugin, mail], created = [], updates = [];
  let tests = 0, tools = 0, finishStop;
  const original = window.fetch.bind(window);
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/local/plugins") return Response.json({ plugins, agents: [] });
    if (path === "/api/local/plugins/accounts" && opts.method === "POST") {
      created.push(JSON.parse(opts.body));
      const account = { id, label: "My Chrome", name: "my-chrome-my-chrome", ready: true, key_state: "not_required", enabled_harnesses: [],
        allowed_tools: [], omp_chat_tools: [], pi_chat_tools: [], codex_chat_tools: [], claude_chat_tools: [], enabled_projects: [], fields: {} };
      plugin.accounts = [account];
      plugin.added = plugin.setup.installed = true;
      return Response.json({ ok: true, account });
    }
    if (path === "/api/local/plugins/accounts/" + id && opts.method === "PUT") {
      const body = JSON.parse(opts.body);
      updates.push(body);
      const reply = () => {
        plugin.accounts[0].enabled_harnesses = body.enabled_harnesses;
        return Response.json({ ok: true, account: plugin.accounts[0] });
      };
      if (body.enabled_harnesses.length) return reply();
      return new Promise((resolve) => { finishStop = () => resolve(reply()); });
    }
    if (path === "/api/local/plugins/accounts/" + id + "/test") {
      tests++;
      return Response.json({ ok: false, ready: true, detail: "Chrome is not running on the computer that runs Eva. Open Chrome there and try again." });
    }
    if (path === "/api/local/plugins/" + id + "/tools") return Response.json({ account_id: id, label: "My Chrome", service: "my-chrome", service_label: "My Chrome",
      on: true, listed: "", looks_only: false, fixed: "Eva asks before each step.", groups: [], programs: [] });
    if (path.endsWith("/check")) tools++;
    return original(url, opts);
  };
  try {
    location.hash = "#/plugins";
    await wait(() => query('[data-plugin-id="my-chrome"] summary'), "the catalogue row");
    query('[data-plugin-id="my-chrome"] summary').click();
    await wait(() => part("add"), "setup");
    const row = query('[data-plugin-id="my-chrome"]');
    check(row.textContent.includes("The agent can see your open tabs."), "no warning before adding");
    check([...row.querySelectorAll(".cmd-code")].some((n) => n.textContent === "chrome://inspect/#remote-debugging"), "no exact address to copy");
    check(!row.querySelector('a[href^="chrome:"]'), "a link Chrome will not open");
    check(row.textContent.includes("Sharing stays off until you turn it on."), "unclear initial state");
    check(/come back here to share it/.test(row.querySelector(".plugin-cli-helper")?.textContent || ""), "the command promises more than it does");
    part("add").click();
    await wait(() => part("share"), "the added account");
    check(created.length === 1 && created[0].service === "my-chrome" && created[0].install_adapter === true &&
      created[0].enabled_harnesses.length === 0, "adding gave access");
    const card = part("body");
    check(location.hash === "#/plugins?app=" + id && !query(".app-page [data-rule], .app-page .app-who, .app-page [aria-haspopup]"), "choices that Chrome does not have");
    check(card.textContent.includes("Not shared") && !card.querySelector('input[type="checkbox"]') &&
      !/FreeHand|OMP|Automatic approvals/.test(card.textContent), "offered another agent or automatic approval");

    part("check").click();
    await wait(() => part("result"), "the Chrome check");
    check(tests === 1 && part("result").textContent.includes("Open Chrome there and try again."), "no plain next step");

    part("share").click();
    await wait(() => part("stop") && !part("stop").disabled, "sharing on");
    check(JSON.stringify(updates) === '[{"enabled_harnesses":["eva"]}]', "shared with more than Eva Native");
    part("stop").click();
    await wait(() => finishStop && part("stop")?.disabled, "stopping");
    check(updates.length === 2 && updates[1].enabled_harnesses.length === 0, "stopping took more than one click");
    finishStop();
    await wait(() => part("share"), "sharing off");
    check(part("body").textContent.includes("No agent can use your Chrome."), "unclear stopped state");
    check(tools === 0, "started the server to list tools");

    location.hash = "#/routines";
    await wait(() => query("#routines-new-btn"), "Routines");
    query("#routines-new-btn").click();
    await wait(() => query("#routine-draft-input"), "the routine request");
    query("#routine-draft-input").value = "Every weekday at 08:00, read my new mail";
    query("#routine-draft-input").dispatchEvent(new Event("input", { bubbles: true }));
    query("#routine-draft-continue").click();
    await wait(() => query(".routine-plugin-option"), "the routine editor");
    const offered = [...document.querySelectorAll(".routine-plugin-option-name")].map((n) => n.textContent);
    check(offered.some((name) => name.includes("Demo mail")) && !offered.some((name) => name.includes("Chrome")), "a routine offered " + offered);
    const width = document.documentElement.scrollWidth;
    check(width <= innerWidth, "page is wider than the screen: " + width);
  } finally {
    window.fetch = original;
  }
  return issues;
})()
