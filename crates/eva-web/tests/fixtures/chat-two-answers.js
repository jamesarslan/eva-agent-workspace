(async () => {
  // A small daemon in the page: it goes on answering without a reader, like the real one.
  const q = (s) => document.querySelector(s);
  const check = (ok, message) => { if (!ok) throw Error(message + "\n" + (q(".chat-view")?.innerText || "").slice(-500)); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + "\n" + (q(".chat-view")?.innerText || "").slice(-500));
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const real = window.fetch;
  const chats = {
    "th-main": { title: "Apples", rows: [], live: null, updated: "2026-12-03T10:00:00Z", said: "2026-12-03T10:00:00Z" },
    "th-morning": { title: "Pears", rows: [], live: null, updated: "2026-12-03T10:00:00Z", said: "2026-12-03T10:00:00Z" },
  };
  let nextId = 9000, stops = 0, menus = 0, hold = null, refuse = null;
  const listWaiters = new Set();
  const wakeList = () => { for (const wake of [...listWaiters]) wake(); };
  const here = () => {
    const rows = Object.entries(chats).map(([id, c]) => ({
      kind: "chat", agent: "eva", id, title: c.title, project: "",
      updated: c.live ? "" : c.updated, said: c.said, state: c.live ? "running" : "idle",
    }));
    const mark = rows.map((r) => [r.id, r.state, r.updated].join(":")).join("|");
    return { mark, rows, more: 0, asks: [], archived: false, used: { routines: false, agents: false, build: false } };
  };
  const frame = (name, data) => new TextEncoder().encode("event: " + name + "\ndata: " + JSON.stringify(data) + "\n\n");
  const reader = (signal, start) => new Response(new ReadableStream({
    start(page) {
      signal?.addEventListener("abort", () => { page.closed = true; try { page.error(new DOMException("left", "AbortError")); } catch { /* closed */ } });
      start(page);
    },
  }), { headers: { "content-type": "text/event-stream" } });
  const json = (value) => new Response(JSON.stringify(value), { headers: { "content-type": "application/json" } });
  const each = (chat, name, data) => { for (const page of chat.live.pages) if (!page.closed) page.enqueue(frame(name, data)); };
  const say = (chat, text) => { chat.live.text += text; each(chat, "delta", { delta: text }); };
  const finish = (chat, notices = []) => {
    const { row, text, pages } = chat.live;
    row.turn_outcome = "done";
    const reply = { id: nextId++, sender: "assistant", turn_id: row.turn_id, turn_outcome: "done", content: text, model_used: "demo", notices };
    chat.rows.push(reply);
    each(chat, "reply", { reply });
    for (const page of pages) if (!page.closed) page.close();
    chat.live = null;
    chat.updated = new Date(Date.parse("2026-12-03T10:00:00Z") + nextId * 1000).toISOString();
    wakeList();
  };
  window.fetch = async (input, init = {}) => {
    const url = new URL(String(input.url || input), location.href);
    const path = url.pathname.replace("/api/dots/eva/", "");
    if (path === "/api/local/model-menu") menus++;
    if (url.pathname === "/api/local/other-evas" && (init.method || "GET") === "GET") {
      const seen = url.searchParams.get("seen") || "", mine = url.searchParams.get("mine") || "";
      const answer = () => {
        const now = here(), news = { version: 1 };
        if (now.mark !== mine) news.here = now;
        if (seen !== "1") Object.assign(news, { computers: [], ask_again_seconds: 180 });
        return Object.keys(news).length > 1 ? json(news) : null;
      };
      const immediate = answer();
      if (immediate) return immediate;
      return new Promise((resolve, reject) => {
        const done = (res) => { clearTimeout(timer); listWaiters.delete(check); init.signal?.removeEventListener("abort", aborted); resolve(res); };
        const aborted = () => { clearTimeout(timer); listWaiters.delete(check); reject(new DOMException("aborted", "AbortError")); };
        const check = () => { const res = answer(); if (res) done(res); };
        const timer = setTimeout(() => done(json({ version: 1 })), 25000);
        listWaiters.add(check);
        init.signal?.addEventListener("abort", aborted, { once: true });
      });
    }
    const chat = chats[url.searchParams.get("thread_id")];
    if (path === "threads" && (init.method || "GET") === "GET") {
      return json({ dot_id: "eva", has_more: false, threads: Object.entries(chats).map(([id, c]) => ({
        id, dot_id: "eva", title: c.title, created_at: "2026-12-03T10:00:00Z", updated_at: c.updated, ...(c.live ? { running: true } : {}),
      })) });
    }
    if (path === "messages" && chat) return json({ dot_id: "eva", thread_id: url.searchParams.get("thread_id"), messages: chat.rows.map((r) => ({ ...r })) });
    if (path === "stop") { stops++; return json({ ok: true }); }
    if (path === "chat/live" && chat) {
      return reader(init.signal, (page) => {
        if (!chat.live) { page.enqueue(frame("idle", { running: false })); page.close(); return; }
        page.enqueue(frame("started", { turn_id: chat.live.row.turn_id, message_id: chat.live.row.id }));
        if (chat.live.text) page.enqueue(frame("delta", { delta: chat.live.text }));
        chat.live.pages.add(page);
      });
    }
    if (/^chat\/(routed\/)?stream$/.test(path)) {
      const body = JSON.parse(init.body);
      const target = chats[body.thread_id];
      if (hold) await hold;
      return reader(init.signal, (page) => {
        if (refuse) { page.enqueue(frame("error", refuse)); page.close(); return; }
        const id = nextId++;
        const row = { id, sender: "user", content: body.message, turn_id: "turn-" + id, turn_outcome: "running", route_engine: body.chat_engine };
        target.rows.push(row);
        target.live = { row, text: "", pages: new Set([page]) };
        wakeList();
        page.enqueue(frame("started", { turn_id: row.turn_id, message_id: id }));
      });
    }
    return real(input, init);
  };
  const [apples, pears] = Object.values(chats);
  const item = (title) => q('#one-list .chat-thread-row[data-chat-title="' + title + '"] .chat-thread-item');
  const open = async (title) => {
    item(title).click();
    await wait(() => item(title)?.getAttribute("aria-current") === "true", "open " + title);
  };
  // Like a person: Send can be pressed when the page has checked the account.
  const send = async (text) => {
    const input = q("#chat-input");
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => q("#chat-send-btn:enabled"), "Send for " + text);
    q("#chat-send-btn").click();
  };
  const shown = () => q(".chat-thread").innerText;
  const count = (text) => shown().split(text).length - 1;

  (await import("/ui/other-evas.js")).refreshMine();
  location.hash = "#/settings";
  await wait(() => q("#settings-guide-open"), "settings");
  location.hash = "#/";
  await wait(() => item("Apples") && item("Pears"), "two chats");
  await open("Pears");
  await open("Apples");
  await wait(() => q("#chat-send-btn") && !shown().includes("Loading"), "ready");

  await send("About apples");
  await wait(() => apples.live, "first question");
  say(apples, "apple-one ");
  await wait(() => count("apple-one") === 1, "first text");
  await wait(() => item("Apples")?.dataset.live === "answering", "the open chat is marked as answering");

  // Leave while it answers, and ask something else.
  await open("Pears");
  await wait(() => !q("#chat-stop-btn"), "second chat has no Stop");
  check(count("apple") === 0, "text crossed into the second chat");
  check([...apples.live.pages].every((p) => p.closed) && apples.live, "the page still reads the first answer");
  say(apples, "apple-two ");
  await send("About pears");
  await wait(() => pears.live, "second question");
  say(pears, "pear-one ");
  await wait(() => count("pear-one") === 1, "second text");
  say(apples, "apple-three ");
  check(count("apple") === 0, "a late piece crossed into the second chat");
  await wait(() => item("Apples")?.dataset.live === "answering" && item("Pears")?.dataset.live === "answering", "both are marked");

  // Come back: everything so far, once, with Stop, and it goes on.
  await open("Apples");
  await wait(() => count("apple-three") === 1, "first answer again");
  for (const piece of ["apple-one", "apple-two", "About apples"]) check(count(piece) === 1, piece + " shown " + count(piece) + " times");
  check(count("pear") === 0 && q("#chat-stop-btn"), "clean chat with Stop");
  check(!shown().includes("still working"), "no waiting note under a live answer");
  say(apples, "apple-four");
  await wait(() => count("apple-four") === 1, "it goes on");
  const asked = menus;
  finish(apples, [{ kind: "chat_model:lane:vertex-main", text: "Your next messages go to another model." },
    { kind: "default_model", text: "New chats start with another model." }]);
  await wait(() => !q("#chat-stop-btn") && count("apple-four") === 1, "first answer done");
  check(q("#chat-model-picker").title.includes("gemini-pro"), "a model picked in an answer that was picked up again");
  await wait(() => menus > asked, "a new default is read again");
  await wait(() => count("apple-one") === 1 && !item("Apples")?.dataset.live, "saved once");

  // The other one ends while nobody looks at it.
  finish(pears);
  location.hash = "#/settings";
  await wait(() => q("#settings-guide-open"), "away");
  location.hash = "#/";
  await wait(() => item("Pears")?.dataset.live === "new", "marked as a new answer");
  await open("Pears");
  await wait(() => count("pear-one") === 1 && !item("Pears").dataset.live, "seen");
  check(stops === 0, "leaving a chat stopped it");

  // A question refused after the person moved on is not lost, and neither is what they typed since.
  let release;
  hold = new Promise((done) => { release = done; });
  refuse = { code: "chat_changed", error: "The conversation changed." };
  await send("Please keep me");
  await wait(() => q("#chat-stop-btn"), "sending");
  await open("Apples");
  await open("Pears");
  await wait(() => q("#chat-stop-btn"), "still sending");
  q("#chat-input").value = "And this too";
  q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
  await open("Apples");
  release();
  hold = null;
  await new Promise((done) => setTimeout(done, 60));
  check(!shown().includes("keep me") && !q("#chat-input").value, "the refused question followed the person");
  await open("Pears");
  await wait(() => q("#chat-input").value, "text handed back");
  check(q("#chat-input").value === "Please keep me\n\nAnd this too", "a text was lost: " + q("#chat-input").value);

  // The same when they stay and type on.
  hold = new Promise((done) => { release = done; });
  await send("Keep this one");
  await wait(() => q("#chat-stop-btn"), "sending while they stay");
  q("#chat-input").value = "And more";
  q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
  release();
  hold = null;
  await wait(() => !q("#chat-stop-btn"), "refused while they stay");
  check(q("#chat-input").value === "Keep this one\n\nAnd more", "a text was lost where they stayed: " + q("#chat-input").value);

  // One that is accepted after the person moved on, and seen again before that.
  refuse = null;
  hold = new Promise((done) => { release = done; });
  await send("Second try");
  await wait(() => q("#chat-stop-btn"), "sending again");
  await open("Apples");
  await open("Pears");
  await wait(() => count("Second try") === 1 && q("#chat-stop-btn"), "question still there");
  await open("Apples");
  release();
  hold = null;
  await wait(() => pears.live && [...pears.live.pages].every((p) => p.closed), "saved, then left alone");
  say(pears, "late-pear");
  await open("Pears");
  await wait(() => count("late-pear") === 1 && count("Second try") === 1, "picked up once");

  // Enter while Eva answers keeps the message as the next one, without sending it yet.
  const box = q("#chat-input");
  box.value = "One more thing";
  box.dispatchEvent(new Event("input", { bubbles: true }));
  box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  await wait(() => q(".work-queue-chip")?.innerText.includes("One more thing"), "queued next message");
  check(q("#chat-input").value === "" && count("One more thing") === 0, "the waiting message was sent early or stayed in the box");

  // Stop belongs to the chat on screen and holds the waiting message instead of sending it.
  q("#chat-stop-btn").click();
  await wait(() => stops === 1, "stop");
  await wait(() => !q("#chat-stop-btn") && q('.work-queue-chip[data-queue-held="true"]'), "stopped and held");
  check(q(".work-queue-chip").innerText.includes("One more thing") && count("One more thing") === 0, "the waiting message was lost or auto-sent on stop");
  // The daemon needs a moment to end it. The mark in the list goes away by itself after that.
  finish(pears);
  const end = Date.now() + 14000;
  while (item("Pears").dataset.live === "answering") {
    check(Date.now() < end, "the stopped chat is still marked as answering");
    await new Promise((done) => setTimeout(done, 100));
  }
  window.fetch = real;
  return "ok";
})()
