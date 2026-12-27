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
  const set = (n, v) => { n.value = v; n.dispatchEvent(new Event("input", { bubbles: true })); };
  const choose = (n, v) => { n.value = v; n.dispatchEvent(new Event("change", { bubbles: true })); };
  const posts = [];
  let pendingInventory = null;
  let failAccount = false, lookupCount = 0;
  const original = window.fetch;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    if (u.origin !== location.origin) throw new Error("external request during first setup");
    if (opts.method === "POST") posts.push(u.pathname);
    if (failAccount && location.hash === "#/first-steps" && u.pathname === "/api/local/model-connections") {
      lookupCount++;
      throw new TypeError("Connection lost");
    }
    if (u.pathname === "/api/local/presets" && pendingInventory) await pendingInventory;
    if (u.pathname.endsWith("/offline-checks")) {
      check(opts.method === "POST" && opts.body === "{}", "unexpected offline payload");
      const count = posts.filter(path => path.endsWith("/offline-checks")).length;
      await new Promise(resolve => setTimeout(resolve, 120));
      if (count === 1) return Response.json({offline:true, elapsed_ms:1, checks:[]});
    }
    if (u.pathname.endsWith("/projects") && $("#settings-memory-panel") && $("#memory-browse-folder-btn")) {
      // Keep directory entry interactive while the saved-project list is pending.
      await new Promise(resolve => setTimeout(resolve, 210));
    }
    return original.call(window, url, opts);
  };
  try {
    const r = await fetch("/api/preview/shared-model", { method: "POST", body: "{}" });
    check(r.ok, "seed failed");
    const id = "shared:studio-router";
    location.hash = "#/first-steps";
    const agent = '[data-first-steps-engine="omp"]';
    await wait(() => $(agent) && $("#setup-project"), "agent picker did not load");
    $(agent).click();
    await wait(() => $(agent)?.getAttribute("aria-pressed") === "true" && !$("#setup-project")?.disabled, "agent preference");
    await wait(() => $(".setup-path")?.innerText.includes("Studio Router"), "setup account differs from launcher");
    const order = [...document.querySelectorAll(".setup-path > [data-setup-step], .setup-path > .setup-start")]
      .map(row => row.dataset.setupStep || "start").join(",");
    check(order === "1,2,start,3,messaging",
      "model, agent and start must come before optional plugins and messaging, got " + order);
    const phone = $('.setup-path > [data-setup-step="messaging"]');
    check(phone.innerText.includes("Telegram") && phone.innerText.includes("WhatsApp Business")
      && phone.querySelector('a[href="#/settings?section=messaging"]')?.innerText === "Open Messaging",
      "missing first-use guidance or the link to Messaging settings");
    check($("#setup-mode-chat")?.getAttribute("aria-pressed") === "true", "first question defaulted to Work");
    $("#setup-mode-work").click();
    fit($(".setup-path"));
    const back = () => $('.page-head a[href="#/first-steps"]');
    for (const route of ["models", "plugins"]) {
      $('.setup-path a[href="#/' + route + '?from=setup"]').click();
      await wait(back, "return link on " + route);
      check(!$("#models-add-wizard"), "existing account opened a new sign-in");
      fit($(".page-head"));
      back().click();
      await wait(() => $(agent)?.getAttribute("aria-pressed") === "true" &&
        $(".setup-path")?.innerText.includes("Studio Router"), "setup lost agent after " + route);
    }
    const test = () => $("#run-offline-checks");
    await wait(test, "no offline test");
    check(!posts.some(path => path.endsWith("/offline-checks")), "offline test must be opt-in");
    // They stand under the fold: a person needs them only when something does not work.
    check(!$("#setup-diagnostics").open && !$(".setup-path").contains(test()), "the offline checks stand between the steps");
    $("#setup-diagnostics").open = true;
    test().scrollIntoView({ block: "center", behavior: "instant" });
    test().focus({ preventScroll: true });
    test().click();
    check(test().disabled && $("#setup-diagnostics").open, "duplicate offline click");
    test().click();
    await wait(() => $(".offline-result")?.innerText.includes("Incomplete report"), "unexpected partial pass");
    test().focus({ preventScroll: true });
    test().click();
    await wait(() => $(".offline-result")?.innerText.includes("Preview only · 3 of 3"), "missing demo label");
    fit($(".offline-caption"), $(".offline-result"));
    const report = $(".offline-result").getBoundingClientRect();
    const bottom = $("#bottom-bar")?.getBoundingClientRect().top || innerHeight;
    check(report.bottom <= bottom + 1 && report.top >= $("#view-host").getBoundingClientRect().top,
      "offline result obscured");
    if (innerWidth <= 390) {
      test().focus({ preventScroll: true });
      test().click();
      $("#view-host").scrollTop = 0;
      await wait(() => $(".offline-result")?.innerText.includes("Preview only · 3 of 3"), "second check");
      check($("#view-host").scrollTop === 0, "offline result stole scroll");
    }
    check($("#setup-mode-work")?.getAttribute("aria-pressed") === "true", "lost the explicit Work destination");
    $("#setup-project").click();
    await wait(() => $("#proj-create"), "folder picker");
    $("#proj-create").click();
    const folder = "new-studio";
    set($("#proj-child-name"), folder);
    $("#proj-child-name").closest("form").requestSubmit();
    await wait(() => $("#work-launch-connection")?.value === id, "shared default missing in Work");
    const modal = $('[data-work-dialog="launcher"][open]');
    check(modal && modal.querySelector('[data-harness="omp"][aria-pressed="true"]'), "wrong launcher");
    check($("#work-launch-project").selectedOptions[0].textContent.includes(folder), "created project not selected");
    fit(modal, modal.querySelector(".dialog-body"));
    check(!location.hash.includes(folder) && !location.hash.includes(id), "route leaked");
    modal.close();
    check(location.hash === "#/work" && !document.body.innerText.includes("Draft unavailable"),
      "setup left a stale draft route when cancelled");
    const registrations = () => posts.filter(path => path.endsWith("/projects")).length;
    const beforeReopen = registrations();
    location.hash = "#/first-steps";
    await wait(() => $("#setup-saved") && !$("#setup-saved").disabled, "saved folder not listed");
    const saved = Array.from($("#setup-saved").options).find(o => o.textContent.includes(folder));
    check(saved && $("#setup-open-project").disabled, "wrong folder or implicit selection");
    choose($("#setup-saved"), saved.value);
    fit($(".setup-start"), $(".setup-buttons"));
    // The folder can arrive first. Keep typing available until the agent's
    // preferred account is known, but never start against an inferred default.
    let release;
    pendingInventory = new Promise(resolve => { release = resolve; });
    $("#setup-open-project").click();
    await wait(() => $("#work-launch-prompt"), "waiting for models blocked the draft");
    const draft = "Keep this task while accounts load";
    set($("#work-launch-prompt"), draft);
    check($("[data-launcher-submit]").disabled, "launch before account review");
    release();
    pendingInventory = null;
    await wait(() => $("#work-launch-connection")?.value === id, "saved folder lost default");
    await wait(() => $("[data-launcher-submit]")?.getAttribute("aria-busy") === "false", "account check pending");
    check($("#work-launch-prompt").value === draft && $("#work-launch-connection").value === id,
      "loading models changed the draft or account");
    check($("#work-launch-project").value === saved.value && registrations() === beforeReopen, "wrong or duplicated project");
    $('[data-work-dialog="launcher"][open]').close();
    location.hash = "#/settings";
    await wait(() => $("#settings-cat-memory"), "settings missing");
    const map = $("#settings-map");
    check(map.hidden, "shortcuts should be collapsed");
    set($("#settings-map-filter"), "model");
    check(!map.hidden && !$("#settings-map-link-models").hidden, "search did not reveal models");
    set($("#settings-map-filter"), "");
    check(map.hidden, "shortcut search did not dismiss");
    set($("#settings-map-filter"), "folder memory");
    $("#settings-map-link-memory").click();
    check($("#settings-cat-memory").getAttribute("aria-current") === "page" && map.hidden, "memory shortcut");
    const mem = () => $("#settings-memory-panel");
    const selectPath = async (machine, path) => {
      await wait(() => $("#memory-browse-folder-btn") && !$("#memory-browse-folder-btn").disabled, "folder button");
      $("#memory-browse-folder-btn").click();
      await wait(() => $("#folder-picker-dialog[open] #fpick-machine-gpu-box"), "paired device not available");
      if (machine) $("#fpick-machine-gpu-box").click();
      await wait(() => $("#fpick-choose")?.dataset.path === (machine ? "/home/remote" : "/home/user"), "wrong device");
      const dialog = $("#folder-picker-dialog");
      fit(dialog);
      const addr = $("#fpick-address");
      set(addr, path);
      addr.closest("form").requestSubmit();
      await wait(() => $("#fpick-choose")?.dataset.path === path, "open path");
      $("#fpick-choose").click();
      await wait(() => $(".memory-destination")?.textContent.endsWith((machine ? machine + ":" : "") + path), "folder changed");
      check(!$(".memory-toggle-list input:nth-child(1)")?.disabled, "folder not ready");
    };
    await selectPath("", "/home/user/dev");
    const first = $("#memory-location").value;
    set(mem().querySelector('[placeholder="Short title"]'), "Theme");
    set(mem().querySelector("textarea"), "Favorite trim");
    mem().querySelector("form").requestSubmit();
    await wait(() => mem().querySelector("article")?.textContent.includes("Favorite trim"), "note did not save");
    set(mem().querySelector("textarea"), "Keep as a draft");
    await selectPath("gpu-box", "/home/remote/sample-workspace");
    check(mem().querySelector("textarea").value === "" && !mem().textContent.includes("Favorite trim"), "folder data crossed devices");
    check($(".memory-destination").textContent.startsWith("Save on this computer for "), "remote reference looks like a remote save");
    set(mem().querySelector('[placeholder="Short title"]'), "Reference");
    set(mem().querySelector("textarea"), "Local to this computer");
    mem().querySelector("form").requestSubmit();
    await wait(() => mem().textContent.includes("Reference note saved on this computer.") &&
      mem().querySelector("article")?.textContent.includes("Local to this computer"), "local reference label");
    choose($("#memory-location"), first);
    await wait(() => mem().querySelector("article")?.textContent.includes("Favorite trim"), "note lost");
    check(mem().querySelector("textarea").value === "Keep as a draft", "wrong draft after switching");
    location.hash = "#/";
    await wait(() => boxKit.account() === id, "default Chat account lost");
    fit($("#chat-composer-form"));
    // A disconnected service should not be mistaken for an empty list.
    failAccount = true;
    location.hash = "#/first-steps";
    await wait(() => $("#setup-retry-accounts"), "no way to recheck accounts");
    check(lookupCount === 2 && !$("#setup-project") && !$("#setup-chat"), "started with an unchecked default");
    failAccount = false;
    $("#setup-retry-accounts").click();
    const pi = '[data-first-steps-engine="pi"]';
    await wait(() => $(pi) && $("#setup-project"), "Pi picker missing");
    $(pi).click();
    await wait(() => $(pi)?.getAttribute("aria-pressed") === "true" && !$("#setup-project")?.disabled, "Pi preference");
    check(!$('[data-setup-destination="work"]'), "Pi should only use this account in chat");
    check(!$(".setup-path").innerText.includes("Choose a shared model"), "Pi asked for the selected account again");
    $("#setup-project").click();
    await wait(() => $("#proj-create"), "Pi folder");
    $("#proj-create").click();
    set($("#proj-child-name"), "pi-studio");
    $("#proj-child-name").closest("form").requestSubmit();
    await wait(() => boxKit.agent() === "pi" && boxKit.account() === id, "Pi account lost");
    await wait(() => boxKit.text("chat-composer-project")?.includes("pi-studio"), "Pi folder lost");
    fit($("#chat-composer-form"));
    if (matchMedia("(min-width: 760px) and (hover: hover)").matches) {
      await wait(() => document.activeElement === $("#chat-input"), "desktop did not focus the new project chat");
    } else {
      check(document.activeElement !== $("#chat-input"), "small screens should not open a keyboard automatically");
    }
    check(!posts.some(p => p.includes("/chat/") || p.endsWith("/chat") || p.endsWith("/sessions")), "setup started work");
    const { renderFirstSteps } = await import("/ui/view-first-steps.js");
    const standalone = document.createElement("section");
    let destination;
    renderFirstSteps(standalone, {
      harnessSettings: { chat_engine: "omp", available_agents: [
        { id: "omp", available: true, supports_chat: true, supports_runs: true },
      ] },
      accounts: {
        model_connections: [{ id, label: "Work server", chat_agents: ["pi"], ready: true }],
        default_harnesses: { omp: { connection_id: id } },
        connection_support: { omp: { supported: true } },
      },
      folderChat: true,
      onAddFolder: (chat, agent) => { destination = [chat, agent]; },
    });
    check(standalone.textContent.includes("Work server") && !standalone.querySelector("#setup-mode-chat, #setup-chat"),
      "offered Chat on a Work-only account");
    standalone.querySelector("#setup-project").click();
    check(destination?.join() === "false,omp", "Work-only account opened the wrong destination");
    return "ok";
  } finally { window.fetch = original; }
})()
