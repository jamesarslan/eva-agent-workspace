// Real browser, in-memory preview. Only the local template endpoints can mutate state.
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
  const click = async s => (await field(s)).click();
  function fill(s, value, type = "input") {
    const input = q(s);
    input.value = value;
    input.dispatchEvent(new Event(type, { bubbles: true }));
  }
  function enter(s) {
    q(s).dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true, bubbles: true }));
  }
  function fits(where) {
    for (const host of [document.documentElement, q("#view-host"), q(".template-dialog[open]"), q(".template-dialog .dialog-body")]) {
      if (host) check(host.scrollWidth <= host.clientWidth + 1, where + " wider than screen");
    }
  }
  const original = window.fetch.bind(window);
  const changes = [], unexpected = [];
  let refuseFirstEdit = true;
  let holdRuns, releaseRuns, holdChat, releaseChat;
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    const method = opts.method || "GET";
    if (method === "GET" && path === "/api/questions" && holdChat) {
      holdChat = false;
      return original(url, opts).then(response => new Promise(resolve => {
        releaseChat = () => resolve(response);
      }));
    }
    if (method === "GET" && path === "/api/runs" && holdRuns) {
      holdRuns = false;
      return original(url, opts).then(response => new Promise(resolve => {
        releaseRuns = () => resolve(response);
      }));
    }
    if (method !== "GET") {
      if (!/^\/api\/local\/templates(\/my-[a-z0-9]+(\/render)?)?$/.test(path) || opts.body.includes("blocked-test")) {
        unexpected.push(method + " " + path);
        return Response.json({}, { status: 405 });
      }
      if (method === "PUT" && refuseFirstEdit) {
        refuseFirstEdit = false;
        return Response.json({ code: "template_changed", error: "Reopen this template." }, { status: 409 });
      }
      if (!path.endsWith("/render")) changes.push(method);
    }
    return original(url, opts);
  };
  const draft = "Release memo";
  const title = "Release memo today";
  // A question can share a name with an HTML form method.
  const prompt = "Prepare this update.\n{notes}\n{querySelector}";
  const answer = "Granskning klar {tomorrow}";
  const filled = "Prepare this update.\n" + answer + "\nDemo";
  const opened = name => wait(() => q("#template-detail-title")?.textContent === name, name);
  try {
    await click("[data-level-choice=work]");
    await click("#settings-templates-link");
    await click("#template-new");
    check(document.activeElement.id === "template-name", "focus name");
    fill("#template-name", draft);
    fill("#template-prompt", prompt);
    fits("editor");
    const box = q("#template-prompt");
    box.value = ":L$$blocked-test";
    box.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertFromPaste" }));
    check(box.value === prompt && q("#template-editor .field-error:not([hidden])"), "private paste");
    await click("#template-editor-cancel");
    await click("#template-keep");
    check(box.value === prompt && !changes.length, "discarded unsaved edits");
    await click("#template-save");
    await opened(draft);
    fill("#template-input-notes", answer);
    await click("#template-edit");
    fill("#template-name", title);
    await click("#template-save");
    await field("#template-editor > .field-error:not([hidden])");
    check(q("#template-name").value === title, "lost rejected edit");
    await click("#template-save");
    await opened(title);
    check(q("#template-input-notes").value === answer, "lost matching answers after edit");
    await click("#template-duplicate");
    check(q("#template-prompt").value === prompt, "copied private answer");
    await click("#template-save");
    await opened("Copy of " + title);
    check(!q("#template-input-notes").value, "persisted answer");
    await click("#template-edit");
    await click("#template-delete");
    check(!changes.includes("DELETE"), "no delete confirmation");
    await click("#template-confirm");
    await field(".templates-view[data-loaded=true] #template-catalog:not([hidden]) #templates-filter");
    fill("#templates-filter", "personal", "change");
    check(document.querySelectorAll(".template-card").length === 1 && q(".template-card").textContent.includes(title), "deleted wrong one");

    // In Chat and Work the templates stand behind "+". A template that is chosen there opens at once.
    const behindPlus = { "#chat-input": "chat-plus", "#work-composer-input": "work-plus" };
    async function insert(input, slash = false, change = false) {
      const plus = behindPlus[input];
      const opener = plus ? "#" + plus : input + "-templates";
      await field(opener);
      const prior = "My draft";
      fill(input, slash ? "/mall release memo" : prior);
      if (slash) enter(input);
      else if (plus) {
        await boxKit.pick(plus, "templates");
        const entry = await wait(() => boxKit.entries(plus).find(id => boxKit.row(plus, id).textContent.toLowerCase().includes("release memo")), "the template behind plus");
        boxKit.row(plus, entry).click();
      } else await click(opener);
      if (slash || !plus) {
        const search = await wait(() => q("#template-picker .template-card") && q("#templates-search"), "picker");
        if (input === "#chat-input" && slash) {
          const previous = q(input);
          (await wait(() => releaseChat, "pending Chat refresh"))();
          await wait(() => !previous.isConnected && q(opener), "replacement Chat composer");
          check(q(input).value === "/mall release memo", "refresh replaced slash text");
        }
        if (input === "#new-run-task") {
          (await wait(() => releaseRuns, "pending run list"))();
          await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        }
        if (slash) check(search.value === "release memo", "lost local search");
        else fill("#templates-search", "release memo");
        enter("#templates-search");
      }
      await field("#template-input-notes");
      fill("#template-input-notes", answer);
      fill("#template-input-querySelector", "Demo");
      await click("#template-render-btn");
      await field("#template-insert");
      fits(input);
      const retarget = change === "other chat";
      if (retarget) {
        const previous = q(input);
        const switcher = q(".chat-thread-item.is-active") ? ".chat-new-btn" : ".chat-thread-item";
        await click(switcher);
        await wait(() => !previous.isConnected && q(opener), "another conversation");
        fill(input, prior);
      } else if (change) fill(input, "Another draft");
      await click("#template-insert");
      if (change) {
        await field('#template-picker .notice[role="alert"]');
        await click('#template-picker [aria-label="Close templates"]');
      }
      check(q(input).value === (retarget ? prior : change ? "Another draft" : slash ? filled : prior + "\n\n" + filled),
        "lost draft in " + input + " (" + (change ? "changed" : slash ? "command" : "append") +
        ", picker " + (q("#template-picker") ? "open" : "closed") + ", length " + q(input).value.length + ")");
    }
    holdChat = true;
    location.hash = "#/chat";
    await insert("#chat-input", true);
    await insert("#chat-input", false, true);
    await insert("#chat-input", false, "other chat");
    location.hash = "#/work/p/p_notes";
    await click('[data-work-launcher="p_notes"]');
    await insert("#work-launch-prompt");
    q('[data-work-dialog="launcher"]').close();
    location.hash = "#/work/s/ws_work1";
    await wait(() => q("#work-composer-input:enabled"), "Work session");
    await insert("#work-composer-input");
    location.hash = "#/factories";
    await click('[data-action="run-task"][data-factory="demo-app"]');
    await field("#factory-run-submit:enabled");
    await insert("#factory-run-task-input", true);
    check(q("#factory-run-dry-run").checked, "changed dry run");
    holdRuns = true;
    location.hash = "#/runs";
    await click("#new-run-open");
    await insert("#new-run-task");
    check(changes.join() === "POST,PUT,POST,DELETE", "wrong explicit changes");
    return unexpected;
  } catch (e) {
    return [...unexpected, String(e.message || e)];
  } finally { window.fetch = original; }
})()
