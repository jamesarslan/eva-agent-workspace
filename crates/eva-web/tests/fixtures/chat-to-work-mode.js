// Continuing a chat with "+" -> "Run as a Work session" takes over the chat's mode
// (Smart, Accept edits, or Allow everything only while the chat has it now).
(async () => {
  const q = sel => document.querySelector(sel);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 8000;
    while (!probe()) {
      check(performance.now() < until, why + " at " + location.hash);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    return probe();
  };
  const prior = window.fetch;
  const creates = [];
  window.fetch = async (path, opts = {}) => {
    const url = new URL(path, location.href);
    check(url.origin === location.origin, "external request");
    if (url.pathname === "/api/local/work-sessions" && opts.method === "POST") {
      creates.push(JSON.parse(opts.body));
      return Response.json({ error: "review only" }, { status: 409 });
    }
    const res = await prior(path, opts);
    if (url.pathname === "/api/local/presets" && (opts.method || "GET") === "GET") {
      const data = await res.json();
      data.native_work_tools = true;
      data.native_default_tools = true;
      data.agent_access = { ...data.agent_access, eva: [
        { id: "read_only", label: "Read only", allowed: true }, ...data.trust_modes,
      ] };
      return Response.json(data);
    }
    return res;
  };
  const ID = "chat-composer-mode";
  const openReview = async (draft, shortcut = false) => {
    q("#chat-input").value = draft;
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => q("#chat-send-btn:enabled"), "composer ready");
    if (shortcut) {
      const button = q("#chat-review-work");
      check(button?.getBoundingClientRect().width > 0 && !button.disabled, "Work shortcut missing");
      button.click();
    } else await boxKit.pick("chat-plus", "work");
    (await wait(() => q('dialog[open] .task-folder[data-project="p_notes"]'), "project picker")).click();
    await wait(() => q("dialog[open] #work-chat-review") && q("[data-launcher-submit]:not(:disabled)"), "review dialog");
  };
  const closeReview = async () => {
    q('dialog[open] [aria-label="Close"]').click();
    await wait(() => location.hash === "#/" && q("#chat-input"), "back in Chat");
  };
  try {
    q("#nav-new").click();
    await wait(() => q("#chat-input") && q("#" + ID), "Chat");

    // 1. Smart stays Smart.
    await wait(() => boxKit.value(ID) === "smart", "starts in Smart: " + boxKit.value(ID));
    await openReview("Work in Smart");
    check(q('input[data-trust="experienced_engineer"]').checked, "Smart chat did not stay Smart");
    check(!q("#work-launch-everything").checked, "Allow everything checked for Smart chat");
    q("[data-launcher-submit]").click();
    await wait(() => creates.length === 1 && !q("[data-launcher-submit]").disabled, "Smart submit");
    check(creates[0].trust_mode === "experienced_engineer" && !creates[0].allow_everything, "Smart payload: " + JSON.stringify(creates[0]));
    await closeReview();

    // 2. Accept edits stays Accept edits.
    await boxKit.pick(ID, "edits");
    await wait(() => boxKit.value(ID) === "edits", "Accept edits");
    await openReview("Work in edits");
    check(q('input[data-trust="edits"]').checked, "Accept edits chat did not stay Accept edits");
    check(!q("#work-launch-everything").checked, "Allow everything checked for Accept edits chat");
    q("[data-launcher-submit]").click();
    await wait(() => creates.length === 2 && !q("[data-launcher-submit]").disabled, "edits submit");
    check(creates[1].trust_mode === "edits" && !creates[1].allow_everything, "edits payload: " + JSON.stringify(creates[1]));
    await closeReview();

    // 3. Allow everything starts as Allow everything when the chat has it now.
    await boxKit.pick(ID, "everything");
    (await wait(() => q('#allow-all-dialog input[data-box="deletes"]'), "Allow everything dialog")).click();
    q("#allow-all-confirm").click();
    await wait(() => boxKit.value(ID) === "everything", "Allow everything active");
    await openReview("Work with everything");
    await wait(() => q("#work-launch-everything")?.checked, "Allow everything not checked in launcher");
    check(q("[data-launcher-submit]").textContent === "Start with everything allowed", "wrong submit label");
    q("[data-launcher-submit]").click();
    await wait(() => creates.length === 3 && !q("[data-launcher-submit]").disabled, "everything submit");
    check(creates[2].session_only === true && creates[2].allow_everything?.in_my_name === false && creates[2].allow_everything?.deletes === true,
      "Allow everything payload: " + JSON.stringify(creates[2]));
    await closeReview();

    // Plan first must override even a previous full grant. Review before sending.
    await boxKit.pick(ID, "plan");
    await wait(() => boxKit.value(ID) === "plan", "Plan first");
    await openReview("Review without changes", true);
    check(q('input[data-trust="read_only"]')?.checked && q("#work-native-tools").checked, "missing Read only");
    check(!q("#work-launch-everything").checked && creates.length === 3, "a review started or inherited full access");
    q("[data-launcher-submit]").click();
    await wait(() => creates.length === 4 && !q("[data-launcher-submit]").disabled, "Read only submit");
    check(creates.every(request => request.session_only === true) && creates[3].trust_mode === "read_only" && creates[3].native_tools && !creates[3].allow_everything,
      "Read only payload: " + JSON.stringify(creates[3]));
    await closeReview();

    // 5. After turning Allow everything off, Work no longer starts in Allow everything.
    await boxKit.pick(ID, "smart");
    await wait(() => boxKit.value(ID) === "smart", "back to Smart");
    await openReview("Work back in Smart");
    check(q('input[data-trust="experienced_engineer"]').checked && !q("#work-launch-everything").checked,
      "Allow everything carried over after turning it off");
    await closeReview();
    return "ok";
  } finally {
    window.fetch = prior;
  }
})()
