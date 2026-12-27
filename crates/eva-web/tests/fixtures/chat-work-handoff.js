// Exercise the real composer and folder picker with synthetic loopback data.
const q = selector => document.querySelector(selector);
const expect = (ok, why) => { if (!ok) throw new Error(why); };
const ready = async selector => {
  const found = await waitForState(() => q(selector), selector);
  expect(found, "missing " + selector);
  return found;
};
const edit = (selector, value) => {
  const el = q(selector);
  el.value = value;
  el.dispatchEvent(new Event("input", { bubbles: true }));
};
const choose = (selector, value) => {
  const el = q(selector);
  el.value = value;
  el.dispatchEvent(new Event("change", { bubbles: true }));
};
const real = window.fetch;
const seed = await real("/api/preview/shared-model", { method:"POST", body:"{}" }).then(r => r.json());
const account = seed.model_connections[0].id;
const ids = ["a".repeat(16), "b".repeat(16)];
const work = "/api/local/work-sessions";
const creates = [], writes = [];
let toolReads = 0;
window.fetch = async (target, options = {}) => {
  const u = new URL(target.url || target, location.href);
  expect(u.origin === location.origin, "external request");
  if ((options.method || "GET") !== "GET") {
    if (u.pathname === work && options.method === "POST") {
      creates.push(JSON.parse(options.body));
      // Reuse a synthetic session for the success navigation. Never start a real agent.
      return Response.json({ session: { id: "ws_work1" } });
    }
    // Picking an agent asks whether it is signed in. That changes nothing.
    if (u.pathname === "/api/local/agent-profiles" && JSON.parse(options.body).action === "host") return real(target, options);
    writes.push(u.pathname);
    return Response.json({ error: "Unexpected write" }, { status: 409 });
  }
  if (u.pathname === "/api/local/plugins") return Response.json({
    agents: [{ id: "eva", enabled: true, policy_accounts: ids }],
    plugins: [{ label: "Browser", transport: "stdio", accounts: ids.map(id => ({
      id, label: id[0], enabled_harnesses: ["omp", "pi"], ready: true, omp_chat_tools: ["inspect_page"],
    })) }],
  });
  if (u.pathname === work + "/omp-plugins") {
    toolReads++;
    return Response.json({ accounts: [{ id: ids[0], label: "Preview", service: "demo", tools: ["inspect_page"] }] });
  }
  return real(target, options);
};
const composer = "#chat-input";
const text = "Check the notes editor.";
const task = "#work-launch-prompt";
const start = "[data-launcher-submit]:not(:disabled)";
const pickAgent = async name => {
  await boxKit.use(name, account);
  expect(boxKit.agent() === name && boxKit.account() === account, "wrong Chat account");
};
const back = async expected => {
  await waitForState(() => q(composer)?.value === expected && boxKit.account() === account,
    "return to original Chat account and expected draft");
  expect(q(composer)?.value === expected && boxKit.account() === account, "wrong draft after review");
  expect(!boxKit.value("chat-composer-project") && !writes.length, "thread moved or permissions changed " + writes);
};
const picker = async () => {
  await ready("#chat-send-btn:not(:disabled)");
  await boxKit.pick("chat-plus", "work");
  const folder = await ready('dialog[open] .task-folder[data-project="p_notes"]');
  expect(folder.innerText.includes("notes-app") && folder.innerText.includes("/home/user/notes-app"),
    "missing folder identity");
  return folder;
};
const review = async () => {
  (await picker()).click();
  await ready(start);
  expect(location.hash === "#/work?launch=review" && q(task).value === text &&
    q("#work-launch-project").disabled && q("#work-launch-project").value === "p_notes" &&
    q("#work-launch-connection").value === account && q('[data-trust="strict"]').checked,
    "review did not preserve the account, project or draft");
  expect(q("#work-chat-review").innerText.includes("Chat tools stay in Chat"), "missing plugin reminder");
};

location.hash = "#/";
await ready(composer);
await pickAgent("omp");
edit(composer, text);
await boxKit.pick("chat-plus", "apps", "all-tools");
(await ready('[data-chat-plugin="' + ids[1] + '"]')).click();
q("#chat-plugins .chat-plugins-actions .primary").click();
const tools = await boxKit.note("chat-plus", "apps");
expect(tools === "1 of 2", "Chat tool selection missing");
const folder = await picker();
const dialog = folder.closest("dialog");
const closed = new Promise(resolve => dialog.addEventListener("close", resolve, { once: true }));
dialog.querySelector('[aria-label="Close"]').click();
await closed;
expect(!dialog.open && !creates.length && !writes.length && q(composer).value === text &&
  !boxKit.value("chat-composer-project") && document.activeElement === q("#chat-plus"),
  "canceling folder choice should return to the unchanged composer");
await review();
expect(!toolReads, "Work loaded tools without a user choice");
q("#work-launch-plugins summary").click();
const tool = await ready('#work-launch-plugins input[type="checkbox"]');
expect(!tool.checked, "Chat permission carried into Work");
tool.click();
edit(task, "Abandoned changes");
q('dialog[open] a[href="#/"]').click();
await back(text);
expect(!creates.length && await boxKit.note("chat-plus", "apps") === tools, "cancel started a session or changed Chat");

await review();
q('[data-harness="eva"]').click();
expect(q("#work-launch-preset")?.value === "lane:" + account.replace(/^shared:/, "") &&
  !q("#work-launch-connection")?.value && q(start), "Native lost the API account from OMP Chat");
q('[data-harness="omp"]').click();
expect(q("#work-launch-connection")?.value === account && q(start), "returning to OMP changed the account");
edit(task, "Discard this change");
q('dialog[open] [aria-label="Close"]').click();
await back(text);
expect(!creates.length && !writes.length, "closing the review submitted work or changed permissions");

for (const prompt of ["A different Work task", text]) {
  await review();
  edit(task, prompt);
  q(start).click();
  await ready(".work-session-title");
  const sent = creates.at(-1);
  expect(sent.prompt === prompt && sent.harness === "omp" && sent.model_connection === account &&
    sent.trust_mode === "strict" && sent.project_id === "p_notes" && !sent.omp_plugins,
    "wrong session destination or inherited tools");
  location.hash = "#/";
  await back(prompt === text ? "" : text);
}
await pickAgent("pi");
edit(composer, text);
await boxKit.pick("chat-plus", "work");
const issue = await ready(".chat-send-issue");
expect(issue.innerText.includes("Chat only") && q(composer).value === text && boxKit.agent() === "pi" &&
  boxKit.account() === account && !q("dialog[open]") && !writes.length && creates.length === 2,
  "unsupported Pi handoff changed or submitted the draft");
