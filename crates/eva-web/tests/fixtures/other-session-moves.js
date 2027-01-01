// A chat on a made-up computer while things go wrong: somebody leaves before there is an answer, the
// computer goes away and comes back, two computers swap their names. No SSH is used.
(async () => {
  const problems = [];
  const check = (ok, what) => { if (!ok) problems.push(what); };
  const pause = (ms) => new Promise((done) => setTimeout(done, ms));
  const until = async (test, what) => {
    for (let i = 0; i < 125; i++) { if (test()) return true; await pause(40); }
    problems.push("never: " + what);
    return false;
  };
  const $ = (sel, root = document) => root?.querySelector(sel), $$ = (sel, root = document) => [...root?.querySelectorAll(sel) || []];
  const pane = () => $(".chat-view.there"), log = () => $(".there-log", pane()), box = () => $("#there-input"), go = () => $("#there-send");
  const says = () => $$(".there-sent, .there-said", pane()).map((one) => one.textContent).join("");
  const write = (text) => { box().value = text; box().dispatchEvent(new Event("input", { bubbles: true })); };
  const enter = () => box().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  const event = (number, kind, text) => ({ number, kind, text }), now = new Date().toISOString();
  const row = (id, title, more) => ({ kind: "chat", id, agent: "eva", title, project: "", state: "idle", updated: now, ...more });
  const overview = { format: "eva-overview-2", version: "0.27.0", needs_you: 0, agents: [{ id: "eva", name: "Eva" }], routines: [], sessions: [], others: [],
    left_out: { agents: 0, routines: 0, sessions: 0, others: 0 }, can: ["look", "work", "chat"], level: "balanced", free_work: false, tools: [] };
  const eva = (name, id, rows) => ({ name, id, mention: id, nicknames: [], address: id, system: null, answered_at: now, problem: null, overview, chats: { needs_you: 0, rows } });
  let computers = [eva("gpu-box", "a@192.0.2.10", [row("c1", "Plan the garden"), row("c2", "Two cameras"), row("ws_1", "Repair the check", { kind: "session", agent: "Eva Native", state: "ended" })]),
    eva("studio", "b@192.0.2.11", [row("c1", "A chat of the studio")])];
  // What was said in each chat, what the requests did, and those that wait.
  const talks = { c1: [event(1, "person", "What can I sow?"), event(2, "answer", "Peas.")], c2: [event(1, "person", "Which one?")], ws_1: [event(1, "person", "Repair it")], c9: [] };
  const states = { ws_1: "ended" }, calls = [], sent = (what, id) => calls.filter((one) => one.do === what && (!id || one.at === id));
  let version = 1, looks = [], hears = [], slow = {}, broken = false, more = {};
  const wake = (list) => list.splice(0).forEach((run) => run());
  const tell = (change) => { change(); version++; wake(looks); wake(hears); };
  const held = (list, options) => new Promise((run, stop) => { list.push(run); options.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError"))); });
  const real = window.fetch, base = "/api/local/other-evas", no = (name) => Response.json({ error: name + " did not answer.", code: "not_reachable" }, { status: 502 });
  window.fetch = async (path, options = {}) => {
    const { pathname, search } = new URL(path, location.href), body = options.body ? JSON.parse(options.body) : null;
    if (pathname === "/api/local/hub") return Response.json({ ok: true });
    if (!pathname.startsWith(base)) return real(path, options);
    if (pathname === base) {
      if (Number(new URLSearchParams(search).get("seen")) === version) await held(looks, options);
      return Response.json({ computers, groups: { order: [], folded: [] }, left_out: [], version, ask_again_seconds: 180,
        here: { mark: "m" + version, rows: [], more: 0, asks: [], archived: false, used: { routines: false, agents: false, build: false } } });
    }
    const [name, action = "refresh"] = pathname.slice(base.length + 1).split("/").map(decodeURIComponent);
    const there = computers.find((one) => name.startsWith("id:") ? one.id === name.slice(3) : one.name === name);
    calls.push({ ...body, do: body?.do || action, at: there?.id });
    if (action === "refresh") return Response.json(there);
    if (broken) return no(there.name);
    const wait = slow[body.do];
    if (wait) { delete slow[body.do]; const how = await new Promise((run) => { wait.end = run; }); if (how === "lost") return no(there.name); }
    if (body.do === "work_options") return Response.json({ projects: [], folders: [], programs: [], presets: [], no_sandbox: false });
    if (body.do === "chat_say") {
      const id = body.id || "c9";
      talks[id] = [...talks[id], event(talks[id].length + 1, "person", body.text)];
      wake(hears);
      return Response.json({ session: id, number: talks[id].length });
    }
    if (body.do === "session_continue") { states.ws_1 = "running"; talks.ws_1 = [...talks.ws_1, event(2, "person", body.prompt)]; return Response.json({ session: "ws_1", number: 2 }); }
    if (body.do === "chat_read" && body.before) return Response.json({ state: "idle", events: [event(1, "person", "The first words")], waiting: [], now: "", number: body.before, more: false, earlier: false });
    if (body.do.endsWith("_read")) {
      const all = () => talks[body.id].filter((one) => one.number > body.after), mark = () => states[body.id] || "idle";
      if (body.wait && !all().length && (!body.seen || body.seen === mark())) await held(hears, options);
      if (broken) return no(there.name);
      return Response.json({ state: states[body.id] || "idle", events: all(), waiting: [], now: "", number: talks[body.id].length, more: false, ...(body.do === "chat_read" ? { mark: mark(), model: "Muse Q4" } : {}), ...(body.after ? {} : more) });
    }
    return Response.json({});
  };
  const at = (id, kind = "chat", computer = "a@192.0.2.10") => "#/there/" + [computer, kind, id, kind === "chat" && "eva"].filter(Boolean).map(encodeURIComponent).join("/");
  const open = async (hash, text) => { location.hash = hash; return until(() => pane() && log()?.textContent.includes(text) && hears.length, "opens " + hash); };
  const hold = (what) => slow[what] = {};
  try {
    (await import("/ui/other-evas.js")).forgetEva("");
    location.hash = "#/";
    if (!await until(() => $$(".hub-group").length === 3, "the side bar")) return problems;
    await until(() => looks.length, "the list");

    // The model stands there, and each text can be copied.
    if (!await open(at("c1"), "Peas.")) return problems;
    check($(".there-model", pane())?.textContent === "Muse Q4", "the model of the chat");
    check($$(".chat-msg .chat-copy", log()).length === 2, "each text has Copy");
    const first = calls.filter((one) => one.do === "chat_read");
    check(first[0].wait === 0 && first[1].wait === 25 && first[1].seen === "idle", "it waits with the mark of the last answer: " + JSON.stringify(first));

    // Enter while the answer is written says why nothing happens.
    tell(() => { states.c1 = "running"; });
    await until(() => go().title === "Stop", "it works");
    write("The next question");
    enter();
    check(says().includes("The answer is not finished.") && box().value === "The next question", "Enter says why: " + says());
    tell(() => { states.c1 = "idle"; });
    await until(() => go().title === "Send" && !says(), "and that is over");
    write("");

    // Somebody sends, looks at another chat and comes back before there is an answer.
    let wait = hold("chat_say");
    write("And in April?");
    enter();
    await until(() => wait.end, "it is on its way");
    if (!await open(at("c2"), "Which one?")) return problems;
    check(box().value === "", "another chat has its own box");
    location.hash = at("c1");
    await until(() => box() && log()?.textContent.includes("Peas."), "back in the first");
    check(box().value === "And in April?" && go().disabled && says().includes("Sending"), "it is still on its way: " + says());
    enter();
    wait.end();
    await until(() => box().value === "" && !says() && log().textContent.includes("And in April?"), "it arrived");
    check(sent("chat_say").length === 1, "and once: " + sent("chat_say").length);

    // A new chat that starts slowly takes nobody back.
    wait = hold("chat_say");
    location.hash = "#/there/a%40192.0.2.10";
    await until(() => $(".there-session-option", pane()), "the form");
    write("Start something");
    go().click();
    await until(() => wait.end, "it starts");
    if (!await open(at("c2"), "Which one?")) return problems;
    wait.end();
    await pause(300);
    check(location.hash === at("c2"), "the page was left: " + location.hash);

    // It goes away with a message under way: one sentence, and the message is there when it is back.
    if (!await open(at("c1"), "Peas.")) return problems;
    wait = hold("chat_say");
    write("Is it still there?");
    enter();
    await until(() => wait.end, "under way");
    broken = true;
    const away = { ...computers[0], problem: { code: "not_reachable", text: "gpu-box did not answer." } }, fine = computers[0];
    tell(() => { computers = [away, computers[1]]; });
    wait.end("lost");
    await until(() => says().includes("arrived when gpu-box is back"), "it says that nobody knows: " + says());
    check(pane().innerText.split("did not answer").length === 2 && !$(".studio-note.error", pane()), "once and not in red: " + pane().innerText);
    check($(".there-where .hub-state", pane()).textContent.includes("Away"), "the head says away");
    const asks = calls.length;
    await pause(600);
    check(calls.length - asks < 4, "it does not ask on and on: " + (calls.length - asks));
    talks.c1 = [...talks.c1, event(talks.c1.length + 1, "person", "Is it still there?")];
    broken = false;
    tell(() => { computers = [fine, computers[1]]; });
    await until(() => box().value === "" && !says() && log().textContent.includes("Is it still there?"), "it had arrived: " + says());
    check(sent("chat_say").filter((one) => one.text === "Is it still there?").length === 1, "nothing is sent by itself");

    // The names of two computers are swapped: the page stays with its computer.
    tell(() => { computers = [{ ...computers[0], name: "studio" }, { ...computers[1], name: "gpu-box" }]; });
    await until(() => $(".there-where strong", pane()).textContent === "studio" && $(".there-chip", pane()).textContent.trim() === "studio", "the new name");
    write("To the same one");
    enter();
    await until(() => sent("chat_say").at(-1).text === "To the same one", "it is sent");
    check(sent("chat_say").at(-1).at === "a@192.0.2.10", "to the same computer");
    await until(() => box().value === "", "and arrives");

    // A long chat says that there is more.
    more = { earlier: true };
    if (!await open(at("c2"), "Which one?")) return problems;
    more = {};
    const button = $$("button", pane()).find((one) => one.textContent === "Show earlier");
    check(button, "Show earlier");
    button?.click();
    await until(() => log().firstChild.textContent.includes("The first words"), "what was said before");

    // An ended session that goes on as itself.
    location.hash = at("ws_1", "session");
    await until(() => $(".studio-chip", pane())?.textContent === "Ended", "an ended session");
    write("Go on");
    enter();
    await until(() => $(".studio-chip", pane())?.textContent === "Working" && log().textContent.includes("Go on"), "it goes on here");
    check(log().textContent.split("Repair it").length === 2, "and says nothing twice");

    // A computer without sessions says so (showing the server's Windows sentence when present), and one that is no longer saved gets nothing.
    tell(() => { computers = [{ ...computers[0], overview: { ...overview, can: ["look", "chat"] }, no_work: "Sessions and commands on studio need macOS or Linux there. Choose Open its Eva in the menu of studio and start the work there." }, computers[1]]; });
    location.hash = "#/there/a%40192.0.2.10";
    await until(() => pane()?.innerText.includes("Choose Open its Eva in the menu of studio"), "server sentence for Windows computer");
    tell(() => { computers = [{ ...computers[0], overview: { ...overview, can: ["look", "chat"] }, no_work: null }, computers[1]]; });
    await until(() => pane()?.innerText.includes("Only chats can be started on studio"), "why there are no projects");
    if (!await open(at("c1"), "Peas.")) return problems;
    write("Too late");
    tell(() => { computers = [computers[1]]; });
    await until(() => go().disabled && $(".there-where .hub-state", pane()).textContent.includes("Not in your list"), "it is gone");
    enter();
    check(says().includes("not in your list of computers"), "why nothing is sent: " + says());
  } finally { window.fetch = real; }
  return problems;
})()
