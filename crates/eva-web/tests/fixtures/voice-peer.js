(async () => {
  const v = voiceKit, { until, must } = v;
  const pane = sel => document.querySelector(".chat-view.there " + sel);
  v.button = () => pane(".box-pick.is-voice");
  v.line = () => pane(".voice-line");
  v.input = () => pane("#there-input");
  v.microphone();
  let tiny = false;
  const real = window.fetch, sent = [], base = "#/there/demo%40192.0.2.10";
  const peer = {
    name: "desk", id: "demo@192.0.2.10", address: "demo@192.0.2.10", nicknames: [],
    answered_at: new Date().toISOString(), problem: null,
    overview: { format: "eva-overview-2", version: "0.28.0", needs_you: 0, agents: [{ id: "eva", name: "Eva" }],
      routines: [], sessions: [], others: [], tools: [], can: ["chat", "work", "look", "chat_place", "chat_attach"] },
    chats: { rows: [], needs_you: 0 },
  };
  window.fetch = async (path, opts = {}) => {
    const url = new URL(path, location.href);
    if (url.pathname === "/api/voice") {
      const status = await (await real(path, opts)).json();
      return Response.json({ ...status, tiny_installed: true });
    }
    if (url.pathname === "/api/voice/takes") tiny = url.searchParams.get("engine") === "tiny";
    if (url.pathname === "/api/local/hub") return Response.json({ ok: true });
    if (url.pathname === "/api/local/other-evas") return Response.json({
      computers: [peer], groups: { order: [], folded: [] }, version: 1, ask_again_seconds: 180,
      here: { mark: "m", rows: [], more: 0, asks: [], archived: false, used: { routines: false, agents: false, build: false } },
    });
    if (!url.pathname.startsWith("/api/local/other-evas/")) return real(path, opts);
    if (!opts.body) return Response.json(peer);
    const body = JSON.parse(opts.body);
    if (body.do === "chat_places") return Response.json({ places: [{ id: "p1", name: "demo-repo", changes: true }], usual: "p1" });
    if (body.do === "chat_read") return body.wait ? new Promise(() => {}) :
      Response.json({ state: "idle", events: [{ number: 7, kind: "answer", text: "Ready." }], number: 7, waiting: [],
        ...(body.with_project ? { project: body.id === "c1" ? "p1" : "", plan: true, changes: body.id === "c1" } : {}) });
    if (body.do === "work_options") return Response.json({ programs: [{ id: "eva", name: "Eva Native" }],
      projects: [{ id: "p1", name: "demo-repo" }], folders: [], presets: [] });
    sent.push(body);
    return Response.json({ session: "c1", number: 0 });
  };
  try {
    await v.server("ready", ["en", "sv", "tr"]);
    (await import("/ui/other-evas.js")).forgetEva("");
    const start = async () => {
      await until(v.shown, "no microphone on the paired computer");
      await v.press();
      await v.spoken(2);
    };
    location.hash = base;
    await start();
    v.line().querySelector(".voice-languages").click();
    const option = document.querySelector('#voice-languages-card [data-entry="tinyasr"]');
    must(option && !tiny, "missing or unexpected TinyASR override");
    option.click();
    v.key("Escape", {}, option);
    await v.press();
    await until(() => v.input().value.includes("one two"), "speech missing in new draft");
    must(!sent.length, "stopping sent the draft");
    v.type(" edited");
    pane("#there-access").click();
    document.querySelector('#there-access-card [data-entry="plan"]').click();
    pane("#there-send").click();
    await until(() => pane(".there-log") && v.shown(), "did not open the new chat");
    must(sent.length === 1 && sent[0].do === "chat_say" && sent[0].id === null && sent[0].plan === true && sent[0].project === "p1" && sent[0].text.includes("edited"), "new draft sent incorrectly");
    await start();
    must(tiny && v.line().textContent.includes("TinyASR"), "TinyASR was not requested for the next recording");
    const previous = v.input();
    location.hash = base + "/chat/c2/eva";
    await until(() => v.input() && v.input() !== previous && !v.listening(), "continued recording");
    await until(async () => (await v.takes()).at(-1).state === "ended", "lost the words when leaving");
    must(!v.input().value && sent.length === 1, "wrong draft after leaving");
    location.hash = base + "/chat/c1/eva";
    await until(() => v.input()?.value.includes("one two"), "lost the original draft");
    v.input().value = "";
    v.input().dispatchEvent(new Event("input", { bubbles: true }));
    await start();
    pane("#there-send").click();
    await until(() => sent.length >= 2, "Send did not wait for the words");
    must(sent.length === 2 && sent[1].id === "c1" && !("plan" in sent[1]) && sent[1].seen_project === "p1" && sent[1].seen_after === 7 && sent[1].text.includes("one two"), "wrong project, thread or duplicate send");
    location.hash = base;
    await until(() => pane(".there-session-option"), "no paired Work choice");
    pane(".there-session-option").click();
    await until(() => pane('select[aria-label="Project"]'), "no project");
    await start();
    await v.press();
    await until(() => v.input().value.includes("one two"), "speech missing in Work");
    must(sent.length === 2, "recording launched Work");
    return "ok";
  } finally {
    localStorage.removeItem("eva.voice.tiny");
    window.fetch = real;
  }
})()
