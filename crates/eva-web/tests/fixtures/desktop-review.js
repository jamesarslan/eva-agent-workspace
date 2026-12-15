// Real browser on the preview. Exercise every click with an in-page fake.
// Never pass a request to an installed provider, account or model.
(async () => {
  const q = s => document.querySelector(s);
  const check = (v, message) => { if (!v) throw new Error(message); };
  async function wait(fn, label) {
    for (let i = 0; i < 250; i++) {
      const result = fn();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label);
  }
  const field = s => wait(() => q(s), s);
  const button = name => wait(() => Array.from(document.querySelectorAll("#desktop-review button"))
    .find(b => b.textContent === name), name);
  const click = async name => (await button(name)).click();
  const close = () => q("#desktop-review [aria-label='Close Computer Use']").click();
  const message = text => wait(() => q("#desktop-review")?.textContent.includes(text), text);
  const fill = (s, value) => {
    const input = q(s);
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  function fits(where) {
    for (const host of [document.documentElement, q("#view-host"), q("#desktop-review"), q("#desktop-review .dialog-body")]) {
      check(host.scrollWidth <= host.clientWidth + 1, where + " wider than screen");
    }
  }

  const original = window.fetch.bind(window);
  const actions = [], unexpected = [];
  let fixture = false, release, signal, result;
  const setup = { platform: "macos", installed: false, node: true, npm: true, version: "fixture" };
  window.fetch = async (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if ((opts.method || "GET") === "GET") return original(url, opts);
    if (path !== "/api/local/plugins/desktop" || opts.method !== "POST" ||
        opts.redirect !== "error" || new Headers(opts.headers).get("X-Eva-Local-Desktop") !== "review") {
      unexpected.push(path);
      return Response.json({}, { status: 405 });
    }
    const body = JSON.parse(opts.body);
    actions.push(body);
    if (!fixture && body.action === "status") return original(url, opts);
    if (body.app && result) return Response.json(result);
    if (body.action === "check") return Response.json({ ok: true, tools: ["one", "two", "three"] });
    if (body.action === "count_windows") return Response.json({ ok: true, windows: 3 });
    if (body.action === "activate") {
      signal = opts.signal;
      return new Promise(resolve => { release = () => resolve(Response.json({ ok: true, dispatched: true })); });
    }
    if (body.action === "install") setup.installed = true;
    return Response.json({ ok: true, setup });
  };

  try {
    location.hash = "#/plugins";
    await field("#plugins-search-input");
    fill("#plugins-search-input", "DeepSeek");
    const launch = await field("#desktop-launcher");
    for (const label of launch.querySelectorAll(".row-title, .row-meta")) {
      check(label.scrollWidth <= label.clientWidth + 1, "clipped desktop launcher at " + innerWidth);
    }
    check(!actions.length, "opening Plugins ran a command");
    launch.click();
    await message("unavailable in this preview");
    close();
    fixture = true;
    launch.click();
    await message("GiB");
    await click("Review installation");
    fits("installation");
    await click("Back");
    check(actions.every(b => b.action === "status"), "automatic installation");
    await click("Review installation");
    await click("Install");
    await click("Check tools");
    await message("Three DeepSeek tools");
    fits("check");
    fill("#desktop-app", "bad/path");
    await click("Review action");
    await message("Enter the exact app name");
    fill("#desktop-app", "Calculator");
    await click("Review action");
    await message("Count windows · Calculator");
    fits("preview");
    check(document.activeElement.textContent === "Back", "preview did not default to Back");
    check(!actions.some(b => b.app), "app request before approval");
    await click("Request approval");
    await message("Calculator · 3 windows");
    close();

    location.hash = "#/chat";
    const input = await field("#chat-input");
    fill("#chat-input", "/desktop");
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true, bubbles: true }));
    await field("#desktop-app");
    check(!input.value && !q("#desktop-app").value, "shortcut retained app data");
    fill("#desktop-app", "Calculator");
    fill("#desktop-action", "activate");
    await click("Review action");
    await message("Bring to front · Calculator");
    await click("Request approval");
    await wait(() => release, "one pending review");
    await click("Stop waiting");
    check(signal.aborted, "closing did not abort the pending request");
    release();
    await new Promise(resolve => setTimeout(resolve, 40));
    check(!q("#desktop-review"), "stale result reopened desktop");
    check(JSON.stringify(actions) === JSON.stringify([
      { action: "status" }, { action: "status" }, { action: "install" }, { action: "check" },
      { action: "count_windows", app: "Calculator" }, { action: "status" },
      { action: "activate", app: "Calculator" },
    ]), "unexpected body or extra desktop action");

    function submit(text) {
      fill("#chat-input", text);
      const field = q("#chat-input");
      field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true, bubbles: true }));
    }
    const resultButton = name => Array.from(document.querySelectorAll("#desktop-chat button"))
      .find(b => b.textContent === name);
    function fitChat() {
      for (const host of [document.documentElement, q("#view-host"), q("#chat-composer-form"), q("#desktop-chat")]) {
        check(host.scrollWidth <= host.clientWidth + 1, "desktop chat overflow at " + innerWidth);
      }
    }
    const before = actions.length;
    for (const invalid of ["/desktop install", "/desktop; activate Calculator", "/desktop screenshot Calculator",
      "/desktop count Calculator\n/desktop front Calendar", "/desktop count sk-bad", "/desktop front bad/path",
      "/desktop front App.app", "/desktop count " + "X".repeat(49)]) {
      submit(invalid);
      await message("Use one exact app name");
      close();
      check(q("#chat-input").value === invalid && actions.length === before, "invalid shortcut made a request");
    }
    const command = "/desktop count Visual Studio Code";
    setup.installed = false;
    submit(command);
    await message("GiB");
    check(actions.length === before + 1 && actions.at(-1).action === "status", "command installed a missing service");
    close();
    setup.installed = true;
    const ready = actions.length;
    fill("#chat-input", command);
    fitChat();
    check(q("#chat-open-work")?.hidden !== false, "local command offered a Work handoff");
    q("#chat-open-work")?.click();
    check(q("#chat-input")?.value === command && location.hash === "#/chat", "desktop shortcut left Chat");
    submit(command);
    await message("Count windows · Visual Studio Code");
    check(actions.length === ready + 1 && actions.at(-1).action === "status", "command acted before confirmation");
    await click("Back");
    check(q("#desktop-app").value === "Visual Studio Code" && q("#desktop-action").value === "count_windows",
      "did not prefill exact app");
    q("#desktop-review").dispatchEvent(new Event("cancel", { cancelable: true }));
    check(!q("#desktop-review") && q("#chat-input").value === command, "cancel lost the command");
    submit(command);
    await message("Count windows · Visual Studio Code");
    const request = await button("Request approval");
    request.click();
    request.click();
    await wait(() => resultButton("Add to draft"), "local result");
    check(actions.length === ready + 3 && actions.at(-1).app === "Visual Studio Code" &&
      actions.at(-1).action === "count_windows", "extra app calls");
    check(q("#desktop-chat").textContent.includes("Visual Studio Code · 3 windows") &&
      !q("#desktop-review") && !q("#chat-input").value, "missing receipt");
    fitChat();
    fill("#chat-input", "Hold my draft");
    check(resultButton("Add to draft").disabled, "would replace a new draft");
    fill("#chat-input", "");
    resultButton("Add to draft").click();
    check(q("#chat-input").value === "Computer Use reported 3 windows in “Visual Studio Code”." &&
      q("#desktop-chat").hidden && !unexpected.length, "result not kept in draft");
    for (const bad of [{ windows: "untrusted output" }, { windows: 3, title: "untrusted output" }]) {
      result = { ok: true, ...bad };
      submit("/desktop count_windows Calculator");
      await click("Request approval");
      await message("Couldn’t verify the desktop result");
      check(!q("#desktop-review").textContent.includes("untrusted output"), "echoed a raw response");
      close();
    }
    result = { ok: true, dispatched: true, partial_sandbox: true };
    submit("/DESKTOP front Calendar");
    await message("Bring to front · Calendar");
    await click("Request approval");
    await wait(() => resultButton("Dismiss"), "dispatch result");
    check(q("#desktop-chat").textContent.includes("Sent the request") &&
      q("#desktop-chat").textContent.includes("partial") && actions.at(-1).action === "activate", "incorrect dispatch state");
    resultButton("Dismiss").click();
    check(q("#desktop-chat").hidden && !q("#chat-input").value, "dismiss inserted result text");
    result = { ok: true, dispatched: false };
    submit("/desktop activate Calculator");
    await click("Request approval");
    await wait(() => resultButton("Dismiss"), "second activation");
    check(q("#desktop-chat").textContent.includes("Could not bring Calculator"), "misreported a failed dispatch");
    const staleAdd = resultButton("Add to draft");
    const mobile = q("#chat-threads-btn").getClientRects().length;
    if (mobile) q("#chat-threads-btn").click();
    const root = mobile ? "#chat-threads-sheet[open]" : ".chat-sidebar";
    (await field(root + ' .proj-new[id$="-new-p_web"]')).click();
    await wait(() => q("#chat-composer-project")?.value === "p_web", "new project");
    staleAdd.click();
    check(q("#desktop-chat").hidden && !q("#chat-input").value, "result leaked into a different project");
    result = null;
    release = null;
    submit("/desktop front Calendar");
    await click("Request approval");
    await wait(() => release, "superseded request");
    fill("#chat-input", "Keep this new draft");
    await wait(() => signal.aborted && !q("#desktop-review"), "draft changed");
    release();
    await new Promise(resolve => setTimeout(resolve, 40));
    check(q("#desktop-chat").hidden && q("#chat-input").value === "Keep this new draft", "late result replaced a new draft");
    release = null;
    submit("/desktop front Calendar");
    await click("Request approval");
    await wait(() => release, "late request");
    location.hash = "#/settings";
    await wait(() => signal.aborted && !q("#desktop-review"), "leave chat");
    release();
    location.hash = "#/chat";
    await field("#chat-input");
    check(!q("#desktop-review") && !q("#desktop-chat")?.textContent.includes("Sent the request"),
      "late result followed a navigation");
    for (const storage of [sessionStorage, localStorage]) {
      check(!JSON.stringify(storage).includes("Visual Studio Code"), "stored a local desktop request");
    }
    check(!unexpected.length, "unexpected account or model access");
    return [];
  } catch (error) {
    return [String(error.message)];
  } finally { window.fetch = original; }
})()
