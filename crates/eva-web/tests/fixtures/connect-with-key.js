// A made-up app: nothing is contacted, and the page never sees the key.
const lock = "$$API_KEY_0A1B2C3D:L$$";
let account = null, held = ["api_key"], lost = false, agents = [], paused = false, refused = false;
const names = { eva: "Eva", demo: "Demo" };
const server = () => ({ service: "brave", known: true, label: "Brave Search", summary: "Web search for agents.", transport: "stdio", runs: "npx demo-search",
  settings: [], fields: [{ slot: "api_key", label: "API key", secret: true, required: true, kind: "text", help: "", placeholder: "", given: false }],
  help: [], docs_url: "", notes: [], warning: "", missing_program: null, own_form: false, sign_in: null,
  connected: account ? ["Brave Search"] : [], accounts: account ? [{ id: account, label: "Brave Search", agents, names: agents.map(id => names[id]), chat: null, paused }] : [] });
answers["POST /api/local/plugins/understand"] = () => ({ servers: [server()], held, lost });
answers["POST /api/local/plugins/connect"] = () => {
  if (refused) return { ok: false, problem: "Brave Search refused this key. Copy it again, or paste another one.", refused_key: true };
  account = "acc-1";
  held = [];
  agents = ["eva", "demo"];
  return { ok: true, account, label: "Brave Search", app: { account_id: "acc-1", label: "Brave Search", listed: "2026-12-20T09:00:00Z", looks_only: false, fixed: "", programs: [],
    groups: [["reads", "Reads", "allow"], ["changes", "Changes", "ask"], ["danger", "Deletes, sends or pays", "ask"]].map(([id, label, rule]) => ({ id, label, rule, different: 0, fresh: 0,
      tools: id === "reads" ? [{ name: "web_search", title: "Web search", summary: "", rule, own: null, follows: rule, note: "", fresh: "", print: "p1" }] : [] })) },
    agents: [{ id: "eva", name: "Eva", can_use: true }, { id: "demo", name: "Demo", can_use: true }] };
};
answers["POST /api/local/plugins/acc-1/who"] = body => { agents = body.who.agents || Object.keys(names); return { ok: true }; };
answers["GET /api/local/plugins/acc-1/who"] = () => ({ agents: Object.entries(names).map(([id, name]) => ({ id, name, can_use: true })), only_for: null });
answers["POST /api/local/plugins/acc-1/switch"] = body => { paused = !body.on; return { ok: true }; };
answers["POST /api/local/plugins/acc-1/give"] = body => { agents = [...agents, body.agent]; return { ok: true }; };
const posted = part => calls.filter(c => c.path.endsWith("/plugins/" + part)).map(c => JSON.parse(c.raw));
const notice = { kind: "connect_app", text: "Use the card under this reply to connect Brave Search.", connect: "Brave Search", data: { keys: { api_key: lock } } };

answers["GET /api/dots/eva/messages"] = () => ({ dot_id: "eva", thread_id: "th-main", messages: [
  { id: 1, dot_id: "eva", sender: "user", turn_id: "one", turn_outcome: "done", content: "add brave with api key " + lock },
  { id: 2, dot_id: "eva", sender: "assistant", turn_id: "one", content: "The card is ready.", created_at: new Date().toISOString(), notices: [notice] }] });
location.hash = "#/chat";
const card = () => q("#main-content .connect-box");
await wait(() => card()?.querySelector("[data-connect-held]"), "the card in Chat");
check(card().textContent.includes("The key from your message") && !q("input", card()), "the key is not in the card");
check(!q(".chat-thread").textContent.includes(notice.text) && !q(".chat-thread").textContent.includes(lock), "the card says it twice");
check(card().textContent.includes("After that Eva’s agents can use it. It reads alone and asks before changes."), "what Connect does");
fit(card());

// Another key: the field is back, and the one of the message is not used.
press("Use another key", card());
const field = await wait(() => q("[data-connect-field=api_key]", card()), "the field");
check(field.type === "password" && document.activeElement === field && !card().textContent.includes("from your message"), "clear the key");
location.hash = "#/settings";
await wait(() => q("#settings-guide-open"), "Settings");

// In Work the same card stands under the answer. One press connects it, and nothing is left to choose.
const path = "/api/local/work-sessions/ws_demo1";
answers["GET " + path] = async (_, original) => {
  const detail = await original(), last = Math.max(...detail.events.map(e => e.seq));
  const event = (n, kind, payload) => ({ session_id: "ws_demo1", seq: last + n, kind, payload, created_at: new Date().toISOString() });
  return { ...detail, events: [...detail.events, event(1, "user_message", { message: "add brave with api key " + lock }),
    event(2, "assistant_text", { text: "The card is ready." }), event(3, "card", notice),
    event(4, "card", { kind: "key_refused", text: "Demo Mail refused its key." }), event(5, "turn_end", { status: "completed" })] };
};
location.hash = "#/work/s/ws_demo1";
await wait(() => card()?.querySelector("[data-connect-held]"), "the card in Work");
const timeline = card().parentElement.textContent;
check(timeline.indexOf("The card is ready.") < timeline.indexOf("The key from your message") && timeline.includes("Demo Mail refused its key."), "order in Work");
check(timeline.includes("Key hidden") && !timeline.includes(lock), "the lock shows in Work");
press("Connect", card());
await wait(() => card()?.textContent.includes("Brave Search is ready"), "connected");
check(JSON.stringify(posted("connect").at(-1).keys) === JSON.stringify({ api_key: lock }) && !Object.keys(posted("connect").at(-1).secrets).length, "what Connect sends");
check(card().textContent.includes("All of Eva’s agents can use it. It reads alone and asks before changes.") && !posted("acc-1/who").length, "what it may do from now on");
check(!q(".app-rules", card())?.offsetParent && !q("input", card()), "a choice before the person asked for one");
press("Change", card());
check(q('[data-rule-of=reads] [aria-pressed=true]', card()).dataset.rule === "allow" && q(".app-rules", card()).offsetParent, "the same three rows");
fit(card());
press("Done", card());
check(card().textContent.includes("Brave Search is ready") && !button("Done", card()) && !posted("acc-1/who").length, "Done only closes");
agents = ["eva"];
fit(card());

// Later the app is connected already. One more agent can get it, and a new key goes to the same account.
const { messageCard } = await import("/ui/message-cards.js");
const show = async (key, chat) => {
  const node = messageCard(notice, { key, thread: "t", ...chat });
  q("#main-content").append(node);
  await wait(() => q(".studio-action", node), "card " + key);
  return node;
};
const mine = await show("a", { agent: "eva", name: "Eva" });
check(mine.textContent.includes("Eva may use it.") && !button("Connect", mine), "already on");
const theirs = await show("b", { agent: "demo", name: "Demo" });
press("Let Demo use it", theirs);
await wait(() => theirs.textContent.includes("Eva and Demo may use it."), "given");
check(posted("acc-1/give")[0].agent === "demo" && !posted("acc-1/who").length, "nobody else changes");
held = ["api_key"];
const renewed = await show("c", { agent: "eva", name: "Eva" });
press("Use this key for Brave Search", renewed);
await wait(() => renewed.textContent.includes("The new key is saved."), "a new key");
check(posted("connect").at(-1).account === "acc-1" && !posted("acc-1/who").length, "the same account");
// Connected, but on for nobody: one press changes it.
agents = []; held = [];
const asks = await show("e", { agent: "eva", name: "Eva" });
await wait(() => button("Turn on for all agents", asks), "the press that helps");
check(asks.textContent.includes("It is on for nobody.") && !button("Connect", asks), "on for nobody");
fit(asks);
let told = 0;
window.addEventListener("eva:apps-changed", () => told++);
press("Turn on for all agents", asks);
await wait(() => asks.textContent.includes("Eva and Demo may use it."), "says who may use it");
check(posted("acc-1/who").at(-1).who === "everyone" && told === 1, "all agents, and the page hears it");
paused = true;
const off = await show("f", { agent: "eva", name: "Eva" });
check(off.textContent.includes("It is switched off for everyone."), "switched off");
press("Turn on", off);
await wait(() => off.textContent.includes("Eva and Demo may use it."), "on again");
account = null; held = []; lost = true;
const later = await show("d", { agent: "eva", name: "Eva" });
check(later.textContent.includes("Eva restarted and no longer holds the key") && q("[data-connect-field=api_key]", later), "after a restart");

// A key that the app refuses makes room for another one, and an empty field says what to do.
held = ["api_key"]; lost = false; refused = true;
const wrong = await show("g", { agent: "eva", name: "Eva" });
press("Connect", wrong);
const empty = await wait(() => q("[data-connect-field=api_key]", wrong), "room for another key");
check(wrong.textContent.includes("Brave Search refused this key.") && !wrong.textContent.includes("from your message"), "the refused key is still offered");
const sent = posted("connect").length;
press("Connect", wrong);
press("Connect", wrong);
check(wrong.querySelectorAll(".connect-gap").length === 1 && q(".connect-gap", wrong).textContent === "API key is missing. Paste it here first.", "one line at the empty field");
check(document.activeElement === empty && posted("connect").length === sent, "nothing is sent without a key");
refused = false;
type(empty, "another-made-up-key");
press("Connect", wrong);
await wait(() => wrong.textContent.includes("Brave Search is ready"), "connected with the other key");
check(!Object.keys(posted("connect").at(-1).keys || {}).length && posted("connect").at(-1).secrets.api_key === "another-made-up-key", "only the new key is sent");
fit(wrong);
