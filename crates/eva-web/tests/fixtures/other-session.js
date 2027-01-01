// Chats and sessions on a made-up computer, open in the middle of the page. No SSH is used.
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
  const words = (node) => node.textContent.replace(/\s+/g, " ").trim();
  const pane = () => $(".chat-view.there"), log = () => $(".there-log", pane());
  const button = (words, root = pane()) => $$("button", root).find((one) => one.textContent.trim() === words);
  const shown = (words) => { const one = button(words); return !!one && one.checkVisibility(); };
  const box = () => $("#there-input"), go = () => $("#there-send");
  const write = (text, node = box()) => { node.value = text; node.dispatchEvent(new Event("input", { bubbles: true })); };
  const pick = (label, id) => { const one = $(`select[aria-label="${label}"]`, pane()); one.value = id; one.dispatchEvent(new Event("change", { bubbles: true })); };
  const calls = [], sent = (verb) => calls.filter((one) => one.do === verb);
  const event = (number, kind, text) => ({ number, kind, text });

  // What the other Eva has. `push` changes it, and a question that waits hears of it.
  let there = { state: "idle", events: [], waiting: [], now: "" }, hears = [], told = null, fail = null, noSandbox = true, placesWait = null;
  let placesFor = {
    eva: { places: [{ id: "p1", name: "demo-repo", folder: "~/demo-repo", changes: true }, { id: "p2", name: "boxed", folder: "~/boxed", changes: false, why: "sandbox" }], usual: "p1" },
    scout: { places: [{ id: "p1", name: "demo-repo", folder: "~/demo-repo", changes: false, why: "only_looks" }], usual: "p1" },
  };
  const last = () => there.events.at(-1)?.number || 0;
  const push = (change) => { there = { ...there, ...change, events: [...there.events, ...change.events || []] }; hears.splice(0).forEach((go) => go()); };
  const overview = { format: "eva-overview-2", version: "0.26.0", needs_you: 0, agents: [{ id: "eva", name: "Eva" }, { id: "scout", name: "Scout" }], routines: [], sessions: [], others: [],
    left_out: { agents: 0, routines: 0, sessions: 0, others: 0 }, can: ["look", "work", "chat"], level: "balanced", free_work: false, tools: [] };
  let eva = { name: "gpu-box", id: "demo@192.0.2.10", mention: "a1", nicknames: [], address: "demo@192.0.2.10", system: null, answered_at: new Date().toISOString(), problem: null, overview,
    chats: { needs_you: 0, rows: [{ kind: "chat", id: "c1", agent: "eva", title: "Plan the garden", project: "garden", state: "idle", updated: new Date().toISOString() },
      { kind: "session", id: "ws_1", agent: "Eva Native", title: "Repair the check", project: "demo-repo", state: "running", updated: new Date().toISOString() }] } };
  let version = 1, looks = [];
  const card = (change) => { eva = { ...eva, ...change }; version++; looks.splice(0).forEach((go) => go()); };
  const held = (list, options) => new Promise((go, stop) => { list().push(go); options.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError"))); });
  const real = window.fetch;
  window.fetch = async (path, options = {}) => {
    const { pathname, search } = new URL(path, location.href), body = options.body ? JSON.parse(options.body) : null;
    if (pathname === "/api/local/hub") return Response.json({ ok: true });
    if (pathname === "/api/local/other-evas") {
      if (Number(new URLSearchParams(search).get("seen")) === version) await held(() => looks, options);
      return Response.json({ computers: [eva], groups: { order: [], folded: [] }, version, ask_again_seconds: 180,
        here: { mark: "m" + version, rows: [], more: 0, asks: [], archived: false, used: { routines: false, agents: false, build: false } } });
    }
    if (pathname === "/api/local/other-evas/id%3Ademo%40192.0.2.10") { calls.push({ do: "refresh" }); return Response.json(eva); }
    if (!pathname.startsWith("/api/local/other-evas/id%3Ademo%40192.0.2.10/")) return real(path, options);
    calls.push(body);
    if (body.do === "chat_places" && placesWait) await new Promise((go) => { const done = placesWait; placesWait = null; done(go); });
    const unreachable = () => Response.json({ error: "gpu-box did not answer. It may have been done all the same. Look again before you repeat it.", code: "not_reachable" }, { status: 502 });
    if (fail === body.do) { fail = null; return unreachable(); }
    if (body.do === "work_options") return Response.json({ projects: [{ id: "p1", name: "demo-repo", folder: "~/demo-repo", sandbox: false }, { id: "p2", name: "demo-repo", folder: "~/old/demo-repo", sandbox: true }],
      folders: ["demo-repo", "notes"], programs: [{ id: "eva", name: "Eva Native" }, { id: "claude", name: "Claude Code" }], presets: [{ program: "eva", name: "Local model" }], no_sandbox: noSandbox });
    if (body.do === "chat_places") return Response.json(placesFor[body.agent] || { places: [], usual: "" });
    if (body.do === "chat_attach") {
      push({ project: body.project });
      return Response.json({});
    }
    if (body.do === "session_history") return Response.json(body.before
      ? { turns: [{ number: 0, who: "user", text: "The very first words", at: null }], more: false }
      : { turns: [{ number: 1, who: "user", text: "Plan the trip", at: null }, { number: 2, who: "tool", text: "Read notes.md", at: null }, { number: 3, who: "assistant", text: "By **train**.", at: null }], more: true });
    if (/^(session_start|session_continue)$/.test(body.do) || (body.do === "chat_say" && !body.id)) {
      there = { state: "running", events: [event(3, "person", body.prompt ?? body.text)], waiting: [], now: "" };
      return Response.json({ session: body.do === "chat_say" ? "c9" : "ws_2", number: 2 });
    }
    if (body.do.endsWith("_read")) {
      // What changed after the last answer is told at once.
      if (!eva.problem && body.wait && body.after === last() && told === there) await held(() => hears, options);
      // An in-flight read must also fail while the computer is away.
      if (body.do === "chat_read" && eva.problem?.code === "not_reachable") return unreachable();
      told = there;
      return Response.json({ state: there.state, events: there.events.filter((e) => e.number > body.after), waiting: there.waiting, now: there.now, number: last(), more: false,
        ...(body.with_project ? { project: there.project || "", plan: true, changes: Boolean(there.project) } : {}) });
    }
    if (body.do === "session_stop") push({ state: "ended" });
    return Response.json(body.do.endsWith("_say") ? { number: last() } : {});
  };
  const open = async (hash, what) => { location.hash = hash; return until(() => pane() && $(".there-title", pane()) && hears.length, what); };

  // A chat there, opened from the side bar. Text from there is shown and does nothing.
  (await import("/ui/other-evas.js")).forgetEva("");
  there = { state: "idle", now: "", waiting: [], events: [event(1, "person", "What can I sow? <b>Now</b>"),
    event(2, "answer", "**Peas**. ![x](https://example.com/spy.png) [Settings](#/settings) [a page](https://example.com/a) <img src=x onerror=alert(1)>\n\n`eva stop` [Approve](/api/approvals/1)")] };
  location.hash = "#/";
  await until(() => $("#chat-input")?.checkVisibility(), "the own chat");
  write("My own draft", $("#chat-input"));
  if (innerWidth <= 860 && document.body.dataset.rail !== "over") $("#chat-threads-btn").click();
  if (!await until(() => $(".hub-row")?.checkVisibility(), "the side bar")) return problems;
  $(".hub-row").click();
  if (!await until(() => $(".is-assistant", log()) && hears.length, "the chat opens")) return problems;
  check(location.hash === "#/there/demo%40192.0.2.10/chat/c1/eva" && $(".there-title", pane()).textContent === "Plan the garden", "its address and title: " + location.hash);
  check($(".there-project", pane())?.textContent === "garden" && $(".there-project", pane()).checkVisibility(), "existing chat shows its project in the head line");
  check(words($(".there-where", pane())) === "gpu-box", "where it is: " + $(".there-where", pane()).textContent);
  check($(".is-user .chat-bubble", log()).textContent === "What can I sow? <b>Now</b>", "text stays text");
  const answer = $(".is-assistant", log());
  check($("strong", answer) && !$("img,video,iframe", answer) && $$("a", answer).map((a) => a.getAttribute("href")).join() === "https://example.com/a", "an address of that Eva or a picture lives here: " + answer.innerHTML);
  check(box() && !$("#chat-input")?.checkVisibility() && words($(".there-chip", pane())) === "gpu-box", "the box says where a message goes");
  check(document.documentElement.scrollWidth <= innerWidth + 1, "the chat fits");

  // A message there. It fails once, stays, and has the same ticket the second time.
  check(go().disabled, "nothing to send");
  write("And in April?");
  fail = "chat_say";
  go().click();
  await until(() => $(".there-sent", pane()).textContent.includes("not there yet"), "a message that failed says so");
  check(box().value === "And in April?", "and stays in the box");
  box().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  await until(() => box().value === "", "Enter sends");
  const says = sent("chat_say");
  check(says.length === 2 && says[0].ticket === says[1].ticket && /^[0-9a-f]{32}$/.test(says[0].ticket) && says[1].id === "c1" && says[1].agent === "eva", "the same ticket: " + JSON.stringify(says));

  // The answer grows, is stopped, and stands there once.
  push({ state: "running", now: "Three are", events: [event(3, "person", "And in April?")] });
  await until(() => $(".there-now", pane()).textContent.includes("Three are"), "the answer as it grows");
  check(go().getAttribute("aria-label") === "Stop" || go().title === "Stop", "Send is Stop meanwhile");
  go().click();
  await until(() => sent("chat_stop").length === 1, "stop goes there");
  push({ state: "idle", now: "", events: [event(4, "answer", "Three are easy.")] });
  await until(() => log().textContent.includes("Three are easy."), "the end");
  check(!$(".there-now", pane()).textContent && pane().textContent.split("Three are").length === 2, "nothing stands there twice");

  // Questions. What is not shown whole cannot be allowed, and a password is not asked for here.
  push({ state: "needs_you", waiting: [{ request: "r1", approval: true, title: "Run git push", text: "git push", reason: "It sends something.", folder: "/home/user/demo-repo", cut: false, options: [] },
    { request: "q1", approval: false, title: "Which branch?", text: "Which branch?", reason: "", folder: "", cut: false, options: ["main", "next"] },
    { request: "q2", approval: false, title: "The password?", text: "This asks for a password or a key. Answer it at that computer.", reason: "", folder: "", cut: false, options: [] },
    { request: "r2", approval: true, title: "Running echo one; …", text: "echo one; …", reason: "It deletes.", folder: "", cut: true, options: [] },
    { request: "q3", approval: false, title: "Which color?", text: "Which color?", reason: "Choose one, or answer in your own words.", folder: "", cut: false, options: ["Blue", "Green"] }] });
  if (!await until(() => $$(".other-question", pane()).length === 5, "what waits is shown")) return problems;
  const [step, question, password, long, free] = $$(".other-question", pane());
  check(step.textContent === "git pushFolder /home/user/demo-repoIt sends something.DenyAllow", "a step says what, where and why: " + step.textContent);
  check(long.textContent.includes("open it on gpu-box") && !button("Allow", long) && button("Deny", long), "a step that is not shown whole cannot be allowed: " + long.textContent);
  check(!$("input, button", password) && !$("input", question) && $("input", free) && button("Answer", free), "who may type an answer");
  const reads = sent("chat_read").length;
  $("input", free).value = "Red";
  push({ events: [event(5, "note", "Still here.")] });
  await until(() => log().textContent.includes("Still here."), "news while somebody types");
  check($("input", free)?.isConnected && $("input", free).value === "Red", "an answer that somebody types stays");
  button("next", question).click();
  await until(() => sent("chat_answer").length === 1, "an answer goes there");
  button("Allow", step).click();
  await until(() => sent("chat_answer").length === 2, "a yes goes there");
  check(JSON.stringify(sent("chat_answer").map((one) => [one.request, one.answer])) === '[["q1","next"],["r1","allow"]]', "the right ones: " + JSON.stringify(sent("chat_answer")));
  check(sent("chat_read").length <= reads + 1, "one question waits for news");
  // The other side was quicker.
  window.fetch = ((next) => async (path, options = {}) => JSON.parse(options.body || "{}").do === "chat_answer"
    ? Response.json({ error: "This was answered already.", code: "gone" }, { status: 409 }) : next(path, options))(window.fetch);
  button("Deny", long).click();
  await until(() => $(".there-said", pane()).textContent.includes("answered already"), "the second answer hears so");

  // Every line of a long step can be read before the yes.
  const lines = Array.from({ length: 300 }, (_, i) => "KEY_" + (i + 1) + "=value").join("\n") + "\nLAST_KEY=value";
  push({ waiting: [{ request: "r3", approval: true, title: "Write config/.env", text: "config/.env\n\nFile contents, 301 lines (4115 bytes)\n" + lines, reason: "It may hold a key.", folder: "", cut: false, options: [] }] });
  if (!await until(() => $(".other-question .ask-all", pane()), "a long step can be opened")) return problems;
  const whole = $(".other-question .ask-all", pane());
  check($("summary", whole).textContent === "Show all 301 lines" && !whole.open, "it starts short");
  $("summary", whole).click();
  check($("pre", whole).checkVisibility() && $("pre", whole).textContent.endsWith("LAST_KEY=value"), "and shows its last line");
  check($$(".other-question > .ask-line", pane()).map((line) => line.textContent).join("|") === "config/.env|File contents, 301 lines (4115 bytes)", "the file and its size stand above it");
  const call = async (text, summary, above) => {
    push({ waiting: [{ request: "r" + summary, approval: true, title: "Write notes/keys.txt", text, reason: "", folder: "", cut: false, options: [] }] });
    const stands = () => $$(".other-question > .ask-line", pane()).map((line) => line.textContent).join("|") + " / " + $(".other-question .ask-all summary", pane())?.textContent;
    await until(() => stands() === above + " / " + summary, "what stands above " + summary);
  };
  push({ waiting: [{ request: "r4", approval: true, title: "Write big.txt", text: "big.txt\n\nFile contents, 6000 lines (148893 bytes)\n" + lines, reason: "", folder: "", cut: true, options: [] }] });
  await until(() => $(".other-question .ask-all summary", pane())?.textContent === "Show its beginning", "a part is not called all of it");
  check(!shown("Allow") && shown("Deny"), "and it can only be denied");
  await call("Path: notes/keys.txt\nPurpose: Writing\nContent:\n" + lines + "\n", "Show all 301 lines", "Path: notes/keys.txt|Purpose: Writing");
  await call("Path: notes/keys.txt\nNote:\nx\nContent:\nsafe\nContent:\n" + lines, "Show all 307 lines", "");
  check(shown("Allow") && document.documentElement.scrollWidth <= innerWidth + 1, "it can be allowed, and it fits");

  // The computer goes away: the chat stays readable, the draft stays, Send is off. It comes back.
  push({ state: "idle", waiting: [], events: [event(6, "answer", "A long line.\n\n".repeat(60))] });
  await until(() => log().textContent.includes("A long line."), "a long answer");
  write("Kept words");
  card({ problem: { code: "not_reachable", text: "gpu-box did not answer." } });
  hears.splice(0).forEach((go) => go());
  if (!await until(() => shown("Try again") && go().disabled, "away is told")) return problems;
  check(box().value === "Kept words" && log().textContent.includes("Peas") && $(".there-where", pane()).textContent.includes("Away"), "the chat and the draft stay");
  const tells = button("Try again").getBoundingClientRect(), form = box().closest("form, .chat-composer, .there-box")?.getBoundingClientRect();
  check(form && tells.bottom <= form.top + 1, "the reason is not behind the message box: " + tells.bottom + " " + form?.top);
  card({ problem: null });
  await until(() => !shown("Try again") && hears.length && !go().disabled, "it goes on by itself when the computer is back");
  check(log().textContent.split("Three are easy.").length === 2, "nothing is said twice after that");

  // Leave and come back: the draft there and the own draft are two.
  location.hash = "#/";
  await until(() => !pane() && $("#chat-input")?.checkVisibility(), "the own chat");
  check($("#chat-input").value !== "Kept words", "a draft for there does not come here");
  if (!await open("#/there/demo%40192.0.2.10/chat/c1/eva", "the chat again")) return problems;
  check(box().value === "Kept words", "the draft is still there");
  write("");

  // A session: it takes a message while it works, it can be interrupted, and it ends.
  there = { state: "running", now: "", waiting: [], events: [event(1, "person", "Repair it"), event(2, "step", "Run cargo test")] };
  if (!await open("#/there/demo%40192.0.2.10/session/ws_1", "the session")) return problems;
  await until(() => $(".other-step", log()), "its steps");
  check($(".there-project", pane())?.textContent === "Eva Native · demo-repo", "the session names the agent and project");
  check($(".studio-chip", pane()).textContent === "Working" && shown("End session"), "its state");
  write("And the docs");
  go().click();
  await until(() => sent("session_say").length === 1 && box().value === "", "a message while it works");

  // The question about a folder names its own answers, and all of its text is there at once.
  const about = "Folder: /home/user/demo-repo\nThis folder brings 9 hooks.\n" + Array.from({ length: 9 }, (_, n) => "- .claude/settings.json: hook " + n).join("\n")
    + "\n\nYes, they may run: They run without another question.\nWork without them: The agent starts without them, also next time.\nNot now: Eva asks again.";
  push({ waiting: [{ request: "folder_1", approval: true, title: "Do you trust this folder?", text: about, reason: "Your message waits for the answer: hello", folder: "", cut: false, options: ["Yes, they may run", "Work without them", "Not now"] }] });
  if (!await until(() => shown("Work without them"), "the question about a folder")) return problems;
  const folder = $(".other-question", pane());
  check(shown("Yes, they may run") && shown("Not now") && !shown("Allow") && !shown("Deny") && !$("input", folder), "its answers");
  check(!$("details, pre", folder) && folder.innerText.includes("would run there and not on this computer.") && folder.innerText.includes("Not now: Eva asks again.") && folder.innerText.includes("Your message waits for the answer: hello"), "all of its text: " + folder.innerText);
  if (innerWidth < 621) check($$("button", folder).every((one) => one.getBoundingClientRect().height >= 44), "a small target");
  const answers = sent("session_answer").length;
  button("Work without them").click();
  await until(() => sent("session_answer").length === answers + 1, "a no about a folder goes there");
  check(sent("session_answer").at(-1).request === "folder_1" && sent("session_answer").at(-1).answer === "deny", "as a no: " + JSON.stringify(sent("session_answer").at(-1)));
  push({ waiting: [] });

  go().click();
  await until(() => sent("session_interrupt").length === 1, "an empty box interrupts");
  button("End session").click();
  await until(() => $(".studio-chip", pane()).textContent === "Ended" && !shown("End session"), "it ends");
  check(calls.filter((one) => ["refresh", "session_stop"].includes(one.do)).map((one) => one.do).slice(-2).join() === "refresh,session_stop", "after a fresh look at what runs there");
  write("Go on with it");
  go().click();
  await until(() => location.hash === "#/there/demo%40192.0.2.10/session/ws_2", "a message goes on as a new session");
  check(sent("session_continue")[0].id === "ws_1", "from the old one");

  // An earlier one of another program.
  location.hash = "#/there/demo%40192.0.2.10/earlier/omp-1";
  if (!await until(() => log()?.children.length === 3 && shown("Show earlier"), "its history")) return problems;
  button("Show earlier").click();
  await until(() => log().firstChild.textContent.includes("The very first words"), "earlier turns come first");
  check(sent("session_history")[1].before === 1 && !button("Show earlier"), "from the right place");

  // A new chat on 0.27.0 (no chat_place): says the other Eva chooses, sends no chat_places and no project field.
  if (innerWidth <= 860 && document.body.dataset.rail !== "over") $("#chat-threads-btn").click();
  check($("#new-chat-computer")?.checkVisibility() && $("#nav-new").title === "New chat on gpu-box", "the sidebar names the paired computer");
  $("#nav-new").click();
  if (!await until(() => $(".there-session-option", pane()), "the form")) return problems;
  check(location.hash === "#/there/demo%40192.0.2.10", "new chat stays on the paired computer");
  check(!$(".there-kinds", pane()) && !sent("chat_read").some(req => "with_project" in req) && !sent("chat_say").some(req => "seen_project" in req || "seen_after" in req),
    "no mode switch and no project fields on older peers");
  check($(".chat-empty-title", pane()).textContent === "What should happen on gpu-box?", "it names the computer");
  check(pane().textContent.includes("The Eva on gpu-box chooses the folder itself. Update it to choose here."), "0.27.0 notice");
  check(sent("chat_places").length === 0, "no chat_places sent to 0.27.0");
  pick("Agent", "scout");
  write("Hello there");
  go().click();
  await until(() => location.hash === "#/there/demo%40192.0.2.10/chat/c9/scout" && $(".there-log", pane()), "the new chat opens");
  check(sent("chat_say").at(-1).id === null && sent("chat_say").at(-1).agent === "scout" && !("project" in sent("chat_say").at(-1)), "0.27.0 omits project");
  check(!sent("model_menu").length && !("model" in sent("chat_say").at(-1)), "no model requests or fields on older peers");

  // A new chat with chat_place: waits for the list, shows Try again on failure, preselects usual with folder,
  // explains what can change, persists draft choice, and falls back visibly if that project disappears.
  card({ overview: { ...overview, can: ["look", "work", "chat", "chat_place"] } });
  let releasePlaces = null;
  placesWait = (go) => { releasePlaces = go; };
  location.hash = "#/there/demo%40192.0.2.10";
  if (!await until(() => releasePlaces && box(), "chat_places waits")) return problems;
  write("Wait for places");
  check(go().disabled, "Send waits while chat_places loads");
  fail = "chat_places";
  releasePlaces();
  await until(() => shown("Try again") && go().disabled, "failure shows Try again and blocks send");
  button("Try again").click();
  if (!await until(() => $('select[aria-label="Project"]', pane()), "places loaded")) return problems;
  const projSelect = () => $('select[aria-label="Project"]', pane());
  check(projSelect().value === "p1" && projSelect().selectedOptions[0].textContent === "demo-repo (~/demo-repo)", "usual project preselected with folder");
  check($(".there-access", pane())?.textContent.trim() === "Ask before edits" && !$("#there-access") && !go().disabled, "editable status without unsupported options and Send ready");
  pick("Project", "");
  check($(".there-access", pane())?.textContent.trim() === "Read-only", "no project status");
  pick("Project", "p2");
  check($(".there-access", pane())?.textContent.trim() === "Read-only outside the sandbox", "sandbox status");
  // Leave and come back with p2 gone: falls back visibly to usual p1.
  placesFor.eva = { places: [{ id: "p1", name: "demo-repo", folder: "~/demo-repo", changes: true }], usual: "p1" };
  location.hash = "#/";
  await until(() => !pane(), "left new chat");
  if (innerWidth <= 860 && document.body.dataset.rail !== "over") $("#chat-threads-btn").click();
  if (!await until(() => $("#new-chat-computer")?.checkVisibility(), "computer selector from local chat")) return problems;
  $("#new-chat-computer").click();
  const chooser = $('dialog[aria-label="New chat on…"]');
  if (!await until(() => button("gpu-box", chooser)?.checkVisibility(), "paired computer in new chat selector")) return problems;
  button("gpu-box", chooser).click();
  if (!await until(() => projSelect()?.value === "p1" && pane().textContent.includes("no longer on gpu-box"), "missing draft project falls back visibly")) return problems;
  // Agent that only looks from another computer says so.
  pick("Agent", "scout");
  if (!await until(() => pane().textContent.includes("Read-only from another computer"), "only_looks status")) return problems;
  pick("Agent", "eva");
  if (!await until(() => projSelect()?.value === "p1", "back to eva")) return problems;
  write("Start with project");
  go().click();
  await until(() => location.hash === "#/there/demo%40192.0.2.10/chat/c9/eva" && $(".there-log", pane()), "chat started with project");
  check(sent("chat_say").at(-1).project === "p1" && !("plan" in sent("chat_say").at(-1)), "chosen project sent: " + JSON.stringify(sent("chat_say").at(-1)));

  // Give an existing conversation a project on the other computer. A change from another
  // device closes the pending selection. A draft belongs to this chat all the way through.
  card({ overview: { ...overview, can: ["look", "work", "chat", "chat_place", "chat_attach"] } });
  there = { state: "idle", project: "", events: [event(1, "person", "Plan a change."), event(2, "answer", "Let's start with notes.")], waiting: [], now: "" };
  const sameChat = "#/there/demo%40192.0.2.10/chat/c10/eva";
  location.hash = sameChat;
  if (!await until(() => shown("Choose project"), "add a project to this chat")) return problems;
  write("Update the notes.");
  button("Choose project").click();
  if (!await until(() => shown("Use project"), "pick a project")) return problems;
  check(go().disabled && button("Use project").disabled && projSelect().value === "", "no implicit folder or send during selection");
  pick("Project", "p1");
  check(!button("Use project").disabled && !sent("chat_attach").length, "picking alone changes nothing");
  button("Cancel").click();
  check(shown("Choose project") && !go().disabled && !sent("chat_attach").length, "cancel preserves the draft");
  button("Choose project").click();
  if (!await until(() => shown("Use project"), "review the choice again")) return problems;
  pick("Project", "p1");
  push({ events: [event(3, "person", "Keep the title.")] });
  if (!await until(() => shown("Choose project") && log().textContent.includes("Keep the title."), "review again when the conversation changes")) return problems;
  button("Choose project").click();
  if (!await until(() => shown("Use project"), "choose after new messages")) return problems;
  pick("Project", "p1");
  button("Use project").click();
  if (!await until(() => $(".there-project", pane())?.textContent === "demo-repo" && !go().disabled, "the project is attached")) return problems;
  const attach = sent("chat_attach").at(-1);
  check(sent("chat_attach").length === 1 && attach.agent === "eva" && attach.id === "c10" && attach.after === 3 && attach.project === "p1", "attach to this chat at the reviewed turn");
  check(!shown("Choose project") && box().value === "Update the notes." && log().children.length === 3 && log().textContent.includes("Let's start with notes."),
    "the draft and history remain in this conversation");
  check(document.documentElement.scrollWidth <= innerWidth + 1, "the chat with a project fits");
  const mode = id => {
    $("#there-access").click();
    check($$("#there-access-card [data-entry]").map(node => node.dataset.entry).join() === "usual,plan", "only approved edits and a read-only plan");
    $('#there-access-card [data-entry="' + id + '"]').click();
  };
  check(words($("#there-access")) === "Ask before edits", "project changes require approval by default");
  mode("plan");
  check(words($("#there-access")) === "Plan first", "plan in the same composer");
  go().click();
  await until(() => box().value === "", "send to the same conversation");
  const continued = sent("chat_say").at(-1);
  check(continued.id === "c10" && continued.plan === true && continued.seen_project === "p1" && continued.seen_after === 3 && !("project" in continued) && location.hash === sameChat && !sent("session_start").length,
    "same chat after choosing a project, without a second session");
  check(words($("#there-access")) === "Ask before edits", "a plan is for one message");
  push({ events: [event(4, "person", continued.text), event(5, "answer", "First review notes.")] });
  if (!await until(() => log().textContent.includes("First review notes."), "plan reply")) return problems;
  mode("plan");
  mode("usual");
  write("Now do it.");
  go().click();
  await until(() => box().value === "", "ask for changes in the same chat");
  const edit = sent("chat_say").at(-1);
  check(edit.id === "c10" && edit.seen_after === 5 && !("plan" in edit) && edit.text === "Now do it.", "default after turning Plan first off");

  // A new Work session in a project.
  if (innerWidth <= 860 && document.body.dataset.rail !== "over") $("#chat-threads-btn").click();
  $("#nav-new").click();
  if (!await until(() => $(".there-session-option", pane()), "the form again")) return problems;
  check(location.hash === "#/there/demo%40192.0.2.10" && $(".there-title", pane()).textContent === "New chat", "a fresh chat stays on the project computer");
  button("Separate Work session").click();
  if (!await until(() => $('select[aria-label="Project"]', pane()), "the projects there")) return problems;
  check($$('select[aria-label="Project"] option', pane()).map((one) => one.textContent).join() === "demo-repo (~/demo-repo),demo-repo (~/old/demo-repo),Another folder", "equal names have their folders");
  write("Repair <b>the</b> check");
  pick("Project", "p2");
  check(go().disabled && pane().textContent.includes("No agent can work in this project"), "why nobody can work there is said before the start");
  pick("Project", "p1");
  check(!$(".there-choices .studio-note", pane()) && box().value === "Repair <b>the</b> check" && shown("Back to chat")
    && pane().textContent.includes("Starts a separate history for a terminal agent or sandbox."), "another project has no warning and explains its separate session");
  fail = "session_start";
  go().click();
  await until(() => pane().textContent.includes("It may have been done all the same."), "a broken connection is told");
  go().click();
  await until(() => location.hash === "#/there/demo%40192.0.2.10/session/ws_2", "the session opens");
  const [first, second] = sent("session_start");
  check(first.ticket === second.ticket && first.project === "p1" && first.folder === null && first.harness === "eva" && first.preset === null, "what is sent: " + JSON.stringify(first));
  check(document.documentElement.scrollWidth <= innerWidth + 1, "the session fits");

  // An older Eva has sessions and no chats. A still older one can do nothing here.
  card({ overview: { ...overview, can: ["look", "work"] }, chats: null });
  location.hash = "#/there/demo%40192.0.2.10";
  await until(() => $('select[aria-label="Project"]', pane()) && !$(".there-session-option", pane()), "only a project");
  there = { state: "needs_you", events: [event(1, "person", "Run the check")], waiting: [], now: "" };
  if (!await open("#/there/demo%40192.0.2.10/session/ws_3", "a session of an older Eva")) return problems;
  const looked = sent("refresh").length;
  push({ state: "idle" });
  await until(() => sent("refresh").length === looked + 1, "the side bar hears that nothing waits there any more");
  location.hash = "#/";
  await until(() => !pane(), "back");
  card({ overview: { ...overview, can: ["look"] } });
  location.hash = "#/there/demo%40192.0.2.10";
  await until(() => pane()?.innerText.split("cannot do this yet").length === 2 && !box().checkVisibility(), "an old Eva says so");

  // A chat that let an agent work there looks for its result, for a day and until it is there.
  const { waitsForResult } = await import("/ui/other-session.js");
  const said = (more, hours = 1) => ({ sender: "assistant", created_at: new Date(Date.now() - hours * 3600000).toISOString(), ...more });
  const sentThere = (hours) => said({ tools_used: [{ name: "work_on_computer" }] }, hours), result = said({ notices: [{ kind: "computer_result", text: "" }] });
  check(waitsForResult([sentThere()]) && waitsForResult([sentThere(), result, sentThere()]), "a result may come");
  check(!waitsForResult([said({})]) && !waitsForResult([sentThere(), result]) && !waitsForResult([sentThere(30)]), "nothing more comes");

  // The setting of an agent.
  const { otherComputers } = await import("/ui/remote-watch.js");
  const host = document.createElement("div"), options = {};
  host.replaceChildren(...otherComputers(options, "eva"));
  const choice = $("select", host);
  check($("h2", host).textContent === "Other computers" && choice.value === "work" && options.other_computers === undefined, "the main Eva looks and works");
  choice.value = "look";
  choice.dispatchEvent(new Event("change"));
  check(options.other_computers === "look" && host.textContent.includes("may see what agents do"), "the choice is saved with the agent, and said");
  host.replaceChildren(...otherComputers({}, "agent-reviewer"));
  check($("select", host).value === "off" && host.textContent.includes("does not use your other computers"), "another agent has none by itself");
  window.fetch = real;
  return problems;
})()
