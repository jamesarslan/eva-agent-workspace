// An unfinished message lives only in this tab. The same assistant can have
// a different draft and choice of account in each project.
(async () => {
  const q = sel => document.querySelector(sel);
  const check = (v, msg) => { if (!v) throw new Error(msg); };
  const wait = async (probe, label) => {
    const until = performance.now() + 4000;
    while (!probe()) {
      if (performance.now() > until) throw new Error(label);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
  };
  const type = text => {
    q("#chat-input").value = text;
    q("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
  };
  const seed = await fetch("/api/preview/shared-model", { method:"POST", body:"{}" }).then(r => r.json());
  const account = seed.model_connections[0].id;
  const real = window.fetch, writes = [];
  window.fetch = (url, opts = {}) => {
    if ((opts.method || url.method || "GET") !== "GET") {
      writes.push(opts.method || url.method);
      return Response.json({}, { status:409 });
    }
    return real(url, opts);
  };
  const folder = "chat-composer-project";
  const mode = () => boxKit.value("chat-composer-mode");
  const open = async (selector, unfold = false) => {
    if (document.body.dataset.rail === "away") {
      q("#chat-threads-btn").click();
      await wait(() => document.body.dataset.rail === "over", "the list");
    }
    if (unfold) {
      await wait(() => q('#one-list [data-key="fold listProjects"]'), "Projects fold");
      const fold = q('#one-list [data-key="fold listProjects"]');
      if (fold.getAttribute("aria-expanded") !== "true") fold.click();
    }
    await wait(() => q("#one-list " + selector), selector);
    const button = q("#one-list " + selector);
    check(button.getBoundingClientRect().width > 0, "hidden " + selector);
    button.click();
    await wait(() => document.body.dataset.rail !== "over" && boxKit.button(folder), "composer");
  };
  const start = id => open('.proj-new[id$="-new-' + id + '"]', true);
  const current = (id, value) => boxKit.value(folder) === id && q("#chat-input").value === value;
  const first = "Only in Notes", second = "Only in Web", other = "No folder";
  try {
    location.hash = "#/";
    await wait(() => q("#chat-composer-project:enabled") && boxKit.agent(), "projects");
    await start("p_notes");
    await boxKit.use("omp", account);
    await boxKit.pick("chat-composer-mode", "plan");
    check(mode() === "plan", "mode not selected");
    type(first);
    await start("p_web");
    check(current("p_web", "") && boxKit.agent() !== "omp", "new folder received Notes draft or agent");
    check(mode() !== "plan", "a different project inherited Plan");
    type(second);
    await boxKit.pick(folder, "p_notes");
    check(current("p_web", second) && q(".chat-send-issue"), "replaced a second draft");
    await open('[data-resume-draft="p_notes"] .chat-thread-item');
    check(current("p_notes", first) && boxKit.agent() === "omp" && boxKit.account() === account,
      "lost folder, account or note");
    check(mode() === "plan", "Plan was lost");
    await open('[data-chat-title="General"] .chat-thread-item');
    await wait(() => current("", "") && q("#chat-actions-btn"), "general chat");
    type(other);
    await start("p_web");
    check(current("p_web", second), "project button lost web draft");
    type("");
    await boxKit.pick(folder, "p_notes");
    check(current("p_notes", first) && boxKit.account() === account, "blank switch lost saved folder draft");
    await open('[data-chat-title="General"] .chat-thread-item');
    await wait(() => current("", other), "did not restore existing thread");
    check(!q('#one-list [data-resume-draft="p_web"]') && q('#one-list [data-resume-draft="p_notes"]'), "stale draft in sidebar");
    check(!q("#rail").textContent.includes(first), "draft text exposed in history");
    for (const storage of [localStorage, sessionStorage]) {
      check(!JSON.stringify(storage).includes(first) && !JSON.stringify(storage).includes(second), "stored draft text");
    }
    check(!writes.length, "sent changes");
  } finally { window.fetch = real; }
  return "ok";
})()
