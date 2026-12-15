// Only the preview fixture project can be changed. No SSH or external calls.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const fit = () => {
    for (const n of [document.documentElement, $("dialog[open]"), $("dialog[open] .dialog-body")]) {
      check(n.clientWidth && n.scrollWidth <= n.clientWidth + 1, "overflow " + n.id);
    }
  };
  const path = "/home/remote/sample-workspace";
  const review = "/api/local/memory/paired-project";
  const calls = [];
  let refusal = "", finish;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    check(u.origin === location.origin, "external call");
    if (opts.method === "POST") {
      check(u.pathname === review, "request to another endpoint");
      const data = JSON.parse(opts.body);
      calls.push(data);
      if (refusal === "stale") return Response.json({error: "Check for changes."}, {status:409});
      if (refusal === "late") await new Promise(resolve => { finish = resolve; });
      if (refusal === "mismatch") return Response.json({...data, machine:"another-box"});
    }
    return original.call(window, url, opts);
  };
  try {
    $("#settings-cat-memory").click();
    await wait(() => $("#memory-location") && $("#settings-memory-panel textarea"), "memory view");
    const start = $("#memory-location").value;
    const draft = $("#settings-memory-panel textarea");
    draft.value = "Keep this local";
    draft.dispatchEvent(new Event("input", { bubbles:true }));
    async function open(path, blocked = false) {
      $("#memory-browse-folder-btn").click();
      await wait(() => $("#fpick-machine-gpu-box"), "paired machine");
      check(!$("#fpick-paired"), "offered remote control for a local folder");
      $("#fpick-machine-gpu-box").click();
      await wait(() => $("#fpick-choose")?.dataset.path === "/home/remote", "remote list");
      const field = $("#fpick-address");
      const before = calls.length;
      field.value = path;
      field.dispatchEvent(new Event("input", { bubbles: true }));
      check($("#fpick-choose").disabled && $("#fpick-paired").disabled, "unopened destination can be chosen");
      $("#fpick-paired").click();
      $("#fpick-choose").click();
      check(!$("#memory-remote") && calls.length === before && $("#folder-picker-dialog[open]"), "selected previous folder");
      field.form.requestSubmit();
      await wait(() => $("#fpick-choose")?.dataset.path === path && !$("#fpick-paired")?.disabled, "remote path");
      check($("#fpick-choose").textContent === "Keep notes here", "local distinction");
      fit();
      $("#fpick-paired").click();
      await wait(() => $("#memory-remote[open]"), "review dialog");
      if (blocked) return;
      await wait(() => $("#memory-remote-on") && $("#memory-remote-host"), "host report");
      const dialog = $("#memory-remote");
      check(dialog.textContent.includes(path) && dialog.textContent.includes("gpu-box") &&
        dialog.textContent.includes("user@192.0.2.10") && dialog.textContent.includes("Preview only"), "target missing");
      check($("#memory-remote-apply").disabled, "can save unchanged state");
      fit();
    }
    const close = async () => {
      $("#memory-remote .dialog-head button").click();
      await wait(() => !$("#memory-remote"), "close");
    };
    await open(path);
    check(!$("#memory-remote-on").checked && $("#memory-remote-auto").disabled && calls.length === 1,
      "new folder implicitly enabled");
    $("#memory-remote-on").click();
    $("#memory-remote-auto").click();
    fit();
    await close();
    check(calls.length === 1, "cancel saved changes");
    await open(path);
    $("#memory-remote-on").click();
    $("#memory-remote-auto").click();
    $("#memory-remote-apply").click();
    await wait(() => $("#memory-remote-recheck") && !$("#memory-remote-on"), "save");
    check($("#memory-remote").textContent.includes("Marked decisions will be saved") && calls.length === 3 &&
      calls[2].confirmation_id && calls[2].enabled && calls[2].auto_practices && calls[2].folder === path &&
      calls[2].machine === "gpu-box", "wrong project or flags");
    $("#memory-remote-recheck").click();
    await wait(() => $("#memory-remote-auto")?.checked && $("#memory-remote-on")?.checked, "readback");
    refusal = "stale";
    $("#memory-remote-on").click();
    $("#memory-remote-apply").click();
    const alert = () => $("#memory-remote [role=alert]");
    await wait(alert, "stale confirmation");
    check(!$("#memory-remote-apply") && calls.length === 5 && !calls[4].enabled &&
      calls[4].auto_practices && calls[4].confirmation_id !== calls[2].confirmation_id, "stale write retried");
    refusal = "mismatch";
    $("#memory-remote-recheck").click();
    await wait(() => alert()?.textContent.includes("confirm"), "mismatch");
    check(!$("#memory-remote-on") && !$("#memory-remote-apply"), "changed host accepted");
    await close();
    refusal = "";
    await open("/home/remote/factories", true);
    await wait(alert, "unregistered folder");
    await close();
    refusal = "late";
    await open(path, true);
    await wait(() => !!finish, "delayed request");
    await close();
    refusal = "";
    finish();
    await new Promise(resolve => requestAnimationFrame(resolve));
    check(!$("#memory-remote") && $("#memory-location").value === start &&
      $("#settings-memory-panel textarea").value === draft.value && !JSON.stringify(calls).includes(draft.value),
      "late dialog, local change or note sent");
    return "ok";
  } catch (e) {
    return e.message;
  } finally { finish?.(); window.fetch = original; }
})()
