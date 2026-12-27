// The page "Computers": every step of a sign-in, what a card says, and what its menu does. The
// answers are made up, so nothing here connects anywhere.
(async () => {
  const $ = (sel, root = document) => root.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("waiting for " + why + ". The page says: " + page().innerText.slice(0, 600));
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const top = () => [...document.querySelectorAll("dialog[open]")].pop();
  const page = () => top() || $("#main-content");
  const button = (text, root = page()) => [...root.querySelectorAll("button, a")].find(b => b.textContent.trim() === text);
  const press = (text, root) => { const b = button(text, root); check(b && !b.disabled, "no button " + text); b.click(); };
  const card = name => [...document.querySelectorAll(".machine-card")].find(c => $("h2", c).textContent === name);
  const menu = (name, entry) => {
    $('[aria-label="More for ' + name + '"]', card(name)).click();
    const names = [...document.querySelectorAll(".menu-item")];
    if (!entry) { const all = names.map(n => n.textContent.trim()); $('[aria-label="More for ' + name + '"]', card(name)).click(); return all; }
    names.find(n => n.textContent.trim() === entry).click();
  };
  const fit = why => check(document.documentElement.scrollWidth <= innerWidth + 1, why + " is wider than the screen");
  const title = () => $(".computer-steps h3")?.textContent;
  const says = (state, more = {}) => ({ state, text: "Words about it.", target: "mila@gpu-room", user: "mila", windows: false, ...more });

  const { renewAgingText } = await import("/ui/dom.js");
  const clock = Date.now;
  let offset = 0;
  const realSetInterval = window.setInterval, realClearInterval = window.clearInterval;
  const activeTimers = new Set();
  let timerPeriod = 0, maxTimers = 0;
  Date.now = () => clock() + offset;
  window.setInterval = (fn, ms, ...rest) => {
    const id = realSetInterval(fn, ms, ...rest);
    if (fn === renewAgingText) {
      timerPeriod = ms;
      activeTimers.add(id);
      if (activeTimers.size > maxTimers) maxTimers = activeTimers.size;
    }
    return id;
  };
  window.clearInterval = id => {
    activeTimers.delete(id);
    return realClearInterval(id);
  };
  let machines = [], screen = null, left = null, machineLoads = 0, tick = null, listed = 0, hangs = false;
  const steps = [], sent = [], original = window.fetch;
  const realTimer = window.setTimeout, realClear = window.clearTimeout;
  window.setTimeout = (run, ms, ...rest) => {
    if (ms === 10_000) {
      const id = realTimer(() => {}, 60_000);
      tick = { id, run: () => { if (tick?.id === id) { tick = null; run(...rest); } } };
      return id;
    }
    return realTimer(run, ms, ...rest);
  };
  window.clearTimeout = id => {
    if (tick?.id === id) tick = null;
    return realClear(id);
  };
  window.fetch = async (input, opts = {}) => {
    const { pathname, searchParams, origin } = new URL(input, location.href);
    if (origin !== location.origin) throw new Error("external request");
    const body = opts.body ? JSON.parse(opts.body) : null;
    if (pathname === "/api/local/machines") {
      machineLoads++;
      return Response.json({ checked_at: "2026-12-04T06:00:00Z", machines, add_command: "eva machines add <name> <user@host>" });
    }
    if (pathname === "/api/agents/screen-setup") { sent.push([pathname, body]); return Response.json(screen(body)); }
    if (pathname.startsWith("/api/local/other-evas/")) {
      const name = decodeURIComponent(pathname.split("/").pop());
      return Response.json({ name, answered_at: null, overview: null, chat_command: null,
        basics: { version: "0.24.1", running: true, update: "https://example.com/latest" },
        problem: { code: "too_old", text: "The Eva on " + name + " is version 0.24.1 too, but was made before it could show its agents." } });
    }
    if (pathname.startsWith("/api/local/other-evas") && ++listed) {
      // Who has seen this waits for news, and none come.
      if (searchParams.get("seen") === "1" && (hangs = true)) await new Promise((_, stop) => opts.signal.addEventListener("abort", () => stop(new DOMException("", "AbortError"))));
      return Response.json({ computers: [], version: 1, ask_again_seconds: 180 });
    }
    if (!pathname.startsWith("/api/local/computers/")) return original(input, opts);
    sent.push([pathname.split("/").pop(), body]);
    if (pathname.endsWith("/look")) return Response.json({ found: [{ name: "gpu-room", address: "gpu-room", from: "ssh", detail: "192.0.2.40" }] });
    if (pathname.endsWith("/remove")) { machines = machines.filter(m => m.target !== body.target); return Response.json({ ok: true, note: left }); }
    if (pathname.endsWith("/rename")) { machines = [{ ...machines[0], name: body.name }]; return Response.json({ ok: true }); }
    const step = steps.shift();
    if (step instanceof Response) return step;
    if (step?.state === "connected") machines = [step.machine];
    return Response.json(step);
  };
  const last = () => sent.at(-1);
  const online = { checked_at: "2026-12-04T06:00:00Z", reachable: true, kex_algorithm: "mlkem768x25519-sha256", pq_kex: true };
  const saved = { name: "gpu-room", target: "mila@gpu-room", system: "Fedora Linux 43", os: "posix", last_check: online,
    require_pq_kex: false, pair_command: "eva machines pair gpu-room", now_at: "192.0.2.77" };

  try {
    // Every page listens, so this one may be waiting for news of the list from before.
    (await import("/ui/other-evas.js")).forgetEva("");
    location.hash = "#/machines";
    // Without a computer the form is there at once. Nothing is looked for before a press.
    const address = await wait(() => $("#machine-target"), "the form");
    check($("h1").textContent === "Computers" && !sent.length && !button("Cancel"), "a quiet start");
    const userHint = $("#machine-user").closest(".studio-field")?.querySelector(".studio-sub")?.textContent;
    check(userHint === "The name of your account on that computer. On Windows, whoami shows it behind the backslash. Empty: the name you use here.",
      "user name field hint");
    press("Look for computers");
    await wait(() => button("Choose"), "the names");
    check($(".computer-found").textContent.includes("From your SSH settings · 192.0.2.40"), "where a name comes from");
    press("Choose");
    check(address.value === "gpu-room" && $("#machine-name").placeholder === "gpu-room", "the name is suggested");
    $("#machine-user").value = "mila";
    fit("the form");

    // A bad address comes back to the form.
    steps.push(Response.json({ error: "Write the user name once.", code: "bad_request" }, { status: 400 }));
    press("Connect");
    await wait(() => $("#main-content").textContent.includes("Write the user name once."), "the refusal");
    check($("#machine-target").value === "gpu-room", "the form lost the address");

    // Windows new_key with line, steps, carry: shows text, fingerprint, steps, line (with hint), carry; hides separate command.
    steps.push(says("new_key", {
      windows: true,
      fingerprint: "SHA256:win",
      command: "ssh-keygen -lf hidden-command",
      line: "Get-Content key.pub",
      on: "windows-box",
      program: "PowerShell as administrator",
      steps: ["Go to windows-box.", "Run the line and compare the fingerprint."],
      carry: "Send the line to windows-box, or open Eva there.",
    }));
    press("Connect");
    await wait(() => title() === "First time: check that this is your computer", "Windows new_key");
    const winNodes = [...$(".computer-steps").children];
    const winTextIdx = winNodes.findIndex(n => n.tagName === "P" && n.textContent === "Words about it.");
    const winKeyIdx = winNodes.findIndex(n => n.matches("code.computer-key") && n.textContent === "SHA256:win");
    const winStepsIdx = winNodes.findIndex(n => n.matches("ol.computer-do"));
    const winBoxIdx = winNodes.findIndex(n => n.matches(".cmd-box"));
    const winCarryIdx = winNodes.findIndex(n => n.matches(".studio-sub") && n.textContent === "Send the line to windows-box, or open Eva there.");
    check(winTextIdx >= 0 && winTextIdx < winKeyIdx && winKeyIdx < winStepsIdx && winStepsIdx < winBoxIdx && winBoxIdx < winCarryIdx,
      "Windows new_key order");
    check([...$(".computer-steps ol.computer-do").querySelectorAll("li")].map(li => li.textContent).join("|") ===
      "Go to windows-box.|Run the line and compare the fingerprint.", "Windows new_key steps");
    check(document.querySelectorAll(".computer-steps .cmd-box").length === 1 &&
      $(".computer-steps .cmd-code")?.textContent === "Get-Content key.pub" &&
      $(".computer-steps .cmd-hint")?.textContent === "On windows-box, in PowerShell as administrator" &&
      !$(".computer-steps").textContent.includes("hidden-command"), "Windows new_key hides separate command");
    fit("Windows new_key");
    steps.push(says("line", { windows: true, on: "windows-box", program: "PowerShell as administrator", line: "Get-Content key.pub" }));
    press("Yes, it is the same");
    await wait(() => title() === "Paste one line on windows-box", "after Windows new_key");
    check(last()[1].confirmed === "SHA256:win" && last()[1].pasted === true, "the yes asks whether the line has worked, and for no password");
    press("Back");
    await wait(() => $("#machine-target"), "back to form after Windows new_key");

    // First the key without line: shows the command to compare it, no steps list. No password before the yes.
    steps.push(says("new_key", { fingerprint: "SHA256:abc", command: "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub" }));
    press("Connect");
    await wait(() => title() === "First time: check that this is your computer", "the key");
    check($("#main-content").textContent.includes("SHA256:abc") && !$('.computer-steps input[type="password"]') &&
      !$(".computer-steps ol.computer-do") &&
      $(".computer-steps .cmd-code")?.textContent === "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub", "the fingerprint alone");
    check(JSON.stringify(last()[1]) === '{"address":"gpu-room","user":"mila","name":""}', "what the first try sends");
    fit("the key");
    steps.push(says("sign_in"));
    press("Yes, it is the same");
    const first = await wait(() => $('.computer-steps input[type="password"]'), "the password field");
    check(last()[1].confirmed === "SHA256:abc" && document.activeElement === first, "the yes names the key");
    check($(".computer-password").textContent.includes("Password of mila on gpu-room"), "whose password");

    // A wrong password: it is asked again, and the old one is gone.
    steps.push(says("wrong_password"));
    first.value = "correct horse";
    press("Sign in once");
    const second = await wait(() => $(".studio-note.error") && $('.computer-steps input[type="password"]'), "the second try");
    check(last()[1].password === "correct horse" && second.value === "" && first.value === "", "the password stayed in the page");

    // On Windows, sign_in notes that the PIN does not work.
    steps.push(says("sign_in", { windows: true }));
    second.value = "second try";
    press("Sign in once");
    await wait(() => $(".computer-password")?.textContent.includes("(not the PIN)"), "Windows PIN note");
    check($(".computer-password").textContent.includes("Password of mila on gpu-room (not the PIN)"), "Windows sign_in label");

    // The other way: a line to paste. Shows steps below text, carry below the line, keeps the box and
    // focus while polling, waits through transient states, and shows later only after the third "line" poll.
    const lineStep = () => says("line", {
      line: "echo key",
      on: "gpu-room",
      program: "PowerShell as administrator",
      steps: ["Go to gpu-room.", "Paste the line and press Enter."],
      carry: "Send the line to gpu-room, or open Eva there.",
      later: "Still waiting? Check that mila is your user name on gpu-room.",
    });
    steps.push(lineStep());
    press("No password? Paste a line");
    await wait(() => title() === "Paste one line on gpu-room" && tick, "the line");
    check(last()[1].line === true && !("password" in last()[1]), "asking for the line");
    const lineNodes = [...$(".computer-steps").children];
    const lineTextIdx = lineNodes.findIndex(n => n.tagName === "P" && n.textContent === "Words about it.");
    const lineStepsIdx = lineNodes.findIndex(n => n.matches("ol.computer-do"));
    const lineBoxIdx = lineNodes.findIndex(n => n.matches(".cmd-box"));
    const lineCarryIdx = lineNodes.findIndex(n => n.matches(".studio-sub") && n.textContent === "Send the line to gpu-room, or open Eva there.");
    check(lineTextIdx >= 0 && lineStepsIdx === lineTextIdx + 1 && lineBoxIdx > lineStepsIdx && lineCarryIdx === lineBoxIdx + 1,
      "line steps below text and carry below line");
    check([...$(".computer-steps ol.computer-do").querySelectorAll("li")].map(li => li.textContent).join("|") ===
      "Go to gpu-room.|Paste the line and press Enter.", "line steps items");
    check($('.computer-steps [role="status"]')?.textContent === "Eva looks every few seconds and goes on by herself.", "status line");
    check($(".computer-steps .cmd-hint")?.textContent === "On gpu-room, in PowerShell as administrator", "where to paste");
    check(!$(".computer-steps .studio-note.warn"), "later is not shown before three line polls");
    check(!button("Try again") && !button("Look again"), "no retry button while looking");
    fit("the line");

    const cmdBox = $(".computer-steps .cmd-box"), copyBtn = button("Copy");
    copyBtn.focus();
    const pollOnce = async (next, label) => {
      const n = sent.length;
      steps.push(next);
      tick.run();
      await wait(() => sent.length === n + 1 && tick, label);
    };
    // Poll 1: still "line" -> box and focus stay, no later note yet.
    await pollOnce(lineStep(), "first line poll");
    check(last()[1].pasted === true && last()[1].confirmed === "SHA256:abc" && !("password" in last()[1]), "pasted poll");
    check($(".computer-steps .cmd-box") === cmdBox && document.activeElement === copyBtn, "line redrew or moved focus");
    check(!$(".computer-steps .studio-note.warn"), "no later after first line poll");

    // Polls 2-4: no_answer, ssh_off, paused must keep waiting without losing the line or counting as "line".
    const awayText = "gpu-room does not answer right now. The line stays good, and Eva goes on looking.";
    for (const awayState of ["no_answer", "ssh_off", "paused"]) {
      await pollOnce(says(awayState), "transient " + awayState);
      check(title() === "Paste one line on gpu-room" && $(".computer-steps .cmd-box") === cmdBox && document.activeElement === copyBtn,
        awayState + " ended waiting or redrew line");
      check($('.computer-steps [role="status"]')?.textContent === awayText, awayState + " watching text");
      check(!$(".computer-steps .studio-note.warn"), awayState + " must not trigger later");
    }

    // Poll 5 (2nd "line" poll): first watching text returns; still no later note.
    await pollOnce(lineStep(), "second line poll");
    check($('.computer-steps [role="status"]')?.textContent === "Eva looks every few seconds and goes on by herself.", "first text returned");
    check(!$(".computer-steps .studio-note.warn"), "no later after second line poll");

    // Poll 6 (3rd "line" poll): later appears as warn note with role status.
    await pollOnce(lineStep(), "third line poll");
    const laterNote = $(".computer-steps .studio-note.warn");
    check(laterNote?.textContent === "Still waiting? Check that mila is your user name on gpu-room." &&
      laterNote.getAttribute("role") === "status", "later note after third line poll");
    check($(".computer-steps .cmd-box") === cmdBox && document.activeElement === copyBtn, "later kept box and focus");
    fit("line with later");

    // Polls 7-8: later stays through another transient state and another "line" poll without duplicating.
    await pollOnce(says("no_answer"), "transient after later");
    check($('.computer-steps [role="status"]')?.textContent === awayText &&
      $(".computer-steps .studio-note.warn") === laterNote, "later kept during transient away");
    await pollOnce(lineStep(), "fourth line poll");
    check($('.computer-steps [role="status"]')?.textContent === "Eva looks every few seconds and goes on by herself." &&
      document.querySelectorAll(".computer-steps .studio-note.warn").length === 1 &&
      $(".computer-steps .studio-note.warn") === laterNote, "later kept once on fourth line poll");

    // After 10 minutes (60 polls total, 8 done above) Eva stops looking on her own and shows "Look again".
    for (let i = 8; i < 60; i++) {
      const n = sent.length;
      steps.push(lineStep());
      tick.run();
      await wait(() => sent.length === n + 1 && (i < 59 ? tick : button("Look again")), "poll " + i);
    }
    check(!tick && button("Look again"), "stopped after 10 minutes");

    // Look again resumes, and a new answer moves on automatically without pressing anything.
    steps.push(lineStep());
    press("Look again");
    await wait(() => tick, "looking again");
    steps.push(says("changed_key", { command: "ssh-keygen -R gpu-room\neva machines pair gpu-room" }));
    tick.run();
    await wait(() => title() === "This may be another computer", "the changed key with its commands");
    check(getComputedStyle($(".computer-steps .cmd-code")).whiteSpace === "pre" && !button("Try again"), "one command in each line, and the last one tries again");
    press("Back");
    await wait(() => $("#machine-target"), "back to form after the changed key");
    steps.push(says("line", { line: "one line" }));
    press("Connect");
    await wait(() => tick, "looking once more");
    steps.push(says("changed_key", { command: "ssh-keygen -R gpu-room" }));
    tick.run();
    await wait(() => title() === "This may be another computer", "the changed key");
    check(!tick, "stopped looking once the step changed");
    check(!$('.computer-steps input[type="password"]') && !button("Yes, it is the same") && $("#main-content").textContent.includes("ssh-keygen -R gpu-room"), "a changed key offers a yes");

    // Not answering and switched off are told apart, each with where to look (Windows command + firewall bullet).
    for (const [state, name, all] of [["no_answer", "No answer", true], ["ssh_off", "SSH is switched off there", false]]) {
      steps.push(says(state));
      press("Try again");
      await wait(() => title() === name, name);
      const text = $("#main-content").textContent;
      check(text.includes("Remote Login") && text.includes("systemctl enable --now sshd") &&
        text.includes("Settings, System, Optional features: add OpenSSH Server. Then open PowerShell as administrator and run:"), "where to switch it on");
      const cmds = [...document.querySelectorAll(".computer-switches .cmd-code")].map(c => c.textContent);
      check(cmds.includes("Start-Service sshd; Set-Service sshd -StartupType Automatic"), "Windows sshd command box");
      check(text.includes("Is it on and awake?") === all, "what else to check");
      check(text.includes("Does a firewall there let SSH in? One that drops everything looks like a computer that is off.") === all,
        "firewall check only on no_answer");
      fit(name);
    }

    // add_key: "Not now" goes back without sending anything; "Yes, add the key" sends step.stamp as string.
    // A second add_key answer redraws with the new text and is never answered automatically.
    steps.push(says("add_key", { through: "laptop", stamp: "stamp-0", text: "laptop can already sign in to gpu-room. May Eva add her key there?" }));
    press("Try again");
    await wait(() => title() === "May Eva add her key?", "the add_key question");
    check($("#main-content").textContent.includes("laptop can already sign in to gpu-room"), "add_key names both computers");
    const beforeNotNow = sent.length;
    press("Not now");
    await wait(() => $("#machine-target"), "back to the form on Not now");
    check(sent.length === beforeNotNow, "Not now sent a request");

    steps.push(says("new_key", { fingerprint: "SHA256:def", command: "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub" }));
    press("Connect");
    await wait(() => button("Yes, it is the same"), "key before add_key");
    steps.push(says("add_key", { through: "laptop", stamp: "stamp-1", text: "laptop can already sign in to gpu-room. May Eva add her key there?" }));
    press("Yes, it is the same");
    await wait(() => title() === "May Eva add her key?", "add_key after new_key");
    const beforeFirstYes = sent.length;
    steps.push(says("add_key", { through: "studio-mac", stamp: "stamp-2", text: "studio-mac can now sign in to gpu-room. May Eva add her key there?" }));
    press("Yes, add the key");
    await wait(() => $("#main-content").textContent.includes("studio-mac can now sign in to gpu-room"), "redrawn add_key");
    check(last()[0] === "connect" && last()[1].yes === "stamp-1" && last()[1].confirmed === "SHA256:def", "first add_key sends string stamp");
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    check(sent.length === beforeFirstYes + 1, "changed add_key was answered automatically");
    // Connected: the card, and one question for the Eva there.
    online.checked_at = new Date(Date.now()).toISOString();
    steps.push(says("connected", { machine: saved }));
    press("Yes, add the key");
    await wait(() => card("gpu-room")?.textContent.includes("was made before it could show"), "the card");
    check(last()[0] === "connect" && last()[1].yes === "stamp-2" && last()[1].confirmed === "SHA256:def", "second add_key sends new stamp and confirmed");

    const box = card("gpu-room");
    const statusNode = [...box.querySelectorAll(".machine-card-line > span")].find(s => s.textContent === "Online, checked just now");
    check(statusNode, "the check age starts at just now: " + box.textContent);
    check(timerPeriod === 30000 && activeTimers.size === 1 && maxTimers === 1, "one 30s timer for check age");
    check(!statusNode.closest("[aria-live], [role=status], [role=alert]"), "check age is not a live region");
    const sentBeforeAge = sent.length;
    offset += 5 * 60_000;
    renewAgingText();
    check(statusNode.textContent === "Online, checked 5 min ago" && statusNode.isConnected && card("gpu-room") === box,
      "check age renews in place without redraw: " + statusNode.textContent);
    check(sent.length === sentBeforeAge, "renewing check age makes no requests");
    check(!$("#machine-target") && button("Add a computer") && button("Connect all my computers with each other"), "the form is folded away");
    check(box.textContent.includes("Fedora Linux 43") && box.textContent.includes("Online") && box.textContent.includes("Eva there: 0.24.1"), "the facts");
    check(!/key exchange|quantum|eva machines/i.test(box.textContent), "details on the card");
    check(button("See the latest version", box).href === "https://example.com/latest", "a dead end for an older Eva");
    check([...box.querySelectorAll("button, a")].length <= 3, "too many buttons");
    check(menu("gpu-room").join() === "Check now,Sign in again,Screen setup,Remote sessions,Name and nicknames,Details,Remove", "the menu: " + menu("gpu-room").join());
    fit("the card");

    menu("gpu-room", "Details");
    check(top().textContent.includes("Protected against future quantum computers") && top().textContent.includes("eva machines pair gpu-room") &&
      top().textContent.includes("Answers now at") && top().textContent.includes("192.0.2.77"), "Details");
    press("Close");

    // The button is there as soon as one saved computer answers, and not when none does.
    const other = { name: "windows-box", target: "user@windows-box", system: "Windows 11", os: "windows", last_check: online,
      require_pq_kex: false, pair_command: "eva machines pair windows-box" };
    machines = [{ ...other, last_check: { checked_at: online.checked_at, reachable: false, cause: "no_answer" } }];
    $("#refresh-btn").click();
    await wait(() => card("windows-box") && !card("gpu-room"), "one offline");
    check(!button("Connect all my computers with each other"), "nothing answers, nothing to connect");
    machines = [saved, other];
    $("#refresh-btn").click();
    await wait(() => button("Connect all my computers with each other"), "the Connect all button");
    fit("two online computers");

    // Nothing missing at the start: no primary Connect them button and no reload on close.
    const loadsBefore = machineLoads;
    steps.push({ here: "laptop", computers: [{ name: "laptop" }, { name: "gpu-room" }, { name: "windows-box" }],
      links: [{ from: "gpu-room", to: "windows-box", way: "works" }], stamp: "done-0" });
    press("Connect all my computers with each other");
    await wait(() => top()?.textContent.includes("All your computers can sign in to each other already."), "already connected");
    check(!button("Connect them"), "no Connect them when nothing is missing");
    press("Close");
    await wait(() => !top(), "closed already-connected sheet");
    check(machineLoads === loadsBefore, "closing without a change reloaded");

    // A plan with missing and cannot (with why and line), a 409 changed re-look, then yes with stamp.
    steps.push({
      here: "laptop",
      computers: [{ name: "laptop" }, { name: "gpu-room" }, { name: "windows-box" }],
      links: [
        { from: "gpu-room", to: "windows-box", way: "missing" },
        { from: "windows-box", to: "gpu-room", way: "cannot", why: "SSH is off on gpu-room.", line: "sudo systemctl enable --now sshd" },
      ],
      means: "Keep each of them locked.",
      stamp: "plan-1",
    });
    press("Connect all my computers with each other");
    await wait(() => button("Connect them"), "the plan");
    check(last()[0] === "together" && JSON.stringify(last()[1]) === "{}", "look sent empty body");
    check(top().textContent.includes("gpu-room can sign in to windows-box") &&
      top().textContent.includes("windows-box cannot sign in to gpu-room") &&
      !top().textContent.includes("windows-box can sign in to gpu-room") &&
      top().textContent.includes("SSH is off on gpu-room.") &&
      top().textContent.includes("sudo systemctl enable --now sshd") &&
      top().textContent.includes("Keep each of them locked."), "plan text");
    fit("connect computers plan");

    // 409 changed: shows the error text and looks again, then applies the new stamp.
    steps.push(Response.json({ code: "changed", error: "Your computers changed while you looked." }, { status: 409 }));
    steps.push({
      here: "laptop",
      computers: [{ name: "laptop" }, { name: "gpu-room" }, { name: "windows-box" }],
      links: [{ from: "gpu-room", to: "windows-box", way: "missing" }],
      stamp: "plan-2",
    });
    press("Connect them");
    await wait(() => top()?.textContent.includes("Your computers changed while you looked.") && button("Connect them"), "409 changed re-look");
    check(sent.at(-2)[1].stamp === "plan-1" && JSON.stringify(last()[1]) === "{}", "409 sent old stamp then looked again");

    const loadsBeforeApply = machineLoads;
    steps.push({
      here: "laptop",
      computers: [{ name: "laptop" }, { name: "gpu-room" }, { name: "windows-box" }],
      links: [{ from: "gpu-room", to: "windows-box", way: "works" }],
      stamp: "plan-2",
    });
    press("Connect them");
    await wait(() => top()?.textContent.includes("Done. All your computers can sign in to each other."), "done connecting");
    check(last()[0] === "together" && last()[1].stamp === "plan-2", "yes sent the exact stamp");
    check(machineLoads === loadsBeforeApply, "onChanged waits for close");
    press("Close");
    await wait(() => !top() && machineLoads > loadsBeforeApply, "onChanged ran on close");

    // Partial result after Connect them: shows what is left with its reason instead of Done.
    steps.push({
      here: "laptop",
      computers: [{ name: "laptop" }, { name: "gpu-room" }, { name: "windows-box" }],
      links: [{ from: "gpu-room", to: "windows-box", way: "missing" }],
      stamp: "plan-3",
    });
    press("Connect all my computers with each other");
    await wait(() => button("Connect them"), "plan for partial result");
    steps.push({
      here: "laptop",
      computers: [{ name: "laptop" }, { name: "gpu-room" }, { name: "windows-box" }],
      links: [{ from: "gpu-room", to: "windows-box", way: "cannot", why: "windows-box refused the key." }],
      stamp: "plan-3",
    });
    press("Connect them");
    await wait(() => top()?.textContent.includes("windows-box refused the key."), "partial result reason");
    check(top().textContent.includes("gpu-room cannot sign in to windows-box") &&
      !top().textContent.includes("Done. All your computers"), "partial result uses cannot and does not claim Done");
    press("Close");
    await wait(() => !top() && button("Connect all my computers with each other"), "closed partial result");

    // Connect computers: two of four computers away shows exactly two entries (reasons at computers not repeated).
    steps.push({
      here: "laptop",
      computers: [
        { name: "laptop" },
        { name: "gpu-room" },
        { name: "box-a", why: "box-a does not answer." },
        { name: "box-b", why: "box-b does not answer." },
      ],
      links: [
        { from: "laptop", to: "gpu-room", way: "works" },
        { from: "gpu-room", to: "laptop", way: "works" },
        { from: "laptop", to: "box-a", way: "cannot", why: "box-a does not answer." },
        { from: "box-a", to: "laptop", way: "cannot", why: "box-a does not answer." },
        { from: "gpu-room", to: "box-a", way: "cannot", why: "box-a does not answer." },
        { from: "box-a", to: "gpu-room", way: "cannot", why: "box-a does not answer." },
        { from: "laptop", to: "box-b", way: "cannot", why: "box-b does not answer." },
        { from: "box-b", to: "laptop", way: "cannot", why: "box-b does not answer." },
        { from: "gpu-room", to: "box-b", way: "cannot", why: "box-b does not answer." },
        { from: "box-b", to: "gpu-room", way: "cannot", why: "box-b does not answer." },
        { from: "box-a", to: "box-b", way: "cannot", why: "box-a does not answer." },
        { from: "box-b", to: "box-a", way: "cannot", why: "box-b does not answer." },
      ],
      stamp: "plan-away",
    });
    press("Connect all my computers with each other");
    await wait(() => top()?.textContent.includes("Nothing Eva can connect on her own."), "two of four away");
    const awayItems = [...top().querySelectorAll(".together-problem")];
    check(awayItems.length === 2, "expected 2 entries for two away computers, got " + awayItems.length);
    check(awayItems.map(li => $("strong", li).textContent).join() === "box-a,box-b", "only the two away computers listed");
    check(!top().textContent.includes("cannot sign in to"), "away reasons must not repeat as direction entries");
    fit("two of four away");
    press("Close");
    await wait(() => !top(), "closed two of four away");

    // Connect computers: computer command box with hint, and directions grouped by why + line.
    steps.push({
      here: "laptop",
      computers: [
        { name: "laptop", why: "SSH is switched off on laptop.", command: "sudo systemctl enable --now sshd" },
        { name: "gpu-room" },
        { name: "windows-box" },
        { name: "studio-mac" },
      ],
      links: [
        { from: "windows-box", to: "gpu-room", way: "missing" },
        { from: "gpu-room", to: "laptop", way: "cannot", why: "SSH is switched off on laptop." },
        { from: "windows-box", to: "laptop", way: "cannot", why: "SSH is switched off on laptop." },
        { from: "gpu-room", to: "windows-box", way: "cannot", why: "The Eva on gpu-room is too old." },
        { from: "gpu-room", to: "studio-mac", way: "cannot", why: "The Eva on gpu-room is too old." },
        { from: "windows-box", to: "studio-mac", way: "cannot", why: "Paste on studio-mac.", line: "echo key-1" },
        { from: "laptop", to: "studio-mac", way: "cannot", why: "Paste on studio-mac.", line: "echo key-1" },
        { from: "studio-mac", to: "windows-box", way: "cannot", why: "Paste on studio-mac.", line: "echo key-2" },
      ],
      means: "Keep each of them locked.",
      stamp: "plan-group",
    });
    press("Connect all my computers with each other");
    await wait(() => button("Connect them"), "grouped plan");
    const grouped = [...top().querySelectorAll(".together-problem")];
    check(grouped.length === 4, "expected 4 problem entries, got " + grouped.length);
    check($("strong", grouped[0]).textContent === "laptop" &&
      $(".studio-sub", grouped[0])?.textContent === "SSH is switched off on laptop." &&
      $(".cmd-code", grouped[0])?.textContent === "sudo systemctl enable --now sshd" &&
      $(".cmd-hint", grouped[0])?.textContent === "On this computer, in a terminal", "computer command box with hint");
    check([...grouped[1].querySelectorAll("strong")].map(s => s.textContent).join("|") ===
      "gpu-room cannot sign in to windows-box|gpu-room cannot sign in to studio-mac" &&
      grouped[1].querySelectorAll(".studio-sub").length === 1 &&
      $(".studio-sub", grouped[1])?.textContent === "The Eva on gpu-room is too old.", "directions grouped by shared why");
    check([...grouped[2].querySelectorAll("strong")].map(s => s.textContent).join("|") ===
      "windows-box cannot sign in to studio-mac|laptop cannot sign in to studio-mac" &&
      grouped[2].querySelectorAll(".cmd-box").length === 1 &&
      $(".cmd-code", grouped[2])?.textContent === "echo key-1" &&
      $("strong", grouped[3]).textContent === "studio-mac cannot sign in to windows-box" &&
      $(".cmd-code", grouped[3])?.textContent === "echo key-2", "grouped by why + line");
    check(!top().textContent.includes("gpu-room cannot sign in to laptop") &&
      !top().textContent.includes("windows-box cannot sign in to laptop"), "computer why not repeated for directions");
    fit("grouped connect problems");
    press("Close");
    await wait(() => !top(), "closed grouped plan");

    machines = [saved];
    $("#refresh-btn").click();
    await wait(() => card("gpu-room") && !card("windows-box"), "back to one computer");

    // The screen helper: the same number does not say that it fits, and one from somebody else can go.
    const helper = more => ({ platform: "linux-x86_64", version: "0.24.1", state: "other", installed: "0.24.1", browser: true, desktop: true,
      files: true, terminal: true, missing: [], fits: false, installable: false, replaceable: true, ...more });
    screen = body => helper(body.op === "install" ? { state: "installed", fits: true, replaceable: false } : {});
    menu("gpu-room", "Screen setup");
    await wait(() => button("Replace it"), "a way out");
    check(top().textContent.includes("eva-d.old") && last()[1].op === "check", "what happens to the old file");
    fit("Screen setup");
    press("Replace it");
    await wait(() => top().textContent.includes("Ready."), "the new helper");
    check(last()[1].replace === true && last()[1].confirmed === true && last()[1].previous === "0.24.1", "the yes for the replacement");
    screen = () => helper({ state: "installed", replaceable: false });
    press("Check again");
    await wait(() => top().textContent.includes("No matching helper has been published yet."), "an equal number that does not fit");
    press("Done");

    menu("gpu-room", "Name and nicknames");
    $("input", top()).value = "attic";
    await wait(() => hangs, "the page waits for news");
    const before = listed;
    press("Save");
    await wait(() => card("attic"), "the new name");
    await wait(() => listed > before, "the list with its Eva is read again at once");
    check(last()[0] === "rename" && last()[1].target === "mila@gpu-room", "Rename");

    // What went wrong is said on the card. A refused sign-in is not a computer that is off.
    const failed = (cause, more = {}) => ({ ...saved, ...more, last_check: { checked_at: online.checked_at, reachable: false, error: "Long words.", cause } });
    for (const [cause, chip, offer] of [["sign_in", "Sign-in refused", "Sign in again"], ["changed_key", "Key changed", "Sign in again"],
      ["new_key", "Not confirmed", "Sign in again"], ["no_answer", "No answer", "Check now"], ["ssh_off", "SSH is off", "Check now"], ["paused", "Wait a moment", "Check now"], ["other", "Not connected", "Check now"]]) {
      machines = [failed(cause)];
      $("#refresh-btn").click();
      await wait(() => card("gpu-room")?.textContent.includes(chip) && button(offer, card("gpu-room")), chip);
      check(!card("gpu-room").textContent.includes("Not reachable"), "the old words");
      check(cause !== "other" || card("gpu-room").textContent.includes("Long words."), "an unknown reason");
      fit(chip);
    }

    // A card with repair replaces the fixed sentence, keeps one button, and drops warning colour when yours is false.
    machines = [failed("sign_in", { repair: { text: "gpu-room lost Eva's key after an update.", command: "eva machines pair gpu-room", yours: true } })];
    $("#refresh-btn").click();
    await wait(() => card("gpu-room")?.textContent.includes("lost Eva's key"), "repair yours true");
    const warnCard = card("gpu-room");
    check($(".computer-trouble .studio-note.warn", warnCard)?.textContent === "gpu-room lost Eva's key after an update.", "repair text in warn note");
    check(!warnCard.textContent.includes("It refused Eva's key."), "fixed sentence replaced");
    check([...warnCard.querySelectorAll(".machine-card-actions .studio-row button")].map(b => b.textContent.trim()).join() === "Sign in again", "one button on repair sign_in");

    machines = [failed("no_answer", { repair: { text: "gpu-room is asleep right now.", yours: false } })];
    $("#refresh-btn").click();
    await wait(() => card("gpu-room")?.textContent.includes("is asleep right now"), "repair yours false");
    const quietCard = card("gpu-room");
    check(!$(".computer-trouble .studio-note.warn", quietCard) && $(".computer-trouble .studio-sub", quietCard)?.textContent === "gpu-room is asleep right now.", "quiet line without warning colour");
    check([...quietCard.querySelectorAll(".machine-card-actions .studio-row button")].map(b => b.textContent.trim()).join() === "Check now", "one button on repair no_answer");
    fit("repair quiet");

    // Sign in again: closing the sheet or leaving the page during "line" stops looking by itself.
    machines = [failed("sign_in")];
    $("#refresh-btn").click();
    await wait(() => card("gpu-room")?.textContent.includes("Sign-in refused"), "the refused sign-in");
    steps.push(lineStep());
    press("Sign in again", card("gpu-room"));
    await wait(() => title() === "Paste one line on gpu-room" && tick, "line in sign-in sheet");
    press("Back");
    await wait(() => !top(), "sheet closed from line");
    check(!tick, "closing the sheet stopped looking");

    // Leaving the page while "line" is open in Add a computer also stops looking.
    press("Add a computer");
    await wait(() => $("#machine-target"), "form for page-leave check");
    $("#machine-target").value = "gpu-room";
    $("#machine-user").value = "mila";
    steps.push(lineStep());
    press("Connect");
    await wait(() => title() === "Paste one line on gpu-room" && tick, "line before leaving page");
    location.hash = "#/settings";
    await wait(() => document.body.dataset.page === "settings", "left to settings");
    check(!tick, "leaving the page stopped looking");
    location.hash = "#/machines";
    await wait(() => card("gpu-room"), "back on computers");
    press("Cancel");
    await wait(() => !$("#machine-target"), "cancelled draft form");

    steps.push(says("sign_in"));
    press("Sign in again", card("gpu-room"));
    await wait(() => $('.computer-steps input[type="password"]', top()), "the password of a saved computer");
    check(last()[1].again === true && last()[1].address === "mila@gpu-room", "signing in again");
    steps.push(says("connected", { machine: saved }));
    $('.computer-steps input[type="password"]', top()).value = "x";
    press("Sign in once");
    await wait(() => !top() && card("gpu-room")?.textContent.includes("Online"), "signed in again");

    // Remove asks once, offers the key, and says when the key had to stay.
    left = "Eva could not take its key off that computer.";
    menu("gpu-room", "Remove");
    check($("input[type=checkbox]", top()).checked, "the key is offered");
    press("Remove");
    await wait(() => top()?.textContent.includes(left), "the key that stayed");
    check(last()[0] === "remove" && last()[1].key === true, "Remove");
    press("Close");
    await wait(() => $("#machine-target") && !$(".machine-card"), "an empty page");
    check(renewAgingText() === 0 && activeTimers.size === 0, "aging timer stops once no card remains");
    return "ok";
  } catch (error) {
    return String(error.stack || error);
  } finally {
    window.fetch = original;
    window.setInterval = realSetInterval;
    window.clearInterval = realClearInterval;
    Date.now = clock;
    window.setTimeout = realTimer;
    window.clearTimeout = realClear;
  }
})()
