// Starting a second session in a folder without Git never chooses Separate worktree by itself.
(async () => {
  const q = sel => document.querySelector(sel);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 8000;
    while (!probe()) {
      check(performance.now() < until, why);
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
    if (url.pathname === "/api/local/work-sessions" && (opts.method || "GET") === "GET") {
      const data = await res.json();
      for (const p of data.projects || []) {
        if (p.id === "p_notes") Object.assign(p, { git_branch: null, git_dirty: null, active_sessions: 1, last_profile: null });
        if (p.id === "p_demo") Object.assign(p, { git_branch: "main", git_dirty: false, active_sessions: 1, last_profile: null });
      }
      return Response.json(data);
    }
    return res;
  };
  const chooseProject = (id) => {
    const field = q("#work-launch-project");
    field.value = id;
    field.dispatchEvent(new Event("change", { bubbles: true }));
  };
  try {
    location.hash = "#/work";
    (await wait(() => q('[data-work-launcher="p_notes"]'), "launcher button")).click();
    await wait(() => q("#work-launch-worktree") && q("[data-launcher-submit]:not(:disabled)"), "launcher ready");
    check(!q("#work-launch-worktree").checked, "Separate worktree chosen by itself for folder without Git");
    q("[data-launcher-submit]").click();
    await wait(() => creates.length === 1 && !q("[data-launcher-submit]").disabled, "submit");
    check(creates[0].worktree === false, "sent worktree: true for folder without Git");

    // Switching to a Git repo with an active session chooses Separate worktree.
    chooseProject("p_demo");
    await wait(() => q("#work-launch-project").value === "p_demo", "switched to p_demo");
    check(q("#work-launch-worktree").checked, "Separate worktree not chosen for Git folder with active session");

    // Switching back to the non-Git folder clears Separate worktree.
    chooseProject("p_notes");
    await wait(() => q("#work-launch-project").value === "p_notes", "switched back to p_notes");
    check(!q("#work-launch-worktree").checked, "Separate worktree stayed on when switching to folder without Git");
    return "ok";
  } finally {
    window.fetch = prior;
  }
})()
