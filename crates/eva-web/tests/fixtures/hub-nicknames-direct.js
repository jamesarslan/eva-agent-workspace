// Clicking "Connection and nicknames" in a computer group's menu opens the Name and nicknames window directly.
(async () => {
  const $ = (sel, root = document) => root.querySelector(sel), $$ = (sel, root = document) => [...root.querySelectorAll(sel)];
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    return probe();
  };
  const base = "/api/local/other-evas", now = new Date().toISOString();
  const overview = { format: "eva-overview-2", version: "0.26.0", web_address: null, made_at: now, needs_you: 0, routines: [], sessions: [],
    agents: [{ id: "eva", name: "Eva" }], left_out: { agents: 0, routines: 0, sessions: 0, others: 0 },
    can: ["look", "work", "chat"], level: "balanced", free_work: false, tools: [], others: [] };
  const box = { name: "gpu-box", id: "demo@192.0.2.10", mention: "a10", nicknames: ["attic"], address: "demo@192.0.2.10",
    system: null, answered_at: now, problem: null, overview, chats: { needs_you: 0, rows: [] } };
  const saved = [];
  const original = window.fetch;
  window.fetch = async (input, opts = {}) => {
    const { pathname, search, origin } = new URL(input, location.href);
    if (origin !== location.origin) throw new Error("external request");
    if (pathname === base + "/gpu-box/names" && opts.method === "PUT") {
      saved.push(JSON.parse(opts.body));
      return Response.json({ nicknames: ["attic", "big one"] });
    }
    if (pathname === base) {
      if (Number(new URLSearchParams(search).get("seen")) === 1) {
        await new Promise((_go, stop) => opts.signal?.addEventListener("abort", () => stop(new DOMException("aborted", "AbortError")), { once: true }));
      }
      return Response.json({ computers: [box], groups: { order: [], folded: [] }, version: 1, ask_again_seconds: 180,
        here: { mark: "m1", rows: [], more: 0, asks: [], archived: false, used: { routines: false, agents: false, build: false } } });
    }
    if (pathname.startsWith(base + "/")) return Response.json(box);
    return original(input, opts);
  };
  try {
    (await import("/ui/other-evas.js")).forgetEva("");
    if (document.body.dataset.rail === "away") {
      $("#chat-threads-btn")?.click();
      await wait(() => document.body.dataset.rail === "over", "drawer open");
    }
    const group = await wait(() => $$(".hub-group").find((g) => g.getAttribute("aria-label") === "gpu-box"), "gpu-box group");
    $('[aria-label="Options for gpu-box"]', group).click();
    const item = await wait(() => $$(".menu-item").find((b) => b.textContent.trim() === "Connection and nicknames"), "menu item");
    const hashBefore = location.hash;
    item.click();
    const dlg = await wait(() => $("dialog[open]"), "Name and nicknames dialog");
    check(location.hash === hashBefore, "should stay on current page, not navigate to " + location.hash);
    const inputs = $$("input", dlg);
    check(inputs.length === 2 && inputs[0].value === "gpu-box" && inputs[1].value === "attic",
      "expected Name and Nicknames inputs, got: " + inputs.map((i) => i.value).join("|"));
    inputs[1].value = "attic, big one";
    $$("button", dlg).find((b) => b.textContent.trim() === "Save").click();
    await wait(() => !$("dialog[open]") && saved.length === 1, "saved nicknames");
    check(JSON.stringify(saved[0]) === '{"nicknames":["attic"," big one"]}', "saved payload: " + JSON.stringify(saved[0]));
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
