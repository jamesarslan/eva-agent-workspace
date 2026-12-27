// Library looks through every agent at once, and the page of a connected app says which agents may use it.
(async () => {
  const check = (ok, issue) => { if (!ok) throw new Error(innerWidth + "px: " + issue); };
  const wait = async (probe, label) => {
    for (let i = 0; i < 300; i++) { const hit = probe(); if (hit) return hit; await new Promise(r => setTimeout(r, 20)); }
    throw new Error("Timed out waiting for " + label);
  };
  const q = s => document.querySelector(s), all = s => [...document.querySelectorAll(s)];
  const id = "d73447d841fbf90a", searches = [], choices = [];
  let apps = [];
  const json = (value, status = 200) => new Response(JSON.stringify(value), { status, headers: { "Content-Type": "application/json" } });
  const agents = () => [{ id: "eva", name: "Eva", enabled: true, policy_accounts: [id] },
    { id: "agent-coast", name: "Coast Researcher", enabled: true, policy_accounts: apps }];
  const original = window.fetch.bind(window);
  const hit = (n, agent, thread, text, sender = "assistant") => ({ id: n, agent, project: "", thread, title: "Tide report", when: "2026-12-20T09:00:00Z", sender, text });
  window.fetch = async (input, init = {}) => {
    const path = new URL(input.url || input, location.href).pathname, body = init.body ? JSON.parse(init.body) : null;
    if (path === "/api/agents" && !body) return json({ level: "balanced", machines: [], life: {},
      dots: [{ id: "eva", name: "Eva", role: "Assistant", capability: "orchestrator", enabled: true },
        { id: "agent-coast", name: "Coast Researcher", role: "Research", capability: "read_only", enabled: true }],
      agent_settings: { "agent-coast": { revision: 1, custom: true, archived: false, options: { tools: { accounts: apps, servers: [], skills: [] } } } } });
    if (path.endsWith("/who") && !body) return json({ agents: agents().map(a => ({ ...a, can_use: true })), only_for: null });
    if (path.endsWith("/who")) { choices.push(body.who); apps = [id]; return json({ ok: true }); }
    if (path.endsWith("/tools")) return json({ account_id: id, label: "Docs", listed: "", groups: [], programs: [] });
    if (path.endsWith("/history")) {
      searches.push(body);
      if (body.message) return json({ hits: [hit(body.message, "agent-coast", "t1", "The harbour tide is <b>high</b> at nine.")] });
      return json({ hits: body.all_agents ? [hit(2, "agent-coast", "t1", "The harbour tide is <b>high</b> at nine."), hit(1, "agent-coast", "t1", "When is high tide?", "user")] : [] });
    }
    if (path === "/api/local/plugins") return json({ agents: agents(), plugins: [{ id: "context7", label: "Context7", added: true, category: "Code", transport: "http",
      accounts: [{ id, label: "Docs", name: "docs", ready: true, enabled_harnesses: ["eva"], allowed_tools: [], omp_chat_tools: [], pi_chat_tools: [], fields: {}, enabled_projects: [] }], setup: { host_os: "macos" } }] });
    return original(input, init);
  };
  location.hash = "#/library";
  const box = await wait(() => q('.library-filter input[type="search"]'), "Library");
  await wait(() => searches.length && q(".library-hit"), "recent chats");
  check(searches[0].all_agents && searches[0].all_projects, "Library starts with every agent and folder");
  box.value = "tide";
  q(".library-filter").requestSubmit();
  await wait(() => q(".library-hit mark"), "marked words");
  check(all(".library-hit").length === 1 && q(".library-hit").textContent.includes("+ 1 more in this chat"), "one row per chat");
  check(q(".library-hit").textContent.includes("Coast Researcher") && !q(".library-hit b"), "the row names the agent and shows text only");
  const agent = all(".library-filter select")[0];
  agent.value = "eva"; agent.dispatchEvent(new Event("change"));
  const wider = await wait(() => all(".library-page button").find(b => b.textContent === "Search all chats"), "a way back to all chats");
  wider.click();
  await wait(() => q(".library-hit"), "all chats again");
  check(agent.value === "" && searches.at(-2).all_agents, "the filter shows all agents again");
  check(document.documentElement.scrollWidth <= innerWidth + 1, "Library overflows");

  location.hash = "#/plugins";
  (await wait(() => q('[data-your-plugin="' + id + '"] a'), "the connected app")).click();
  const line = await wait(() => q(".app-who"), "the agents line");
  check(line.querySelector(".app-who-now").textContent === "Eva", "the page says who may use the app: " + line.textContent);
  line.click();
  (await wait(() => q('dialog[open] input[value="everyone"]'), "agent choices")).click();
  all("dialog[open] button").find(b => b.textContent === "Save").click();
  await wait(() => q(".app-who-now")?.textContent === "All agents", "the saved choice");
  check(choices.length === 1 && choices[0] === "everyone", "saved once: " + JSON.stringify(choices));
  return "ok";
})()
