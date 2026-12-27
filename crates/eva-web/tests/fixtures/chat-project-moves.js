// A slow project change holds just that thread. The destination shown by
// the composer must match the one Eva has actually saved before sending.
(async () => {
  const q = s => document.querySelector(s);
  const check = (v, msg) => { if (!v) throw new Error(msg); };
  const wait = async (probe, label) => {
    const until = performance.now() + 4000;
    while (!probe()) {
      if (performance.now() > until) throw new Error(label);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
  };
  const choose = (selector, value) => {
    const el = q(selector);
    el.value = value;
    el.dispatchEvent(new Event("change", { bubbles:true }));
  };
  const folder = "#chat-composer-project", project = () => boxKit.value("chat-composer-project");
  const type = () => {
    q("#chat-input").value = "Keep this draft.";
    q("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
  };
  const real = window.fetch, moves = [], sent = [];
  let release, reject = false;
  window.fetch = async (url, opts = {}) => {
    const method = opts.method || url.method || "GET";
    if (method === "PATCH") {
      moves.push(JSON.parse(opts.body).project_id);
      await new Promise(done => { release = done; });
      if (reject) return Response.json({ error:"That folder is unavailable." }, { status:409 });
    } else if (method !== "GET") {
      sent.push(method);
      return Response.json({}, { status:409 });
    }
    return real(url, opts);
  };
  const paused = () => {
    check(q(folder).disabled && q("#chat-send-btn")?.disabled, "the chat can send during a move");
    check(q("#chat-move-progress") && !q("#chat-actions-btn"), "missing progress or second action");
    check(q("#chat-input")?.value === "Keep this draft.", "draft lost");
    check(q("#chat-plus").disabled, "Work can still be opened");
    q("#chat-input").dispatchEvent(new KeyboardEvent("keydown", { key:"Enter", bubbles: true }));
    q("#chat-send-btn").click();
    check(!sent.length && location.hash === "#/chat/eva/th-main", "started while moving");
  };
  try {
    location.hash = "#/";
    await wait(() => q(folder + ":enabled") && q("#chat-actions-btn"), "starting chat");
    type();
    const before = project();
    const dest = before === "p_web" ? "p_notes" : "p_web";
    await boxKit.pick("chat-composer-project", dest);
    await wait(() => moves.length, "move request");
    paused();
    release();
    await wait(() => project() === dest && !q(folder).disabled, "new project");
    check(q("#chat-input").value === "Keep this draft." && !sent.length, "lost draft after move");
    // Closing a dialog cannot end the server operation that was started in it.
    q("#chat-actions-btn").click();
    [...document.querySelectorAll(".menu-item")].find((b) => b.textContent.trim() === "Move to a project…").click();
    await wait(() => q("#chat-move"), "options of the chat");
    choose("#chat-move", before);
    reject = true;
    q("#chat-move").closest("form").requestSubmit();
    await wait(() => moves.length === 2, "dialog move");
    q("#project-dialog").close();
    paused();
    release();
    await wait(() => project() === dest && !q(folder).disabled && q("#chat-actions-btn"), "rollback");
    check(q("#chat-input").value === "Keep this draft." && !sent.length, "failed move sent or cleared draft");
    check(q(".chat-send-issue") && q(".chat-send-issue").innerText.length, "failed move not reported");
    check(moves[0] === dest && (moves[1] || "") === before, "wrong target");
  } finally { release?.(); window.fetch = real; }
  return "ok";
})()
