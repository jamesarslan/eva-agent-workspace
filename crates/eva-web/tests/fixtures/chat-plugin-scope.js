// Seed model choices via the loopback preview. Only the plugin inventory is
// synthetic, so a filter has to survive actual stream and history refreshes.
(async () => {
  const $ = (s) => document.querySelector(s);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5500;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const fit = (...nodes) => {
    for (const n of [document.documentElement, ...nodes])
      check(n.scrollWidth <= n.clientWidth + 1, "overflow in " + (n.id || n.className));
  };
  const ids = ["a","b","c"].map(letter => letter.repeat(16));
  const connections = {
    agents: [{ id: "eva", policy_accounts: ids.slice(0, 2), enabled: true }],
    plugins: [{ label: "Browser", transport: "stdio", accounts: ids.map((id, i) => ({
      id, label: ["Docs", "Research", "Private"][i], ready: true, enabled_harnesses: ["eva", "omp", "pi"],
      omp_chat_tools: ["inspect_page"], pi_chat_tools: ["inspect_page"],
    })) }],
  };
  const turns = [];
  const pluginWrites = [];
  let accountRefresh;
  let holdProject;
  const projectReady = new Promise(resolve => { holdProject = resolve; });
  const original = window.fetch;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    check(u.origin === location.origin, "unexpected external request");
    if (location.hash === "#/" && u.pathname === "/api/local/projects") await projectReady;
    if (accountRefresh && u.pathname === "/api/local/model-connections") await accountRefresh;
    if (u.pathname === "/api/local/plugins/native-sources" && (opts.method || "GET") === "GET") {
      return Response.json({servers:[{id:"docs",name:"Docs"}],skills:[{name:"review",description:"Review changes"}]});
    }
    if (u.pathname.startsWith("/api/local/plugins")) {
      if (u.pathname !== "/api/local/plugins" || (opts.method || "GET") !== "GET") pluginWrites.push(u.pathname);
      return Response.json(connections);
    }
    if (u.pathname.includes("/chat/") && opts.method === "POST") turns.push(JSON.parse(opts.body));
    return original.call(window, url, opts);
  };
  // The apps of this chat stand behind "+", and "All tools" there opens the whole choice.
  const note = (entry = "apps") => boxKit.note("chat-plus", entry);
  const box = (n) => $('[data-chat-plugin="' + ids[n] + '"]');
  const dialog = () => $("#chat-plugins[open]");
  const open = async () => {
    await boxKit.pick("chat-plus", "apps", "all-tools");
    await wait(() => dialog() && box(2), "missing plugin choices");
    fit(dialog(), dialog().querySelector(".dialog-body"), dialog().querySelector(".chat-plugins-actions"));
    check(box(2).disabled && !box(2).checked, "policy excluded account selectable");
  };
  const click = async (text) => {
    const btn = [...dialog().querySelectorAll("button")].find(b => b.textContent === text);
    check(btn && !btn.disabled, "missing " + text);
    btn.click();
    if (text !== "Turn all off") await wait(() => !$("#chat-plugins"), "dialog stayed open");
  };
  const send = async (text, expected) => {
    const before = turns.length;
    const input = $("#chat-input");
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    $("#chat-send-btn").click();
    if ($("#chat-handoff-send")) $("#chat-handoff-send").click();
    await wait(() => turns.length > before && !$("#chat-stop-btn") && !$("#chat-input").value, "missing answer to " + text);
    check(turns.length === before + 1 && JSON.stringify(turns.at(-1).route?.plugins) === JSON.stringify(expected),
      "wrong account filter on " + text);
    check(!pluginWrites.length, "chat changed saved permissions");
    fit($("#chat-composer-form"), $("#chat-composer-footer"));
  };
  try {
    check((await fetch("/api/preview/shared-model", { method:"POST", body:"{}" })).ok, "seed failed");
    location.hash = "#/first-steps";
    const agent = '[data-first-steps-engine="omp"]';
    await wait(() => $(agent) && $("#setup-project"), "agent picker did not load");
    $(agent).click();
    await wait(() => $(agent)?.getAttribute("aria-pressed") === "true" && !$("#setup-project").disabled, "agent preference");
    $('[data-setup-destination="chat"]').click();
    $("#setup-project").click();
    await wait(() => $("#proj-create"), "folder picker");
    $("#proj-create").click();
    $("#proj-child-name").value = "browser-lab";
    $("#proj-child-name").dispatchEvent(new Event("input", { bubbles: true }));
    $("#proj-child-name").closest("form").requestSubmit();
    await wait(() => boxKit.account() === "shared:studio-router", "chat setup");
    check(boxKit.text("chat-composer-project").includes("browser-lab"),
      "project not shown while Chat checks it");
    check(!(await boxKit.list("chat-plus")).includes("apps") && $("#chat-send-btn").disabled && !turns.length && !pluginWrites.length,
      "tools or send allowed before checking the folder");
    holdProject();
    await open();
    check(box(0).checked && box(1).checked, "not inheriting grants");
    box(1).click();
    await click("Cancel");
    await open();
    check(box(1).checked && $("#chat-plugins-default").checked, "cancel changed selection");
    box(1).click();
    await click("Use in chat");
    check(await note() === "1 of 2" && !turns.length, "draft was sent or lost: " + await note());
    await send("Describe the guide", { accounts: [ids[0]] });
    location.hash = "#/settings";
    await wait(() => $("#settings-guide-open"), "open settings");
    // The choice of this chat is restored before the account check finishes.
    // Exercise that state deliberately instead of racing the loopback response.
    let resume;
    accountRefresh = new Promise(resolve => { resume = resolve; });
    location.hash = "#/";
    await wait(() => $("#chat-send-btn"), "Chat");
    check($("#chat-send-btn")?.disabled, "send enabled before rechecking the saved account");
    resume();
    accountRefresh = null;
    await wait(() => $("#chat-send-btn")?.disabled === false &&
      boxKit.account() === "shared:studio-router", "saved account did not return");
    check(await note() === "1 of 2", "saved account limit disappeared");
    await send("Find the next page", { accounts: [ids[0]] });
    await open();
    await click("Turn all off");
    await click("Use in chat");
    check(await note() === "Off", "off state not visible");
    await send("Answer without plugin accounts", { accounts: [] });
    await open();
    check(!box(0).checked && !box(1).checked, "selected off but still checked");
    $("#chat-plugins-default").click();
    await click("Use in chat");
    await send("Use the saved permissions", "restore_defaults");
    await send("Still using the saved permissions", undefined);
    check(await note() === "Browser", "default state not restored: " + await note());
    check(!(await boxKit.list("chat-plus")).includes("skills"), "OMP brings its own skills");
    await boxKit.use("harness");
    check((await boxKit.list("chat-plus")).includes("skills"), "skills of Eva Native are missing");
    await open();
    await click("Turn all off");
    $('[data-chat-plugin="server:docs"]').click();
    $('[data-chat-plugin="skill:review"]').click();
    await click("Use in chat");
    check(await note() === "1 of 3" && await note("skills") === "1 of 1", "native tool count: " + await note() + ", " + await note("skills"));
    const native = { native: { accounts: [], servers: ["docs"], skills: ["review"] } };
    await send("Review with docs", native);
    check(turns.at(-1).route.expected_project_id, "missing project check");
    location.hash = "#/settings";
    await wait(() => $("#settings-guide-open"), "open settings");
    location.hash = "#/";
    await wait(() => $("#chat-send-btn")?.disabled === false, "Chat again");
    check(await note() === "1 of 3", "lost native choices");
    await send("Keep using those choices", native);
    return "ok";
  } finally { window.fetch = original; }
})()
