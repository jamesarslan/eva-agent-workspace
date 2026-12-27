// Edit an installed skill, review the difference, replace it and undo that.
// The market routes are made up here. Everything else is the real page.
(async () => {
  const $ = (s) => document.querySelector(s);
  const check = (v, why) => { if (!v) throw new Error(innerWidth + "px: " + why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5500;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const top = () => [...document.querySelectorAll("dialog.studio-sheet")].at(-1);
  const closeAll = async () => {
    for (const dialog of document.querySelectorAll("dialog.studio-sheet[open]")) dialog.close();
    await wait(() => !top(), "panels did not close");
  };
  const press = async (text) => (await wait(() => [...(top() || document).querySelectorAll("button")]
    .find(b => b.textContent === text && !b.disabled), "missing button " + text)).click();
  const text = (step) => "---\nname: proof-card\ndescription: Check a card.\n---\nOpen the card.\n" + step + "\nClose the card.\n";
  const skill = (digest) => ({ name: "proof-card", key: "library-" + digest, digest, description: "Check a card.", category: "Your library",
    source: "Local file", link: "", version: "", documents: 1, omitted: null, builtin: false });
  let now = { digest: "a".repeat(64), body: text("Use the blue pen.") }, versions = [];
  const calls = [];
  const answer = (input) => {
    calls.push(input);
    const files = { "SKILL.md": now.body };
    switch (input.op) {
      case "inspect": return { summary: skill(now.digest), files, agents: ["Reviewer"], stamp: "s", versions };
      case "edit": return { summary: skill("b".repeat(64)), files: { "SKILL.md": input.body }, token: "t",
        installed: { digest: now.digest, stamp: "s", agents: ["Reviewer"], files } };
      case "replace":
        versions = [{ id: 7, replaced_at: "2026-12-14T12:00:00Z", source: "Local file", files }];
        now = { digest: "b".repeat(64), body: calls.findLast(c => c.op === "edit").body };
        return { ok: true, summary: skill(now.digest), undo: 7 };
      case "restore":
        now = { digest: "a".repeat(64), body: versions[0].files["SKILL.md"] };
        versions = [];
        return { ok: true, summary: skill(now.digest), undo: 8 };
      case "health": return { capacity: 256, items: [{ name: "proof-card", digest: now.digest, usage: { agents: ["Reviewer"], reads: 3, last: "2026-10-01",
        bytes: 120, unused: true, results: { done: 2, failed: 1, stopped: 0, corrected: 1 } } }] };
      default: throw new Error("unexpected " + input.op);
    }
  };
  const original = window.fetch;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    if (u.pathname !== "/api/market") return original.call(window, url, opts);
    const json = (body) => new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });
    if (opts.method === "POST") return json(answer(JSON.parse(opts.body)));
    const page = await (await original.call(window, url, opts)).json();
    return json({ ...page, skills: [...page.skills, skill(now.digest)] });
  };
  try {
    location.hash = "#/market";
    const open = async () => (await wait(() => [...document.querySelectorAll(".market-card")].find(c => c.innerText.includes("proof-card")), "installed skill")).click();
    await open();
    await press("Edit skill");
    const area = await wait(() => top()?.querySelector("textarea"), "skill editor");
    area.value = text("Use the green pen.");
    await press("Review changes");
    const diff = await wait(() => top()?.querySelector(".text-diff"), "difference");
    check(diff.querySelector(".removed").innerText.includes("blue pen") && diff.querySelector(".added").innerText.includes("green pen"), "wrong difference");
    check(diff.querySelectorAll(".added, .removed").length === 2, "unchanged lines marked as changed");
    const save = [...top().querySelectorAll("button")].find(b => b.textContent === "Replace installed version");
    check(save.disabled && !calls.some(c => c.op === "replace"), "a review is required first");
    check(top().innerText.includes("Reviewer"), "affected agents missing");
    check(top().scrollWidth <= top().clientWidth + 1, "review overflow");
    top().querySelector("input[type=checkbox]").click();
    await press("Replace installed version");
    await wait(() => top()?.innerText.includes("is updated for Reviewer"), "replacement not confirmed");
    check(calls.findLast(c => c.op === "replace").stamp === "s", "agent list not checked");
    await press("Undo");
    await wait(() => calls.some(c => c.op === "restore" && c.version === 7) && !top()?.innerText.includes("is updated"), "undo not sent");

    // The same change again, then back through Earlier versions.
    await closeAll();
    await open();
    await press("Edit skill");
    (await wait(() => top()?.querySelector("textarea"), "skill editor")).value = text("Use the red pen.");
    await press("Review changes");
    (await wait(() => top()?.querySelector("input[type=checkbox]"), "review box")).click();
    await press("Replace installed version");
    await wait(() => top()?.innerText.includes("is updated"), "second replacement");
    await closeAll();
    await open();
    (await wait(() => top()?.querySelector(".market-versions summary"), "earlier versions")).click();
    await press("Compare");
    await wait(() => top().querySelector(".market-versions .added")?.innerText.includes("blue pen"), "comparison");
    await press("Put this version back");
    await wait(() => calls.filter(c => c.op === "restore").length === 2, "restore not sent");
    await closeAll();

    [...document.querySelectorAll("button")].find(b => b.textContent === "Review library").click();
    await wait(() => top()?.innerText.includes("Results: 2 finished · 1 failed · 1 corrected"), "results missing");
    check(top().querySelector(".market-usage-row").innerText.includes("Unused for 60 days"), "unused mark missing");
    top().close();
    return "ok";
  } finally {
    window.fetch = original;
    await closeAll();
    location.hash = "#/settings";
  }
})()
