// Connect an app of the catalogue with a sign-in in the browser. The sign-in service is synthetic.
(async () => {
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label + ": " + row()?.textContent);
  };
  const check = (ok, issue) => { if (!ok) throw new Error(issue + ": " + row()?.textContent); };
  const row = () => document.querySelector('[data-plugin-id="notion"]');
  const button = text => [...row()?.querySelectorAll("button") || []].find(b => b.textContent.trim() === text);
  const fits = () => ![document.documentElement, row()].some(n => n.scrollWidth > n.clientWidth + 1);
  const id = "f000000000000004", address = "https://mcp.example.com/mcp";
  const notion = { id: "notion", label: "Notion", category: "work", summary: "Pages and databases.", added: false, transport: "stdio",
    sign_in: address, accounts: [], setup_steps: ["Create an integration."],
    fields: [{ key: "token", label: "Integration token", secret: true, required: true }],
    setup: { publisher: "Notion", auth: "token", launcher: "npx", missing_launcher: "npx", host_os: "linux", version: "1.0.0" } };
  const server = { service: "notion", known: true, label: "Notion", summary: notion.summary, transport: "stdio", runs: "npx -y demo",
    settings: [], fields: [{ slot: "token", label: "Integration token", secret: true, required: true, given: false }],
    notes: [], warning: "", missing_program: "node", own_form: false, connected: [], sign_in: { address, warning: "" } };
  const app = { account_id: "f000000000000004", label: "Notion", listed: "2026-12-20T09:00:00Z", looks_only: false, fixed: "", programs: [],
      groups: [["reads", "Reads", "allow"], ["changes", "Changes", "ask"], ["danger", "Deletes, sends or pays", "ask"]].map(([id, label, rule]) => ({ id, label, rule, different: 0, fresh: 0,
        tools: id === "reads" ? [{ name: "find_page", title: "Find page", summary: "", rule, own: null, follows: rule, note: "", fresh: "", print: "p1" }] : [] })) };
  const sent = [];
  let answer = null, made = 0, gone = false;
  const ended = [];
  const original = window.fetch;
  window.fetch = async (url, opts = {}) => {
    const path = new URL(url, location.href).pathname, method = opts.method || "GET";
    if (path === "/api/local/plugins") return Response.json({ plugins: [notion], agents: [] });
    if (path === "/api/local/plugins/understand") return Response.json({ servers: [server] });
    if (path === "/api/local/plugins/sign-in/demo" + made && method === "GET") {
      return gone ? Response.json({ error: "Eva no longer waits for this sign-in. Start again." }, { status: 400 }) : Response.json({ waiting: !answer, result: answer });
    }
    if (path.startsWith("/api/local/plugins/sign-in/") && method === "DELETE") { ended.push(path.split("/").at(-1)); return Response.json({ ok: true }); }
    if (method === "POST" && path.startsWith("/api/local/plugins/")) {
      sent.push([path.split("/").slice(4).join("/"), JSON.parse(opts.body)]);
      return Response.json(path.endsWith("/sign-in") ? { id: "demo" + ++made, open: "https://example.com/authorize?try=" + made, site: "example.com" } : { ok: true });
    }
    if (path === "/api/local/plugins/" + id + "/tools") return Response.json(app);
    if (path.startsWith("/api/local/plugins/") || method !== "GET") throw new Error(method + " " + path);
    return original.call(window, url, opts);
  };
  try {
    location.hash = "#/plugins";
    await wait(row, "the app");
    check(!row().textContent.includes("Needs"), "a sign-in needs no program");
    row().querySelector("summary").click();
    await wait(() => button("Sign in with the browser"), "the sign-in");
    check(row().querySelector(".connect-runs").textContent === address && !row().querySelector("input") && !row().textContent.includes("Node.js"), "a sign-in asks for nothing");
    check(fits(), "sign-in overflow");

    button("Use a key instead").click();
    await wait(() => row().querySelector('[data-plugin-account-form] input[type="password"]'), "the key form");
    check(!button("Sign in with the browser") && row().querySelector(".plugin-guide"), "one way at a time");
    button("Sign in with the browser instead").click();
    await wait(() => button("Sign in with the browser"), "the way back");

    button("Sign in with the browser").click();
    const page = n => row()?.querySelector('a[href="https://example.com/authorize?try=' + n + '"]');
    await wait(() => page(1), "the page to open");
    check(JSON.stringify(sent) === JSON.stringify([["sign-in", { text: "notion", pick: 0, label: "" }]]), "one request " + JSON.stringify(sent));
    check(row().textContent.includes("good for about ten minutes") && fits(), "how long the page is good");
    // A new link takes the place of the old one, which Eva forgets.
    button("Start again").click();
    await wait(() => page(2), "a fresh link");
    check(!page(1) && ended.join() === "demo1", "the old attempt goes on " + ended);
    // Each end says why and offers the same new start.
    answer = { ok: false, problem: "The sign-in was refused, by you or by Notion." };
    await wait(() => row().textContent.includes(answer.problem), "the reason");
    check(!page(2) && !row().textContent.includes("Waiting for you") && fits(), "it still waits");
    answer = null;
    button("Start again").click();
    await wait(() => page(3), "a new start after a failure");
    gone = true;
    await wait(() => row().textContent.includes("no longer waits for this sign-in"), "a wait that ended by itself");
    gone = false;
    button("Start again").click();
    await wait(() => page(4), "a new start after the end");
    sent.length = 1;
    // The page is drawn again while the person signs in.
    location.hash = "#/settings";
    await wait(() => !row(), "another page");
    location.hash = "#/plugins";
    await wait(() => page(4), "the same sign-in");

    notion.added = true;
    const account = { id, label: "Notion", name: "notion", ready: true, needs_key: false, key_state: "ready", signed_in: true, read_only: false,
      enabled_harnesses: ["eva"], enabled_projects: [], allowed_tools: ["find_page"], omp_chat_tools: [], pi_chat_tools: [], fields: {} };
    notion.accounts = [account];
    answer = { ok: true, account: id, label: "Notion", app, agents: [{ id: "eva", name: "Eva", can_use: true }] };
    await wait(() => row()?.textContent.includes("Notion is ready") && button("Done"), "what it may do from now on");
    check(row().textContent.includes("It reads alone and asks before changes.") && fits(), "one line about what it may do");
    // Somebody removes the account in another place. The card does not speak of it any more.
    const again = async () => {
      location.hash = "#/settings";
      await wait(() => !row(), "another page");
      location.hash = "#/plugins";
      await wait(row, "the app again");
    };
    Object.assign(notion, { added: false, accounts: [] });
    await again();
    await wait(() => button("Sign in with the browser"), "a new start");
    check(!button("Done"), "a card of a removed account");
    button("Sign in with the browser").click();
    Object.assign(notion, { added: true, accounts: [account] });
    await wait(() => row()?.textContent.includes("Notion is ready") && button("Done"), "ready again");
    button("Done").click();
    await wait(() => !button("Done"), "a finished card");
    check(sent.length === 2 && sent.every(one => one[0] === "sign-in"), "Done saved something: " + JSON.stringify(sent));

    const page_of = () => document.querySelector('[data-app-page="' + id + '"]');
    const at = async () => {
      location.hash = "#/settings";
      await wait(() => !page_of(), "another page");
      location.hash = "#/plugins?app=" + id;
      await wait(() => page_of()?.querySelector("h1"), "the page of the app");
    };
    const menu = async () => {
      page_of().querySelector('[aria-haspopup="menu"]').click();
      await wait(() => document.querySelector(".menu[role=menu]"), "the menu");
      const names = [...document.querySelectorAll(".menu [role=menuitem]")].map(item => item.textContent.trim());
      document.querySelector(".menu[role=menu]").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      return names;
    };
    await at();
    const entries = await menu();
    check(entries.includes("Sign in again") && !entries.includes("Change key or settings"), "a sign-in has no key to edit: " + entries);
    check(document.documentElement.scrollWidth <= innerWidth + 1, "account overflow");
    Object.assign(account, { needs_key: true, ready: false });
    notion.needs_key = true;
    await at();
    await wait(() => page_of().textContent.includes("Its sign-in is missing") && [...page_of().querySelectorAll("button")].some(b => b.textContent === "Sign in again"), "a lost sign-in");
    account.signed_in = false;
    notion.setup.missing_launcher = null;
    await at();
    await wait(() => page_of().textContent.includes("Something is missing, such as its key") && [...page_of().querySelectorAll("button")].some(b => b.textContent === "Fix it"), "a missing key");
    return [];
  } finally { window.fetch = original; }
})()
