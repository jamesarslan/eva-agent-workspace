// This only talks to the loopback preview. Simulated writes stay in this page.
(async () => {
  const original = window.fetch;
  const $ = (selector) => document.querySelector(selector);
  const input = () => $("#chat-input");
  const engine = () => $("#chat-composer-engine");
  const account = () => $("#chat-model-connection");
  const send = () => $("#chat-send-btn");
  const dialog = () => $("#chat-handoff[open]");
  const transcript = () => $(".chat-thread")?.textContent || "";
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const choose = (node, value) => {
    check(node && [...node.options].some(o => o.value === value && !o.disabled), "missing choice");
    node.value = value;
    node.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const type = (text) => {
    input().value = text;
    input().dispatchEvent(new Event("input", { bubbles: true }));
  };
  const fit = () => {
    for (const n of [document.documentElement, $("#chat-composer-form"), $("#chat-composer-footer"),
                     dialog(), dialog()?.querySelector(".dialog-body")]) {
      if (n) check(n.scrollWidth <= n.clientWidth + 1, "overflow in " + (n.id || n.className));
    }
    const modal = dialog()?.getBoundingClientRect();
    if (modal) check(modal.top >= 0 && modal.bottom <= innerHeight, "handoff outside viewport");
    const bar = $("#bottom-bar")?.getBoundingClientRect();
    const composer = $("#chat-composer-form").getBoundingClientRect();
    check(composer.bottom <= (bar?.height ? bar.top : innerHeight) + 1, "composer obscured");
  };
  const switchThread = async (title) => {
    const narrow = $("#chat-threads-btn").getClientRects().length > 0;
    if (narrow) $("#chat-threads-btn").click();
    const root = narrow ? $("#chat-threads-sheet[open]") : $(".chat-sidebar");
    const selector = title ? '.chat-thread-item[data-title="' + title + '"]' : ".chat-new-btn";
    const button = root?.querySelector(selector);
    check(button?.getClientRects().length, "thread control not visible");
    button.click();
    await wait(() => !$("#chat-threads-sheet[open]") && input(), "thread selector still open");
  };
  const profile = (n, agent, label) => ({
    id: "vp_" + String(n).repeat(32), agent, label, existing: n === 1,
    installed: true, ready: true, state: "ready", in_use: false, chat_allowed: true,
    billing: agent === "claude" ? "Claude account" : "ChatGPT account",
  });
  const primary = profile(1, "codex", "Everyday");
  const other = profile(2, "codex", "Workshop subscription");
  const writer = profile(3, "claude", "Writing");
  const freehand = profile(4, "freehand", "Drafts");
  const signed = [primary, other, writer, freehand];
  const main = "th-main";
  const old = "th-morning";
  const rows = new Map([
    [main, [
      { id: 11, sender: "user", content: "Check headings", route_engine: "codex", route_profile: primary.id },
      { id: 12, sender: "assistant", content: "Original answer" },
    ]],
    [old, [
      { id: 21, sender: "user", content: "Earlier question" },
      { id: 22, sender: "assistant", content: "Earlier answer" },
    ]],
  ]);
  const threads = [{ id: main, title: "General" }, { id: old, title: "Earlier" }];
  threads.push({ id: "th-shared", title: "Shared" });
  rows.set("th-shared", rows.get(main).slice());
  const posts = [];
  const unexpected = [];
  const frame = (type, data) => "event: " + type + "\ndata: " + JSON.stringify(data) + "\n\n";
  const stream = (body) => new Response(body, { headers: { "content-type": "text/event-stream" } });
  const json = (body, status = 200) => Response.json(body, { status });
  const base = "/api/dots/eva";
  const route = base + "/chat/routed/stream";
  let profiles = signed;
  let revision = 30;
  let failure = "";
  let creates = 0;
  let reads = 0;
  let holdCreation = false;
  let holdAccounts = false;
  let failAccounts = false;
  let releaseAccounts;
  let release;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    const path = u.pathname;
    const method = opts.method || "GET";
    if (u.origin !== location.origin) {
      unexpected.push("external");
      throw new Error("external request");
    }
    if (path === "/api/local/plugins" && method === "GET") return json({
      agents: [{ id: "eva", policy_accounts: ["a".repeat(16)] }],
      plugins: [{ label: "Browser", transport: "stdio", accounts: [{
        id: "a".repeat(16), label: "Research", ready: true, enabled_projects: [],
        codex_chat_tools: ["inspect_page"], claude_chat_tools: ["inspect_page"],
      }] }],
    });
    if (path === "/api/local/lanes" && method === "GET") return json({ lanes: [] });
    if (path === "/api/local/model-connections" && method === "GET") {
      reads++;
      if (holdAccounts) await new Promise(resolve => { releaseAccounts = resolve; });
      if (failAccounts) return json({}, 503);
      // The first Chat request can beat a slower account list on a fresh install.
      if (reads === 1) await new Promise(resolve => setTimeout(resolve, 520));
      return json({
        vendor_profiles: profiles,
        model_connections: [{ id: "lane:sample", label: "Studio", ready: true, billing: "OpenRouter Free" }],
        connection_support: { freehand: { supported: true } },
      });
    }
    if (path === base + "/threads" && method === "GET") return json({ threads });
    if (path === base + "/threads" && method === "POST") {
      const thread = { id: "th-created-" + ++creates, title: JSON.parse(opts.body).title };
      if (holdCreation) {
        const accepted = await new Promise(resolve => { release = resolve; });
        if (!accepted) return json({ error: "Could not create thread." }, 409);
      }
      threads.unshift(thread);
      rows.set(thread.id, []);
      return json({ thread });
    }
    if (path === base + "/messages" && method === "GET") {
      const thread_id = u.searchParams.get("thread_id") || "";
      return json({ dot_id: "eva", thread_id, messages: rows.get(thread_id) || [] });
    }
    if (path === base + "/activity" && method === "GET") return json({ running: false });
    if (path === route && method === "POST") {
      const body = JSON.parse(opts.body);
      const guard = new Headers(opts.headers).get("X-Eva-Latest-Message-Id");
      posts.push({ body, guard });
      const messages = rows.get(body.thread_id);
      if (failure === "other-tab") {
        messages.push({ id: ++revision, sender: "user", content: "From another tab", route_engine: "claude",
          route_profile: writer.id }, { id: ++revision, sender: "assistant", content: "New reply" });
        return json({ code: "chat_changed", error: "Conversation changed" }, 409);
      }
      if (failure === "409" || failure === "race") {
        messages.push({ id: ++revision, sender: "assistant", content: "Late answer " + revision });
        const issue = { code: "chat_changed", error: "Conversation changed" };
        return failure === "409" ? json(issue, 409) : stream(frame("error", issue));
      }
      if (failure === "missing") return json({ code: "chat_route", error: "Check this sign-in." }, 409);
      if (failure) return json({}, Number(failure));
      const turn_id = "sent-" + posts.length;
      messages.push({
        id: ++revision, sender: "user", content: body.message, turn_id, turn_outcome: "done",
        route_engine: body.chat_engine, route_profile: body.route.profile_id === "default" ? null : body.route.profile_id,
      });
      const reply = { id: ++revision, sender: "assistant", content: "Reply " + posts.length, turn_id };
      messages.push(reply);
      return stream(frame("activity", { turn_id, running: true }) + frame("reply", { reply }));
    }
    if (method !== "GET") {
      unexpected.push(path);
      throw new Error("unexpected write");
    }
    return original.call(window, url, opts);
  };
  const assertPost = (thread, agent, profileId, reviewed, latest, text) => {
    const { body, guard } = posts.at(-1);
    check(body.thread_id === thread && body.message === text && guard === String(latest), "wrong message or stale guard");
    check(body.chat_engine === agent && body.route.agent === agent && body.route.profile_id === profileId &&
      body.route.confirm_history === reviewed, "wrong account, agent or history decision");
    check(!unexpected.length && !("messages" in body), "extra request or copied transcript");
  };
  const share = async () => {
    send().click();
    await wait(dialog, "missing handoff review");
    $("#chat-handoff-send").click();
  };
  const refresh = async () => {
    const before = reads;
    location.hash = "#/settings";
    await wait(() => $("#settings-guide-open"), "open settings");
    location.hash = "#/";
    await wait(() => reads > before && input(), "account refresh");
  };
  try {
    location.hash = "#/";
    await wait(() => location.hash.includes("first-steps") ||
      (account()?.value === primary.id && account().getAttribute("aria-busy") !== "true" &&
        transcript().includes("Original answer")), "stored profile");
    check(!location.hash.includes("first-steps"), "sent a checked account back to setup");
    const labelled = (text) => [...document.querySelectorAll(".chat-msg-label")].some((el) => el.textContent.endsWith(text));
    check(labelled("Codex CLI · Everyday"), "missing saved destination");
    const pickTool = async () => {
      const pill = () => $(".chat-plugins-pill");
      check(pill()?.textContent === "Plugins off", "vendor tools inherited another sign-in’s selection");
      pill().click();
      await wait(() => $("[data-chat-plugin]"), "vendor account missing");
      const box = $("[data-chat-plugin]");
      check(!box.disabled && !box.checked && !$("#chat-plugins-default"), "implicit agent permission");
      box.click();
      $("#chat-plugins .chat-plugins-actions .primary").click();
      await wait(() => !$("#chat-plugins") && pill()?.textContent === "Plugins · 1", "plugin filter not applied");
    };
    await pickTool();
    const draft = "Summarize the pending changes.";
    type(draft);
    choose(engine(), "claude");
    await pickTool();
    choose(engine(), "codex");
    await pickTool();
    check(account().value === primary.id && input().value === draft && send().textContent === "Send",
      "return to the saved destination proposed a different account");
    choose(account(), other.id);
    check(account().value === other.id && input().value === draft && engine().value === "codex", "same-agent switch");
    check($(".chat-plugins-pill").textContent === "Plugins off", "same-agent switch inherited tool consent");
    check(labelled("Codex CLI · Everyday") && !labelled("Codex CLI · " + other.label), "draft rewrote history");
    if (innerWidth >= 1280) {
      const label = account().closest(".custom-select").querySelector(".custom-select-label");
      check(label.textContent === other.label && label.scrollWidth <= label.clientWidth + 1,
        "desktop account name is clipped");
    }
    send().click();
    await wait(dialog, "same-agent handoff review");
    check($("#chat-handoff-title").textContent === "Switch accounts?" &&
      $("#chat-model-connection-hint").textContent.includes("this account"), "same-agent switch described a new agent");
    check(dialog().innerText.includes(other.label) && dialog().innerText.includes("usage") &&
      document.activeElement?.textContent === "Cancel", "handoff omits destination, usage or safe focus");
    fit();
    document.activeElement.click();
    await wait(() => !dialog() && document.activeElement === input(), "cancel did not restore focus");
    check(input().value === draft && account().value === other.id && !posts.length && !creates, "cancel sent or lost draft");
    await share();
    await wait(() => transcript().includes("Reply 1") && send(), "first reviewed reply");
    assertPost(main, "codex", other.id, true, 12, draft);
    check(posts[0].body.route.plugins?.accounts?.length === 0, "a different account received a tool selection");
    check(labelled("Codex CLI · Everyday") && labelled("Codex CLI · " + other.label), "reply lost provenance");
    check(posts.length === 1 && !creates && !input().value, "extra send after approval");
    const another = "Include the tests.";
    type(another);
    send().click();
    await wait(() => transcript().includes("Reply 2") && send(), "continue without another switch");
    assertPost(main, "codex", other.id, false, 32, another);
    choose(engine(), "claude");
    check(account().value === "" && !posts[2], "changing agent reused the prior account");
    choose(account(), writer.id);
    type(draft);
    await share();
    await wait(() => transcript().includes("Reply 3") && send(), "other-agent reply");
    assertPost(main, "claude", writer.id, true, 34, draft);
    fit();
    // Another tab can win the message race either before or during SSE.
    for (const kind of ["409", "race"]) {
      failure = kind;
      const n = posts.length;
      const last = revision;
      type(another);
      send().click();
      await wait(() => transcript().includes("Late answer " + (last + 1)) && $(".chat-send-issue"), "stale chat not refreshed");
      check(posts.length === n + 1 && input().value === another && account().value === writer.id, "stale send lost draft");
      assertPost(main, "claude", writer.id, false, last, another);
    }
    for (const status of ["404", "405"]) {
      failure = status;
      const n = posts.length;
      const before = reads;
      send().click();
      await wait(() => reads > before && $(".chat-send-issue") && send(), "older endpoint should stop");
      check(posts.length === n + 1 && input().value === another && account().value === writer.id, "older daemon fallback");
      assertPost(main, "claude", writer.id, false, revision, another);
    }
    // The daemon removed the account while this tab still showed it as ready.
    profiles = [primary, other];
    failure = "missing";
    send().click();
    await wait(() => account()?.value === writer.id && account().selectedOptions[0].disabled &&
      send()?.disabled, "deleted account silently changed to default");
    assertPost(main, "claude", writer.id, false, revision, another);
    choose(engine(), "codex");
    check(account().value === other.id && send().textContent === "Review switch", "lost the reviewed account");
    choose(engine(), "claude");
    check(account().value === writer.id && account().selectedOptions[0].disabled && send().disabled,
      "missing account fell back to the agent default");
    check(input().value === another && posts.length === 8 && !dialog(), "missing account lost the draft");
    fit();
    const changed = { ...writer, state: "changed", ready: false, detail: "The sign-in changed." };
    profiles = [primary, other, changed];
    await refresh();
    await wait(() => $("#chat-model-connection-hint")?.textContent.includes("changed"), "changed identity warning");
    input().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true }));
    check(account().value === writer.id && input().value === another && send().disabled && posts.length === 8,
      "changed identity submitted with keyboard");
    profiles = signed;
    failure = "";
    await refresh();
    await wait(() => account()?.value === writer.id && !send().disabled, "restored sign-in");

    // A draft, unsent account and agent belong to one chat, including on mobile.
    choose(engine(), "codex");
    choose(account(), primary.id);
    await switchThread("Earlier");
    await wait(() => transcript().includes("Earlier answer"), "legacy conversation");
    check(!input().value && engine().value === "harness", "another chat inherited the account");
    choose(engine(), "claude");
    check(account().value === "", "another thread inherited the last Claude account");
    choose(account(), writer.id);
    const legacy = "Review the older example.";
    type(legacy);
    await share();
    await wait(() => transcript().includes("Reply 9") && send(), "legacy handoff");
    assertPost(old, "claude", writer.id, true, 22, legacy);
    await switchThread("General");
    await wait(() => transcript().includes("Reply 3") && account()?.value === primary.id, "return to draft");
    check(input().value === another && engine().value === "codex" && !creates, "thread switch retargeted the draft");

    await switchThread("");
    check(!input().value && engine().value === "harness" && !creates, "new draft inherited a sign-in");
    check(account()?.value === "" && !$("#chat-no-model-bar"), "no choice for a new Chat without native models");
    check(![...account().options].some(o => o.value === "lane:sample"), "offered a Work API account to Eva Native");
    const starter = "Prepare a draft.";
    type(starter);
    check(send().disabled, "would send without a ready native model or a chosen sign-in");
    type("/today");
    check(!send().disabled, "local navigation requires an account");
    type("/settings");
    check(!send().disabled, "settings guide requires an account");
    type(starter);
    choose(account(), writer.id);
    check(engine().value === "claude" && account().value === writer.id && input().value === starter,
      "choosing a checked sign-in did not select the matching agent and retain the draft");
    check(!creates && !unexpected.length && posts.length === 9, "choosing an account created work");
    fit();
    type("");
    choose(engine(), "freehand");
    const groups = account().querySelectorAll("optgroup");
    check(groups.length === 2 && groups[0].label.includes("Chat") && groups[1].label.includes("Work"), "API and sign-in mixed");
    choose(account(), "lane:sample");
    check(send().textContent === "Review in Work", "API connection offered Chat");
    choose(engine(), "claude");
    check(account().value === "lane:sample" && send().disabled, "changed a Work draft to a Chat sign-in");
    choose(engine(), "freehand");
    check(account().value === "lane:sample", "lost the API connection on return");
    choose(account(), freehand.id);
    check(send().textContent === "Send" && !creates && posts.length === 9, "sign-in kept Work review");
    profiles = [...signed.slice(0, -1), { ...freehand, chat_allowed: false }];
    holdAccounts = true;
    await refresh();
    await wait(() => account()?.getAttribute("aria-busy") === "true" &&
      account().selectedOptions[0]?.disabled && send()?.disabled, "did not wait for the account check");
    check(account().value === freehand.id, "lost the pinned FreeHand account while checking");
    check(account().getAttribute("aria-invalid") !== "true" &&
      $("#chat-model-connection-hint")?.textContent.includes("Checking this sign-in") &&
      !$("#chat-model-connection-hint a"), "reported an error during an unfinished check");
    holdAccounts = false;
    releaseAccounts();
    await wait(() => account()?.value === freehand.id && account().selectedOptions[0]?.disabled &&
      account().getAttribute("aria-busy") !== "true" && send()?.disabled &&
      $("#chat-model-connection-hint")?.textContent.includes("FreeHand runs commands without asking"),
      "did not apply the current safety level");
    check(document.body.innerText.includes("FreeHand runs commands without asking"), "missing safety guidance");
    profiles = signed;
    failAccounts = true;
    await refresh();
    await wait(() => account()?.value === freehand.id && account().getAttribute("aria-invalid") === "true" &&
      account().getAttribute("aria-busy") !== "true" && send()?.disabled &&
      $("#chat-model-connection-hint")?.textContent.includes("Could not verify this sign-in"),
      "a failed check must block the selected account");
    check(!creates && posts.length === 9, "a failed check sent the draft");
    failAccounts = false;
    await refresh();
    await wait(() => account()?.value === freehand.id && !send()?.disabled, "FreeHand did not recover");
    choose(engine(), "codex");
    choose(account(), other.id);
    const fresh = "Start a new outline.";
    type(fresh);
    choose(engine(), "freehand");
    check(account().value === freehand.id, "lost the previous FreeHand selection");
    choose(engine(), "codex");
    check(input().value === fresh && !creates && posts.length === 9, "agent switch changed or sent the draft");
    send().click();
    await wait(() => transcript().includes("Reply 10") && send(), "new chat should send without sharing history");
    assertPost("th-created-1", "codex", other.id, false, 0, fresh);
    check(!dialog() && creates === 1 && posts.length === 10 && !unexpected.length, "extra thread, message or settings request");
    choose(account(), "");
    choose(engine(), "freehand");
    choose(engine(), "codex");
    check(account().value === "" && send().textContent === "Review switch", "explicit default was forgotten");
    const latest = revision;
    type("Continue with the default account.");
    await share();
    await wait(() => transcript().includes("Reply 11") && send(), "default switch");
    assertPost("th-created-1", "codex", "default", true, latest, "Continue with the default account.");
    check(posts.length === 11 && creates === 1, "extra request on explicit default");

    // Even switching back to the exact same draft (A → B → A) invalidates a delayed creation.
    holdCreation = true;
    for (const decision of ["leave", "reject", "return"]) {
      await switchThread("");
      choose(engine(), "codex");
      choose(account(), other.id);
      const unsent = "Pending draft " + decision;
      type(unsent);
      release = null;
      send().click();
      await wait(() => release, "thread creation did not start");
      check(input().readOnly && engine().disabled && account().disabled && send().disabled &&
        $("#chat-composer-project").disabled, "destination can change while creating a thread");
      await switchThread("Earlier");
      await wait(() => transcript().includes("Earlier answer"), "earlier conversation");
      const separate = "Separate draft " + decision;
      type(separate);
      if (decision === "return") await switchThread("");
      release(decision !== "reject");
      // Let the response handler and its rendering pass finish before checking for an extra send.
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      if (decision !== "return") {
        check(input().value === separate, "late response replaced a different draft");
        await switchThread("");
      }
      check(input().value === unsent && account()?.value === other.id && !send().disabled, "lost the unsent draft");
      check(posts.length === 11 && !unexpected.length, "late response submitted an abandoned turn");
    }
    check(creates === 4, "extra thread creation");

    rows.get(old).unshift({ id: 19, sender: "user", content: "Try the outline.", turn_id: "interrupted",
      turn_outcome: "interrupted", route_engine: "freehand", route_profile: freehand.id });
    await switchThread("Earlier");
    await wait(() => $(".chat-review-retry:enabled"), "interrupted turn");
    $(".chat-review-retry").click();
    choose(engine(), "freehand");
    choose(account(), "lane:sample");
    const note = $("#chat-retry-note").textContent;
    check(send().disabled && note.includes("sign-in") && note.includes("API"), "wrong retry choices: " + note);
    choose(account(), freehand.id);
    check(!send().disabled && input().value === "Try the outline." && posts.length === 11 && !unexpected.length,
      "selecting a named sign-in should enable review without starting Work or sending");
    fit();
    // No explicit picker change. A second tab switches the saved conversation
    // while this tab still has a draft for the account it opened with.
    await switchThread("Shared");
    await wait(() => account()?.value === primary.id && transcript().includes("Original answer"), "inherited sign-in");
    type(draft);
    failure = "other-tab";
    send().click();
    await wait(() => transcript().includes("New reply") && $(".chat-send-issue") && send(), "different account in another tab");
    assertPost("th-shared", "codex", primary.id, false, 12, draft);
    check(posts.length === 12 && input().value === draft && account().value === primary.id &&
      send().textContent === "Review switch", "stale response changed the draft destination to " + account().selectedOptions[0].text);
    send().click();
    await wait(dialog, "stale history needs a review");
    check(dialog().innerText.includes(primary.label) && posts.length === 12, "wrong account on re-review");
    dialog().querySelector("button").click();
    await wait(() => !dialog() && input().value === draft, "lost the draft on cancel");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
