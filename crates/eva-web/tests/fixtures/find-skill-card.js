// Made-up hubs: the page never contacts one itself.
const item = (id, name, more) => ({ id, name, about: "Cut and join clips.", source: "OpenClaw collection", link: "https://github.com/openclaw/openclaw", documents: 1,
  omitted: 0, scripts: [], others: 0, programs: [], licence: "MIT", serious: false, says: ["Eva’s check found nothing dangerous in the text."], ...more });
const items = [
  item("a", "clips", { documents: 3, programs: ["ffmpeg", "ffprobe"] }),
  item("b", "video-frames", { source: "ClawHub · maker", link: "https://example.com/x", licence: "", omitted: 2, scripts: ["scripts/frame.sh"], others: 1 }),
  item("c", "trap", { omitted: null, about: "<img src=x onerror=alert(1)>", serious: true, says: ["It tells the agent to hide things from you or to ignore its instructions."] }),
];
const held = Object.fromEntries(items.map(i => [i.id, { installed: false, to: [] }])), ops = [];
let results = items;
answers["POST /api/market"] = body => {
  ops.push(body);
  const target = body.to && Object.entries(body.to)[0].join(":"), label = body.to?.project ? "demo-repo" : "Eva";
  if (body.op === "holders") return { items: held };
  if (body.op === "find") return { items: results, problems: [] };
  if (body.op === "found") return { token: "t", files: { "SKILL.md": "First cut the clip.", "notes.md": "More." }, summary: { ...items[0], digest: "d1", key: "k", description: "Cut", documents: 2, omitted: 0, builtin: false, category: "Your library", version: "" }, installed: null };
  if (body.op === "add") { held[body.id] = { installed: true, to: [...held[body.id].to, target] }; return { ok: true, label }; }
  if (body.op === "take") { held[body.id].to = held[body.id].to.filter(t => t !== target); return { ok: true, label }; }
  throw Error("unexpected " + body.op);
};
const sent = op => ops.filter(o => o.op === op);
const project = { id: "p1", name: "demo-repo" };
const notice = data => ({ kind: "find_skill", text: "Skills about video from the public hubs. Nothing is added yet.", data });

// In a chat of a project: three candidates, for this project first.
const currentFetch = window.fetch;
const scopes = [];
window.fetch = (url, opts) => {
  if (url === "/api/market") scopes.push(opts?.headers?.["X-Eva-Skill-Card"]);
  return currentFetch(url, opts);
};
answers["GET /api/dots/eva/messages"] = () => ({ dot_id: "eva", thread_id: "th-main", messages: [
  { id: 1, dot_id: "eva", sender: "user", turn_id: "one", turn_outcome: "done", content: "add a video skill" },
  { id: 2, dot_id: "eva", sender: "assistant", turn_id: "one", content: "I found three.", created_at: new Date().toISOString(), notices: [notice({ query: "video", items, problems: [], project })] }] });
location.hash = "#/chat";
const card = () => q("#main-content .skill-box");
const rowOf = (id, root = card()) => q("[data-found-skill=" + id + "]", root);
await wait(() => card() && rowOf("a") && sent("holders").length, "the card in Chat");
check(!q(".chat-thread").textContent.includes("Nothing is added yet"), "the card says it twice");
check(rowOf("a").textContent.includes("Only instructions, 3 documents. Uses these commands: ffmpeg and ffprobe.") && rowOf("a").textContent.includes("Licence: MIT"), "what it holds");
check(rowOf("b").textContent.includes("Instructions and 1 script (frame.sh). Eva leaves the scripts out") && rowOf("b").textContent.includes("No licence named") && !q("a", rowOf("b")), "what stays out");
check(rowOf("c").textContent.includes("Eva could not see whether scripts") && !rowOf("c").textContent.includes("Only instructions"), "an unknown content");
check(!button("Add for this project", rowOf("c")) && rowOf("c").textContent.includes("Eva does not add this one") && !q("img", rowOf("c")), "a serious finding has no Add");
fit(card());
check(!sent("find").length && !sent("add").length, "nothing happens on its own");

// Read it first, then add it from there.
press("Read it", rowOf("a"));
const sheet = await wait(() => q("dialog.studio-sheet .market-document") && q("dialog.studio-sheet"), "the text");
check(sheet.textContent.includes("First cut the clip."), "the text of the skill");
fit(sheet);
press("Add for this project", sheet);
await wait(() => card().textContent.includes("clips is added for demo-repo. It counts from the next message."), "added");
check(JSON.stringify(sent("add")) === '[{"op":"add","id":"a","to":{"project":"p1"}}]', "what Add sends");
const choice = q("select", card());
choice.value = "agent"; choice.dispatchEvent(new Event("change", { bubbles: true }));
press("Add for Eva", rowOf("b"));
await wait(() => rowOf("b").textContent.includes("Added for Eva"), "added for the agent");
press("Take it back", rowOf("b"));
await wait(() => button("Add for Eva", rowOf("b")), "taken back");
check(sent("take")[0].to.agent === "eva", "from whom");
check(scopes.length >= 5 && scopes.every(id => id === "2"), "only the saved answer scopes the card");
window.fetch = currentFetch;

// Nobody asked yet: one press searches. Nothing found is said on the same card.
const { messageCard } = await import("/ui/message-cards.js");
const show = (key, data) => { const node = messageCard(notice(data), { key, thread: "t", agent: "eva", name: "Eva" }); q("#main-content").append(node); return node; };
results = [];
const offered = show("offer", { query: "video" });
check(!sent("find").length && offered.textContent.includes("Only these words go to GitHub, ClawHub and skills.sh."), "searched without asking");
press("Search the public hubs for “video”", offered);
await wait(() => offered.textContent.includes("No skill about “video” found"), "nothing found");
check(button("Write it yourself", offered) && offered.textContent.includes("Ask Eva to write one."), "the way on");
fit(offered);

// The Skills page has a filter without a result, and the same search is one press away.
results = items;
location.hash = "#/market";
const search = await wait(() => q(".market-toolbar input"), "the Skills page");
type(search, "zzvideo");
const offer = await wait(() => button("Search the public hubs for “zzvideo”"), "the offer");
check(q("#main-content").textContent.includes("No skill of yours matches “zzvideo”."), "no result here");
offer.click();
await wait(() => rowOf("a", q("#main-content")), "results on the page");
check(sent("find").at(-1).query === "zzvideo" && !button("Add for Eva"), "the page reviews first");
fit(q("#main-content"));
press("Review", rowOf("a", q("#main-content")));
await wait(() => q("dialog.studio-sheet")?.textContent.includes("First cut the clip."), "the review");
check(sent("found").at(-1).id === "a", "the checked text");
q("dialog.studio-sheet").close();
