// Use the loopback preview's real handlers. Delay only responses already returned
// by the server, so a late answer from another location is deterministic.
(async () => {
  const $ = (s) => document.querySelector(s);
  const check = (v, why) => { if (!v) throw new Error(innerWidth + "px: " + why); };
  const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
  const wait = async (probe, why) => {
    const end = performance.now() + 5500;
    while (!probe()) {
      check(performance.now() < end, why);
      await frame();
    }
  };
  const reach = (node) => {
    check(node && !node.disabled, "control unavailable");
    node.scrollIntoView({ block: "center", behavior: "instant" });
    const r = node.getBoundingClientRect();
    const target = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    check(r.left >= -1 && r.right <= innerWidth + 1 && node.contains(target),
      "covered control " + (node.id || node.localName));
    return node;
  };
  const fit = () => {
    for (const n of [document.documentElement, $("#settings-memory-panel"), $("#memory-recall"),
      $(".memory-add-box"), $(".memory-entries-list")])
      check(n.scrollWidth <= n.clientWidth + 1, "overflow in " + (n.id || n.className));
  };
  const change = (node, value) => {
    reach(node).value = value;
    node.dispatchEvent(new Event(node.matches("select") ? "change" : "input", { bubbles: true }));
  };
  const original = window.fetch;
  const writes = [];
  let pending;
  const hold = (match) => {
    let release;
    const promise = new Promise(resolve => { release = resolve; });
    pending = { match, promise, release, arrived: false };
    return async () => {
      check(pending.arrived, "expected delayed response");
      pending = null;
      release();
      await frame();
      await frame();
    };
  };
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    check(u.origin === location.origin, "unexpected origin");
    const path = decodeURIComponent(u.pathname);
    const method = opts.method || "GET";
    if (method === "PUT" && path.endsWith("/consolidation")) writes.push([path, JSON.parse(opts.body).enabled]);
    const delay = method === "GET" && pending?.match(path, u.searchParams) ? pending : null;
    const reply = await original.call(window, url, opts);
    if (delay) {
      await reply.clone().text();
      delay.arrived = true;
      await delay.promise;
    }
    return reply;
  };
  const picker = () => $("#memory-location");
  const title = () => $(".memory-add-box input");
  const body = () => $(".memory-add-box textarea");
  const kind = () => $(".memory-add-box select");
  const search = () => $('#settings-memory-panel input[type="search"]');
  const list = () => $(".memory-entries-list");
  const count = () => list().querySelectorAll("article").length;
  const more = () => [...list().querySelectorAll("button")].find(b => b.textContent === "Show more");
  const toggle = () => $("#memory-group-marked");
  const open = () => reach($("#memory-recall summary")).click();
  const compose = () => $("#memory-compose");
  const add = async () => {
    check(!compose().open && count() > 0, "saved notes should come before the empty editor");
    reach($("#memory-compose summary")).click();
    await wait(() => compose().open && body().getClientRects().length, "note editor did not open");
  };
  const select = async (id, size) => {
    change(picker(), id);
    await wait(() => picker().value === id && count() === size, "location did not load");
    check(!$("#memory-recall").open && !search().value, "old search or preview persisted");
  };
  const ready = async (enabled, summary) => {
    await wait(() => toggle()?.checked === enabled && !toggle().disabled &&
      $("#memory-recall").innerText.includes(summary), "preview " + summary);
    fit();
  };
  try {
    await wait(() => picker(), "initial locations");
    location.hash = "#/";
    await wait(() => !picker(), "leave Settings");
    check((await fetch("/api/preview/memory", { method:"POST", body:"{}" })).ok, "seed failed");
    location.hash = "#/settings";
    await wait(() => $("#settings-cat-memory"), "Settings");
    reach($("#settings-cat-memory")).click();
    await wait(() => picker()?.options.length === 3, "missing folder choices");
    const option = name => [...picker().options].find(o => o.textContent.endsWith(name)).value;
    const a = option("Lantern Room"), b = option("Kite");
    const path = "/api/local/memory/scopes/" + a + "/consolidation";
    await select(a, 3);
    await add();
    change(title(), "Lantern draft");
    change(body(), "Check the frame.");
    change(kind(), "procedure");
    open();
    await ready(false, "3 eligible lines · 2");
    check($(".memory-preview-row").innerText.includes("sunlight") && !writes.length, "preview changed the setting");
    reach(toggle()).click();
    await ready(true, "3 eligible lines · 2");
    await wait(() => count() === 3, "grouping hid a saved note");
    check(body().value === "Check the frame." && kind().value === "procedure", "save lost draft");

    const closed = new Promise(resolve => $("#memory-recall").addEventListener("toggle", resolve, { once: true }));
    open();
    await closed;
    const releasePreview = hold(p => p === path);
    open();
    await wait(() => pending.arrived, "folder preview was not requested");
    await select(b, 50);
    check(!title().value && !body().value && kind().value === "decision", "folder draft leaked");
    await add();
    change(body(), "Kite draft");
    open();
    await ready(false, "2 eligible lines · 1");
    await releasePreview();
    check(!toggle().checked && !$("#memory-recall").innerText.includes("sunlight") &&
      $(".memory-preview-row").innerText.includes("balance"), "late preview replaced current folder");

    const releasePage = hold((p,q) => p.endsWith("/entries") && q.get("offset") === "50");
    reach(more()).click();
    await wait(() => pending.arrived, "second page was not requested");
    await select(a, 3);
    await releasePage();
    check(compose().open && count() === 3 && !list().innerText.includes("Kite") && title().value === "Lantern draft" &&
      body().value === "Check the frame." && kind().value === "procedure", "late page replaced list or draft");
    open();
    await ready(true, "3 eligible lines · 2");
    reach(toggle()).click();
    await ready(false, "3 eligible lines · 2");
    check(JSON.stringify(writes) === JSON.stringify([[path,true],[path,false]]), "unexpected grouping writes");

    const vote = label => {
      const card = [...list().querySelectorAll("article")].find(n => n.querySelector("p").textContent === "Check  sunlight.");
      return [...card.querySelectorAll("button")].find(n => n.innerText === label);
    };
    await wait(() => count() === 3, "originals after restore");
    reach(vote("Unhelpful 0")).click();
    await ready(false, "No repeated lines among eligible notes.");
    await wait(() => count() === 3 && vote("Unhelpful 1"), "rating did not update");
    check(vote("Unhelpful 1").closest("article").innerText.includes("Skipped in recall"), "exclusion not explained");
    check(!$(".memory-preview-row") && title().value === "Lantern draft", "rejected copy remains or draft lost");
    reach(vote("Helpful 0")).click();
    await ready(false, "3 eligible lines · 2");
    await wait(() => count() === 3 && vote("Helpful 1"), "rating did not recover");
    check(!list().innerText.includes("Skipped in recall"), "restored note still labelled as skipped");

    await select(b, 50);
    check(body().value === "Kite draft", "wrong draft after return");
    reach(more()).click();
    await wait(() => count() === 57 && !more(), "second page missing");
    check(new Set([...list().querySelectorAll("strong")].map(n => n.innerText)).size === 56, "missing unique manual notes");
    fit();
    const releaseSearch = hold((p,q) => p.endsWith("/entries") && q.get("q") === "Manual 37");
    change(search(), "Manual 37");
    await wait(() => pending.arrived, "search was not requested");
    change(search(), "7 Manual");
    await wait(() => count() === 1 && list().querySelector("strong").innerText === "Manual 7", "word search");
    await releaseSearch();
    check(count() === 1 && list().querySelector("strong").innerText === "Manual 7" &&
      body().value === "Kite draft" && !more(), "late search changed the results");
    fit();
    return "ok";
  } finally {
    pending?.release();
    window.fetch = original;
  }
})()
