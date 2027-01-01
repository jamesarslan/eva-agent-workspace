// The own apps that failed: the cause in one line and the button that solves it.
(async () => {
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label);
  };
  const check = (ok, issue) => { if (!ok) throw new Error(issue); };
  const row = id => document.querySelector('[data-your-plugin="' + id + '"]');
  const button = (id, text) => [...row(id).querySelectorAll("button")].find(b => b.textContent.trim() === text);
  const account = (id, label, tested, more = {}) => ({ id, label, name: label.toLowerCase(), ready: true, needs_key: false, key_state: "ready", signed_in: false,
    read_only: false, enabled_harnesses: ["eva"], enabled_projects: [], allowed_tools: [], omp_chat_tools: [], pi_chat_tools: [], fields: {},
    tested: { at: "2026-01-02T10:00:00Z", ok: false, count: 0, ...tested }, ...more });
  const plugin = (id, label, one) => ({ id, label, category: "work", summary: label, added: true, transport: "stdio", accounts: [one], setup_steps: [],
    fields: [{ key: "token", label: "Token", secret: true, required: true }], setup: { publisher: label, auth: "token", launcher: "npx", host_os: "linux", version: "1.0.0" } });
  const refused = "Slack did not accept this key. It said: Authentication failed - check your tokens";
  const stopped = "The program of Notes stopped. It said: The folder is missing";
  const plugins = [
    plugin("slack", "Slack", account("a000000000000001", "Slack", { why: refused, refused_key: true })),
    plugin("notes", "Notes", account("a000000000000002", "Notes", { why: stopped })),
    plugin("tasks", "Tasks", account("a000000000000003", "Tasks", { why: "Your sign-in has ended. Sign in again.", refused_key: true }, { signed_in: true })),
    plugin("old", "Old", account("a000000000000004", "Old", {})),
  ];
  // A pasted server whose key stands in the text.
  const server = { service: "own-slack", known: false, label: "Slack", summary: "", transport: "stdio", runs: "npx -y demo", settings: [],
    fields: [{ slot: "token", label: "Token", secret: true, required: true, given: true }], notes: [], warning: "", missing_program: null, own_form: false, connected: [], sign_in: null };
  const sent = [];
  const original = window.fetch;
  window.fetch = async (url, opts = {}) => {
    const path = new URL(url, location.href).pathname, method = opts.method || "GET";
    if (path === "/api/local/plugins/a000000000000002/check") return Response.json({ ok: false, problem: stopped, sign_in_again: false, refused_key: false });
    if (path === "/api/local/plugins/understand") return Response.json({ servers: [server] });
    if (path === "/api/local/plugins/connect") {
      sent.push(JSON.parse(opts.body).secrets);
      return Response.json({ ok: false, problem: refused, asks_sign_in: false, sign_in_at: null, refused_key: true });
    }
    if (method !== "GET") throw new Error(method + " " + path);
    return original.call(window, url, opts);
  };
  try {
    const { yourPlugins } = await import("/ui/plugin-rows.js");
    const opened = [];
    let read = 0;
    document.querySelector("#view-host").replaceChildren(yourPlugins(plugins, { agents: [], openForm: (plugin, one) => opened.push([plugin.id, one?.id]), changed: () => { read += 1; } }));
    const says = (id, ...texts) => texts.every(text => row(id).textContent.includes(text));
    check(says("a000000000000001", "Key refused", refused) && button("a000000000000001", "Change the key"), "a refused key");
    check(says("a000000000000002", "Did not work", stopped) && button("a000000000000002", "Test"), "a stopped program");
    check(says("a000000000000003", "Its sign-in has ended") && button("a000000000000003", "Sign in again") && !button("a000000000000003", "Change the key"), "an ended sign-in");
    check(says("a000000000000004", "Did not answer") && !row("a000000000000004").querySelector(".your-plugin-why"), "an older test without a cause");
    check(document.documentElement.scrollWidth <= document.documentElement.clientWidth + 1, "overflow at " + innerWidth);
    check([...document.querySelectorAll(".your-plugin")].every(one => one.querySelectorAll("button:not(.remove-app)").length === 1 && one.querySelector(".remove-app")), "more than the one button that helps");
    button("a000000000000002", "Test").click();
    await wait(() => read === 1, "the list is read again after a failed test");
    check(row("a000000000000002").textContent.split(stopped).length === 2, "the cause twice");
    button("a000000000000001", "Change the key").click();
    check(JSON.stringify(opened) === JSON.stringify([["slack", "a000000000000001"]]), "the form with the key " + JSON.stringify(opened));

    const { connectBox } = await import("/ui/plugin-connect.js");
    document.querySelector("#view-host").replaceChildren(connectBox({ text: "npx -y demo" }));
    const card = () => document.querySelector(".connect-card"), key = () => card().querySelector("input[type=password]");
    const press = text => [...card().querySelectorAll("button")].find(b => b.textContent.trim() === text).click();
    await wait(card, "the pasted server");
    check(card().textContent.includes("Taken from your text: Token") && !key(), "the key from the text");
    press("Connect");
    await wait(() => card().textContent.includes(refused), "the refusal");
    check(key() && document.activeElement === key() && !card().textContent.includes("Taken from your text"), "a place for another key");
    key().value = "demo-other-key";
    press("Connect");
    await wait(() => sent.length === 2, "the second try");
    check(JSON.stringify(sent) === JSON.stringify([{}, { token: "demo-other-key" }]), "the other key " + JSON.stringify(sent));
    return [];
  } finally { window.fetch = original; }
})()
