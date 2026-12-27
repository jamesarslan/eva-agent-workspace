// Real renderer and API client, with an in-page loopback fixture. Nothing is sent to an agent.
(async () => {
  const { createTrialChat } = await import("/ui/trial-chat.js");
  const { renderChat } = await import("/ui/view-chat.js");
  const { fetchHealth, clearToken } = await import("/ui/api.js");
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 3000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const health = { trial: true, trial_file_id: "b".repeat(32), bind: location.host,
    bearer_auth_enforced: true, features: ["look", "projects", "offline_checks"] };
  const project = { id: "one", name: "Demo", folder: "/home/user/work/demo", shown: true, folder_exists: true };
  const other = { ...project, id: "two", folder: "/home/user/work/other" };
  let context = { health, composer: "draft", projectId: project.id, projects: [project, other] };
  const practice = createTrialChat(() => context);
  const host = document.createElement("main");
  // Mount in the page, spanning the former navigation and content columns.
  host.style.gridColumn = "1 / -1";
  document.body.replaceChildren(host);
  const $ = sel => host.querySelector(sel);
  const draw = (props = {}) => renderChat(host, {
    activeDotId: "eva", dots: [], threads: [], messages: [], approvals: [], draft: "",
    newDraft: true, projects: context.projects, newChatProjectId: context.projectId,
    showFirstRunWelcome: true, trialPractice: practice, ...props,
  });
  const sample = { folder: project.folder, schema_version: 1,
    languages: [{ name: "JavaScript" }, { name: "private-name" }],
    limits: { hit: false, files_seen: 7, max_files: 5000, not_looked_at: [] },
    size: { largest_files: [{ path: "private-name.glb" }] },
    proposed_check: { commands: ["npm test"] } };
  let report = sample, saved = [project, other], actual = project.folder;
  let look = 0, reads = 0, runs = 0, unexpected = 0, resume, hold = false;
  const original = window.fetch;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    if (u.origin === location.origin && opts.method === "GET") {
      if (u.pathname === "/api/health") return Response.json(health);
      // The start page of a chat that has a model looks for things to go on with.
      if (["/api/today", "/api/local/work-sessions", "/api/routines/custom"].includes(u.pathname)) return Response.json({});
      // The message box asks whether anybody can write speech down. Here nobody can.
      if (u.pathname === "/api/voice") return Response.json({ ready: false });
      if (u.pathname === "/api/local/projects") { reads++; return Response.json({ projects: saved }); }
      if (u.pathname === "/api/local/folders" && u.searchParams.get("path") === project.folder &&
          !u.searchParams.has("machine")) return Response.json({ path: actual, parent: "/home/user/work" });
      if (u.pathname === "/api/local/look" && u.searchParams.get("folder") === project.folder) {
        look++;
        if (hold) await new Promise(resolve => { resume = resolve; });
        return Response.json(report);
      }
    } else if (u.origin === location.origin && u.pathname === "/api/local/offline-checks" &&
        opts.method === "POST" && opts.body === "{}") {
      runs++;
      return Response.json({ offline: true, elapsed_ms: 9, checks: ["edit_timeout", "deferred_write", "folder_memory"]
        .map(id => ({ id, passed: true })) });
    }
    unexpected++;
    throw new Error("unexpected request");
  };
  try {
    await fetchHealth();
    for (const change of [{ trial: false }, { bind: "other" }, { trial_file_id: "" },
      { bearer_auth_enforced: false }, { features: ["projects"] }]) {
      context.health = { ...health, ...change };
      check(!practice.panel(), "ordinary or incompatible host");
    }
    context.health = health;
    for (const change of [{ shown: false }, { folder_exists: false }, { folder: "../other" },
      { machine: "paired" }, { folder: "//outside/share" }]) {
      context.projects = [{ ...project, ...change }];
      check(!practice.panel(), "ineligible project");
    }
    context.projects = [project, other];
    for (const change of [{ activeThreadId: "existing", newDraft: false },
      { messages: [{ sender: "user", content: "already sent" }] }, { chatConnection: "review" },
      { lanesData: { lanes: [{ reachable: true }] } }]) {
      draw(change);
      check(!$("#trial-chat"), "covered an active conversation or ready account");
    }
    draw();
    check($("#trial-inspect") && !$("#trial-chat").closest("[role=log]") &&
      $("#trial-chat a").hash === "#/models" && !reads && !look && !runs, "unexpected initial state");
    const inspect = async () => {
      $("#trial-inspect").click();
      await wait(() => !$("#trial-inspect").disabled, "inspector stayed busy");
      return $("#trial-chat").innerText;
    };
    const full = await inspect();
    check(look === 1 && reads === 2 && full.includes("7 files inspected") && full.includes("GLB") &&
      full.includes("npm test") && full.includes("not run") && !full.includes("private-name") &&
      !full.includes(project.folder), "project summary was incomplete or disclosed a path");
    report = { ...sample, limits: { ...sample.limits, hit: true }, proposed_check: { commands: ["private-script"] } };
    const partial = await inspect();
    check(partial.includes("Partial scan") && !partial.includes("private-script"), "unchecked command or partial scan");
    const box = $("#trial-chat");
    check(box.scrollWidth <= box.clientWidth + 1 && box.getBoundingClientRect().right <= innerWidth + 1,
      "overflow " + [innerWidth, box.scrollWidth, box.clientWidth, box.getBoundingClientRect().right]);
    if (innerWidth <= 390) check($("#trial-inspect").offsetHeight >= 44 && box.querySelector("a").offsetHeight >= 44,
      "small tap target");
    saved = [other];
    check((await inspect()).includes("Could not verify") && look === 2, "substituted same-name project");
    saved = [project];
    actual = other.folder;
    check((await inspect()).includes("Could not verify") && look === 2, "followed redirected folder");
    actual = project.folder;
    report = { ...sample, folder: other.folder };
    check((await inspect()).includes("Could not verify"), "accepted another folder's answer");
    report = sample;
    hold = true;
    $("#trial-inspect").click();
    $("#trial-inspect").click();
    await wait(() => resume, "pending inspection");
    check(look === 4, "duplicate inspection");
    context.projectId = other.id;
    draw();
    context.projectId = project.id;
    draw();
    resume();
    await new Promise(resolve => requestAnimationFrame(resolve));
    check(!$(".trial-chat-result") && !$("#trial-inspect").disabled, "restored a stale result on return");
    resume = null;
    $("#trial-inspect").click();
    await wait(() => resume, "pending sign-out");
    clearToken();
    resume();
    await new Promise(resolve => requestAnimationFrame(resolve));
    check(!$(".trial-chat-result"), "showed a result after the session changed");
    context.projectId = "";
    draw();
    check(!$("#trial-inspect") && !runs, "automatic practice");
    $("#run-offline-checks").click();
    await wait(() => $(".offline-result").textContent.includes("3 of 3 passed"), "offline results");
    check(runs === 1 && !unexpected, "unexpected write or network request");
    return "ok";
  } finally { window.fetch = original; }
})()
