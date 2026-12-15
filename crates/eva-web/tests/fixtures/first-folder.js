// A new computer can open a folder while diagnostics are still running.
// A saved account never implicitly supplies its tools to a different project.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 4500;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const choose = (sel, next) => {
    const node = $(sel);
    check(node && !node.disabled, sel + " unavailable");
    node.value = next;
    node.dispatchEvent(new Event("change", { bubbles:true }));
  };
  let release, waiting = false, presets = 0;
  const hold = new Promise(resolve => { release = resolve; });
  const projects = [
    {id:"p_studio", name:"Studio", folder:"/home/demo/Studio", shown:true},
    {id:"p_print", name:"Print", folder:"/home/demo/Print", shown:true},
  ];
  const agent = (id, label) => ({ id, label, available:true, ready:true, supports_chat:true, supports_runs:true });
  const profile = { id:"vp_" + "1".repeat(32), agent:"codex", label:"Reading", installed:true, ready:true,
    state:"ready", chat_allowed:true };
  const account = {id:"a1b2c3d4e5f61234", label:"Manual", ready:true,
    enabled_projects:[], codex_chat_tools:["list"], claude_chat_tools:[], allowed_tools:["list"]};
  const posts = [];
  let active = "omp";
  let empty = false;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    const path = u.pathname;
    check(u.origin === location.origin, "external request");
    if (opts.method && opts.method !== "GET") {
      posts.push({ path, body: JSON.parse(opts.body || "{}") });
      if (path === "/api/dots/eva/threads") {
        // Simulate a stale response or a host that ignored the requested folder.
        return Response.json({thread:{ id:"th_other", title:"Print", project_id:projects[0].id }});
      }
      return Response.json({}, {status:409});
    }
    if (path === "/api/local/doctor") {
      waiting = true;
      await hold;
    }
    if (path === "/api/local/presets") presets++;
    if (path === "/api/settings/harness") return Response.json({ chat_engine:active, chat_mode:"chat",
      available_agents:[agent("omp","OMP"), agent("codex","Codex")] });
    if (path === "/api/local/projects") return Response.json({projects: empty ? projects : projects.slice(0,1)});
    if (path === "/api/local/lanes") return Response.json({lanes:[]});
    if (path === "/api/local/model-connections") return Response.json({
      vendor_profiles:empty ? [profile] : [],model_connections:[],
    });
    if (path === "/api/local/plugins") return Response.json({
      agents:[{id:"eva",enabled:true,policy_accounts:[account.id]}],
      plugins:[{ label:"Reading",transport:"stdio",accounts:[account] }],
    });
    if (path === "/api/dots/eva/threads") return Response.json({threads:[]});
    if (path === "/api/dots/eva/messages") return Response.json({messages:[], dot_id:"eva", thread_id:""});
    return original.call(window, url, opts);
  };
  try {
    location.hash = "#/first-steps";
    await wait(() => waiting && $("#setup-open-project"), "slow doctor blocked folder");
    check($("#setup-open-project").textContent === "Open Studio" && !$("#setup-open-project").disabled, "saved folder unavailable");
    check(!presets && $(".first-steps-view").dataset.loaded === "false", "setup blocked on presets");
    const model = () => $('[data-setup-step="1"]');
    check(!model().classList.contains("is-set") && model().textContent.includes("unverified"), "install verified an account");
    check($('[data-setup-step="2"]').classList.contains("is-set"), "installed agent missing");
    release();
    await wait(() => $(".first-steps-view")?.dataset.loaded === "true", "diagnostics missing");
    check(!model().classList.contains("is-set") && $("#setup-open-project").textContent.includes("Studio"), "wrong late status");

    empty = true;
    active = "codex";
    location.hash = "#/";
    await wait(() => $("#chat-use-" + profile.id), "blank chat");
    $("#chat-use-" + profile.id).click();
    const text = "Describe my draft";
    $("#chat-input").value = text;
    $("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
    const project = "#chat-composer-project";
    choose(project, projects[0].id);
    check($(project).value === projects[0].id && $("#chat-input").value === text, "first folder dropped");
    const pill = () => $(".chat-plugins-pill");
    pill().click();
    await wait(() => $('[data-chat-plugin]:enabled'), "vendor picker");
    $('[data-chat-plugin]').click();
    $("#chat-plugins .primary").click();
    await wait(() => !$("#chat-plugins") && pill().textContent.includes("1"), "tools not applied");
    choose(project, projects[1].id);
    check($(project).value === projects[1].id && !pill().textContent.includes("1") &&
      $("#chat-model-connection").value === profile.id && $("#chat-input").value === text, "tool or destination drift");
    $("#chat-input").form.requestSubmit();
    await wait(() => document.body.textContent.includes("Could not verify the new chat and folder"), "did not block a wrong folder");
    check(posts.length === 1 && posts[0].path.endsWith("/threads") && posts[0].body.project_id === projects[1].id &&
      $("#chat-input").value === text, "wrong folder sent or draft lost");
    return "ok";
  } catch (e) {
    return e.message;
  } finally { release(); window.fetch = original; }
})()
