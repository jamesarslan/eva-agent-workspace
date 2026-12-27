// The picker reads metadata only. Folder lists require an explicit save and reuse.
(async () => {
  const { chooseChatPlugins } = await import("/ui/chat-plugins.js");
  const { workPluginPicker } = await import("/ui/work-plugins.js");
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 4000;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const original = window.fetch;
  const project = { id: "p_demo" };
  const id = "b".repeat(16);
  let applied, saved, writes = 0;
  const tools = ["list", "read", "add", "edit", "copy"];
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    check(u.origin === location.origin, "external contact");
    if (u.pathname === "/api/local/work-sessions/omp-plugins") {
      if (opts.method === "POST") {
        const req = JSON.parse(opts.body);
        check(req.project_id === project.id && req.expected === (saved ? "abc" : ""), "wrong project or revision");
        writes++;
        saved = req.choices.length ? req.choices : null;
        return Response.json({ revision: saved ? "abc" : "" });
      }
      return Response.json({ accounts: [{ id, label:"Account", service:"demo", tools }],
        ...(saved ? { saved, revision:"abc" } : {}) });
    }
    if (u.pathname === "/api/local/plugins") return Response.json({
      agents:[{id:"eva",enabled:true,policy_accounts:[id]}],
      plugins:[{label:"Demo",transport:"stdio",accounts:[{id,ready:true,enabled_harnesses:["eva"]}]}],
    });
    if (u.pathname === "/api/local/plugins/native-sources") {
      check(u.searchParams.get("agent") === "eva" && u.searchParams.get("project_id") === project.id, "wrong folder");
      return Response.json({ servers:[{id,name:"Server"}], skills:[{name:"review",description:"Inspect a patch"}] });
    }
    return original(url, opts);
  };
  const open = limit => chooseChatPlugins({
    agentId:"eva", engine:"harness", nativeTools:true, project, current:()=>true, limit, onChoose: v => { applied = v; },
  });
  const finish = async () => {
    $("#chat-plugins .primary").click();
    await wait(() => !$("#chat-plugins"), "apply");
  };
  const box = group => $('[data-tool-group="' + group + '"] input');
  const filter = (node,q) => { node.value = q; node.dispatchEvent(new Event("input")); };
  const fit = node => check(node.scrollWidth <= node.clientWidth + 1, "overflow in " + node.className);
  const launcher = document.createElement("dialog");
  launcher.className = "dialog work-dialog";
  launcher.dataset.workDialog = "launcher";
  let picker;
  try {
    await open();
    check(box("servers").checked && box("accounts").checked && box("skills").checked, "missing defaults");
    fit($("#chat-plugins .dialog-body"));
    filter($("#chat-plugins input[type=search]"), "patch");
    check(!box("servers").getClientRects().length && box("skills").getClientRects().length, "search");
    filter($("#chat-plugins input[type=search]"), "");
    box("servers").click();
    await finish();
    check(applied.accounts[0] === id && !applied.servers.length && applied.skills[0] === "review", "scope crossed sources");
    await open(applied);
    check(!box("servers").checked && box("skills").checked, "scope lost");
    $("#chat-plugins .chat-plugins-actions button").click();
    await finish();
    check(Object.values(applied).every(ids => !ids.length), "turn off all");
    await open([id]);
    check(!box("servers").checked && box("skills").checked && box("accounts").checked, "legacy defaults broadened");
    $("#chat-plugins-default").click();
    await finish();
    check(applied === null && !writes, "restore defaults");
    picker = workPluginPicker();
    launcher.append(picker.box);
    document.body.append(launcher);
    launcher.showModal();
    picker.sync({project, agent:"omp", account:"shared:demo", enabled:true});
    picker.box.open = true;
    const btn = name => [...picker.box.querySelectorAll("button")].find(b => b.textContent.startsWith(name));
    await wait(() => $("#work-launch-plugins fieldset"), "load");
    fit(picker.box);
    filter($("#work-launch-plugins input[type=search]"), "read");
    btn("Select shown").click();
    check(picker.accounts()[0].tools.join() === "read" && !writes, "search selected extra tools");
    btn("Save for folder").click();
    await wait(() => !btn("Use saved list").hidden, "save");
    // A refresh checks the person's own picks again. Only a click adds the saved list.
    btn("Refresh").click();
    check(!picker.accounts().length && picker.waiting(), "used picks before the check finished");
    await wait(() => picker.accounts().length, "picks after a refresh");
    check(picker.accounts()[0].tools.join() === "read" && !picker.waiting(), "refresh lost the picks");
    btn("Clear selection").click();
    btn("Refresh").click();
    await wait(() => !btn("Use saved list").hidden, "load folder list");
    check(!picker.accounts().length && writes === 1, "implicit tool grant");
    btn("Use saved list").click();
    check(picker.accounts()[0].tools.join() === "read", "wrong tools");
    btn("Forget list").click();
    await wait(() => btn("Use saved list").hidden && writes === 2, "remove list");
    return "ok";
  } catch (e) { return e.stack || e.message; }
  finally { picker?.dispose(); launcher.remove(); window.fetch = original; }
})()
