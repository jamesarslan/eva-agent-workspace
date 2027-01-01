(async () => {
  const { renderSettings, clearSettingsSession } = await import("/ui/view-settings.js");
  const { setToken } = await import("/ui/api.js");
  const host = document.createElement("div");
  const $ = sel => host.querySelector(sel);
  const panel = () => $("#settings-messaging-panel");
  const find = label => [...panel().querySelectorAll("button")].find(b => b.textContent === label && !b.disabled);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, label) => {
    for (let i = 0; i < 160; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    throw new Error(label);
  };
  // The read-only preview can redraw Settings as startup requests complete.
  // Keep the synthetic owner session on its own mount, away from that route.
  location.hash = "#/today";
  await wait(() => document.body.dataset.page === "today", "leave preview settings");
  document.getElementById("main-content").before(host);
  const draw = (service = "fixture") => renderSettings(host, {
    signedIn: true, authEnforced: true, health: { service, features: ["chat_channels"] },
  });
  const click = label => {
    check(find(label), "missing " + label);
    find(label).click();
  };
  const field = key => $("#msg-field-" + key);
  const secret = "private-example-value";
  const sampleBot = ["7", secret].join(":");
  const app = "private-app-example";
  const code = "sample-once";
  const hidden = () => {
    for (const value of [secret, code, app]) {
      check(![panel().textContent, location.href, JSON.stringify(localStorage), JSON.stringify(sessionStorage)]
        .some(t => t.includes(value)), "private field disclosed or stored");
      check(![...panel().querySelectorAll("*")].some(n => [...n.attributes].some(a => a.value.includes(value))),
        "private field in attributes");
    }
  };
  const id = "b".repeat(32);
  const peer = "90021";
  const url = "https://t.me/example_bot?start=" + code;
  const callback = "http://127.0.0.1:4312/webhooks/whatsapp/" + id;
  const projects = Array.from({ length: 34 }, (_, i) => ({ id: "p" + i, name: i < 2 ? "Orbit" : "Area " + i }));
  const bot = { id, kind: "telegram", label: "Updates", state: "pairing", bot_name: "example_bot", project_ids: [],
    expires_at: new Date(Date.now() + 580000).toISOString(), pair_url: url };
  let report = { linked_whatsapp: "Waiting for a linked phone.", preview: false, can_connect: true, legacy_telegram: false, projects, accounts: [] };
  const original = window.fetch, open = window.open;
  const writes = [], launches = [], violations = [];
  let reads = 0, delay, release, fail = false, timer;
  const realTimer = window.setTimeout;
  window.setTimeout = (fn, ms, ...args) => {
    if (ms === 3000 && fn.name === "load") { timer = fn; return 0; }
    return realTimer(fn, ms, ...args);
  };
  window.open = (...args) => launches.push(args);
  window.fetch = async (url, opts = {}) => {
    const path = new URL(url, location.href);
    if (path.pathname !== "/api/local/channels") {
      if ((opts.method || "GET") !== "GET") { violations.push("other change"); return Response.json({}); }
      return original(url, opts);
    }
    if (path.search || opts.redirect !== "error" || opts.headers.Authorization !== "Bearer sample-owner") violations.push("auth");
    if (opts.method === "GET") {
      reads++;
      if (delay) await delay;
    } else {
      if (opts.method !== "POST" || opts.headers["Content-Type"] !== "application/json") violations.push("method");
      const data = JSON.parse(opts.body);
      writes.push(data);
      if (fail) return Response.json({ error: secret }, { status: 400 });
      if (data.action === "link_phone") report.device = { id, state:"pairing", number:data.number, contacts:data.contacts };
      else if (data.action === "phone_code") return Response.json({grid:Array(21).fill("1".repeat(21))});
      else if (data.action === "phone_senders") report.device.contacts = data.contacts;
      else if (data.kind === "telegram") report.accounts = [bot];
      else if (data.kind === "whatsapp") report.accounts = [{ id, kind: "whatsapp", label: "Helper",
        state: "checking", webhook_url: callback, project_ids: data.project_ids }];
      else if (data.action === "existing") report.accounts = [{ id, kind: "telegram", label: "@example_bot", state: "ready",
        existing: true, bot_name: "example_bot", project_ids: data.project_ids, peer_hint: peer }];
      else if (data.action === "approve") report.accounts = [{ ...bot, state: "ready" }];
      else if (data.action === "projects") Object.assign(report.accounts[0], {
        project_ids: data.project_ids, show_progress: data.show_progress,
      });
      else if (data.action === "disconnect") report.accounts = report.accounts.filter(a => a.id !== data.id);
    }
    return Response.json(report);
  };
  const refresh = async () => {
    click("Refresh");
    await wait(() => find("Refresh"), "refresh");
  };
  try {
    clearSettingsSession();
    setToken("sample-owner");
    draw();
    $("#settings-cat-messaging").click();
    await wait(() => find("Add bot"), "owner permissions");
    check(panel().textContent.includes("Waiting for a linked phone."), "linked device status");
    click("Add bot");
    const token = field("token");
    check(token.type === "password" && token.autocomplete === "new-password" && !token.value &&
      !$(".msg-projects input:checked") && !$("#msg-confirm").checked, "shared by default or private field prefilled");
    field("label").value = "Updates";
    token.value = sampleBot;
    draw();
    check(token === field("token") && token.value === sampleBot && reads === 1, "routine redraw reloaded a private form");
    hidden();
    click("Create pairing link");
    check(!writes.length, "saved without consent");
    $("#msg-confirm").click();
    click("Create pairing link");
    check(!token.value, "retained private input after submit");
    await wait(() => find("Open Telegram"), "pending link");
    check(writes.length === 1 && writes[0].token === sampleBot && writes[0].kind === "telegram" &&
      writes[0].label === "Updates" && !writes[0].project_ids.length && writes[0].confirm, "bot creation shape");
    check(!launches.length && typeof timer === "function", "automatic external navigation or missing poll");
    hidden();
    const pair = find("Open Telegram");
    pair.click();
    check(launches.length === 1 && launches[0].join("|") === [url, "_blank", "noopener,noreferrer"].join("|"), "pair destination");
    report.accounts = [{ ...bot, state: "confirm", peer_hint: peer }];
    await timer();
    pair.click();
    check(launches.length === 1 && !find("Open Telegram") && writes.length === 1, "stale link or automatic approval");
    const approve = find("Approve ID " + peer);
    check(approve && $(".msg-account").innerText.includes(peer), "missing private ID confirmation");
    approve.click();
    approve.click();
    await wait(() => $(".msg-state")?.textContent === "Connected", "connection state");
    check(writes.length === 2 && writes[1].action === "approve" && writes[1].id === id && writes[1].peer_hint === peer &&
      !("token" in writes[1]), "incorrect or duplicate approval");
    click("Disconnect");
    click("Cancel");
    check(writes.length === 2, "cancel removed connection");
    click("Disconnect");
    click("Disconnect now");
    await wait(() => !$(".msg-account"), "confirmed disconnect");
    check(writes.length === 3 && writes[2].action === "disconnect" && writes[2].id === id, "wrong account");
    for (const bad of [url.replace("t.me", "example.com"), url + "&payload=x", url.replace("example_bot", "another_bot")]) {
      report.accounts = [{ ...bot, pair_url: bad }];
      await refresh();
      check(!find("Open Telegram"), "untrusted bot link offered");
    }
    report.accounts = [{ ...bot, expires_at: new Date(Date.now() - 60000).toISOString(), state: "confirm", peer_hint: peer }];
    await refresh();
    check(!find("Approve ID " + peer) && !find("Open Telegram") && $(".msg-state").textContent === "Expired", "expired request");
    report.accounts = [bot];
    report.legacy_telegram = true;
    await refresh();
    check(!find("Add bot") && !find("Disconnect") && !find("Open Telegram") && find("Add number"), "legacy Telegram conflict");
    click("Add number");
    field("label").value = "Helper";
    field("owner_number").value = "123";
    field("phone_id").value = "1234";
    field("app_secret").value = app;
    field("token").value = secret;
    field("verify_token").value = "x".repeat(24);
    $("#msg-confirm").click();
    check(!field("owner_number").checkValidity(), "invalid phone accepted");
    field("owner_number").value = "+123456789";
    field("verify_token").value = "bad";
    check(!field("verify_token").checkValidity(), "short verify token accepted");
    field("verify_token").value = "x".repeat(24);
    check($(".msg-setup").checkValidity(), "valid setup rejected");
    $(".msg-access summary").click();
    const picks = [...panel().querySelectorAll(".msg-projects input")];
    check(picks.length === 34 && $(".msg-projects").innerText.includes("p0"), "ambiguous projects");
    picks.slice(0, 32).forEach(n => n.click());
    check(picks[32].disabled, "too many projects");
    picks.slice(0, 31).forEach(n => n.click());
    check(!picks[32].disabled, "limits did not reset");
    hidden();
    click("Connect WhatsApp");
    await wait(() => $(".msg-access code"), "number setup");
    const account = writes[3];
    check(account.kind === "whatsapp" && account.label === "Helper" && account.app_secret === app &&
      account.token === secret && account.verify_token.length === 24 && account.phone_id === "1234" &&
      account.owner_number === "+123456789" && account.project_ids.join(",") === "p31" &&
      account.confirm && $(".msg-access code").textContent === callback, "wrong Business fields or webhook");
    hidden();
    click("Edit projects");
    const edit = () => [...panel().querySelectorAll(".msg-projects input")];
    check(edit().length === 34 && edit()[31].checked && $(".msg-access").open, "wrong projects on edit");
    edit()[0].click();
    click("Cancel");
    check(writes.length === 4 && find("Edit projects") && !$(".msg-projects"), "cancel leaked changes");
    click("Edit projects");
    check(!edit()[0].checked && edit()[31].checked, "retained cancelled project");
    const progress = $("#msg-progress");
    check(progress && !progress.checked && !progress.disabled, "activity is opt-in");
    edit()[31].click();
    check(progress.disabled && !progress.checked, "no counts outside the selected projects");
    edit()[18].click();
    progress.click();
    click("Save projects");
    await wait(() => find("Edit projects"), "update project access");
    check(writes.length === 5 && writes[4].action === "projects" && writes[4].id === id &&
      writes[4].expected_project_ids.join() === "p31" && writes[4].project_ids.join() === "p18" &&
      writes[4].expected_show_progress === false && writes[4].show_progress === true &&
      Object.keys(writes[4]).length === 6 && $(".msg-account").innerText.includes("Area 18") &&
      $(".msg-account").innerText.includes("/watch"),
      "project update lost scope or resent credentials");
    report.accounts[0].webhook_url = callback + "?unexpected=1";
    await refresh();
    check(!$(".msg-access code"), "untrusted callback shown");
    report.can_connect = false;
    await refresh();
    check(!find("Add bot") && !find("Add number") && !find("Disconnect") && !find("Edit projects"), "read-only management bypass");
    report = { ...report, can_connect: true, accounts: [], existing_telegram: { bot_id: "12345", peer_hint: peer, bot_name: "example_bot" } };
    await refresh();
    click("Use existing bot");
    check(!panel().querySelector("input[type=password]") && !find("Link project chats") &&
      panel().textContent.includes(peer) && panel().textContent.includes("/chat"), "existing account missing scope");
    edit()[6].click();
    click("Cancel");
    check(writes.length === 5 && find("Use existing bot"),"cancel linked the existing bot");
    click("Use existing bot");
    check(!edit()[6].checked, "kept project after closing");
    edit()[3].click();
    $("#msg-confirm").click();
    click("Link project chats");
    await wait(() => find("Unlink chats"), "reuse active bot");
    check(!find("Use existing bot") && !find("Add bot") && find("Edit projects") && !find("Disconnect") &&
      writes[5].expected_peer === peer && writes[5].expected_bot === "12345" && writes[5].action === "existing" &&
      writes[5].confirm && writes[5].project_ids.join() === "p3" && Object.keys(writes[5]).length === 5,
      "existing bot requested keys or lost choice");
    // A formerly dedicated bot can be left offline when the configured bot starts.
    const saved = "a".repeat(32);
    report.accounts.push({ ...bot, id: saved, state: "offline", label: "Saved bot", peer_hint: peer, project_ids: ["p3"] });
    await refresh();
    const row = find("Disconnect")?.closest(".msg-account");
    check(row?.textContent.includes("Saved bot") && row.querySelectorAll("button").length === 1 &&
      find("Unlink chats") && !find("Add bot"), "paused bot must offer only disconnect");
    click("Disconnect");
    const stale = find("Disconnect now");
    report.can_connect = false;
    await refresh();
    stale.click();
    check(!find("Disconnect") && writes.length === 6, "old confirmation removed an account after losing access");
    report.can_connect = true;
    await refresh();
    click("Disconnect");
    click("Disconnect now");
    await wait(() => !find("Disconnect") && find("Unlink chats"), "only the configured bot remains");
    check(writes.length === 7 && writes[6].action === "disconnect" && writes[6].id === saved &&
      Object.keys(writes[6]).length === 2, "wrong saved bot removed");
    click("Unlink chats");
    check(panel().innerText.includes("original bot"), "unclear unlink");
    click("Unlink now");
    await wait(() => find("Use existing bot"), "unlink");
    check(writes[7].action === "disconnect" && writes[7].id === id && !find("Add bot"),"secondary poll after unlink");
    report = { ...report, legacy_telegram: false, can_connect: true, accounts: [] };
    await refresh();
    click("Add bot");
    field("label").value = "Error test";
    field("token").value = sampleBot;
    $("#msg-confirm").click();
    fail = true;
    click("Create pairing link");
    await wait(() => find("Create pairing link"), "error recovery");
    check(!field("token").value && !$("#msg-confirm").checked, "failed save retained private input or consent");
    hidden();
    const previous = field("token");
    previous.value = secret;
    $("#settings-cat-general").click();
    check(!previous.value && !panel().querySelector("input"), "category switch kept private fields");
    delay = new Promise(resolve => { release = resolve; });
    $("#settings-cat-messaging").click();
    click("Practice commands");
    release();
    await new Promise(resolve => realTimer(resolve, 40));
    check($(".msg-practice") && !$(".msg-provider"), "late status replaced example");
    delay = null;
    clearSettingsSession();
    setToken("sample-owner", { remember: true });
    draw();
    $("#settings-cat-messaging").click();
    await wait(() => find("Add bot"), "remembered sign-in");
    fail = false;
    report.device = {state:"available"};
    await refresh();
    click("Link WhatsApp");
    const phones = panel().querySelectorAll('input[type="tel"]');
    phones[0].value = "+15550120000";
    phones[1].value = "+15550120001";
    $(".msg-setup input[required][type=checkbox]").click();
    click("Show QR code");
    await wait(() => $(".msg-qr") && !$(".msg-qr").hidden, "pairing code");
    check(writes[9].scan.length === 32 && writes[10].scan === writes[9].scan, "private scan");
    report.device.state = "paired";
    report.linked_whatsapp = "Connected.";
    await refresh();
    click("Edit people");
    click("Add person");
    const inputs = panel().querySelectorAll(".msg-setup input:not([type=checkbox])");
    inputs[2].value = "Other";
    inputs[3].value = "+15550120002";
    $(".msg-setup input[type=checkbox]").click();
    $(".msg-setup input[required][type=checkbox]").click();
    click("Save people");
    await wait(() => find("Edit people"), "saving allowed people");
    check(writes[11].id === id && writes[11].contacts.length === 2 && writes[11].contacts[0].can_send && !writes[11].contacts[1].can_send && !writes[11].contacts[1].can_choose_bots && panel().textContent.includes("Other · …0002"), "allowed people");
    check(!panel().textContent.includes("1555012"), "phone numbers visible outside edit");
    click("Add bot");
    const remembered = field("token");
    remembered.value = secret;
    localStorage.removeItem("eva.session.token");
    window.dispatchEvent(new StorageEvent("storage", { key: "eva.session.token", storageArea: localStorage }));
    check(!remembered.value && !panel().querySelector("input") &&
      panel().textContent.includes("another tab"), "owner change kept a live form");
    setToken("sample-owner");
    draw("eva-web-preview");
    await wait(() => $(".msg-status")?.textContent.includes("Could not"), "inconsistent preview");
    check(!find("Add bot") && !find("Add number") && !panel().querySelector("input"), "preview accepted a live form");
    check(!violations.length && writes.length === 12 && launches.length === 1, "transport boundary");
    return "ok";
  } finally {
    release?.();
    clearSettingsSession();
    host.remove();
    setToken("");
    window.fetch = original;
    window.open = open;
    window.setTimeout = realTimer;
  }
})()
