// A small daemon in the page, there before Eva's own code. Like the real one it refuses a message that
// names an older position or older settings of the agent. The test slows its answers and changes the
// settings behind the page's back.
(() => {
  const real = window.fetch;
  const json = (value, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
  const frame = (name, data) => new TextEncoder().encode("event: " + name + "\ndata: " + JSON.stringify(data) + "\n\n");
  const usual = { model: { engine: "", profile: "", model: "", effort: "" }, fallbacks: [], full_projects: [], screen: "off", workers: 4 };
  const daemon = window.daemon = {
    // Null: no settings were ever saved for the agent. `told` is what the page read last.
    eva: { revision: 4, options: usual },
    usual,
    chats: { "th-main": { title: "Apples", rows: [] }, "th-pears": { title: "Pears", rows: [] } },
    posts: [], held: {}, told: undefined, capability: "", asEvent: false, keepOpen: false, live: null, unread: false, threadsRead: 0, nextId: 9000,
    // Answers to this path wait until `go`.
    hold(path) { const one = {}; one.wait = new Promise((done) => { one.go = () => { delete this.held[path]; done(); }; }); this.held[path] = one; },
    add(chat, sender, content, more = {}) {
      const row = { id: this.nextId++, sender, content, turn_outcome: "done", ...(sender === "user" ? { route_engine: "harness" } : { model_used: "demo" }), ...more };
      this.chats[chat].rows.push(row);
      return row;
    },
  };
  const settings = () => daemon.eva ? { eva: { custom: false, archived: false, ...daemon.eva } } : {};
  const hears = [];
  const notify = () => hears.splice(0).forEach((go) => go());
  const list = () => {
    const rows = Object.entries(daemon.chats).map(([id, chat]) => ({
      kind: "chat", agent: "eva", id, title: chat.title, project: "",
      updated: "2026-12-03T10:00:00Z", said: "2026-12-03T10:00:00Z", state: "idle",
    }));
    return {
      mark: rows.map((r) => r.id + ":" + r.title).join(","),
      rows, more: 0, asks: [], archived: false, used: { routines: false, agents: false, build: false },
    };
  };
  const refusal = { error: "The conversation changed. Review the latest messages before sending again.", code: "chat_changed" };
  const stop = () => {
    const { row, page, thread } = daemon.live;
    row.turn_outcome = "stopped";
    daemon.add(thread, "assistant", "Half an ans", { turn_id: row.turn_id, turn_outcome: "stopped" });
    daemon.live = null;
    try { page.close(); } catch { /* The page left. */ }
  };
  const answer = (dot, body, headers, signal) => {
    const chat = daemon.chats[body.thread_id];
    const named = { position: Number(headers.get("X-Eva-Latest-Message-Id")), revision: Number(headers.get("X-Eva-Agent-Revision")) };
    const right = chat && !daemon.live && named.position === (chat.rows.at(-1)?.id ?? 0) && named.revision === (dot === "eva" && daemon.eva?.revision || 0);
    daemon.posts.push({ text: body.message, ...named, access: headers.get("X-Eva-Project-Access"), right });
    if (!right && !daemon.asEvent) return json(refusal, 409);
    return new Response(new ReadableStream({
      start(page) {
        if (!right) { page.enqueue(frame("error", refusal)); return page.close(); }
        const row = daemon.add(body.thread_id, "user", body.message, { turn_id: "turn-" + daemon.nextId, turn_outcome: "running" });
        page.enqueue(frame("started", { turn_id: row.turn_id, message_id: row.id }));
        if (daemon.keepOpen) {
          daemon.live = { row, page, thread: body.thread_id };
          return signal?.addEventListener("abort", () => { try { page.error(new DOMException("left", "AbortError")); } catch { /* closed */ } });
        }
        row.turn_outcome = "done";
        page.enqueue(frame("reply", { reply: daemon.add(body.thread_id, "assistant", "Answer to " + body.message, { turn_id: row.turn_id }) }));
        page.close();
      },
    }), { headers: { "content-type": "text/event-stream" } });
  };
  window.fetch = async (input, init = {}) => {
    const url = new URL(String(input.url || input), location.href);
    // Every agent has the same chats here.
    const dot = url.pathname.match(/^\/api\/dots\/([^/]+)\//)?.[1] || "eva";
    const path = url.pathname.replace("/api/dots/" + dot + "/", ""), reads = (init.method || "GET") === "GET";
    const thread = url.searchParams.get("thread_id");
    await daemon.held[path + (path === "messages" ? ":" + thread : "")]?.wait;
    if (path === "/api/overview" && reads) {
      return json({ ...(await (await real(input, init)).json()), agent_settings: daemon.unread ? null : settings() });
    }
    if (path === "/api/local/other-evas" && reads) {
      await daemon.held["/api/overview"]?.wait;
      const now = list();
      if (url.searchParams.get("seen") === "1" && url.searchParams.get("mine") === now.mark) {
        await new Promise((go, stop) => {
          hears.push(go);
          init.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError")));
        });
      }
      return json({ version: 1, computers: [], left_out: [], groups: { order: [], folded: [] }, ask_again_seconds: 180, here: list() });
    }
    if (path === "/api/agents" && reads) {
      const index = { ...(await (await real(input, init)).json()), agent_settings: settings() };
      if (daemon.capability) index.dots = index.dots.map((dot) => dot.id === "eva" ? { ...dot, capability: daemon.capability } : dot);
      daemon.told = daemon.eva;
      return json(index);
    }
    if (path === "threads" && reads) {
      daemon.threadsRead++;
      return json({ dot_id: dot, has_more: false, threads: Object.entries(daemon.chats).map(([id, chat]) => ({
        id, dot_id: dot, title: chat.title, created_at: "2026-12-03T10:00:00Z", updated_at: "2026-12-03T10:00:00Z" })) });
    }
    if (path === "threads" && init.method === "POST") {
      const id = "th-new-" + daemon.nextId++, { title } = JSON.parse(init.body);
      daemon.chats = { [id]: { title, rows: [] }, ...daemon.chats };
      notify();
      return json({ thread: { id, dot_id: dot, title, project_id: "", created_at: "2026-12-03T10:00:00Z", updated_at: "2026-12-03T10:00:00Z" } }, 201);
    }
    if (path === "messages" && daemon.chats[thread]) {
      return json({ dot_id: dot, thread_id: thread, messages: daemon.chats[thread].rows.map((row) => ({ ...row })) });
    }
    if (path === "stop") { if (daemon.live) stop(); return json({ ok: true }); }
    if (/^chat\/(routed\/)?stream$/.test(path)) return answer(dot, JSON.parse(init.body), new Headers(init.headers), init.signal);
    return real(input, init);
  };
  daemon.add("th-main", "user", "What are apples?");
  daemon.add("th-main", "assistant", "Fruit.");
  daemon.add("th-pears", "user", "What are pears?");
  daemon.add("th-pears", "assistant", "Fruit too.");
  // The first look at the settings hangs, and then the daemon could not read them.
  daemon.unread = true;
  daemon.hold("/api/overview");
  // A first visit also waits for what this computer allows.
  if (location.hash === "#/") daemon.hold("/api/local/work-level");
})();
