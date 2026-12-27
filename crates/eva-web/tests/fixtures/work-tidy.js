// The preview's own sessions, plus made-up work copies and a made-up handover.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const button = (text, root = document) => [...root.querySelectorAll("button")].find(b => b.textContent.trim() === text);
  const writes = [];
  let copies = [
    { id: "ws_a", title: "Fix the total", project_name: "Notes", ended_at: "2026-12-07T10:00:00Z", folder: "/home/user/.eva/worktrees/ws_a", in_use: false, live: false,
      reason: "It has 2 unsaved changes.", changed: ["app.txt", "<img src=x>"], changed_count: 2, ignored: [], ignored_count: 0, rebuilt: ["node_modules/"], rebuilt_count: 1, commits: [], commits_count: 0, size_bytes: 42000000, stamp: "one", state: "kept", why: "It has 2 unsaved changes.", branch: "" },
    { id: "ws_b", title: "Still working", project_name: "Notes", ended_at: null, folder: "/home/user/.eva/worktrees/ws_b", in_use: true, live: true,
      reason: null, changed: [], changed_count: 0, ignored: [], ignored_count: 0, rebuilt: [], rebuilt_count: 0, commits: [], commits_count: 0, size_bytes: 9000000, stamp: "two", state: "in_use", why: "Its session is open.", branch: "" },
    { id: "ws_c", title: "Add a filter", project_name: "Notes", ended_at: "2026-12-08T10:00:00Z", folder: "/home/user/.eva/worktrees/ws_c", in_use: false, live: false,
      reason: null, changed: [], changed_count: 0, ignored: [], ignored_count: 0, rebuilt: [], rebuilt_count: 0, commits: [], commits_count: 0, size_bytes: 3000000, stamp: "three", state: "finished", why: "Everything in it is in main.", branch: "agent/filter" },
  ];
  let removed = [], cleanup = { mode: "ask", days: 7, remove_branch: false };
  const others = [{ id: "", title: "my-copy", project_name: "Notes", folder: "/home/user/my-copy", branch: "mine", state: "other", why: "Eva did not make this copy, so it never removes it." }];
  let changed = true;
  const original = window.fetch;
  window.fetch = async (input, opts = {}) => {
    const { pathname, origin } = new URL(input, location.href);
    if (origin !== location.origin) throw new Error("external request");
    const body = opts.body ? JSON.parse(opts.body) : null;
    if ((opts.method || "GET") !== "GET") writes.push([pathname, body]);
    if (pathname === "/api/local/work-copies") {
      const done = copies.filter(c => c.state === "finished");
      return Response.json({ copies: structuredClone(copies), others, removed, cleanup, total_bytes: copies.reduce((n, c) => n + c.size_bytes, 0),
        finished: { count: done.length, bytes: done.reduce((n, c) => n + c.size_bytes, 0) } });
    }
    if (pathname.endsWith("/work-copies/finished")) return Response.json({ count: 1, bytes: 3000000 });
    if (pathname.endsWith("/work-copies/cleanup")) return Response.json(cleanup = body);
    if (pathname.endsWith("/remove-finished")) {
      const gone = copies.filter(c => body.ids.includes(c.id));
      copies = copies.filter(c => !body.ids.includes(c.id));
      removed = gone.map(c => ({ ...c, tip: "abc", branch_removed: false, removed_at: "2026-12-09T10:00:00Z", can_undo: true }));
      return Response.json({ removed: gone.map(c => ({ id: c.id, text: "Work copy removed." })), kept: [], freed_bytes: 3000000 });
    }
    if (pathname.endsWith("/undo")) {
      copies.push({ ...removed[0], state: "kept", why: "You brought it back, so Eva leaves it to you." });
      removed = [];
      return Response.json({ text: "The work copy is back on its branch agent/filter. Files that were in no commit did not come back." });
    }
    if (pathname.endsWith("/remove")) {
      if (changed) return Response.json({ error: "The folder changed since you looked. Check it again before removing it." }, { status: 409 });
      copies = copies.filter(c => c.id !== "ws_a");
      return Response.json({ ok: true });
    }
    if (pathname.endsWith("/handover")) {
      const notes = body || { goal: "Fix the total", decisions: "", next: "Run the tests" };
      const hidden = notes.goal.includes("hide-me");
      return Response.json({ notes, notes_from: body ? "person" : "first_message", hidden, file_name: "handover-demo.md", ask: "Write a short handover.",
        text: "# Handover: Notes\n\n" + notes.goal.replace("hide-me", "[REDACTED]") + "\n" + notes.decisions });
    }
    return original(input, opts);
  };
  try {
    location.hash = "#/today";
    await wait(() => $(".td-left .work-left"), "What is left on Today");
    const lines = [...$(".td-left .work-left").querySelectorAll("dt")].map(n => n.textContent.replace(/ \(\d+\)/, ""));
    check(lines.join() === "Done,Left,Waiting for you,Next", "four lines: " + lines);
    $(".td-left a").click();
    await wait(() => $('[data-side-section="left"] .work-left'), "What is left in the session");

    // Text that was not scanned yet can never be saved.
    button("Create handover").click();
    await wait(() => $("dialog[open] .agent-export"), "handover preview");
    check(![...$("dialog[open] .studio-sheet-body").childNodes].some(n => n.nodeType === Node.TEXT_NODE), "stray text in the sheet");
    const goal = $("dialog[open] textarea");
    goal.value = "Use hide-me now";
    goal.dispatchEvent(new Event("input"));
    check(button("Save file").disabled, "an unchecked edit can be saved");
    await wait(() => !button("Save file").disabled, "checked edit");
    check($("dialog[open] .agent-export").textContent.includes("[REDACTED]") && $("dialog[open]").textContent.includes("Eva hid text"), "hidden value");
    check($("dialog[open]").scrollWidth <= $("dialog[open]").clientWidth + 1, "handover overflow");
    button("Start a new session with it").click();
    await wait(() => $('dialog[data-work-dialog="launcher"]')?.open, "Work launcher");
    const prompt = $('dialog[data-work-dialog="launcher"] textarea').value;
    check(prompt.includes("# Handover: Notes") && !prompt.includes("hide-me"), "handover in the new draft");
    check(writes.every(([path]) => path.endsWith("/handover")), "a session was started");
    $('dialog[data-work-dialog="launcher"]').close();

    // A sheet closes when the page changes, so let the move finish first.
    await new Promise(resolve => { addEventListener("hashchange", resolve, { once: true }); location.hash = "#/work"; });
    await wait(() => button("Work copies (1 finished)"), "Work copies button");
    button("Work copies (1 finished)").click();
    await wait(() => $('[data-work-copy="ws_a"]'), "list of copies");
    check(!button("Remove", $('[data-work-copy="ws_b"]')), "a copy in use can be removed");
    check(!$('[data-work-copy="ws_a"] img') && $("dialog[open]").textContent.includes("54.0 MB in 3 copies"), "names stay text and sizes add up");
    const before = writes.length;
    button("Remove", $('[data-work-copy="ws_a"]')).click();
    check(writes.length === before && $('[data-work-copy="ws_a"]').textContent.includes("It has 2 unsaved changes. You cannot get back"), "Remove must ask first");
    check($('[data-work-copy="ws_a"]').textContent.includes("Files that tools can make again (1)"), "what goes with the copy is not named");
    button("Keep it").click();
    button("Remove", $('[data-work-copy="ws_a"]')).click();
    button("Remove this copy").click();
    await wait(() => button("Check again"), "changed folder");
    check(writes.at(-1)[1].stamp === "one", "the person removes what they saw");
    changed = false;
    button("Check again").click();
    await wait(() => $('[data-work-copy="ws_a"]') && !button("Check again"), "fresh list");
    button("Remove", $('[data-work-copy="ws_a"]')).click();
    button("Remove this copy").click();
    await wait(() => !$('[data-work-copy="ws_a"]') && $('[data-work-copy="ws_b"]'), "removed copy");

    // A finished copy goes at once, because Undo brings it back.
    check(!button("Remove", $('[data-work-copy="ws_b"]')) && $("dialog[open]").textContent.includes("my-copy"), "copies that stay are named");
    button("Remove finished (1)").click();
    await wait(() => $('[data-removed-copy="ws_c"]'), "removed list");
    check(JSON.stringify(writes.at(-1)[1]) === '{"ids":["ws_c"],"pulls":false}', "only what the person saw as finished");
    check($("dialog[open]").textContent.includes("Freed 3.0 MB"), "what was freed");
    button("Undo", $('[data-removed-copy="ws_c"]')).click();
    await wait(() => $('[data-work-copy="ws_c"][data-state="kept"]'), "copy is back");

    const mode = $('dialog[open] select');
    check(mode.value === "ask" && $(".work-copy-days").hidden, "Ask me is the default");
    mode.value = "auto";
    mode.dispatchEvent(new Event("change"));
    await wait(() => !$(".work-copy-days").hidden, "days for By itself");
    check(cleanup.mode === "auto" && cleanup.days === 7, "saved choice");
    check($("dialog[open]").scrollWidth <= $("dialog[open]").clientWidth + 1, "copies overflow");
    $("dialog[open]").close();
    return "ok";
  } catch (error) {
    return String(error.stack || error);
  } finally {
    window.fetch = original;
  }
})()
