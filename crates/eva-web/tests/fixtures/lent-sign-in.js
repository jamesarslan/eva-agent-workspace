// A ChatGPT plan that Eva Native uses itself is an account like every other: Chat, Work, an agent,
// a routine and the defaults take its models, and a person can still fix Codex for one of them.
const usual = window.fetch;
const second = "vp_" + "6".repeat(32);
const levels = { efforts: ["low", "high"], default_effort: "low", engines: ["harness", "codex"] };
const lent = (profile) => ["", "demo-large", "demo-small"].map((model) => {
  const sign = profile || "codex";
  return menuKit.row(model, { "": "Codex CLI default", "demo-large": "Demo Large", "demo-small": "Demo Small" }[model],
    { engine: "harness", profile: sign, model, work: { harness: "eva", preset: "lane:" + sign + (model && "/" + model), model_connection: "", model: "" } },
    { ...levels, own: { engine: "codex", profile, model, work: { harness: "codex", preset: "default", model_connection: profile, model } } });
});
const eva = ["harness", "Eva Native"], plan = { kind: "chatgpt", kind_label: "ChatGPT plan" };
const menu = { accounts: [menuKit.account("host:codex", "ChatGPT plan", eva, lent(""), plan), menuKit.account(second, "Studio plan", eva, lent(second), plan)] };
const sent = [], agents = [], routines = [], running = {};
const engines = [["harness", "Eva Native", "native"], ["codex", "Codex CLI", "cli"]].map(([id, label, kind]) => ({
  id, label, kind, available: true, ready: true, supports_chat: true, sign_in: kind === "cli" ? "signed_in" : "" }));
Object.assign(report, {
  model_connections: [], catalog: [], native_default_configured: true, native_work_configured: true,
  vendor_profiles: [{ id: second, agent: "codex", label: "Studio plan", state: "ready", ready: true, installed: true, enabled: true, native: true }],
  agent_sign_in: { codex: { installed: true, sign_in: "signed_in", checked_at: 1700000000, native: true, models: [] } },
});
window.fetch = async (target, options = {}) => {
  const url = new URL(target, location.href), path = url.pathname, method = options.method || "GET";
  const listed = menuKit.answer(menu, url, options);
  if (listed) return listed;
  if (path === "/api/settings/harness" && method === "GET") return json({ chat_engine: "harness", available_agents: engines });
  if (path === workPath && method === "POST") {
    creates.push(JSON.parse(options.body));
    return json({ error: "review only" }, 409);
  }
  if (running.id && path === workPath + "/" + running.id + "/choice") {
    running.asked = JSON.parse(options.body);
    return json({ error: "review only" }, 409);
  }
  if (path === "/api/agents" && method === "POST") {
    agents.push(JSON.parse(options.body));
    return json({ ok: true, id: "agent-workshop" });
  }
  if (path === "/api/routines/custom" && method === "POST") {
    routines.push(JSON.parse(options.body));
    return json({ error: "review only" }, 409);
  }
  if (path.endsWith("/chat/routed/stream")) {
    sent.push(JSON.parse(options.body));
    return json({ error: "review only", code: "chat_route" }, 409);
  }
  if (path.endsWith("/threads") && method === "GET") return json({ threads: [] });
  if (path.endsWith("/messages") && method === "GET") return json({ messages: [] });
  const response = await usual(target, options);
  if (path !== "/api/local/presets") return response;
  const data = await response.json();
  data.agent_model = true;
  for (const sign of ["codex", second]) for (const model of ["", "/demo-large"]) {
    data.presets.push({ source: "eva_lane", name: "lane:" + sign + model, harness: "eva", label: "Demo", ready: true,
      thinking_level: "low", thinking_levels: ["low", "high"] });
  }
  return json(data);
};
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

// Chat: the sign-in goes with the message, and the model and level with it.
location.hash = "#/";
await ready("#chat-model-picker");
query("#refresh-btn").click();
const chat = "chat-model-picker";
const send = async (text) => {
  const before = sent.length, input = await ready("#chat-input");
  input.value = text;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  await menuKit.until(() => !query("#chat-send-btn").disabled, () => "cannot send: " + query("#chat-composer-form").innerText);
  query("#chat-send-btn").click();
  await menuKit.until(() => sent.length > before, "nothing was sent");
  const { route, chat_engine, chat_model } = sent.at(-1);
  return [chat_engine, route.agent, route.profile_id, chat_model || ""];
};
await menuKit.level(chat, "Demo Large", "High", "host:codex");
await menuKit.until(() => menuKit.shown(chat) === "Demo Large · High", () => "wrong button: " + menuKit.shown(chat));
let got = await send("First");
expect(same(got, ["harness", "harness", "codex", "demo-large:high"]), "wrong request: " + got);
await menuKit.open(chat);
let ticked = menuKit.rows(chat).filter(row => row.getAttribute("aria-selected") === "true");
expect(ticked.length === 1 && ticked[0].dataset.account === "host:codex" && menuKit.name(ticked[0]) === "Demo Large", "the model in use has no tick of its own");
await menuKit.level(chat, "Demo Small", "Low", second);
got = await send("Second");
expect(same(got, ["harness", "harness", second, "demo-small:low"]), "wrong request of the second plan: " + got);
await menuKit.levels(chat, "Demo Large", "host:codex");
query("#" + chat + '-menu [data-side="runs-codex"]').click();
await menuKit.until(() => boxKit.agent() === "codex", "Codex was not fixed for this chat");
got = await send("Third");
expect(got[0] === "codex" && got[2] !== "codex" && got[3] === "demo-large:high", "wrong request in Codex: " + got);
await menuKit.open(chat);
ticked = menuKit.rows(chat).filter(row => row.getAttribute("aria-selected") === "true");
expect(ticked.length === 1 && ticked[0].dataset.account === "host:codex", "the model in Codex has no tick");
query("#" + chat).click();

// Work: one of Eva's models, or the agent program that a person fixed.
location.hash = "#/work";
(await ready('[data-work-launcher="p_notes"]')).click();
const pick = "work-launch-pick", submit = "[data-launcher-submit]";
await ready("#" + pick);
const start = async (count) => {
  await menuKit.until(() => !query(submit).disabled, () => "cannot start: " + query('dialog[data-work-dialog="launcher"]').innerText);
  query(submit).click();
  await menuKit.until(() => creates.length === count, "no session was asked for");
  const { harness, preset, model_connection = "", agent_model = "" } = creates.at(-1);
  return [harness, preset, model_connection, agent_model];
};
await menuKit.level(pick, "Demo Large", "High", "host:codex");
got = await start(1);
expect(same(got, ["eva", "lane:codex/demo-large", "", "thinking:high"]), "wrong session: " + got);
// A model that no list but the menu has.
await menuKit.pick(pick, "Demo Small", second);
got = await start(2);
expect(same(got, ["eva", "lane:" + second + "/demo-small", "", "thinking:low"]), "wrong session of the second plan: " + got);
// Explicitly choosing Codex before the same model keeps its own route.
query('[data-harness="codex"]').click();
await menuKit.level(pick, "Demo Large", "High", "host:codex");
got = await start(3);
expect(same(got, ["codex", "default", "", "demo-large:high"]), "the agent changed under the selection: " + got);
query('dialog[data-work-dialog="launcher"]').close();

// A session that runs in Codex stays there, and one of Eva stays with Eva.
for (const [harness, preset, wanted] of [["codex", "default", ["codex", "default", "", "demo-large:high"]],
  ["eva", "lane:codex", ["eva", "lane:codex/demo-large", "", "thinking:high"]]]) {
  const made = await browserFetch(workPath, { method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ project_id: "p_notes", harness, preset, trust_mode: "strict", model_connection: "" }) });
  const session = (await made.json()).session;
  running.id = session.id;
  location.hash = "#/work/s/" + session.id;
  await menuKit.level("work-session-model", "Demo Large", "High", "host:codex");
  await menuKit.until(() => running.asked, () => "the session in " + harness + " was not changed: " + query("#main-content").innerText);
  const { model_connection = "", agent_model } = running.asked;
  got = [running.asked.harness, running.asked.preset, model_connection, agent_model];
  expect(same(got, wanted), "wrong change of a session in " + harness + ": " + got);
  running.asked = null;
  location.hash = "#/today";
  await menuKit.until(() => !query("#work-session-model"), "the session stayed open");
}

// The default of new chats, and a routine.
location.hash = "#/models";
await menuKit.level("models-default-chat", "Demo Large", "High", "host:codex");
await menuKit.until(() => menu.asked?.some(body => body.action === "default"), "the default was not saved");
expect(same(menu.asked.find(body => body.action === "default"), { action: "default", place: "chat", account: "host:codex", model: "demo-large", effort: "high" }),
  "wrong default: " + JSON.stringify(menu.asked));
location.hash = "#/routines";
(await ready("#routines-new-btn")).click();
const wish = await ready("#routine-draft-input");
wish.value = "Every 6 hours, say hello";
wish.dispatchEvent(new Event("input", { bubbles: true }));
query("#routine-draft-continue").click();
await ready("#routine-field-model");
await menuKit.level("routine-field-model", "Demo Large", "High", "host:codex");
query("#routine-save-btn").click();
await menuKit.until(() => routines.length, () => "the routine was not saved: " + query("#routine-editor-form").innerText);
expect(routines[0].model === "lane:codex/demo-large:high", "wrong model of the routine: " + JSON.stringify(routines[0]));

// An agent keeps the sign-in, the model and the level apart.
location.hash = "#/agents";
await ready(".agent-card");
const button = (text, root) => [...root.querySelectorAll("button")].find(b => b.textContent.trim() === text);
button("New agent", document).click();
const editor = await ready("dialog[open].agent-editor, dialog[open] .agent-editor");
const name = editor.querySelector('[aria-label="Name"], input[type="text"]');
name.value = "Workshop";
name.dispatchEvent(new Event("input", { bubbles: true }));
button("Models", editor).click();
await menuKit.level("agent-model-pick", "Demo Large", "High", "host:codex");
expect(menuKit.shown("agent-model-pick") === "Demo Large · High", "the agent shows " + menuKit.shown("agent-model-pick"));
button("Create agent", editor).click();
await menuKit.until(() => agents.length, () => "the agent was not saved: " + editor.innerText);
expect(same(agents[0].options.model, { engine: "harness", profile: "codex", model: "demo-large", effort: "high" }), "wrong model of the agent: " + JSON.stringify(agents[0].options.model));
