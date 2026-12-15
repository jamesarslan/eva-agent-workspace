// An isolated plugin account. No login, host tools, adapter or model requests.
(async () => {
  const { reviewSharing, reviewProjects } = await import("/ui/plugin-sharing.js");
  const { chooseChatPlugins } = await import("/ui/chat-plugins.js");
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 3000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const $ = sel => document.querySelector(sel);
  const fit = (...nodes) => {
    for (const n of nodes) check(n?.clientWidth && n.scrollWidth <= n.clientWidth + 1, "overflow in " + n?.className);
  };
  const { buildApprovalCard } = await import("/ui/view-chat.js");
  for (const detail of ["{}", '{"max":1}']) {
    const card = buildApprovalCard({
      id: "one", title: "Use tool once?", kind: "harness_tool", source_dot: "eva", status: "pending",
      action_payload_json: JSON.stringify({ tool: "recent_commits", plugin_engine: "claude",
        plugin_service: "github-cli", plugin_account: "Workshop", detail }),
    }, {});
    check(card.querySelector(".approval-card-body").textContent === "github-cli · Workshop",
      "missing account on one-use consent");
    check(card.querySelector(".approval-action-box").textContent === (detail === "{}" ? "No arguments" : detail),
      "wrong one-use arguments");
  }
  const original = window.fetch;
  const folder = "C:\\Users\\demo\\Studio";
  const first = { id: "p_one", name: "Studio", folder: "c:/users/demo/studio", folder_exists: true };
  const second = { id: "p_two", name: "Other", folder: "C:\\Projects\\Other", folder_exists: true };
  const account = {
    id: "a1b2c3d4e5f61234", label: "Research", ready: true, enabled_projects: [folder],
    allowed_tools: ["inspect_page"], omp_chat_tools: ["inspect_page"],
    pi_chat_tools: [], codex_chat_tools: [], claude_chat_tools: [],
  };
  const plugin = { label: "Browser", transport: "stdio", setup: { host_os: "windows" }, accounts: [account] };
  const agents = [{ id: "eva", policy_accounts: [account.id], enabled: true, omp_read_only: true, pi_read_only: true }];
  const tools = ["inspect_page", "new_page", "test__tool", "a".repeat(38)].map((name, i) =>
    ({ name, title: name, reads_only: i !== 1 }));
  const writes = [];
  let applied;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    if ((opts.method || "GET") !== "GET" || u.origin !== location.origin) {
      writes.push(u.pathname);
      throw new Error("unexpected request");
    }
    if (u.pathname === "/api/local/plugins") return Response.json({ agents, plugins: [plugin] });
    if (u.pathname === "/api/local/projects") return Response.json({ projects: [first, second] });
    return original.call(window, url, opts);
  };
  const pill = (col, name) => $('[data-sharing-col="' + col + '"][value="' + name + '"]');
  const box = () => $("[data-chat-plugin]");
  const close = async () => {
    $("#chat-plugins").close();
    await wait(() => !$("#chat-plugins"), "close");
  };
  const choose = (engine, project, options = {}) => chooseChatPlugins({
    agentId: "eva", engine, project, profile: true, vendorTools: true, mode: "chat", current: () => true,
    onChoose: ids => { applied = ids; }, ...options,
  });
  const matrix = () => reviewSharing(account, tools,
    (id, expected, next) => {
      check(id === account.id && expected.enabled_projects?.join() === folder, "missing folder snapshot");
      check(!("enabled_projects" in next), "tools changed folders");
      writes.push("save");
      Object.assign(account, next);
    }, () => "Description", "browser");
  try {
    matrix();
    const narrow = innerWidth < 880;
    check(!!$('[data-agents="vendor"]').getClientRects().length === narrow, "unexpected tab visibility");
    if (narrow) $('[data-agents="vendor"]').click();
    check(pill(3, "inspect_page").getClientRects().length && !pill(3, "inspect_page").checked, "initial Codex grant");
    fit($("#plugin-sharing"), $(".sharing-head"), $(".sharing-row"), $(".sharing-actions"));
    check(pill(3, "test__tool").disabled && pill(4, "a".repeat(38)).disabled, "unusable tool names");
    const add = $('[data-sharing-bulk="3"]');
    add.value = "read";
    add.dispatchEvent(new Event("change", { bubbles: true }));
    check(pill(3, "inspect_page").checked && !pill(3, "new_page").checked, "read-only set");
    pill(4, "new_page").click();
    check(pill(0, "new_page").checked, "missing Allow");
    pill(0, "new_page").click();
    check(!pill(4, "new_page").checked, "Allow did not clear Claude");
    pill(4, "inspect_page").click();
    if (narrow) $('[data-agents="main"]').click();
    check(pill(1, "inspect_page").checked && !pill(2, "inspect_page").checked, "other agent changed");
    $("[data-sharing-apply]").click();
    await wait(() => !$("#plugin-sharing"), "matrix close");
    check(account.claude_chat_tools.join() === "inspect_page" && account.codex_chat_tools.join() === "inspect_page",
      "missing vendor grants");
    account.pi_chat_tools = ["inspect_page"];
    account.enabled_harnesses = ["eva"];
    for (const engine of ["omp", "pi", "harness"]) {
      await choose(engine, second, { profile: false });
      check(box().checked && !box().disabled && $("#chat-plugins-default").checked, "project links limited global Chat sharing");
      const text = $("#chat-plugins").textContent;
      check(text.includes("across projects") && text.includes(engine === "harness" ?
        "enabled custom MCP servers" : "Custom MCP servers stay off"), "missing scope for " + engine);
      fit($("#chat-plugins"), $("#chat-plugins .dialog-body"), $("#chat-plugins .chat-plugins-actions"));
      await close();
      if (engine === "harness") continue;
      for (const options of [{ mode: "plan", profile: false }, { sandboxed: true, profile: false }, { profile: true }]) {
        await choose(engine, first, { limit: [account.id], ...options });
        const note = $("#chat-plugins").textContent;
        check(box().checked && note.includes("when plugins are available again") && !note.includes("can run at this level"),
          "unavailable tools appeared active for " + engine);
        await close();
      }
    }
    for (const engine of ["codex", "claude"]) {
      await choose(engine, first);
      check(!box().disabled && !box().checked && !$("#chat-plugins-default"), "implicit or unavailable tools");
      check(box().closest("label").textContent.includes("Connected projects only"), "missing project limit");
      fit($("#chat-plugins"), $("#chat-plugins .dialog-body"), $("#chat-plugins .chat-plugins-actions"));
      box().click();
      $("#chat-plugins .primary").click();
      await wait(() => !$("#chat-plugins"), "account selection");
      check(applied?.join() === account.id, "wrong account");
      for (const [project, opts] of [[undefined, {}], [second, {}], [first, { mode: "plan" }], [first, { sandboxed: true }],
          [{ ...first, machine_id: "another" }, {}]]) {
        await choose(engine, project, opts);
        check(box().disabled, "off-project account selectable");
        await close();
      }
      await choose(engine, second, { limit: applied });
      check(box().checked && !box().disabled && $("#chat-plugins .primary").disabled, "stale scope selectable");
      box().click();
      check(!$("#chat-plugins .primary").disabled, "cannot clear stale grant");
      await close();
    }
    await reviewProjects(account, "windows");
    check($("#plugin-projects").textContent.includes("across projects"), "unclear scope of project links");
    for (const project of [first, second]) {
      const row = $('[data-project-toggle="' + project.id + '"]');
      check(row, "missing project");
      row.click();
      check($(".plugin-project-confirm")?.textContent.includes("turn off"), "missing reset warning");
      $(".plugin-project-confirm button").click();
    }
    $("#plugin-projects").close();
    check(writes.join() === "save", "unexpected change");
    return "ok";
  } finally { window.fetch = original; }
})()
