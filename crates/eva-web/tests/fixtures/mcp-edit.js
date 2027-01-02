// Both sources of MCP servers in one tab. Record the request, never run a program.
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
  const input = (id, value) => {
    const node = $("#mcp-server-" + id);
    node.value = value;
    node.dispatchEvent(new Event("input", { bubbles:true }));
  };
  const account = { id:"one", label:"Shared docs", enabled_harnesses:[], omp_all_folders:true, omp_chat_tools:["search"] };
  const plugin = { id:"docs", label:"Docs", transport:"stdio", fields:[], accounts:[account] };
  const args = ["--folder", "notes folder", ""];
  let server = { id:"demo", name:"Demo", revision:'"old"', enabled:true,
    transport:{kind:"stdio", command:"demo", args, env_keys:["DEMO_KEY"]} };
  const calls = [], original = window.fetch.bind(window);
  window.fetch = (url, opts = {}) => {
    const { pathname } = new URL(url, location.href);
    if (pathname === "/api/local/plugins") return Response.json({plugins:[plugin], agents:[]});
    if (!pathname.startsWith("/api/local/mcp-servers")) return original(url, opts);
    if (pathname === "/api/local/mcp-servers") return Response.json({servers:[server]});
    const body = JSON.parse(opts.body || "{}");
    calls.push({path:pathname, method:opts.method, body, revision:new Headers(opts.headers).get("If-Match")});
    if (calls.length === 1) return Response.json({error:"Review the updated server first."}, {status:412});
    server = pathname.endsWith("/command") ? {...server, approved_command:body.approved, revision:'"approved"'}
      : { ...server, enabled:false, ...body, revision:'"new"' };
    return Response.json(server);
  };
  const edit = () => $('[data-mcp-action="edit"]');
  const submit = () => $('#mcp-add-form button[type="submit"]').click();
  try {
    location.hash = "#/plugins";
    await wait(edit, "the MCP list");
    $('[data-plugin-page="servers"]').click();
    const row = $('[data-managed-mcp="one"]');
    check(row?.hash === "#/plugins?app=one" && row.textContent.includes("all trusted folders")
      && !row.textContent.includes("nobody"), "missing shared account or wrong access");
    input("id", "later");
    edit().click();
    check($("#mcp-server-id").readOnly, "the ID could change");
    check($("#mcp-server-args").value === JSON.stringify(args), "loading lost arguments");
    check(!$("#mcp-pass-env").checked, "presumed access to a secret");
    $("#mcp-pass-env").click();
    input("command", "other");
    check(!$("#mcp-pass-env").checked, "shared a secret with a different program");
    submit();
    await wait(() => $("#mcp-add-form").textContent.includes("Review the updated server first."), "another tab's change");
    check($("#mcp-server-command").value === "other", "lost the draft on rejection");
    check(calls[0].method === "PUT" && calls[0].revision === '"old"' && calls[0].body.transport.env_keys.length === 0,
      "did not bind an edit to the reviewed command");
    check(JSON.stringify(calls[0].body.transport.args) === JSON.stringify(args), "lost an argument when saving");
    submit();
    await wait(() => $("#mcp-server-id").value === "later", "saved edit and previous draft");
    check($('[data-mcp-server-id="demo"]').textContent.includes("Disabled"), "edit left it enabled");
    $('[data-mcp-action="toggle"]').click();
    await wait(() => calls.length === 3, "new review");
    check(calls[2].revision === '"new"' && calls[2].body.enabled, "did not review the new command");
    const command = () => $('[data-mcp-action="command"]');
    await wait(() => command() && !command().disabled, "the CLI review");
    command().click();
    check(calls.length === 3, "approved a command before review");
    $('[data-mcp-action="confirm-command"]').click();
    await wait(() => command().textContent.includes("Revoke"), "CLI grant");
    check(calls[3].revision === '"new"' && calls[3].body.approved && calls[3].path.endsWith("/command"), "wrong CLI approval");
    command().click();
    await wait(() => !command().disabled && command().textContent.includes("Review"), "CLI revocation");
    check(calls[4].revision === '"approved"' && calls[4].body.approved === false, "wrong revocation");
    $('[data-mcp-action="remove"]').click();
    check(calls.length === 5 && $('[data-mcp-action="confirm-remove"]'), "removed without asking");
  } finally {
    window.fetch = original;
  }
  return issues;
})()
