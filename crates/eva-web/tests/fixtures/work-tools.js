// Exercise the ordinary local preview, including its project and memory handlers.
(async () => {
  const $ = (s) => document.querySelector(s);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5500;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const fit = (...nodes) => {
    for (const n of [document.documentElement, ...nodes]) {
      check(n.scrollWidth <= n.clientWidth + 1, "overflow in " + (n.id || n.className));
    }
  };

  const sent = [], visits = [];
  let submissions = 0, resumes = 0, continued = "";
  const revoked = "Access to the selected OMP tools changed. Review Plugins and start a new Work session.";
  const code = "omp_plugins_unavailable";
  let release, hold, single = false, missing = [];
  const original = window.fetch;
  const path = "/api/local/work-sessions";
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    if (u.origin !== location.origin) throw new Error("external request");
    if (u.pathname === path + "/omp-plugins") {
      visits.push(u.search);
      if (hold) await hold;
      if (single) return Response.json({ accounts: [
        {id:"account-0", label:"Studio 0", service:"demo", tools:["inspect_4"]},
      ] });
      return Response.json({ accounts: Array.from({length:5}, (_, i) => ({
          id: "account-" + i, label: "Studio " + i, service: "demo", read_only: i === 1,
          tools: Array.from({length:i ? 1:25}, (_, j) => "inspect_" + j)
        })).filter(a => !missing.includes(a.id)) });
    }
    if (u.pathname === path && opts.method === "POST") {
      sent.push(JSON.parse(opts.body));
      return Response.json({error:"Review the choices again."}, {status:409});
    }
    if (u.pathname.startsWith(path + "/ws_revoked")) {
      const id = "ws_revoked";
      if (u.pathname.endsWith("/events")) {
        // The rejected input must also recover when the status stream is delayed.
        return new Response(new ReadableStream({start(c) {
          opts.signal?.addEventListener("abort", () => c.close(), {once:true});
        }}), {headers:{"Content-Type":"text/event-stream"}});
      }
      if (u.pathname.endsWith("/input")) {
        submissions++;
        return Response.json({code,error:revoked}, {status:409});
      }
      if (u.pathname.endsWith("/resume")) {
        if (++resumes === 1) return Response.json({error:"Synthetic retry."}, {status:409});
        return Response.json({session:{id,status:"idle",live:true}});
      }
      const stopped = submissions > 0 && resumes < 2;
      const failure = {status:"failed",last_error_code:code,last_error:revoked};
      const events = [{seq:1,kind:"session_status",payload:{status:"idle"}}];
      if (submissions) events.push({seq:2,kind:"error",payload:{message:revoked}},
        {seq:3,kind:"session_status",payload:failure});
      if (resumes >= 2) events.push({seq:4,kind:"session_status",payload:{status:"starting"}},
        {seq:5,kind:"session_status",payload:{status:"idle"}});
      return Response.json({
        session:{id,title:id,harness:"omp",trust_mode:"strict",project_name:id,project_id:sent[0].project_id,
          model_connection:"shared:studio-router",live:!stopped,resumable:stopped,
          ...(stopped ? failure : {status:"idle"})},
        events, events_first_seq:1, events_last_seq:events.length,
      });
    }
    if (u.pathname.startsWith(path + "/ws_model_gone")) {
      const id = "ws_model_gone";
      if (u.pathname.endsWith("/events")) {
        return new Response(new ReadableStream({start(c) {
          opts.signal?.addEventListener("abort", () => c.close(), {once:true});
        }}), {headers:{"Content-Type":"text/event-stream"}});
      }
      if (u.pathname.endsWith("/resume")) {
        continued = JSON.parse(opts.body).omp_primary?.selector || "none";
        return Response.json({session:{id,status:"idle",live:true}});
      }
      const failure = {status:"failed", last_error_code:"omp_model_missing", last_error:"OMP no longer lists this model."};
      const events = [{seq:1,kind:"status",payload:{state:"retrying",text:"Try 1"}},
        {seq:2,kind:"status",payload:{state:"retrying",text:"Try 2"}},
        {seq:3,kind:"status",payload:{state:"setStatus",key:"build",text:"Building 1"}},
        {seq:4,kind:"status",payload:{state:"setStatus",key:"build",text:"Building 2"}},
        {seq:5,kind:"status",payload:{state:"setStatus",key:"test",text:"Testing now"}},
        {seq:6,kind:"status",payload:{state:"info",text:"A note"}},
        {seq:7,kind:"status",payload:{state:"setStatus",key:"test",text:""}},
        {seq:8,kind:"session_status",payload:failure},
        // The person tried once more, and OMP still does not have the model.
        {seq:9,kind:"session_status",payload:{status:"starting"}},
        {seq:10,kind:"error",payload:{message:failure.last_error}},
        {seq:11,kind:"session_status",payload:failure}];
      if (continued) events.push({seq:12,kind:"session_status",payload:{status:"starting"}},
        {seq:13,kind:"session_status",payload:{status:"idle"}});
      return Response.json({
        session:{id,title:id,harness:"omp",trust_mode:"strict",project_name:id,project_id:sent[0].project_id,
          live:!!continued,resumable:!continued,...(continued ? {status:"idle"} : failure)},
        events, events_first_seq:1, events_last_seq:events.length,
        pending_approvals: continued ? [
          {request_id:"many",tool_name:"read",summary:"Read a.txt and 1 more",path:"a.txt",detail:"Path: a.txt; /elsewhere/b.txt"},
        ] : [],
      });
    }
    if (u.pathname.startsWith(path + "/ws_launch_")) {
      const id = u.pathname.split("/").pop();
      const launch = id === "ws_launch_new" ? {
        tools: ["eva_demo_1__inspect_4", "eva_demo_2__inspect_4", "eva_demo_2__" + "x".repeat(52)],
        labels: ["Daily", "Studio <One>"],
      } : id === "ws_launch_old" ? { tools:["mcp__demo_1__legacy"] } : undefined;
      return Response.json({
        session:{id, title:id, harness:"omp", status:"ended", live:false, trust_mode:"strict",
          model_connection:"shared:studio-router", project_name:id, omp_plugin_launch:launch},
        events_has_more_before:true, events_first_seq:901, events_last_seq:902,
        events:[...(id === "ws_launch_none" ? [{session_id:id, seq:900, kind:"status", payload:{
            state:"routing", text:"Using demo", model:"demo", context:"32,768 tokens, as the server reports",
            thinking:"Medium, picked by Eva from the levels the server takes"}}] : []),
          {session_id:id, seq:901, kind:"user_message", payload:{text:"Recent question"}},
          {session_id:id, seq:902, kind:"tool_start", payload:{tool_call_id:"c", tool_name:"eva_demo_2__inspect_4", args:{}}}],
      });
    }
    return original.call(window, url, opts);
  };
  try {
    await fetch("/api/preview/shared-model", {method:"POST",body:"{}"});
    location.hash = "#/first-steps";
    const agent = '[data-first-steps-engine="omp"]';
    await wait(() => $(agent) && $("#setup-project"), "agent picker did not load");
    $(agent).click();
    await wait(() => $(agent)?.getAttribute("aria-pressed") === "true" && !$("#setup-project")?.disabled, "agent preference");
    $("#setup-mode-work").click();
    $("#setup-project").click();
    await wait(() => $("#proj-create"), "folder picker");
    $("#proj-create").click();
    const name = $("#proj-child-name");
    name.value = "test-studio";
    name.dispatchEvent(new Event("input",{bubbles:true}));
    name.closest("form").requestSubmit();
    const submit = () => $("[data-launcher-submit]");
    const box = () => $("#work-launch-plugins");
    const toggle = () => box().querySelector("summary").click();
    const options = () => [...box().querySelectorAll('input[type="checkbox"]')];
    const action = text => [...box().querySelectorAll("button")].find(b => b.textContent === text).click();
    await wait(() => box() && !box().hidden && !submit()?.disabled, "tools unavailable");
    const project = $("#work-launch-project").value;
    check(visits.length === 0 && !box().open, "silent lookup");
    hold = new Promise(r=> {release = r;});
    toggle();
    await wait(() => visits.length === 1, "tools not requested");
    check(visits[0] === "?project_id="+encodeURIComponent(project), "wrong project query");
    $("#work-launch-worktree").click();
    release();
    hold = null;
    toggle();
    await wait(() => box().innerText.includes("worktree"), "worktree conflict missing");
    check(options().length===0 && visits.length===1, "stale tools");
    $("#work-launch-worktree").click();
    toggle();
    await wait(() => options().length===29, "tools missing");
    check(box().innerText.includes("29 tools listed for 5 accounts") &&
      box().innerText.includes("up to 24 tools across 4 accounts"), "listing confused with limits");
    fit(box(),box().querySelector(".work-plugins-list"),box().closest(".dialog-body"));
    check(!options().some(o=>o.checked), "silent permission");
    options().slice(0,24).forEach(o=>o.click());
    check(options()[24].disabled && !options()[2].disabled, "tool cap");
    action("Clear selection");
    options()[0].click();
    options().slice(25,28).forEach(o=>o.click());
    check(options()[28].disabled && !options()[1].disabled,"account cap");
    check(box().querySelector("summary").innerText.includes("4 plugin tools selected · 4 accounts"),
      "wrong selected tool and account counts");
    // Every change checks the picks again. A tool that is no longer listed is named, never kept.
    missing = ["account-3"];
    action("Refresh");
    await wait(() => options().length===28 && visits.length===3, "refresh");
    check(options().filter(o=>o.checked).length===3 && !options().some(o=>o.checked && o.dataset.account==="account-3"),
      "refresh lost the picks or kept an outdated one");
    check(box().innerText.includes("Studio 3 · demo: inspect_0 is no longer shared with OMP") &&
      box().querySelector("summary").innerText.includes("3 plugin tools selected · 3 accounts · 1 removed"), "removed a tool without a word");
    missing = [];
    options().filter(o=>o.checked && o.dataset.account!=="account-0").forEach(o=>o.click());
    options()[0].click();
    options()[4].click();
    $("#work-launch-worktree").click();
    check(box().querySelector("summary").innerText.includes("1 plugin tool paused") && !options().length, "worktree hid the paused tool");
    $("#work-launch-worktree").click();
    await wait(() => options().length===29 && options()[4].checked, "tools after the worktree change");
    check(!box().open, "a change opened the list");
    $('[data-harness="codex"]').click();
    check(box().hidden && !options().length, "other agent kept tools");
    $('[data-harness="omp"]').click();
    await wait(() => box() && !box().hidden && !submit()?.disabled, "return to OMP");
    await wait(() => options().length===29, "not checked again");
    check(options().filter(o=>o.checked).length===1 && options()[4].checked, "agent switch lost or added tools");
    check(box().querySelector("summary").innerText.includes("1 plugin tool"), "selection hidden");
    submit().click();
    await wait(() => sent.length===1 && !submit()?.disabled, "launch");
    check($("#work-launch-connection-hint")?.textContent.includes("high effort"), "launcher effort");
    check(sent[0].harness==="omp" && sent[0].project_id===project && sent[0].model_connection==="shared:studio-router", "changed project or model");
    check(JSON.stringify(sent[0].omp_plugins)===JSON.stringify([{account_id:"account-0",tools:["inspect_4"]}]),"incorrect tools");
    toggle();
    action("Clear selection");
    submit().click();
    await wait(() => sent.length===2 && !submit()?.disabled, "launch without tools");
    check(!("omp_plugins" in sent[1]), "included tools for opt-out");
    single = true;
    action("Refresh");
    await wait(() => options().length===1, "single-account refresh");
    check(box().innerText.includes("1 tool listed for 1 account.") && !box().innerText.includes("24 tools"),
      "one eligible tool should not imply more are available");
    box().closest("dialog").close();
    const lookups = visits.length;
    const panel = '[data-side-section="info"]';
    const launch = () => $(panel + " .work-plugin-launch");
    for (const suffix of ["new", "old", "none"]) {
      const id = "ws_launch_" + suffix;
      location.hash = "#/work/s/" + id;
      await wait(() => $(panel)?.textContent.includes(id), "session " + id);
      if (innerWidth < 1180) {
        $('[data-work-drawer-toggle="true"]').click();
        await wait(() => $('.work-session-layout[data-drawer-open="true"]'), "session details drawer");
      }
      await wait(() => $(panel)?.textContent.includes("high effort"), "Work account effort");
      if (suffix === "none") {
        check(!launch(), "another session inherited plugin names");
        check($(panel).textContent.includes("Working context32,768 tokens, as the server reports"),
          "the details do not say how much text the model gets");
        check($(panel).textContent.includes("ThinkingMedium, picked by Eva from the levels the server takes"),
          "the details do not say how hard the model thinks and who chose it");
        continue;
      }
      check(!$(panel).textContent.includes("Working context"), "a size that nobody reported");
      const text = launch()?.innerText || "";
      check(text.includes("Plugin tools at launch") && text.includes("does not restore"), "historical scope absent");
      if (suffix === "new") {
        check(text.includes("Daily · demo") && text.includes("Studio <One> · demo") &&
          text.split("inspect_4").length === 3 && text.includes("x".repeat(51)) &&
          !text.includes("eva_demo") && !text.includes("mcp__") && !launch().querySelector("one"), "wrong account or tool names");
        check($("[data-work-timeline]").textContent.includes("inspect_4 on Studio <One>") &&
          !$("[data-work-timeline]").textContent.includes("eva demo"), "the activity shows an internal tool name");
      } else {
        check(text.includes("mcp__demo_1__legacy") && !text.includes("Daily"), "guessed a label for old history");
      }
      fit($(panel), launch());
    }
    check(visits.length === lookups, "historical display probed current plugins");
    location.hash = "#/work/s/ws_revoked";
    await wait(() => $(panel)?.textContent.includes("ws_revoked"), "live session");
    const input = $("#work-composer-input"), send = () => $("[data-composer-send]");
    const resume = () => $("[data-session-resume]"), error = () => $("[data-composer-error]");
    const history = () => $("[data-work-timeline]").textContent;
    const draft = "Keep this unsent draft";
    input.value = draft;
    input.dispatchEvent(new Event("input", {bubbles:true}));
    await wait(() => !send().disabled, "session never ready");
    send().click();
    await wait(() => resume() && !resume().disabled, "no recovery action on revoked input");
    const banner = $('[data-banner-kind="failed"]');
    check(banner.textContent.includes("Plugin access changed") &&
      banner.textContent.includes("without plugin tools") && !banner.textContent.includes("Manage connection"),
      "wrong explanation for revoked access");
    check(history().includes("because plugin access changed") && !history().includes("unexpectedly") &&
      !history().includes(revoked), "unexpected or duplicate failure in history");
    resume().click();
    await wait(() => $(".work-banner-error")?.textContent.includes("Synthetic retry."), "missing resume failure");
    check(!error().hidden && input.value === draft, "failed resume cleared the warning or draft");
    resume().click();
    await wait(() => !resume() && !send().disabled && history().includes("Resumed."), "session not resumed");
    check(submissions === 1 && resumes === 2 && input.value === draft &&
      error().hidden && !error().textContent && !history().includes("unexpectedly"),
      "accepted resume sent or lost the draft or left a stale error");
    location.hash = "#/work/s/ws_model_gone";
    await wait(() => $("#work-resume-model")?.options.length > 1, "no model choice for a session whose model is gone");
    check(resume().disabled && $('[data-banner-kind="failed"]').textContent.includes("OMP no longer lists this model."),
      "a missing model needs a choice before it can resume");
    check(history().includes("Try 2") && !history().includes("Try 1") &&
      history().includes("Building 2") && !history().includes("Building 1"), "each retry or status added a line");
    check(!history().includes("Testing now") && history().includes("A note"), "a cleared status stayed");
    check(!history().includes("Resumed.") && !history().includes("unexpectedly") &&
      !history().includes("OMP no longer lists this model.") &&
      history().split("its model is not available in OMP").length === 2, "a failed resume was told as a success or twice");
    const choice = $("#work-resume-model").options[1].value;
    $("[data-banner-kind] .custom-select-trigger").click();
    $('[data-banner-kind] [data-value="' + choice + '"]').click();
    check(!resume().disabled, "a chosen model did not enable Resume");
    resume().click();
    await wait(() => !resume(), "session did not resume with the chosen model");
    check(continued === choice, "resumed with " + continued + " instead of " + choice);
    await wait(() => history().includes("Resumed."), "a finished resume is not told");
    await wait(() => $(".work-approval-detail")?.textContent.includes("/elsewhere/b.txt"),
      "the question names only the first of two places");
    location.hash = "#/work/s/ws_launch_none";
    await wait(() => $(panel)?.textContent.includes("ws_launch_none"), "close recovered session");
    return "ok";
  } catch (e) {return e.stack || e.message;}
  finally {release?.(); window.fetch = original;}
})()
