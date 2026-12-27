// A clean browser visit. The only network requests allowed here are local reads.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("Missing " + why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const field = (sel, text) => {
    $(sel).value = text;
    $(sel).dispatchEvent(new Event("input", { bubbles: true }));
  };
  // An unfinished form has its own way back. Without one, Models links to the page before it.
  const goBack = async (href, back, end, link = "#models-back") => {
    $(href).click();
    await wait(() => $(link), "return link " + back);
    check($(link).getAttribute("href") === back, "wrong return path");
    check(document.querySelectorAll("#models-back, #draft-return").length === 1, "two return links");
    $(link).click();
    await wait(() => $(end), "return from Models");
  };
  const project = { id: "p_notes", name: "Notes", folder: "/work/Notes", shown: true, folder_exists: true };
  const session = { id: "native-idle", project_id: project.id, project_name: project.name,
    harness: "eva", preset: "local", status: "idle", live: true, trust_mode: "strict" };
  const work = "/api/local/work-sessions";
  const report = { native_default_configured: false, native_work_configured: false,
    connection_support: {}, vendor_profiles: [], model_connections: [], default_harnesses: {} };
  const demo = id => ({ id: "shared:" + id, label: id, model: "test-local", ready: true,
    chat_agents: ["harness", "omp"], keyless: true, billing: "Local · test-local" });
  let writes = 0;
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    if (url.origin === location.origin && url.pathname === "/api/agents/readiness" &&
      options.method === "POST" && JSON.parse(options.body).op === "status") {
      return Response.json({ projects: [project], platform:"windows", version:"test", data:true });
    }
    if (url.origin !== location.origin || (options.method || "GET") !== "GET") {
      writes++;
      return Response.json({}, { status: 409 });
    }
    const path = url.pathname;
    if (path === "/api/settings/harness") return Response.json({
      chat_engine: "harness", available_agents: [
        { id: "harness", kind: "native", available: true, ready: true, supports_chat: true },
        { id: "omp", kind: "cli", available: true, ready: true, supports_chat: true },
      ],
    });
    if (path === "/api/local/lanes") return Response.json({ lanes: [] });
    if (path === "/api/local/model-connections") return Response.json(report);
    if (path === "/api/dots/eva/threads") return Response.json({ threads: [] });
    if (path === "/api/dots/eva/messages") return Response.json({ messages: [], dot_id: "eva", thread_id: "" });
    if (path === "/api/local/projects") return Response.json({ projects: [project] });
    if (path === work) return Response.json({ sessions: [session], projects: [project], needs_you: [] });
    if (path === work + "/" + session.id) return Response.json({ session, events: [] });
    if (path === work + "/" + session.id + "/events") {
      return new Response(new ReadableStream(), { headers: { "content-type": "text/event-stream" } });
    }
    if (path === "/api/local/presets") return Response.json({ ...report, device_readiness:true, omp: { installed: false },
      freehand: { installed: false },
      presets: [{ harness: "eva", name: "local", label: "Automatic", ready: report.native_work_configured },
        ...["claude", "codex"].map(harness => ({ harness, name: "default", source: "builtin", ready: false })),
        ...report.model_connections.map(p => ({ harness: "eva", name: "lane:" + p.label, label: p.label, ready: true,
          ...(p.label === "Green" ? { thinking_level: "medium", thinking_levels: ["low", "medium", "high", "default"] } : {}) }))] });
    return original.call(window, target, options);
  };
  try {
    const text = "Keep this draft";
    location.hash = "#/first-steps";
    await wait(() => $("#setup-open-project") && $('[data-setup-destination="chat"][aria-pressed="true"]'), "setup");
    $("#setup-open-project").click();
    await wait(() => boxKit.value("chat-composer-project") === project.id && $("#chat-welcome a.primary"), "project Chat");
    check(!$("#chat-no-model-bar"), "a missing model is said twice");
    field("#chat-input", text);
    check($("#chat-send-btn").disabled, "empty account enabled Send");
    $("#chat-input").form.requestSubmit();
    field("#chat-input", "/today");
    check(!$("#chat-send-btn").disabled, "local shortcut disabled");
    field("#chat-input", text);
    report.model_connections = [demo("Blue"), demo("Green")];
    await goBack("#chat-welcome a.primary", "#/", "#chat-input");
    await wait(() => document.querySelectorAll(".chat-start-choice").length === 2, "both accounts");
    check(!$("#chat-no-model-bar") && !$("#chat-welcome").innerText.includes("Connect a model") &&
      $("#chat-send-btn").disabled && !boxKit.account(), "false invitation or silent choice");
    $(".chat-start-choice").click();
    check(boxKit.account() === "shared:Blue" && !$("#chat-send-btn").disabled &&
      $("#chat-input").value === text && boxKit.value("chat-composer-project") === project.id, "lost project or Chat draft");
    location.hash = "#/work/p/" + project.id;
    const start = '[data-work-start="p_notes"]';
    await wait(() => $(start), "quick start");
    check($(start).textContent.includes("Choose model"), "misleading Start");
    const heading = $(".work-project-heading");
    check(heading.offsetHeight <= Math.ceil(parseFloat(getComputedStyle(heading).lineHeight)) + 1 &&
      document.documentElement.scrollWidth <= innerWidth, "setup split a short project name");
    $(start).click();
    const submit = "[data-launcher-submit]";
    await wait(() => $("#work-launch-preset-uses a"), "launcher link");
    field("#work-launch-prompt", text);
    await wait(() => $(".work-launch-path .check-folder"), "permission check");
    $(".work-launch-path .check-folder").click();
    const sheet = 'dialog[aria-label="Folders and agent screens"]';
    await wait(() => $(sheet + " details[open] select"), "project permissions");
    check($(sheet + " select").value === project.id, "checked a different project");
    $(sheet + " footer button.primary").click();
    await wait(() => !$(sheet), "close permission checks");
    check($("#work-launch-prompt").value === text && !writes, "permission check modified the draft or workspace");
    check($(submit).disabled, "empty order enabled Start");
    $(submit).form.requestSubmit();
    await goBack("#work-launch-preset-uses a", "#/work/p/" + project.id, "#work-launch-prompt", "#draft-return");
    check($("#work-launch-project").value === project.id && $("#work-launch-prompt").value === text &&
      $(submit).disabled, "lost Work draft");
    await wait(() => $(submit)?.getAttribute("aria-busy") === "false", "restoring Work access");
    check($("#work-launch-prompt").value === text && $(submit).disabled, "draft changed after access loaded");
    for (const agent of ["omp", "claude", "codex", "freehand"]) {
      $('[data-harness="' + agent + '"]').click();
      check($(submit).disabled && !$("#work-launch-connection") && $("#work-launch-preset-uses").textContent.includes("not installed") &&
        $("#work-launch-preset-uses a")?.hash === "#/models?tab=agents", "missing CLI offered " + agent);
      $(submit).form.requestSubmit();
    }
    $('[data-harness="eva"]').click();
    const preset = $("#work-launch-preset");
    preset.value = "lane:Green";
    preset.dispatchEvent(new Event("change", { bubbles: true }));
    await wait(() => $(submit)?.getAttribute("aria-busy") === "false", "launcher access still pending");
    check($("#work-launch-preset").value === "lane:Green", "access refresh replaced the explicit preset");
    check(!$(submit).disabled, "explicit preset unavailable");
    const levels = $("#work-launch-thinking");
    check(!levels.closest(".field").hidden && [...levels.options].map(o => o.textContent).join() === "Default (Medium),Low,Medium,High,Model’s own",
      "wrong levels for a local model: " + [...levels.options].map(o => o.textContent));
    $("dialog[open]").close();
    const sessionPath = "#/work/s/" + session.id;
    location.hash = sessionPath;
    const connect = "[data-work-session-banner] a";
    await wait(() => $(connect) && $(".work-status-pill")?.innerText.includes("Needs model"), "session guidance");
    field("#work-composer-input", text);
    check($("[data-composer-send]").disabled && !$(".work-session-view").innerText.includes("session is ready"),
      "session falsely ready");
    report.native_work_configured = true;
    await goBack(connect, sessionPath, "#work-composer-input");
    await wait(() => !$("[data-composer-send]")?.disabled, "session recheck");
    check($("#work-composer-input").value === text && !writes, "lost session draft or started something");
    return "ok";
  } catch (e) {
    return String(e.message || e);
  } finally { window.fetch = original; }
})()
