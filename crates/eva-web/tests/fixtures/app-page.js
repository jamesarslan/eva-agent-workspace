// The page of a connected app against the answers of a made Eva: three rows, one save for each press.
(async () => {
  const issues = [];
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const $ = sel => document.querySelector(sel);
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Timed out waiting for " + label);
  };
  const id = "a000000000000001";
  const account = { id, label: "Demo shop", name: "demo-shop", ready: true, key_state: "ready", enabled_harnesses: [], enabled_projects: [],
    allowed_tools: [], omp_chat_tools: [], pi_chat_tools: [], codex_chat_tools: [], claude_chat_tools: [], fields: {}, only_for: null,
    paused: false, read_only: false, signed_in: false, tested: { ok: true, at: new Date().toISOString() } };
  const plugins = [
    { id: "demo-shop", label: "Demo shop", category: "Work", summary: "A made shop.", transport: "stdio", added: true, fields: [{ key: "url", label: "Address" }],
      accounts: [account], setup: { host_os: "linux", auth: "none" } },
    { id: "github", label: "GitHub", category: "Code", summary: "Code.", transport: "http", added: false, accounts: [], fields: [], setup: { host_os: "linux" } },
  ];
  const agents = ["Eva", "Scout"].map(name => ({ id: name.toLowerCase(), name, engine: "harness", enabled: true, policy_accounts: [id] }));
  const rules = { reads: "allow", changes: "ask", danger: "ask" };
  const tools = [["list_items", "List items", "reads", ""], ["count_items", "Count items", "reads", "new"], ["create_item", "Create item", "changes", ""],
    ["add_comment", "Add comment", "changes", ""], ["delete_item", "Delete item", "danger", ""]];
  const own = {}, programs = { claude: false, codex: false, omp: false };
  const sharing = {unrestricted:true, projects:0, omp_tools:0, direct:{}, omp_all_folders:false};
  const report = () => ({ account_id: id, label: account.label, service: "demo-shop", service_label: "Demo shop", on: true, listed: "2026-12-20T09:00:00Z",
    looks_only: false, fixed: "", sharing,
    groups: [["reads", "Reads"], ["changes", "Changes"], ["danger", "Deletes, sends or pays"]].map(([key, label]) => {
      const rows = tools.filter(t => t[2] === key).map(([name, title, , fresh]) => ({ name, title, summary: "What " + title + " does.", own: own[name] || null,
        rule: own[name] || (fresh ? "ask" : rules[key]), follows: rules[key], note: name === "add_comment" ? "Others can see what it writes." : "", fresh, print: "p-" + name }));
      return { id: key, label, rule: rules[key], different: rows.filter(t => t.rule !== rules[key]).length, fresh: rows.filter(t => t.fresh).length, tools: rows };
    }),
    programs: Object.entries(programs).map(([key, on]) => ({ id: key, label: key + " Chat", on })) });
  const calls = [], original = window.fetch.bind(window);
  window.fetch = (url, opts = {}) => {
    const { pathname } = new URL(url, location.href), method = opts.method || "GET";
    if (!pathname.startsWith("/api/local/plugins")) return original(url, opts);
    if (pathname === "/api/local/plugins") return Response.json({ plugins, agents });
    const part = pathname.split("/").pop(), body = JSON.parse(opts.body || "{}");
    calls.push([method, part, body]);
    if (part === "tools" && method === "GET") return Response.json(report());
    if (part === "access") {
      Object.assign(rules, body.groups);
      for (const [name, rule] of Object.entries(body.tools || {})) if (rule) own[name] = rule; else delete own[name];
      for (const name of Object.keys(body.seen || {})) tools.find(t => t[0] === name)[3] = "";
      return Response.json(report());
    }
    if (part === "who" && method === "GET") return Response.json({ agents: agents.map(a => ({ ...a, can_use: true })), only_for: account.only_for });
    if (part === "who") { account.enabled_harnesses = ["eva"]; account.only_for = body.who === "everyone" ? null : body.who; return Response.json({ ok: true }); }
    if (part === "program") {
      programs[body.program] = body.on;
      if (body.program === "omp") {
        sharing.omp_tools = body.on ? 2 : 0;
        if (!body.on) sharing.omp_all_folders = false;
      }
      return Response.json(report());
    }
    if (part === "sharing") {
      if (body.scope === "omp_folders") sharing.omp_all_folders = body.on;
      else if (body.scope === "direct") sharing.direct[body.program] = body.on;
      return Response.json(report());
    }
    if (part === "switch") { account.paused = !body.on; return Response.json({ ok: true }); }
    if (part === "check") account.tested = { ok: true, at: "2026-12-20T10:00:00Z" };
    if (part === "check") return Response.json({ ok: true, app: report() });
    if (method === "DELETE") { plugins[0].accounts = []; plugins[0].added = false; return Response.json({ ok: true }); }
    issues.push("unexpected request " + method + " " + pathname);
    return Response.json({}, { status: 400 });
  };
  const last = () => JSON.stringify(calls.at(-1));
  const text = node => node?.innerText.replace(/\s+/g, " ").trim() || "";
  const button = (name, root = document) => [...root.querySelectorAll("button")].find(b => b.textContent === name);
  const rule = (row, word) => $('[data-rule-of="' + row + '"] [data-rule="' + word + '"]');
  const chosen = row => $('[data-rule-of="' + row + '"] [aria-pressed="true"]')?.dataset.rule;
  const open = row => $('[data-rule-of="' + row + '"] .app-rule-open');
  // A real press focuses the button too.
  const press = node => { node.focus(); node.click(); };
  const fits = () => document.documentElement.scrollWidth <= innerWidth + 1;
  try {
    location.hash = "#/plugins";
    const row = () => $('[data-your-plugin="' + id + '"]');
    await wait(row, "the row of the app");
    check(text(row()).includes("On for nobody"), "an app that nobody can use does not say so");
    check(!calls.length, "opening the page asked an app: " + JSON.stringify(calls));
    button("Turn on for all agents", row()).click();
    await wait(() => text(row()).includes("All agents"), "one press for all agents");
    check(last() === '["POST","who",{"who":"everyone"}]' && calls.length === 1 && !button("Turn on for all agents", row()), "wrong press for all agents");

    row().querySelector(".your-plugin-name").click();
    await wait(() => rule("reads", "allow"), "the page of the app");
    const page = () => $("[data-app-page]");
    check(calls.length === 2 && calls[1].slice(0, 2).join() === "GET,tools", "the page asked for more than the saved list");
    check($(".app-page h1").textContent === "Demo shop" && text($(".app-state")).startsWith("Works, checked "), "name or state: " + text($(".app-state")));
    check(text($(".app-who")) === "Who may use it All agents", "who may use it");
    check([...page().querySelectorAll(".app-rule-line strong")].map(text).join() === "Reads,Changes,Deletes, sends or pays", "the three rows");
    check(["reads", "changes", "danger"].map(chosen).join() === "allow,ask,ask", "the saved choices");
    check([...page().querySelectorAll("[data-rule-of=reads] > .app-rule-line [data-rule]")].map(b => b.textContent).join() === "Allow,Ask,Off", "the three words");
    check(!page().querySelector("input[type=checkbox]:not([role=switch]), .btn.danger, form"), "more than the page needs");
    check(text(open("reads")).includes("2 tools 1 new"), "the row hides a new tool: " + text(open("reads")));
    check(fits(), "the page is too wide");

    // A new tool asks until the person has seen it. Its mark stays while the row is open.
    press(open("reads"));
    await wait(() => calls.at(-1)[1] === "access", "the look at a new tool");
    check(last() === '["POST","access",{"seen":{"count_items":"p-count_items"}}]', "seen: " + last());
    await wait(() => chosen("tool:count_items") === "allow", "a seen tool follows its row");
    check(text($('[data-rule-of="tool:count_items"]')).includes("New") && document.activeElement === open("reads"), "the mark or the focus went away");
    open("reads").click();
    check(!text(open("reads")).includes("new") && !$('[data-rule-of="tool:count_items"]'), "the row did not close");

    // One tool on its own, and back.
    open("danger").click();
    const saves = calls.length;
    rule("tool:delete_item", "ask").click();
    check(calls.length === saves, "the chosen word saved again");
    press(rule("tool:delete_item", "off"));
    await wait(() => chosen("tool:delete_item") === "off", "one tool off");
    check(last() === '["POST","access",{"tools":{"delete_item":"off"}}]' && chosen("danger") === "off" && text(open("danger")).endsWith("1 tool"), "one tool: " + last() + text(open("danger")));
    check(document.activeElement === rule("tool:delete_item", "off"), "a press lost the focus");
    rule("tool:delete_item", "ask").click();
    await wait(() => calls.length === saves + 2, "back to its row");
    check(last() === '["POST","access",{"tools":{"delete_item":null}}]', "a tool that follows its row kept a choice: " + last());

    open("changes").click();
    rule("tool:create_item", "allow").click();
    await wait(() => text(open("changes")).includes("2 tools, 1 on Allow"), "one tool differs from its row: " + text(open("changes")));
    rule("tool:create_item", "ask").click();
    await wait(() => text(open("changes")).endsWith("2 tools"), "both follow their row again");
    open("changes").click();
    rule("changes", "allow").click();
    await wait(() => chosen("changes") === "allow", "a whole row");
    check(last() === '["POST","access",{"groups":{"changes":"allow"}}]', "one row: " + last());
    button("Undo").click();
    await wait(() => chosen("changes") === "ask", "undo");
    open("changes").click();
    check(text($('[data-rule-of="tool:add_comment"]')).includes("Others can see what it writes."), "a comment hides that others see it");
    check(fits(), "an open row is too wide");
    if (innerWidth < 621) check([...page().querySelectorAll(".app-rule button, .app-rule-open")].every(b => b.getBoundingClientRect().height >= 44), "a small target");

    // The rest is in one menu.
    const menu = () => $(".menu[role=menu]");
    const pick = async name => {
      page().querySelector('[aria-haspopup="menu"]').click();
      await wait(menu, "the menu");
      [...menu().querySelectorAll("[role=menuitem]")].find(item => item.textContent.trim() === name).click();
    };
    page().querySelector('[aria-haspopup="menu"]').click();
    await wait(menu, "the menu");
    const names = [...menu().querySelectorAll("[role=menuitem]")].map(item => item.textContent.trim());
    check(["Test", "Change key or settings", "Connect another account", "Other programs", "In the terminal", "Remove"].every(name => names.includes(name)), "menu: " + names);
    menu().dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await pick("Other programs");
    const sheet = () => $("dialog[open]");
    await wait(sheet, "other programs");
    [...sheet().querySelectorAll("label")].find(l => l.textContent === "codex Chat").querySelector("input").click();
    await wait(() => programs.codex, "one program on");
    check(last() === '["POST","program",{"program":"codex","on":true}]' && !programs.claude, "program: " + last());
    check(text(sheet()).includes("Eva cannot ask there"), "a program that starts the app itself needs a word");
    const share = key => sheet().querySelector('[data-share="' + key + '"]');
    await wait(() => !sheet().querySelector("[inert]"), "program saved");
    check(share("omp-folders").disabled, "empty account can be auto-discovered");
    share("chat-omp").click();
    await wait(() => !share("omp-folders").disabled, "OMP Chat enabled");
    check(!share("omp-folders").checked && !share("direct-omp").checked, "implicit project grant");
    share("omp-folders").click();
    await wait(() => sharing.omp_all_folders && !sheet().querySelector("[inert]"), "trusted folders enabled");
    check(last() === '["POST","sharing",{"scope":"omp_folders","on":true}]', "wrong folder grant");
    share("direct-claude").click();
    await wait(() => sharing.direct.claude && !sheet().querySelector("[inert]"), "one direct program");
    check(last() === '["POST","sharing",{"scope":"direct","program":"claude","on":true}]' && programs.codex, "stale engine update");
    share("chat-omp").click();
    await wait(() => !share("omp-folders").checked && share("omp-folders").disabled, "folder grant revoked");
    check(share("direct-claude").checked && fits(), "program choice lost or overflowed");
    button("Done", sheet()).click();
    await wait(() => !sheet(), "close other programs");
    await pick("In the terminal");
    await wait(sheet, "commands");
    check(text(sheet()).includes("eva plugins ask " + id + " changes"), "the command for the same choice: " + text(sheet()));
    button("Done", sheet()).click();
    await pick("Test");
    await wait(() => calls.at(-1)[1] === "tools" && calls.some(c => c[1] === "check"), "a test");

    $(".app-who").click();
    await wait(sheet, "who may use it");
    sheet().querySelector('input[value="agents"]').click();
    [...sheet().querySelectorAll(".connect-agents label")].find(l => l.textContent === "Scout").querySelector("input").click();
    button("Save", sheet()).click();
    await wait(() => text($(".app-who")).endsWith("Scout"), "only one agent");

    await pick("Change key or settings");
    await wait(() => $('[data-plugin-account-form="' + id + '"]'), "the form of the key");
    check(!$('[data-plugin-account-form] input[type="checkbox"]'), "the form asks for permissions too");
    await pick("Remove");
    check(!calls.some(c => c[0] === "DELETE"), "removed without a question");
    button("Remove", page()).click();
    await wait(() => location.hash === "#/plugins" && !row() && $("#plugin-catalog"), "back to the list");
    location.hash = "#/plugins?app=" + id;
    await wait(() => text($("#view-host")).includes("not connected any more"), "the page of a removed app");
  } finally {
    window.fetch = original;
  }
  return issues;
})()
