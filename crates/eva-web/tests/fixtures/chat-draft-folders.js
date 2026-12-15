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
  const choose = (sel, value) => {
    q(sel).value = value;
    q(sel).dispatchEvent(new Event("change", { bubbles:true }));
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
  const engine = "#chat-composer-engine", profile = "#chat-model-connection", folder = "#chat-composer-project";
  const open = async selector => {
    const mobile = q("#chat-threads-btn").getClientRects().length;
    if (mobile) q("#chat-threads-btn").click();
    const root = mobile ? "#chat-threads-sheet[open]" : ".chat-sidebar";
    await wait(() => q(root + " " + selector), selector);
    const button = q(root + " " + selector);
    check(button.getBoundingClientRect().width > 0, "hidden " + selector);
    button.click();
    await wait(() => !q("#chat-threads-sheet[open]") && q(folder), "composer");
  };
  const start = id => open('.proj-new[id$="-new-' + id + '"]');
  const current = (id, value) => q(folder)?.value === id && q("#chat-input").value === value;
  const first = "Only in Notes", second = "Only in Web", other = "No folder";
  try {
    location.hash = "#/";
    await wait(() => q('#chat-composer-project option[value="p_web"]'), "projects");
    await start("p_notes");
    choose(engine, "omp");
    await wait(() => Array.from(q(profile)?.options || []).some(o => o.value === account), "account");
    choose(profile, account);
    choose("#chat-composer-mode", "plan");
    check(q("#chat-composer-mode").value === "plan", "mode not selected");
    type(first);
    await start("p_web");
    check(current("p_web", "") && q(engine).value !== "omp", "new folder received Notes draft or agent");
    check(q("#chat-composer-mode").value === "chat", "a different project inherited Plan");
    type(second);
    choose(folder, "p_notes");
    check(current("p_web", second) && q(".chat-send-issue"), "replaced a second draft");
    await open('[data-resume-draft="p_notes"]');
    check(current("p_notes", first) && q(engine).value === "omp" && q(profile).value === account,
      "lost folder, account or note");
    check(q("#chat-composer-mode").value === "plan", "Plan was lost");
    await open('.chat-thread-item[data-title="General"]');
    await wait(() => current("", "") && q("#chat-actions-btn"), "general chat");
    type(other);
    await start("p_web");
    check(current("p_web", second), "project button lost web draft");
    type("");
    choose(folder, "p_notes");
    check(current("p_notes", first) && q(profile)?.value === account, "blank switch lost saved folder draft");
    await open('.chat-thread-item[data-title="General"]');
    await wait(() => current("", other), "did not restore existing thread");
    check(!q('[data-resume-draft="p_web"]') && q('[data-resume-draft="p_notes"]'), "stale draft in sidebar");
    check(!q(".chat-sidebar").textContent.includes(first), "draft text exposed in history");
    for (const storage of [localStorage, sessionStorage]) {
      check(!JSON.stringify(storage).includes(first) && !JSON.stringify(storage).includes(second), "stored draft text");
    }
    check(!writes.length, "sent changes");
  } finally { window.fetch = real; }
  return "ok";
})()
